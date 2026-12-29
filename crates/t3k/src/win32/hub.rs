//! The hub: a message-only window, one in the process, on the UI thread. It
//! holds what must outlive any single window: the panes wake the UI thread
//! through it, it runs the timer that brings frames while the system is in a
//! modal loop, for all windows at once, and it owns the clipboard.
//!
//! Like the window procedure, its procedure only records what happened.

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, HWND_MESSAGE,
    KillTimer, PostMessageW, PostQuitMessage, RegisterClassExW, SetTimer, SetWindowLongPtrW,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_NCCREATE, WM_NCDESTROY, WM_TIMER, WNDCLASSEXW,
};
use windows::core::{Error, HSTRING, PCWSTR};

use t3k_core::model::PaneId;
use t3k_core::session::SessionEnd;

use crate::branding::APP_ID;
use crate::win32::clipboard::SystemClipboard;
use crate::win32::drop::Ole;
use crate::win32::window::{MODAL_TIMER_MS, guarded, stored};

/// Posted by a pane thread when its pane has something new; `wparam` is the
/// number of the pane.
const WM_HUB_PANE: u32 = WM_APP + 1;
/// Posted when another thread has left a text for the UI thread.
const WM_HUB_NOTICE: u32 = WM_APP + 2;
/// Posted when requests wait for the UI thread.
const WM_HUB_REQUEST: u32 = WM_APP + 3;
/// The timer that drives frames inside a modal loop.
const TIMER: usize = 1;
/// Woken panes kept between two turns of the loop. A pane has one wake on its
/// way, so this is far above what the panes of a process can send; only messages
/// that are not ours could reach it.
const MAX_WOKEN: usize = 4096;

/// What the application says after it was called from inside a modal loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalDraw {
    /// Something still waits to be drawn: call again.
    Again,
    /// Nothing waits until this long from now: call again then, or sooner if a
    /// wake or paint request comes.
    Later(Duration),
    /// The application could not look, for it is in use: call again.
    Busy,
    /// Nothing waits. The next wake or paint request starts the calls again.
    Idle,
}

/// Draws all windows from inside a modal loop.
type ModalHandler = Box<dyn FnMut() -> ModalDraw>;

/// Hears what Windows says about the end of the logon session.
type EndHandler = Box<dyn FnMut(SessionEnd)>;

/// The latest text another thread left for the UI thread.
type Notice = Arc<Mutex<Option<String>>>;

/// What the procedure of the hub and the windows of the hub share.
#[derive(Default)]
pub(super) struct HubState {
    /// The hub window as a number; zero once it is destroyed.
    hwnd: Cell<isize>,
    /// The panes woken since the application last took them, each once.
    woken: Cell<Vec<PaneId>>,
    timed: Cell<Option<PaneId>>,
    /// When the first wake of the timed pane was received that nothing has
    /// taken yet.
    woke_at: Cell<Option<Instant>>,
    modal: RefCell<Option<ModalHandler>>,
    end: RefCell<Option<EndHandler>>,
    /// Windows that are in a modal loop.
    modal_windows: Cell<u32>,
    /// The interval of the modal timer in milliseconds, 0 while there is none.
    timer: Cell<u32>,
    failure: RefCell<Option<String>>,
    notice: Notice,
    /// OLE for the drop targets of the windows of the hub, set up by the first
    /// of them. It is undone with this state, after the last window.
    pub(super) ole: OnceCell<Ole>,
}

impl HubState {
    /// Tells the application what Windows says about the end of the logon
    /// session. It is called from a window procedure.
    pub(super) fn session_end(&self, said: SessionEnd) {
        // Busy only if the handler itself caused the message.
        if let Ok(mut handler) = self.end.try_borrow_mut()
            && let Some(handler) = handler.as_mut()
        {
            handler(said);
        }
    }

    /// See [`Hub::notifier`].
    pub(super) fn notifier(&self) -> HubNotifier {
        HubNotifier {
            hwnd: self.hwnd.get(),
            notice: Arc::clone(&self.notice),
        }
    }

    fn window(&self) -> Option<HWND> {
        match self.hwnd.get() {
            0 => None,
            hwnd => Some(HWND(hwnd as *mut c_void)),
        }
    }

    fn pane_woke(&self, pane: PaneId) {
        let mut woken = self.woken.take();
        if woken.len() < MAX_WOKEN && !woken.contains(&pane) {
            woken.push(pane);
        }
        self.woken.set(woken);
        if self.timed.get() == Some(pane) && self.woke_at.get().is_none() {
            self.woke_at.set(Some(Instant::now()));
        }
    }

    pub(super) fn fail(&self, message: String) {
        if let Ok(mut failure) = self.failure.try_borrow_mut() {
            failure.get_or_insert(message);
        }
    }

    pub(super) fn in_modal(&self) -> bool {
        self.modal_windows.get() > 0
    }

    /// Records whether a window is in a modal loop. `counted` is the flag of
    /// that window that says whether it is in the count.
    pub(super) fn window_modal(&self, counted: &Cell<bool>, modal: bool) {
        if counted.replace(modal) == modal {
            return;
        }
        let count = self.modal_windows.get();
        self.modal_windows.set(if modal {
            count.saturating_add(1)
        } else {
            count.saturating_sub(1)
        });
        if !self.in_modal() {
            self.set_timer(0);
        }
    }

    /// Makes sure that the application is called soon, if a modal loop is on.
    pub(super) fn arm_timer(&self) {
        if self.in_modal() {
            self.set_timer(MODAL_TIMER_MS);
        }
    }

    pub(super) fn timer_running(&self) -> bool {
        self.timer.get() != 0
    }

    /// Makes the modal timer fire every `interval` milliseconds, or removes it
    /// with 0.
    fn set_timer(&self, interval: u32) {
        if interval == self.timer.get() {
            return;
        }
        let Some(hwnd) = self.window() else {
            self.timer.set(0);
            return;
        };
        // SAFETY: our own window; no timer function is passed. A timer of the
        // same identifier is replaced.
        unsafe {
            if interval != 0 {
                // Zero means that no timer was made, and then one that runs
                // goes on as it was; a later message tries again.
                if SetTimer(Some(hwnd), TIMER, interval, None) != 0 {
                    self.timer.set(interval);
                }
            } else {
                // Fails only if the window is gone, and the timer with it.
                let _ = KillTimer(Some(hwnd), TIMER);
                self.timer.set(0);
            }
        }
    }

    /// Lets the application draw while its own loop does not run.
    pub(super) fn run_modal(&self) {
        // Busy means that the handler itself caused this message; the outer
        // call decides about the timer.
        let Ok(mut handler) = self.modal.try_borrow_mut() else {
            return;
        };
        let draw = handler
            .as_mut()
            .map_or(ModalDraw::Idle, |handler| handler());
        drop(handler);
        let interval = match draw {
            ModalDraw::Again | ModalDraw::Busy => MODAL_TIMER_MS,
            // Rounded up, so that it is not early by a part of a millisecond.
            ModalDraw::Later(wait) => u32::try_from(wait.as_micros().div_ceil(1000))
                .unwrap_or(u32::MAX)
                .max(MODAL_TIMER_MS),
            ModalDraw::Idle => 0,
        };
        self.set_timer(if self.in_modal() { interval } else { 0 });
    }
}

/// Lets a pane thread tell the UI thread that its pane has something new.
#[derive(Debug, Clone, Copy)]
pub struct HubWaker {
    /// The window handle as a number: a handle is only an identifier, and
    /// posting to one that is gone fails.
    hwnd: isize,
}

impl HubWaker {
    /// Says that `pane` has something new. Returns whether the message was
    /// posted; if not (the queue is full, or the hub is gone) the caller tries
    /// again or gives up.
    pub fn post(self, pane: PaneId) -> bool {
        let hwnd = HWND(self.hwnd as *mut c_void);
        let number = WPARAM(pane.get() as usize);
        // SAFETY: posting passes no pointers, and the system checks the handle.
        unsafe { PostMessageW(Some(hwnd), WM_HUB_PANE, number, LPARAM(0)) }.is_ok()
    }
}

/// Lets a thread that has one thing to say tell it to the user through the UI
/// thread. A newer text takes the place of one that was not taken yet.
#[derive(Debug)]
pub struct HubNotifier {
    /// As in [`HubWaker`].
    hwnd: isize,
    notice: Notice,
}

impl HubNotifier {
    /// Leaves `text` and wakes the UI thread. After the hub is gone there is
    /// nobody to tell.
    pub fn tell(self, text: String) {
        // Nothing panics while the lock is held, so it guards no broken state.
        *self.notice.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
        let hwnd = HWND(self.hwnd as *mut c_void);
        // SAFETY: posting passes no pointers, and the system checks the handle.
        // A failure leaves the text for the next turn of the loop.
        let _ = unsafe { PostMessageW(Some(hwnd), WM_HUB_NOTICE, WPARAM(0), LPARAM(0)) };
    }
}

/// Lets a thread that has left something in a channel tell the UI thread: the one
/// that takes requests from outside, which keeps to one message on its way at a
/// time, and one that has looked at a pane, which posts once.
#[derive(Debug, Clone, Copy)]
pub struct HubRequestWaker {
    /// As in [`HubWaker`].
    hwnd: isize,
}

impl HubRequestWaker {
    /// Returns whether the message was posted, as [`HubWaker::post`].
    pub fn post(self) -> bool {
        let hwnd = HWND(self.hwnd as *mut c_void);
        // SAFETY: posting passes no pointers, and the system checks the handle.
        unsafe { PostMessageW(Some(hwnd), WM_HUB_REQUEST, WPARAM(0), LPARAM(0)) }.is_ok()
    }
}

/// The hub window of this thread, destroyed when dropped.
pub struct Hub {
    /// The window procedure reads this through the pointer in the window.
    state: Rc<HubState>,
}

/// Registers the class of the hub; more than once is no error.
fn register_class(name: &HSTRING) -> Result<HINSTANCE, String> {
    let failed = |e: Error| format!("registering the hub window class failed: {e}");
    // SAFETY: the class name is NUL-terminated and copied by the call, the
    // window procedure has the required signature and the struct is fully
    // initialised.
    unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None).map_err(failed)?);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(hubproc),
            hInstance: instance,
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            let error = Error::from_thread();
            if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                return Err(failed(error));
            }
        }
        Ok(instance)
    }
}

impl Hub {
    /// Makes the hub on the calling thread, which must be the one that pumps
    /// messages.
    pub fn create() -> Result<Self, String> {
        let name = HSTRING::from(format!("{APP_ID}-hub"));
        let instance = register_class(&name)?;
        let state = Rc::new(HubState::default());
        // SAFETY: the class is registered; the create parameter is the pointer
        // the window procedure stores, and `state` lives as long as the window
        // because `Hub` owns it.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                &name,
                None,
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(instance),
                Some(Rc::as_ptr(&state).cast()),
            )
        }
        .map_err(|e| format!("creating the hub window failed: {e}"))?;
        state.hwnd.set(hwnd.0 as isize);
        Ok(Self { state })
    }

    pub(super) fn shared(&self) -> Rc<HubState> {
        Rc::clone(&self.state)
    }

    fn hwnd(&self) -> HWND {
        HWND(self.state.hwnd.get() as *mut c_void)
    }

    pub fn waker(&self) -> HubWaker {
        HubWaker {
            hwnd: self.state.hwnd.get(),
        }
    }

    pub fn notifier(&self) -> HubNotifier {
        self.state.notifier()
    }

    pub fn request_waker(&self) -> HubRequestWaker {
        HubRequestWaker {
            hwnd: self.state.hwnd.get(),
        }
    }

    /// The text another thread has left since the last call.
    pub fn take_notice(&self) -> Option<String> {
        self.state
            .notice
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// Puts into `into`, in place of what it held, the panes woken since the
    /// last call, each once. No allocation once the vectors have grown.
    pub fn take_woken(&self, into: &mut Vec<PaneId>) {
        into.clear();
        let mut woken = self.state.woken.take();
        into.append(&mut woken);
        self.state.woken.set(woken);
    }

    /// Notes from now on when a wake of `pane` is received; `None` stops it.
    pub fn time_wakes(&self, pane: Option<PaneId>) {
        self.state.timed.set(pane);
        self.state.woke_at.set(None);
    }

    /// When the wake of the timed pane was received that `pane` acknowledges
    /// now.
    pub fn take_wake_time(&self, pane: PaneId) -> Option<Instant> {
        if self.state.timed.get() == Some(pane) {
            self.state.woke_at.take()
        } else {
            None
        }
    }

    /// Sets what draws all windows while a modal loop of the system runs. It is
    /// called from inside a window procedure, so it must take the application
    /// with `try_borrow_mut` and answer [`ModalDraw::Busy`] if it cannot. It
    /// must not keep the application alive (capture a `Weak`).
    pub fn set_modal_handler(&self, handler: ModalHandler) {
        if let Ok(mut slot) = self.state.modal.try_borrow_mut() {
            *slot = Some(handler);
        }
    }

    /// Sets what hears of the end of the logon session, which every window of
    /// the hub is told of. It is called from inside a window procedure, so it
    /// must take the application with `try_borrow_mut`, and it must not keep
    /// it alive (capture a `Weak`). Windows may stop the program as soon as it
    /// returns.
    pub fn set_end_handler(&self, handler: EndHandler) {
        if let Ok(mut slot) = self.state.end.try_borrow_mut() {
            *slot = Some(handler);
        }
    }

    /// Whether any window of this hub is in a modal loop.
    pub fn in_modal(&self) -> bool {
        self.state.in_modal()
    }

    // For the tests; a window asks the hub through the state they share.
    #[cfg(test)]
    pub fn modal_timer_running(&self) -> bool {
        self.state.timer_running()
    }

    /// What went wrong inside the procedure of the hub or of any of its
    /// windows, the modal handler and the menu state handlers included; kept
    /// when the window is gone. The application polls this after each pump,
    /// before it takes a `false` from the pump for a normal end.
    /// [`Events::take_failure`](crate::win32::window::Events::take_failure) is
    /// for a window made with `Window::create`.
    pub fn take_failure(&self) -> Option<String> {
        self.state.failure.try_borrow_mut().ok()?.take()
    }

    /// The Windows clipboard, used on behalf of the hub, so that it does not
    /// depend on any window that can be closed.
    pub fn clipboard(&self) -> SystemClipboard {
        SystemClipboard::new(self.hwnd())
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        let hwnd = self.hwnd();
        self.state.set_timer(0);
        self.state.hwnd.set(0);
        // SAFETY: clearing the pointer first keeps the window procedure away
        // from the state. A failure to destroy leaves nothing to do.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// The pane a wake message names; `None` for a number that names none.
fn pane_of(wparam: WPARAM) -> Option<PaneId> {
    u32::try_from(wparam.0).ok().and_then(PaneId::new)
}

extern "system" fn hubproc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_NCCREATE {
        // SAFETY: for WM_NCCREATE, lparam points to the CREATESTRUCTW whose
        // create parameter is the `HubState` passed to CreateWindowExW.
        unsafe {
            if let Some(create) = (lparam.0 as *const CREATESTRUCTW).as_ref() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            }
        }
    }
    // Taken before the message is handled, so that a failure has its place
    // whatever the handler has destroyed.
    // SAFETY: the slot of a hub window holds zero or its `HubState`.
    let state = unsafe { stored::<HubState>(hwnd) };
    guarded(
        || handle(hwnd, state.as_deref(), message, wparam, lparam),
        || {
            // The panic hook has already logged it. End the message loop.
            if let Some(state) = &state {
                state.fail(crate::log::panic_notice("the hub window"));
            }
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        },
    )
}

fn handle(
    hwnd: HWND,
    state: Option<&HubState>,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(state) = state {
        match message {
            WM_HUB_PANE => {
                if let Some(pane) = pane_of(wparam) {
                    state.pane_woke(pane);
                    // Only recorded, as for a window: the timer picks it up,
                    // after the input that moves or closes the menu.
                    state.arm_timer();
                }
                return LRESULT(0);
            }
            // Only a wake: the text or the requests are taken with the input,
            // from a modal loop by the timer.
            WM_HUB_NOTICE | WM_HUB_REQUEST => {
                state.arm_timer();
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == TIMER => {
                if state.in_modal() {
                    state.run_modal();
                } else {
                    state.set_timer(0);
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                state.hwnd.set(0);
                // SAFETY: the window is going away; forget the pointer.
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            }
            _ => {}
        }
    }
    // SAFETY: forwards the unchanged arguments.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::Duration;

    use super::*;
    use crate::win32::window::{pump, wait};

    fn pane(number: u32) -> PaneId {
        PaneId::new(number).expect("not zero")
    }

    /// Windows and their messages belong to a thread, so every test that makes
    /// one has a thread of its own.
    fn on_own_thread(test: impl FnOnce() + Send + 'static) {
        std::thread::spawn(test).join().expect("the test thread");
    }

    /// Pumps until `done` or for ten seconds: on a busy machine a timer can
    /// take a while.
    fn pump_until(mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        let mut messages = 0;
        while !done() && Instant::now() < end {
            wait(None, Some(Duration::from_millis(5))).expect("wait");
            assert!(pump(&mut messages), "the loop was told to quit");
        }
    }

    fn send(hub: &Hub, message: u32, wparam: usize) {
        // SAFETY: a message without pointers to a window of this thread.
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                hub.hwnd(),
                message,
                Some(WPARAM(wparam)),
                None,
            );
        }
    }

    #[test]
    fn wakes_from_many_threads_all_arrive() {
        on_own_thread(|| {
            const THREADS: u32 = 8;
            const PANES_EACH: u32 = 25;
            let hub = Hub::create().expect("hub");
            let waker = hub.waker();
            let threads: Vec<_> = (0..THREADS)
                .map(|thread| {
                    std::thread::spawn(move || {
                        let first = thread * PANES_EACH + 1;
                        (first..first + PANES_EACH).all(|number| waker.post(pane(number)))
                    })
                })
                .collect();
            for thread in threads {
                assert!(thread.join().expect("poster"), "a post failed");
            }
            let mut all = Vec::new();
            let mut batch = vec![pane(9999)];
            pump_until(|| {
                hub.take_woken(&mut batch);
                all.extend_from_slice(&batch);
                all.len() >= (THREADS * PANES_EACH) as usize
            });
            all.sort();
            let expected: Vec<_> = (1..=THREADS * PANES_EACH).map(pane).collect();
            assert_eq!(all, expected);
            hub.take_woken(&mut batch);
            assert!(batch.is_empty(), "what was taken comes again");
        });
    }

    #[test]
    fn a_text_from_another_thread_arrives_once() {
        on_own_thread(|| {
            let hub = Hub::create().expect("hub");
            assert_eq!(hub.take_notice(), None);
            let (first, second) = (hub.notifier(), hub.notifier());
            std::thread::spawn(move || {
                first.tell("first".to_owned());
                second.tell("second".to_owned());
            })
            .join()
            .expect("the teller");
            let mut messages = 0;
            assert!(pump(&mut messages));
            assert_eq!(messages, 2, "the loop is woken");
            assert_eq!(hub.take_notice().as_deref(), Some("second"));
            assert_eq!(hub.take_notice(), None);
            // Telling a hub that is gone does nothing.
            let late = hub.notifier();
            drop(hub);
            late.tell("late".to_owned());
        });
    }

    #[test]
    fn a_pane_woken_twice_is_listed_once() {
        on_own_thread(|| {
            let hub = Hub::create().expect("hub");
            for number in [3, 1, 3, 3, 1] {
                assert!(hub.waker().post(pane(number)));
            }
            let mut messages = 0;
            assert!(pump(&mut messages));
            let mut woken = Vec::new();
            hub.take_woken(&mut woken);
            assert_eq!(woken, [pane(3), pane(1)]);
        });
    }

    #[test]
    fn the_list_of_woken_panes_is_bounded() {
        let state = HubState::default();
        for number in 1..=MAX_WOKEN as u32 + 10 {
            state.pane_woke(pane(number));
        }
        assert_eq!(state.woken.take().len(), MAX_WOKEN);
    }

    #[test]
    fn numbers_that_name_no_pane_are_ignored() {
        on_own_thread(|| {
            let hub = Hub::create().expect("hub");
            let mut bad = vec![0];
            #[cfg(target_pointer_width = "64")]
            bad.extend([u32::MAX as usize + 1, usize::MAX]);
            for number in bad {
                send(&hub, WM_HUB_PANE, number);
            }
            send(&hub, WM_HUB_PANE, u32::MAX as usize);
            let mut woken = Vec::new();
            hub.take_woken(&mut woken);
            assert_eq!(woken, [pane(u32::MAX)]);
        });
    }

    #[test]
    fn a_post_after_the_hub_is_gone_fails() {
        on_own_thread(|| {
            let hub = Hub::create().expect("hub");
            let waker = hub.waker();
            assert!(waker.post(pane(1)));
            drop(hub);
            assert!(!waker.post(pane(1)));
            let from_elsewhere = std::thread::spawn(move || waker.post(pane(2)));
            assert!(!from_elsewhere.join().expect("poster"));
        });
    }

    #[test]
    fn the_first_wake_of_the_timed_pane_is_timed() {
        on_own_thread(|| {
            let hub = Hub::create().expect("hub");
            send(&hub, WM_HUB_PANE, 1);
            assert_eq!(hub.take_wake_time(pane(1)), None, "nothing is timed yet");
            hub.time_wakes(Some(pane(1)));
            send(&hub, WM_HUB_PANE, 2);
            assert_eq!(hub.take_wake_time(pane(1)), None);
            let before = Instant::now();
            send(&hub, WM_HUB_PANE, 1);
            let first = Instant::now();
            std::thread::sleep(Duration::from_millis(2));
            send(&hub, WM_HUB_PANE, 1);
            assert_eq!(hub.take_wake_time(pane(2)), None);
            let at = hub.take_wake_time(pane(1)).expect("timed");
            assert!(before <= at && at <= first);
            assert_eq!(hub.take_wake_time(pane(1)), None);
            send(&hub, WM_HUB_PANE, 1);
            hub.time_wakes(None);
            assert_eq!(hub.take_wake_time(pane(1)), None);
        });
    }

    #[test]
    fn the_timer_calls_the_application_while_a_window_is_modal() {
        on_own_thread(|| {
            let hub = Hub::create().expect("hub");
            let calls = Rc::new(Cell::new(0));
            let answer = Rc::new(Cell::new(ModalDraw::Busy));
            hub.set_modal_handler(Box::new({
                let calls = Rc::clone(&calls);
                let answer = Rc::clone(&answer);
                move || {
                    calls.set(calls.get() + 1);
                    answer.get()
                }
            }));
            // Outside a modal loop a wake starts no timer.
            send(&hub, WM_HUB_PANE, 1);
            assert!(!hub.modal_timer_running());

            let (first, second) = (Cell::new(false), Cell::new(false));
            hub.state.window_modal(&first, true);
            hub.state.window_modal(&second, true);
            send(&hub, WM_HUB_PANE, 1);
            assert!(hub.modal_timer_running());
            // Busy keeps the timer.
            pump_until(|| calls.get() >= 3);
            assert!(calls.get() >= 3);
            assert!(hub.modal_timer_running());
            answer.set(ModalDraw::Again);
            pump_until(|| calls.get() >= 5);
            assert!(hub.modal_timer_running());
            answer.set(ModalDraw::Idle);
            pump_until(|| !hub.modal_timer_running());
            assert!(!hub.modal_timer_running());

            // A wake starts it again.
            let before = calls.get();
            answer.set(ModalDraw::Again);
            send(&hub, WM_HUB_PANE, 2);
            pump_until(|| calls.get() > before);
            assert!(calls.get() > before);

            // It lasts as long as any window is modal.
            hub.state.window_modal(&first, false);
            hub.state.window_modal(&first, false);
            assert!(hub.in_modal() && hub.modal_timer_running());
            hub.state.window_modal(&second, false);
            assert!(!hub.in_modal() && !hub.modal_timer_running());
        });
    }

    #[test]
    fn a_later_call_has_a_longer_timer_until_something_wakes_the_loop() {
        on_own_thread(|| {
            let hub = Hub::create().expect("hub");
            let calls = Rc::new(Cell::new(0));
            hub.set_modal_handler(Box::new({
                let calls = Rc::clone(&calls);
                move || {
                    calls.set(calls.get() + 1);
                    ModalDraw::Later(Duration::from_micros(60_000_001))
                }
            }));
            let counted = Cell::new(false);
            hub.state.window_modal(&counted, true);
            send(&hub, WM_HUB_PANE, 1);
            assert_eq!(hub.state.timer.get(), MODAL_TIMER_MS);
            pump_until(|| calls.get() == 1);
            assert_eq!(hub.state.timer.get(), 60_001);
            // A wake does not wait for it.
            send(&hub, WM_HUB_PANE, 2);
            assert_eq!(hub.state.timer.get(), MODAL_TIMER_MS);
            pump_until(|| calls.get() == 2);
            assert_eq!(hub.state.timer.get(), 60_001);
            hub.state.window_modal(&counted, false);
            assert!(!hub.modal_timer_running());
        });
    }

    #[test]
    fn a_panic_in_the_modal_handler_is_kept_and_ends_the_loop() {
        on_own_thread(|| {
            let hub = Hub::create().expect("hub");
            hub.set_modal_handler(Box::new(|| std::panic::resume_unwind(Box::new("boom"))));
            let counted = Cell::new(false);
            hub.state.window_modal(&counted, true);
            assert_eq!(hub.take_failure(), None);
            send(&hub, WM_TIMER, TIMER);
            let failure = hub.take_failure().expect("recorded");
            assert!(failure.contains("panicked"), "{failure}");
            let mut messages = 0;
            assert!(!pump(&mut messages), "no quit was posted");
        });
    }

    #[test]
    fn a_handler_that_causes_a_call_of_itself_is_not_entered_again() {
        on_own_thread(|| {
            let hub = Hub::create().expect("hub");
            let state = hub.shared();
            let calls = Rc::new(Cell::new(0));
            hub.set_modal_handler(Box::new({
                let calls = Rc::clone(&calls);
                let state = Rc::downgrade(&state);
                move || {
                    calls.set(calls.get() + 1);
                    if let Some(state) = state.upgrade() {
                        state.run_modal();
                    }
                    ModalDraw::Again
                }
            }));
            let counted = Cell::new(false);
            state.window_modal(&counted, true);
            state.run_modal();
            assert_eq!(calls.get(), 1);
            assert!(hub.modal_timer_running());
        });
    }
}
