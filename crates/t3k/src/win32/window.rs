//! The window, its procedure and the waits of the message loop. The procedure
//! only records what happened; the loop acts on it.
//!
//! While the system runs a modal loop of its own (the title bar or a border is
//! held, a menu is open) our loop does not run. Then the procedure calls the
//! modal handler, and keeps a timer only as long as that handler says that a
//! frame is still wanted.
//!
//! A window made with [`Window::create_in`] is one of several: destroying it
//! does not end the message loop, and the modal handler and timer are those of
//! the [`Hub`], which draw all windows.

use std::cell::{Cell, OnceCell, RefCell};
use std::os::windows::io::{AsRawHandle, BorrowedHandle};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    COLORREF, ERROR_CLASS_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
    WAIT_EVENT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, DC_BRUSH, EndPaint, FillRect, GetMonitorInfoW, GetStockObject,
    HBRUSH, HDC, HMONITOR, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, PAINTSTRUCT, ScreenToClient, SetDCBrushColor, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThreadId, INFINITE, WaitForSingleObject};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    FLASHW_ALL, FLASHW_STOP, FLASHW_TIMERNOFG, FLASHW_TRAY, FLASHWINFO, FlashWindowEx, GA_ROOT,
    GCLP_WNDPROC, GWL_EXSTYLE, GWLP_USERDATA, GetAncestor, GetClassLongPtrW, GetClientRect,
    GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    HMENU, HTCLIENT, IDC_ARROW, IDC_HAND, IDC_IBEAM, IDC_NO, IDC_SIZEALL, IDC_SIZENS, IDC_SIZEWE,
    IsIconic, IsWindow, IsZoomed, KillTimer, LoadCursorW, MA_NOACTIVATE, MB_ICONERROR, MB_OK,
    MINMAXINFO, MSG, MWMO_INPUTAVAILABLE, MessageBoxW, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, PostMessageW, PostQuitMessage, QS_ALLINPUT, RegisterClassExW, SC_KEYMENU,
    SC_MOUSEMENU, SC_MOVE, SC_SIZE, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWMAXIMIZED,
    SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    SendMessageW, SetCursor, SetForegroundWindow, SetMenu, SetTimer, SetWindowLongPtrW,
    SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WM_APP,
    WM_CANCELMODE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_DESTROY,
    WM_DPICHANGED, WM_ENDSESSION, WM_ENTERMENULOOP, WM_ENTERSIZEMOVE, WM_ERASEBKGND,
    WM_EXITMENULOOP, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_INITMENUPOPUP, WM_KEYDOWN, WM_KEYUP,
    WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEACTIVATE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_PAINT,
    WM_QUERYENDSESSION, WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS, WM_SIZE,
    WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WNDCLASSEXW, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOPMOST, WS_MAXIMIZE, WS_OVERLAPPEDWINDOW, WindowFromPoint,
};
use windows::core::{BOOL, Error, HSTRING, PCWSTR, w};

use t3k_core::alacritty_terminal::vte::ansi::NamedColor;
use t3k_core::command::{Command, State as CommandState};
use t3k_core::default_color;
use t3k_core::input::{Mods, MouseButton};
use t3k_core::session::SessionEnd;

use crate::app::event::{InputEvent, MouseInput, MouseKind};
use crate::app::keyboard;
use crate::branding::{APP_ID, APP_NAME};
use crate::win32::drop::{DropHandler, DropSite};
use crate::win32::hub::{Hub, HubState};
use crate::win32::menu::{MeasuringBar, MenuBar};
use crate::win32::{self, about, input};

/// The timer that drives frames inside a modal loop.
const MODAL_TIMER: usize = 1;
/// Shorter than a frame; Windows rounds it up to its timer resolution.
pub(super) const MODAL_TIMER_MS: u32 = 10;
/// Posted by [`Window::open_menu_bar`]: open the menu bar from the message
/// loop, when nothing is borrowed.
const WM_OPEN_MENU: u32 = WM_APP + 2;
/// Menu commands kept between two turns of the loop.
const MAX_QUEUED_COMMANDS: usize = 64;
/// Most waitable handles [`wait_any`] takes: the system's limit of 64, less one
/// for the message queue.
pub const MAX_WAIT_FRAMES: usize = 63;
/// How often the client size is corrected for a menu bar that wraps.
const SIZE_CORRECTIONS: usize = 2;
/// Keyboard and mouse messages kept between two turns of the loop; more are
/// dropped and counted, except those that end something (see [`ends_a_state`]).
const MAX_QUEUED_INPUT: usize = 4096;
/// `MK_LBUTTON`, `MK_RBUTTON` and `MK_MBUTTON` in the `wparam` of a mouse
/// message.
const BUTTONS_HELD: usize = 0x0001 | 0x0002 | 0x0010;
/// `MK_CONTROL`, likewise.
const CONTROL_HELD: usize = 0x0008;

/// What the window procedure reports. Only cells, so a re-entrant call can
/// always record what happened.
#[derive(Default)]
pub struct Events {
    /// The newest client size; zero while minimised.
    pub size: Cell<Option<(u32, u32)>>,
    pub paint: Cell<bool>,
    pub dpi: Cell<Option<u32>>,
    pub close: Cell<bool>,
    /// When the latest key press was taken from the queue.
    pub key_taken: Cell<Option<Instant>>,
    /// Whether the window has the keyboard focus, after it changed.
    pub focus: Cell<Option<bool>>,
    input: Cell<Vec<InputEvent>>,
    /// The commands chosen in the menu bar, not yet executed.
    commands: Cell<Vec<Command>>,
    /// Messages that did not fit into the queue.
    lost_input: Cell<usize>,
    /// Inside the system's size or move loop.
    sizing: Cell<bool>,
    /// Inside a menu loop.
    menu: Cell<bool>,
    /// A menu loop has ended since this was last asked.
    menu_closed: Cell<bool>,
    /// Calls of `DefWindowProcW` that may run a modal loop.
    modal_calls: Cell<u32>,
    /// Whether the modal timer exists.
    timer: Cell<bool>,
    /// Windows was asked to tell when the pointer leaves the client area.
    leave_asked: Cell<bool>,
    /// See [`Window::ignore_pointer`].
    pointer_ignored: Cell<bool>,
    /// The Ctrl that AltGr brings was left out; its right Alt comes next.
    made_up_ctrl: Cell<bool>,
    /// When `WM_NCCREATE` and `WM_CREATE` arrived.
    pub nccreate: Cell<u64>,
    pub create: Cell<u64>,
    failure: RefCell<Option<String>>,
}

impl Events {
    /// Records the first failure; the loop ends the program with it. What goes
    /// wrong in the procedure of a window of a hub is kept by the hub instead,
    /// see [`Hub::take_failure`].
    pub fn fail(&self, message: String) {
        if let Ok(mut failure) = self.failure.try_borrow_mut() {
            failure.get_or_insert(message);
        }
    }

    pub fn take_failure(&self) -> Option<String> {
        self.failure.try_borrow_mut().ok()?.take()
    }

    /// Queues an event. Of mouse moves in a row only the last one matters.
    fn push_input(&self, event: InputEvent) {
        let mut queue = self.input.take();
        let full = queue.len() >= MAX_QUEUED_INPUT;
        // Above the limit there is one place for each event that ends
        // something, so that a drag and its timer cannot outlive the button.
        let reserved = full
            && ends_a_state(&event)
            && !queue[MAX_QUEUED_INPUT..]
                .iter()
                .any(|queued| same_end(queued, &event));
        match (&event, queue.last_mut()) {
            (InputEvent::Mouse(new), Some(InputEvent::Mouse(last)))
                if new.kind == MouseKind::Move
                    && last.kind == MouseKind::Move
                    && new.mods == last.mods =>
            {
                *last = *new;
            }
            _ if !full || reserved => queue.push(event),
            _ => self.lost_input.set(self.lost_input.get().saturating_add(1)),
        }
        self.input.set(queue);
    }

    /// The focus came or went: the newest state for the drawing, and a loss
    /// also in its place among the input, because the focus can be back before
    /// the loop looks.
    pub fn focus_changed(&self, focused: bool) {
        self.focus.set(Some(focused));
        if !focused {
            self.push_input(InputEvent::FocusLost);
        }
    }

    pub fn take_input(&self) -> Vec<InputEvent> {
        self.input.take()
    }

    fn push_command(&self, command: Command) {
        let mut queue = self.commands.take();
        if queue.len() < MAX_QUEUED_COMMANDS {
            queue.push(command);
        } else {
            self.lost_input.set(self.lost_input.get().saturating_add(1));
        }
        self.commands.set(queue);
    }

    /// The commands chosen in the menu bar since the last call, in order. The
    /// application executes them; the window procedure never does.
    pub fn take_commands(&self) -> Vec<Command> {
        self.commands.take()
    }

    /// Whether a menu, the system menu included, has been closed since the
    /// last call. It took keys that the window did not see.
    pub fn take_menu_closed(&self) -> bool {
        self.menu_closed.take()
    }

    /// How many messages were dropped since the last call.
    pub fn take_lost_input(&self) -> usize {
        self.lost_input.take()
    }

    /// Whether a modal loop of the system may be running instead of ours.
    pub fn in_modal(&self) -> bool {
        self.sizing.get() || self.menu.get() || self.modal_calls.get() > 0
    }
}

/// Draws from inside a modal loop. Returns whether a frame is still wanted.
type ModalHandler = Box<dyn FnMut() -> bool>;

/// Says how the item of a command looks in a menu that opens; `None` if it
/// cannot tell now, which leaves the item as it was.
type MenuStateHandler = Box<dyn FnMut(Command) -> Option<CommandState>>;

/// What [`PopupMenu::show`](crate::win32::menu::PopupMenu::show) needs of the
/// window a popup belongs to. It is taken from the window while the application
/// is at hand and used after the application has been let go of.
#[derive(Debug, Clone, Copy)]
pub struct PopupAnchor {
    /// The window handle as a number, as in [`Waker`].
    pub(super) hwnd: isize,
    /// Whether the window may open menus at all.
    pub(super) activate: bool,
}

impl PopupAnchor {
    /// Whether the window never opens menus: it is one nobody attends to.
    pub fn unattended(self) -> bool {
        !self.activate
    }

    /// The window, if a menu may open for it now: it is not unattended, it
    /// still exists and it is in the foreground.
    pub(super) fn owner(self) -> Option<HWND> {
        let hwnd = HWND(self.hwnd as *mut std::ffi::c_void);
        // SAFETY: queries; the system checks the handle.
        let usable = self.activate
            && unsafe { IsWindow(Some(hwnd)).as_bool() && GetForegroundWindow() == hwnd };
        usable.then_some(hwnd)
    }
}

/// The mouse pointer over the client area.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Arrow,
    /// Over a field a text is typed into.
    Text,
    /// Over a divider that moves left and right.
    SizeWE,
    /// Over a divider that moves up and down.
    SizeNS,
    /// A pane header is dragged to where it can be dropped.
    Move,
    /// A pane header is dragged to where it cannot.
    No,
    /// Over a link that a click would open.
    Hand,
}

#[derive(Default)]
struct State {
    events: Events,
    modal: RefCell<Option<ModalHandler>>,
    activate: bool,
    oversize: bool,
    /// Set for a window of a hub, see [`Window::create_in`].
    hub: Option<Rc<HubState>>,
    /// Whether the hub counts this window as being in a modal loop.
    counted: Cell<bool>,
    /// The window is being destroyed; the hub no longer counts it.
    gone: Cell<bool>,
    cursor: Cell<CursorShape>,
    raise_requests: Cell<u32>,
    /// The taskbar button has been asked to flash and has not stopped.
    flashing: Cell<bool>,
    /// Times it was asked to start.
    flash_requests: Cell<u32>,
    /// Times the window was shown behind the one that is typed in.
    background_shows: Cell<u32>,
    /// Asked to be maximised while it may not be activated.
    maximized_unattended: Cell<bool>,
    /// A frame was presented, which covers the client area from then on.
    has_content: Cell<bool>,
    /// What fills it until then, 0xRRGGBB; see [`Window::set_background`].
    background: Cell<Option<u32>>,
    /// The attached menu bar.
    menu: RefCell<Option<MenuBar>>,
    menu_state: RefCell<Option<MenuStateHandler>>,
    /// What the drop target of the window works with.
    drop_site: DropSite,
}

impl State {
    /// Records a failure of the window procedure. That of a window of a hub
    /// goes to the hub: the window can be closed before the loop looks.
    fn fail(&self, message: String) {
        match &self.hub {
            Some(hub) => hub.fail(message),
            None => self.events.fail(message),
        }
    }

    /// Whether our message loop may not be running: this window, or any window
    /// of its hub, is in a modal loop.
    fn modal_loop_running(&self) -> bool {
        self.events.in_modal() || self.hub.as_ref().is_some_and(|hub| hub.in_modal())
    }

    /// Tells the hub whether this window is in a modal loop.
    fn sync_hub(&self) {
        if let Some(hub) = &self.hub {
            let modal = !self.gone.get() && self.events.in_modal();
            hub.window_modal(&self.counted, modal);
        }
    }
}

/// Lets another thread post key messages to the window, for the developer
/// commands.
#[derive(Debug, Clone, Copy)]
pub struct Waker {
    /// The window handle as a number: a handle is only an identifier, and
    /// posting to one that is gone fails.
    hwnd: isize,
}

impl Waker {
    fn window(self) -> HWND {
        HWND(self.hwnd as *mut std::ffi::c_void)
    }

    /// Posts the press and release of a key to the window, for the developer
    /// commands. The messages carry no modifiers and need no focus.
    pub fn post_key(self, vk: u16, extended: bool, system: bool) -> Result<(), String> {
        let (down, up) = if system {
            (WM_SYSKEYDOWN, WM_SYSKEYUP)
        } else {
            (WM_KEYDOWN, WM_KEYUP)
        };
        let pressed = 1 | input::scancode(vk) << 16 | isize::from(extended) << 24;
        // Bits 30 and 31: the key was down and goes up.
        let released = pressed | 0xC000_0000_u32 as isize;
        for (message, lparam) in [(down, pressed), (up, released)] {
            // SAFETY: a message without pointers; the system checks the handle.
            unsafe {
                PostMessageW(
                    Some(self.window()),
                    message,
                    WPARAM(usize::from(vk)),
                    LPARAM(lparam),
                )
            }
            .map_err(|e| format!("posting a key message failed: {e}"))?;
        }
        Ok(())
    }
}

/// Tells the user about an error that ends the program.
pub fn error_box(message: &str) {
    // SAFETY: both strings are NUL-terminated and live for the call.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            &HSTRING::from(APP_NAME),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WindowOptions {
    /// Whether the window takes the keyboard focus when shown or clicked.
    pub activate: bool,
    /// Allows a window larger than the screen, for load tests.
    pub oversize: bool,
}

fn ex_style(activate: bool) -> WINDOW_EX_STYLE {
    if activate {
        WS_EX_APPWINDOW
    } else {
        WS_EX_APPWINDOW | WS_EX_NOACTIVATE
    }
}

/// The registered window class.
pub struct Class {
    instance: HINSTANCE,
    name: HSTRING,
}

impl Class {
    pub fn register() -> Result<Self, String> {
        let name = HSTRING::from(format!("{APP_ID}-window"));
        let failed = |e: Error| format!("registering the window class failed: {e}");
        // SAFETY: the class name is NUL-terminated and copied by the call, the
        // window procedure has the required signature and the struct is fully
        // initialised.
        unsafe {
            let instance = HINSTANCE::from(GetModuleHandleW(None).map_err(failed)?);
            // Each window is given the icons itself, see `icon::give`.
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: instance,
                hCursor: LoadCursorW(None, IDC_ARROW).map_err(failed)?,
                lpszClassName: PCWSTR(name.as_ptr()),
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                let error = Error::from_thread();
                // A second registration finds the same class.
                if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                    return Err(failed(error));
                }
            }
            Ok(Self { instance, name })
        }
    }
}

/// A window that is never shown, made to be measured and destroyed when
/// dropped.
struct Probe(HWND);

impl Probe {
    /// A maximised one on the monitor that `work` is the free part of.
    fn maximized(work: RECT, bar: Option<MeasuringBar>) -> Result<Self, String> {
        // SAFETY: the class is one of the system and both names are
        // NUL-terminated. A menu given here goes with the window.
        let hwnd = unsafe {
            CreateWindowExW(
                // Without `WS_VISIBLE` it is neither shown nor activated.
                ex_style(false),
                w!("STATIC"),
                w!(""),
                WS_OVERLAPPEDWINDOW | WS_MAXIMIZE,
                work.left,
                work.top,
                (work.right - work.left) / 2,
                (work.bottom - work.top) / 2,
                None,
                bar.as_ref().map(MeasuringBar::handle),
                None,
                None,
            )
        }
        .map_err(|e| format!("measuring a maximized window failed: {e}"))?;
        if let Some(bar) = bar {
            bar.release();
        }
        Ok(Self(hwnd))
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        // SAFETY: our own window, made on this thread. There is nothing to do
        // about a failure.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// A window of this thread, destroyed when dropped.
pub struct Window {
    hwnd: HWND,
    /// The window procedure reads this through the pointer in the window.
    state: Rc<State>,
}

impl Window {
    /// The only window of the program: the message loop ends if it is destroyed
    /// while it lives, and it has its own modal handler and timer.
    pub fn create(class: &Class, options: WindowOptions) -> Result<Self, String> {
        Self::open(
            class,
            State {
                activate: options.activate,
                oversize: options.oversize,
                ..State::default()
            },
        )
    }

    /// One of the windows of `hub`.
    /// Destroying it does not end the message loop; the application decides
    /// when the loop ends. In a modal loop the handler of the hub is called,
    /// see [`Hub::set_modal_handler`].
    pub fn create_in(class: &Class, options: WindowOptions, hub: &Hub) -> Result<Self, String> {
        Self::open(
            class,
            State {
                activate: options.activate,
                oversize: options.oversize,
                hub: Some(hub.shared()),
                ..State::default()
            },
        )
    }

    fn open(class: &Class, state: State) -> Result<Self, String> {
        let activate = state.activate;
        let state = Rc::new(state);
        // SAFETY: the class is registered; the create parameter is the pointer
        // the window procedure stores, and `state` lives as long as the window
        // because `Window` owns both.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style(activate),
                &class.name,
                &HSTRING::from(APP_NAME),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                None,
                None,
                Some(class.instance),
                Some(Rc::as_ptr(&state).cast()),
            )
        }
        .map_err(|e| format!("creating the window failed: {e}"))?;
        use_dark_title_bar(hwnd);
        crate::win32::icon::give(hwnd);
        Ok(Self { hwnd, state })
    }

    /// The colour, 0xRRGGBB, that fills the client area until a frame covers
    /// it, in place of the built-in background of the terminal.
    pub fn set_background(&self, color: u32) {
        self.state.background.set(Some(color));
    }

    /// For [`PopupMenu::show`](crate::win32::menu::PopupMenu::show).
    pub fn popup_anchor(&self) -> PopupAnchor {
        PopupAnchor {
            hwnd: self.hwnd.0 as isize,
            activate: self.state.activate,
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn events(&self) -> &Events {
        &self.state.events
    }

    /// Only for a window made with [`Window::create`]. The windows of a hub
    /// share the handler of the hub, see [`Hub::set_modal_handler`]; calling
    /// this for one of them is a mistake in the program, which stops a debug
    /// build.
    pub fn set_modal_handler(&self, handler: ModalHandler) {
        debug_assert!(
            self.state.hub.is_none(),
            "a window of a hub has no modal handler of its own"
        );
        if let Ok(mut slot) = self.state.modal.try_borrow_mut() {
            *slot = Some(handler);
        }
    }

    pub fn waker(&self) -> Waker {
        Waker {
            hwnd: self.hwnd.0 as isize,
        }
    }

    pub fn set_title(&self, title: &str) -> Result<(), String> {
        // SAFETY: our own window and a NUL-terminated string live for the call.
        unsafe { SetWindowTextW(self.hwnd, &HSTRING::from(title)) }
            .map_err(|e| format!("setting the window title failed: {e}"))
    }

    pub fn hide(&self) {
        // SAFETY: our own window; the return value is the previous visibility.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// Queues an event as if it had been read from a message, for the developer
    /// command: a posted key message carries no modifier state.
    pub fn inject(&self, event: InputEvent) {
        self.state.events.push_input(event);
    }

    /// Posts the press and release of a key to this window, see
    /// [`Waker::post_key`].
    pub fn post_key(&self, vk: u16, extended: bool, system: bool) -> Result<(), String> {
        self.waker().post_key(vk, extended, system)
    }

    /// Posts to this window, and to no other, what Windows sends as the logon
    /// session ends, for the developer commands. `ends` is whether it then
    /// does end or goes on after all.
    pub fn post_session_end(&self, ends: bool) -> Result<(), String> {
        let told = WPARAM(usize::from(ends));
        for (message, wparam) in [(WM_QUERYENDSESSION, WPARAM(0)), (WM_ENDSESSION, told)] {
            // SAFETY: our own window; no pointers are passed.
            unsafe { PostMessageW(Some(self.hwnd), message, wparam, LPARAM(0)) }
                .map_err(|e| format!("posting the end of the session failed: {e}"))?;
        }
        Ok(())
    }

    /// Queues one UTF-16 unit of typed text, as the keyboard would.
    pub fn post_char(&self, unit: u16) -> Result<(), String> {
        // SAFETY: our own window; no pointers are passed.
        unsafe {
            PostMessageW(
                Some(self.hwnd),
                WM_CHAR,
                WPARAM(usize::from(unit)),
                LPARAM(1),
            )
        }
        .map_err(|e| format!("posting a character failed: {e}"))
    }

    pub fn modal_timer_running(&self) -> bool {
        match &self.state.hub {
            Some(hub) => hub.timer_running(),
            None => self.state.events.timer.get(),
        }
    }

    /// Does what a modal loop of the system does when a border is held for
    /// `duration`: only dispatches messages, so that our loop does not run. For
    /// the developer command; no borrow of the application may be held.
    pub fn simulate_modal_loop(&self, duration: Duration) -> Result<(), String> {
        let end = std::time::Instant::now() + duration;
        // SAFETY: our own window; the messages carry no pointers.
        unsafe {
            SendMessageW(self.hwnd, WM_ENTERSIZEMOVE, None, None);
        }
        let mut count = 0;
        loop {
            let left = end.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            wait(None, Some(left))?;
            if !pump(&mut count) {
                break;
            }
        }
        // SAFETY: as above.
        unsafe {
            SendMessageW(self.hwnd, WM_EXITSIZEMOVE, None, None);
        }
        Ok(())
    }

    pub fn dpi(&self) -> Result<u32, String> {
        // SAFETY: a query on our own window.
        match unsafe { GetDpiForWindow(self.hwnd) } {
            0 => Err("GetDpiForWindow failed".to_owned()),
            dpi => Ok(dpi),
        }
    }

    pub fn client_size(&self) -> Result<(u32, u32), String> {
        let mut rect = RECT::default();
        // SAFETY: `rect` is a live local and the window is ours.
        unsafe { GetClientRect(self.hwnd, &mut rect) }
            .map_err(|e| format!("GetClientRect failed: {e}"))?;
        Ok((
            (rect.right - rect.left).max(0) as u32,
            (rect.bottom - rect.top).max(0) as u32,
        ))
    }

    /// Resizes without moving or activating. With a menu bar the client area
    /// still gets the size asked for, however many rows the bar takes.
    pub fn set_client_size(&self, width: u32, height: u32) -> Result<(), String> {
        let dpi = self.dpi()?;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: i32::try_from(width).unwrap_or(i32::MAX),
            bottom: i32::try_from(height).unwrap_or(i32::MAX),
        };
        let menu = self.has_menu_bar();
        // SAFETY: `rect` is a live local.
        unsafe {
            AdjustWindowRectExForDpi(
                &mut rect,
                WS_OVERLAPPEDWINDOW,
                menu,
                ex_style(self.state.activate),
                dpi,
            )
        }
        .map_err(|e| format!("resizing the window failed: {e}"))?;
        self.set_outer_size(rect.right - rect.left, rect.bottom - rect.top)?;
        if menu {
            self.correct_client_size(width, height)?;
        }
        Ok(())
    }

    fn set_outer_size(&self, width: i32, height: i32) -> Result<(), String> {
        // SAFETY: our own window.
        unsafe {
            SetWindowPos(
                self.hwnd,
                None,
                0,
                0,
                width,
                height,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .map_err(|e| format!("resizing the window failed: {e}"))
    }

    /// The computation of the window size knows one row of a menu bar. Measures
    /// what came of it and adds the difference.
    fn correct_client_size(&self, width: u32, height: u32) -> Result<(), String> {
        // SAFETY: a query on our own window.
        if self.is_minimised() || unsafe { IsZoomed(self.hwnd) }.as_bool() {
            return Ok(());
        }
        let missing = |wanted: u32, got: u32| {
            let difference = i64::from(wanted) - i64::from(got);
            i32::try_from(difference).unwrap_or(0)
        };
        for _ in 0..SIZE_CORRECTIONS {
            let got = self.client_size()?;
            if got == (width, height) {
                break;
            }
            let mut outer = RECT::default();
            // SAFETY: `outer` is a live local and the window is ours.
            unsafe { GetWindowRect(self.hwnd, &mut outer) }
                .map_err(|e| format!("GetWindowRect failed: {e}"))?;
            self.set_outer_size(
                (outer.right - outer.left).saturating_add(missing(width, got.0)),
                (outer.bottom - outer.top).saturating_add(missing(height, got.1)),
            )?;
        }
        Ok(())
    }

    /// Shows the window and leaves the keyboard where it is. The window can be
    /// activated later like any other.
    ///
    /// A window is made at the top of the others and showing it without
    /// activating does not move it, so it would cover the window being typed
    /// in. It is therefore put right below that one first. Below a window that
    /// stays on top it already is.
    pub fn show_in_background(&self) {
        let shows = &self.state.background_shows;
        shows.set(shows.get().saturating_add(1));
        put_below_typed_in(self.hwnd);
        // SAFETY: our own window; the return value is the previous visibility.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
    }

    /// Shows or restores the window, activating it only if it may be.
    pub fn show(&self) {
        let command = if self.state.activate {
            SW_SHOW
        } else {
            SW_SHOWNOACTIVATE
        };
        // SAFETY: our own window; the return value is the previous visibility.
        unsafe {
            let _ = ShowWindow(self.hwnd, command);
        }
    }

    /// Shows the window maximised, which activates it. One that may not be
    /// activated is only shown, and counts as maximised: give it the size of
    /// [`Window::client_room`] first.
    pub fn show_maximized(&self) {
        if !self.state.activate {
            self.state.maximized_unattended.set(true);
            self.show();
            return;
        }
        // SAFETY: our own window; the return value is the previous visibility.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWMAXIMIZED);
        }
    }

    /// Whether the window fills the screen it is on; not while it is minimised.
    pub fn is_maximized(&self) -> bool {
        // SAFETY: a query on our own window.
        self.state.maximized_unattended.get() || unsafe { IsZoomed(self.hwnd) }.as_bool()
    }

    fn monitor(&self) -> HMONITOR {
        // SAFETY: our own window; the call always names a monitor.
        unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) }
    }

    /// The part of the monitor of the window that the task bar leaves free.
    fn work_area(&self) -> Result<RECT, String> {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` is a live local with its size set.
        if unsafe { GetMonitorInfoW(self.monitor(), &mut info) }.as_bool() {
            Ok(info.rcWork)
        } else {
            Err("the size of the screen is not known".to_owned())
        }
    }

    /// The largest client area that a window of the kind of this one can have on
    /// the monitor this one is on; `menu` says that it has a menu bar.
    pub fn client_room(&self, menu: bool) -> Result<(u32, u32), String> {
        let work = self.work_area()?;
        let mut frame = RECT::default();
        // SAFETY: `frame` is a live local.
        unsafe {
            AdjustWindowRectExForDpi(
                &mut frame,
                WS_OVERLAPPEDWINDOW,
                menu,
                ex_style(self.state.activate),
                self.dpi()?,
            )
        }
        .map_err(|e| format!("measuring the window frame failed: {e}"))?;
        let room = |free: i32, taken: i32| free.saturating_sub(taken).max(1).cast_unsigned();
        Ok((
            room(work.right - work.left, frame.right - frame.left),
            room(work.bottom - work.top, frame.bottom - frame.top),
        ))
    }

    /// The client area of a maximised window of the kind of this one on the
    /// monitor this one is on; `menu` says that it has a menu bar. It is larger
    /// than [`Window::client_room`], because the system puts the borders of a
    /// maximised window off the screen, so it is measured: on a window made for
    /// that, which is never shown.
    pub fn maximized_client(&self, menu: bool) -> Result<(u32, u32), String> {
        let work = self.work_area()?;
        let bar = menu.then(MeasuringBar::new).transpose()?;
        let probe = Probe::maximized(work, bar)?;
        let mut client = RECT::default();
        // SAFETY: `client` is a live local and the window is ours.
        unsafe { GetClientRect(probe.0, &mut client) }
            .map_err(|e| format!("GetClientRect failed: {e}"))?;
        let length = |from: i32, to: i32| to.saturating_sub(from).max(1).cast_unsigned();
        Ok((
            length(client.left, client.right),
            length(client.top, client.bottom),
        ))
    }

    /// Puts the window onto the monitor of `other` if it is on another one,
    /// `step` pixels down and right of its corner. Neither the size, the order
    /// of the windows nor the focus changes.
    pub fn move_to_monitor_of(&self, other: &Window, step: i32) -> Result<(), String> {
        if self.monitor() == other.monitor() {
            return Ok(());
        }
        let work = other.work_area()?;
        self.set_position(
            work.left.saturating_add(step),
            work.top.saturating_add(step),
        )
    }

    /// Moves a window that reaches past the free part of its monitor back into
    /// it, as far as it fits.
    pub fn keep_on_screen(&self) -> Result<(), String> {
        let work = self.work_area()?;
        let mut outer = RECT::default();
        // SAFETY: `outer` is a live local and the window is ours.
        unsafe { GetWindowRect(self.hwnd, &mut outer) }
            .map_err(|e| format!("GetWindowRect failed: {e}"))?;
        let x = outer.left.min(work.right - (outer.right - outer.left));
        let y = outer.top.min(work.bottom - (outer.bottom - outer.top));
        let (x, y) = (x.max(work.left), y.max(work.top));
        if (x, y) == (outer.left, outer.top) {
            return Ok(());
        }
        self.set_position(x, y)
    }

    fn set_position(&self, x: i32, y: i32) -> Result<(), String> {
        // SAFETY: our own window.
        unsafe {
            SetWindowPos(
                self.hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .map_err(|e| format!("moving the window failed: {e}"))
    }

    /// To be called once the first frame was presented: until then the window
    /// shows the background colour of the terminal.
    pub fn content_shown(&self) {
        self.state.has_content.set(true);
    }

    /// Minimises without activating another window.
    pub fn minimise(&self) {
        // SAFETY: as in `show`.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWMINNOACTIVE);
        }
    }

    /// Delivers a `WM_PAINT` as the system's modal loop would, so that the
    /// drawing done inside the window procedure can be tested.
    pub fn paint_as_in_modal_loop(&self) {
        let modal = &self.state.events.sizing;
        let before = modal.replace(true);
        // SAFETY: our own window; UpdateWindow sends WM_PAINT before returning.
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            let _ = UpdateWindow(self.hwnd);
        }
        modal.set(before);
    }

    pub fn is_minimised(&self) -> bool {
        // SAFETY: a query on our own window.
        unsafe { IsIconic(self.hwnd) }.as_bool()
    }

    /// Whether nothing speaks against the window being the active one of the
    /// system: it is the foreground window. An unattended window never is, so
    /// that only the focus it is told of counts.
    pub fn may_be_active(&self) -> bool {
        !self.state.activate || self.is_foreground()
    }

    pub fn is_foreground(&self) -> bool {
        // SAFETY: a getter without arguments.
        unsafe { GetForegroundWindow() == self.hwnd }
    }

    /// Brings the window to the user: restores it if it is minimised and makes
    /// it the foreground window, or flashes it if the system refuses that. An
    /// unattended window only counts the request.
    pub fn raise(&self) {
        let requests = &self.state.raise_requests;
        requests.set(requests.get().saturating_add(1));
        if !self.state.activate {
            return;
        }
        if self.is_minimised() {
            // SAFETY: our own window; the return value is the previous
            // visibility.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
        }
        // SAFETY: our own window.
        if unsafe { SetForegroundWindow(self.hwnd) }.as_bool() {
            return;
        }
        let flash = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd: self.hwnd,
            dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
            uCount: 0,
            dwTimeout: 0,
        };
        // SAFETY: `flash` is a live local with its size set.
        unsafe {
            let _ = FlashWindowEx(&flash);
        }
    }

    /// Whether the user is at this window: it is the foreground window. An
    /// unattended window never is, so it goes by `told`, whether it has been
    /// told that it has the keyboard focus.
    pub fn is_in_front(&self, told: bool) -> bool {
        if self.state.activate {
            self.is_foreground()
        } else {
            told
        }
    }

    /// Flashes the taskbar button until the window comes to the foreground, or
    /// stops that. Nothing happens if it is as asked already. The window is not
    /// activated and the focus is not taken. An unattended window only counts
    /// the request.
    pub fn set_flashing(&self, on: bool) {
        if self.state.flashing.replace(on) == on {
            return;
        }
        if on {
            let requests = &self.state.flash_requests;
            requests.set(requests.get().saturating_add(1));
        }
        if !self.state.activate {
            return;
        }
        let flash = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd: self.hwnd,
            dwFlags: if on {
                FLASHW_TRAY | FLASHW_TIMERNOFG
            } else {
                FLASHW_STOP
            },
            uCount: 0,
            dwTimeout: 0,
        };
        // SAFETY: `flash` is a live local with its size set, and names our own
        // window.
        unsafe {
            let _ = FlashWindowEx(&flash);
        }
    }

    /// The window has come to the foreground, which ended its flashing.
    pub fn flash_ended(&self) {
        self.state.flashing.set(false);
    }

    pub fn is_flashing(&self) -> bool {
        self.state.flashing.get()
    }

    /// How often the taskbar button was asked to start flashing, for the
    /// developer commands.
    pub fn flash_requests(&self) -> u32 {
        self.state.flash_requests.get()
    }

    /// Keeps the real pointer out of the window, for the developer driver: what
    /// its script does with the mouse reaches the application by another way,
    /// and a pointer that happens to move over the window would end a scripted
    /// drag.
    pub fn ignore_pointer(&self) {
        self.state.events.pointer_ignored.set(true);
    }

    /// For the developer driver, whose windows are never activated: it cannot
    /// be seen from them how they were shown.
    pub fn background_shows(&self) -> u32 {
        self.state.background_shows.get()
    }

    /// How often [`Window::raise`] was called, for the developer commands.
    pub fn raise_requests(&self) -> u32 {
        self.state.raise_requests.get()
    }

    /// The pointer shown over the client area.
    pub fn cursor(&self) -> CursorShape {
        self.state.cursor.get()
    }

    /// Sets the pointer shown over the client area.
    pub fn set_cursor(&self, shape: CursorShape) {
        // While the mouse is captured, or rests, no message asks for the
        // pointer, so it is changed now if it is ours to change.
        if self.state.cursor.replace(shape) != shape && pointer_here(self.hwnd) {
            apply_cursor(shape);
        }
    }

    /// A point of the client area in screen coordinates.
    pub fn screen_point(&self, x: i32, y: i32) -> (i32, i32) {
        screen_point_of(self.hwnd.0 as isize, (x, y))
    }

    /// Attaches `bar` in place of the menu bar the window has, or takes it away.
    /// The client area changes, which is reported as a new size.
    pub fn set_menu_bar(&self, bar: Option<MenuBar>) -> Result<(), String> {
        let mut slot = self
            .state
            .menu
            .try_borrow_mut()
            .map_err(|_| "the menu is in use".to_owned())?;
        // SAFETY: our own window and a menu that lives as long as it is
        // attached: the slot below keeps it.
        unsafe { SetMenu(self.hwnd, bar.as_ref().map(MenuBar::handle)) }
            .map_err(|e| format!("setting the menu bar failed: {e}"))?;
        // The old one is detached now and destroyed here.
        *slot = bar;
        Ok(())
    }

    pub fn has_menu_bar(&self) -> bool {
        // Borrowed for writing only while the bar is being replaced.
        self.state
            .menu
            .try_borrow()
            .is_ok_and(|menu| menu.is_some())
    }

    /// Sets what tells the state of the items of a menu that opens. It is
    /// called from inside the window procedure, so it must take the application
    /// with `try_borrow_mut` and answer `None` if it cannot.
    pub fn set_menu_state(&self, handler: MenuStateHandler) {
        if let Ok(mut slot) = self.state.menu_state.try_borrow_mut() {
            *slot = Some(handler);
        }
    }

    /// Sets what is told about files dragged over the window, once it is a drop
    /// target, see [`Window::register_drop_target`]. The handler is called on
    /// this thread while messages are dispatched, so it must take the
    /// application with `try_borrow_mut` and answer [`DropAnswer::None`] if it
    /// cannot. It must not keep the application or the window alive (capture a
    /// `Weak`), and must return without waiting: the source of the drag waits
    /// for the answer.
    ///
    /// [`DropAnswer::None`]: crate::win32::drop::DropAnswer::None
    pub fn set_drop_handler(&self, handler: DropHandler) {
        self.state.drop_site.set_handler(handler);
    }

    /// Makes the window a drop target, once; it stays one until it is destroyed.
    /// Sets up OLE on this thread if this is the first time.
    pub fn register_drop_target(&self) -> Result<(), String> {
        // The hub outlives its windows, so OLE stays while they come and go.
        let ole: &OnceCell<_> = match &self.state.hub {
            Some(hub) => &hub.ole,
            None => &self.state.drop_site.ole,
        };
        self.state.drop_site.register(self.hwnd, ole)
    }

    /// Opens the menu bar, as the keyboard would. It opens from the message
    /// loop, so this may be called with the application borrowed. Returns false
    /// if there is no bar to open. Nothing opens in an unattended window, or in
    /// one that is not in the foreground by then.
    pub fn open_menu_bar(&self) -> Result<bool, String> {
        if !self.has_menu_bar() {
            return Ok(false);
        }
        if self.state.activate {
            // SAFETY: our own window; no pointers are passed.
            unsafe { PostMessageW(Some(self.hwnd), WM_OPEN_MENU, WPARAM(0), LPARAM(0)) }
                .map_err(|e| format!("opening the menu failed: {e}"))?;
        }
        Ok(true)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // While the window still exists.
        self.state.drop_site.revoke(self.hwnd);
        // A window destroyed inside a modal loop must not keep its timer.
        self.state.gone.set(true);
        self.state.sync_hub();
        // SAFETY: clearing the pointer first keeps the window procedure away
        // from the state while it is torn down.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
        }
        // The modal handler may close a window whose menu is open: the menu
        // loop is ended before its menu and its window go.
        if self.state.events.menu.get() {
            // SAFETY: our own window; the message carries nothing.
            unsafe {
                SendMessageW(self.hwnd, WM_CANCELMODE, None, None);
            }
        }
        // The bar is detached, so that the window does not destroy it, and is
        // destroyed once, after the window: here, or with the state if this is
        // a call from the menu state handler, which has the bar borrowed.
        let mut bar = None;
        if !matches!(self.state.menu.try_borrow().as_deref(), Ok(None)) {
            // SAFETY: our own window.
            let detached = unsafe { SetMenu(self.hwnd, None) }.is_ok();
            bar = self
                .state
                .menu
                .try_borrow_mut()
                .ok()
                .and_then(|mut menu| menu.take());
            if !detached && let Some(gone) = bar.take() {
                // The window is gone already, and its menu with it.
                gone.forget();
            }
        }
        // SAFETY: destroying an already destroyed window only returns an error,
        // which needs no handling here.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
        drop(bar);
    }
}

/// Puts `hwnd`, a window of this thread, right below the window that is typed
/// in, see [`Window::show_in_background`].
pub(super) fn put_below_typed_in(hwnd: HWND) {
    // SAFETY: our own window, and a handle that is only looked at and named as
    // a place in the order of windows: one that went away meanwhile makes these
    // calls fail, which leaves the window where it was.
    unsafe {
        let typed_in = GetForegroundWindow();
        let stays_on_top =
            |hwnd| GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        if !typed_in.is_invalid() && typed_in != hwnd && !stays_on_top(typed_in) {
            let _ = SetWindowPos(
                hwnd,
                Some(typed_in),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
}

/// A dark title bar, as the content below is dark.
fn use_dark_title_bar(hwnd: HWND) {
    let dark = BOOL::from(true);
    // SAFETY: the pointer and size are those of a live `BOOL`, which is what
    // the attribute takes. Windows before 10 2004 refuses it; only the colour
    // of the title bar depends on it.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark).cast(),
            size_of::<BOOL>() as u32,
        )
    };
}

/// Whether the pointer shown is decided by this window: it has the capture, or
/// the mouse is over its client area.
fn pointer_here(hwnd: HWND) -> bool {
    if input::has_capture(hwnd) {
        return true;
    }
    let mut point = POINT::default();
    let mut client = RECT::default();
    // SAFETY: getters that write into live locals.
    unsafe {
        GetCursorPos(&mut point).is_ok()
            && WindowFromPoint(point) == hwnd
            && ScreenToClient(hwnd, &mut point).as_bool()
            && GetClientRect(hwnd, &mut client).is_ok()
            && (0..client.right).contains(&point.x)
            && (0..client.bottom).contains(&point.y)
    }
}

fn apply_cursor(shape: CursorShape) {
    let name = match shape {
        CursorShape::Arrow => IDC_ARROW,
        CursorShape::Text => IDC_IBEAM,
        CursorShape::SizeWE => IDC_SIZEWE,
        CursorShape::SizeNS => IDC_SIZENS,
        CursorShape::Move => IDC_SIZEALL,
        CursorShape::No => IDC_NO,
        CursorShape::Hand => IDC_HAND,
    };
    // SAFETY: a cursor of the system, which is shared and never destroyed.
    unsafe {
        if let Ok(cursor) = LoadCursorW(None, name) {
            SetCursor(Some(cursor));
        }
    }
}

/// The window on top at a point of the screen, as the system orders the windows
/// of all programs, as a number; `None` where there is none.
pub fn window_at((x, y): (i32, i32)) -> Option<isize> {
    // SAFETY: queries without pointers; the system checks the handle. A null
    // handle, of no window, has no ancestor.
    let top = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
    (!top.is_invalid()).then_some(top.0 as isize)
}

/// Where a point of the client area of the window with the number `window` is
/// on the screen.
pub fn screen_point_of(window: isize, (x, y): (i32, i32)) -> (i32, i32) {
    let mut point = POINT { x, y };
    // SAFETY: `point` is a live local; the system checks the handle, and a
    // failure leaves the point unchanged.
    let _ = unsafe { ClientToScreen(HWND(window as *mut std::ffi::c_void), &mut point) };
    (point.x, point.y)
}

/// The point of the client area of the window with the number `window` that a
/// point of the screen is, by the mapping of the system; `None` outside that
/// area, or if the window is gone.
pub fn client_point_within(window: isize, (x, y): (i32, i32)) -> Option<(i32, i32)> {
    let hwnd = HWND(window as *mut std::ffi::c_void);
    let mut point = POINT { x, y };
    let mut client = RECT::default();
    // SAFETY: getters that write into live locals; the system checks the
    // handle.
    let found = unsafe {
        ScreenToClient(hwnd, &mut point).as_bool() && GetClientRect(hwnd, &mut client).is_ok()
    };
    let inside = (0..client.right).contains(&point.x) && (0..client.bottom).contains(&point.y);
    (found && inside).then_some((point.x, point.y))
}

/// Dispatches every queued message, counting them. Returns false at `WM_QUIT`.
pub fn pump(count: &mut u64) -> bool {
    pump_each(|_| *count += 1)
}

/// Dispatches every queued message. `taken` is told the window of each before
/// that, as a number; it may be closed by the time this returns. Returns false
/// at `WM_QUIT`.
pub fn pump_each(mut taken: impl FnMut(isize)) -> bool {
    let mut message = MSG::default();
    // SAFETY: `message` is a live local, filled in before it is used.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            if message.message == WM_QUIT {
                return false;
            }
            taken(message.hwnd.0 as isize);
            // The About window has the keys of a dialog, and translates and
            // dispatches those itself.
            if !about::dialog_message(&message) {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    true
}

fn milliseconds(duration: Duration) -> u32 {
    // Rounded up, and below the value that means "for ever".
    u32::try_from(duration.as_micros().div_ceil(1000))
        .unwrap_or(u32::MAX)
        .min(INFINITE - 1)
}

/// Sleeps until a message arrives, `frame` is signalled or `timeout` passes.
/// Without a timeout the wait has no limit. Returns whether `frame` was.
pub fn wait(frame: Option<BorrowedHandle<'_>>, timeout: Option<Duration>) -> Result<bool, String> {
    let handles = [frame.map_or_else(HANDLE::default, |h| HANDLE(h.as_raw_handle()))];
    let handles = &handles[..usize::from(frame.is_some())];
    // SAFETY: the handle, if passed, is borrowed from its owner for the call.
    let result = unsafe {
        MsgWaitForMultipleObjectsEx(
            Some(handles),
            timeout.map_or(INFINITE, milliseconds),
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        )
    };
    if result == WAIT_FAILED {
        return Err(format!("waiting failed: {}", Error::from_thread()));
    }
    Ok(frame.is_some() && result == WAIT_EVENT(WAIT_OBJECT_0.0))
}

/// Sleeps until a message arrives, one of `frames` is signalled or `timeout`
/// passes. Returns the index of the signalled handle, the lowest if several
/// are; only that one is consumed. Takes at most [`MAX_WAIT_FRAMES`].
pub fn wait_any(
    frames: &[BorrowedHandle<'_>],
    timeout: Option<Duration>,
) -> Result<Option<usize>, String> {
    let mut handles = [HANDLE::default(); MAX_WAIT_FRAMES];
    let used = handles.get_mut(..frames.len()).ok_or_else(|| {
        format!(
            "waiting failed: {} handles, more than {MAX_WAIT_FRAMES}",
            frames.len()
        )
    })?;
    for (slot, frame) in used.iter_mut().zip(frames) {
        *slot = HANDLE(frame.as_raw_handle());
    }
    // SAFETY: the handles are borrowed from their owners for the call.
    let result = unsafe {
        MsgWaitForMultipleObjectsEx(
            Some(used),
            timeout.map_or(INFINITE, milliseconds),
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        )
    };
    if result == WAIT_FAILED {
        return Err(format!("waiting failed: {}", Error::from_thread()));
    }
    // A message and the timeout give numbers that are no index.
    let index = result.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
    Ok((index < used.len()).then_some(index))
}

/// Waits for one object, where messages must not be dispatched. Returns whether
/// it was signalled in time.
pub fn wait_one(object: BorrowedHandle<'_>, timeout: Duration) -> bool {
    // SAFETY: the handle is borrowed from its owner for the call.
    let result =
        unsafe { WaitForSingleObject(HANDLE(object.as_raw_handle()), milliseconds(timeout)) };
    result == WAIT_OBJECT_0
}

/// Runs `body`, turning a panic into the result of `on_panic`: a panic must not
/// unwind out of an `extern "system"` function, which would abort the process.
pub(super) fn guarded<T>(body: impl FnOnce() -> T, on_panic: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|_| on_panic())
}

/// The state stored in a window, if it has any. The result keeps the state
/// alive, so that a handler may close the window whose message is being handled.
///
/// # Safety
/// `hwnd` must be a window of this thread whose user data is zero or comes from
/// `Rc::as_ptr` of an `Rc<T>` that its owner keeps until it has cleared the
/// slot.
pub(super) unsafe fn stored<T>(hwnd: HWND) -> Option<Rc<T>> {
    // SAFETY: a getter; the system checks the handle.
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const T;
    if pointer.is_null() {
        return None;
    }
    // SAFETY: the owner's `Rc` is alive, so the pointer is that of a live `Rc`
    // and one more may be made of it.
    unsafe {
        Rc::increment_strong_count(pointer);
        Some(Rc::from_raw(pointer))
    }
}

/// A window of [`Class`] found by its handle; its state stays usable for as long
/// as the value lives.
pub(super) struct WindowRef(Rc<State>);

impl WindowRef {
    pub(super) fn drop_site(&self) -> &DropSite {
        &self.0.drop_site
    }

    /// Records a failure, as the window procedure does.
    pub(super) fn fail(&self, message: String) {
        self.0.fail(message);
    }
}

/// `None` unless `hwnd` names a window of [`Class`] that belongs to the calling
/// thread and whose owner has not let go of it. The handle may be stale.
pub(super) fn window_ref(hwnd: HWND) -> Option<WindowRef> {
    // The procedure of the class, not of the window: that one is replaced when
    // another program's hook subclasses the window.
    // SAFETY: getters; the system checks the handle.
    let ours = unsafe {
        GetWindowThreadProcessId(hwnd, None) == GetCurrentThreadId()
            && GetClassLongPtrW(hwnd, GCLP_WNDPROC) == wndproc as *const () as usize
    };
    if !ours {
        return None;
    }
    // SAFETY: a window of this thread and of [`Class`], whose slot holds zero or
    // its `State`.
    unsafe { stored::<State>(hwnd) }.map(WindowRef)
}

extern "system" fn wndproc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_NCCREATE {
        // SAFETY: for WM_NCCREATE, lparam points to the CREATESTRUCTW whose
        // create parameter is the `State` passed to CreateWindowExW.
        unsafe {
            if let Some(create) = (lparam.0 as *const CREATESTRUCTW).as_ref() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            }
        }
    }
    // Taken before the message is handled: a handler may close the window and
    // then panic, and the failure still needs its place.
    // SAFETY: the slot of a window of [`Class`] holds zero or its `State`.
    let state = unsafe { stored::<State>(hwnd) };
    guarded(
        || match &state {
            Some(state) => handle(hwnd, state, message, wparam, lparam),
            // SAFETY: forwards the unchanged arguments.
            None => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        },
        || {
            // The panic hook has already logged it. Close the window.
            if let Some(state) = &state {
                state.fail(crate::log::panic_notice("the window procedure"));
            }
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        },
    )
}

fn low_word(value: isize) -> u32 {
    (value & 0xFFFF) as u32
}

fn high_word(value: isize) -> u32 {
    ((value >> 16) & 0xFFFF) as u32
}

/// Creates or removes the modal timer so that it exists exactly when `wanted`.
fn set_modal_timer(hwnd: HWND, state: &State, wanted: bool) {
    let timer = &state.events.timer;
    if wanted == timer.get() {
        return;
    }
    // SAFETY: our own window; no timer function is passed.
    unsafe {
        if wanted {
            // Zero means that no timer was made; a later message tries again.
            timer.set(SetTimer(Some(hwnd), MODAL_TIMER, MODAL_TIMER_MS, None) != 0);
        } else {
            // Fails only if the window is gone, and the timer with it.
            let _ = KillTimer(Some(hwnd), MODAL_TIMER);
            timer.set(false);
        }
    }
}

/// Lets the application draw while its own loop does not run.
fn run_modal(hwnd: HWND, state: &State) {
    if let Some(hub) = &state.hub {
        hub.run_modal();
        return;
    }
    // Busy means that the handler itself caused this message.
    let Ok(mut handler) = state.modal.try_borrow_mut() else {
        return;
    };
    let wanted = handler.as_mut().is_some_and(|handler| handler());
    set_modal_timer(hwnd, state, wanted && state.events.in_modal());
}

/// A modal state began, or there may be something to draw while one lasts.
fn want_modal_frames(hwnd: HWND, state: &State) {
    match &state.hub {
        Some(hub) => {
            state.sync_hub();
            hub.arm_timer();
        }
        None => set_modal_timer(hwnd, state, true),
    }
}

/// A modal state ended; without any left the timer goes.
fn leave_modal(hwnd: HWND, state: &State) {
    if state.hub.is_some() {
        state.sync_hub();
    } else if !state.events.in_modal() {
        set_modal_timer(hwnd, state, false);
    }
}

/// The default handling of a message during which the system may run a modal
/// loop of its own.
fn modal_default(
    hwnd: HWND,
    state: &State,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let calls = &state.events.modal_calls;
    calls.set(calls.get() + 1);
    want_modal_frames(hwnd, state);
    // SAFETY: forwards arguments that the system gave or made for this window.
    let result = unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    calls.set(calls.get().saturating_sub(1));
    leave_modal(hwnd, state);
    result
}

/// Greys and checks the items of the menu `opening`, if it is one of the bar.
fn refresh_menu(state: &State, opening: HMENU) {
    let (Ok(menu), Ok(mut handler)) = (state.menu.try_borrow(), state.menu_state.try_borrow_mut())
    else {
        return;
    };
    if let (Some(bar), Some(handler)) = (menu.as_ref(), handler.as_mut()) {
        bar.refresh(opening, handler);
    }
}

/// The command of the item of the menu bar with the number `id`.
fn menu_command(state: &State, id: u16) -> Option<Command> {
    state.menu.try_borrow().ok()?.as_ref()?.command(id)
}

/// Whether a system command is the one that Alt or F10 alone send to open the
/// menu, which would swallow the keys that follow. With a key (Alt+Space) the
/// window menu opens.
fn swallows_menu_key(wparam: WPARAM, lparam: LPARAM) -> bool {
    (wparam.0 & 0xFFF0) as u32 == SC_KEYMENU && lparam.0 == 0
}

/// The modifiers of a mouse message whose `wparam` this is; `keys` is what the
/// state of the keyboard says. Ctrl is what the message itself says: that state
/// can still hold one that was let go while another window had the keyboard.
fn mouse_mods(wparam: WPARAM, keys: Mods) -> Mods {
    Mods {
        ctrl: wparam.0 & CONTROL_HELD != 0,
        ..keys
    }
}

/// Queues a mouse message; `point` is in client coordinates.
fn mouse(events: &Events, kind: MouseKind, point: (i32, i32), mods: Mods) {
    events.push_input(InputEvent::Mouse(MouseInput {
        kind,
        x: point.0,
        y: point.1,
        mods,
        time: input::message_time(),
    }));
}

/// The message that `TrackMouseEvent` asks for. The `windows` crate has it among
/// the common controls, which this program has no other use for.
const WM_MOUSELEAVE: u32 = 0x02A3;

/// Whether dropping this event would leave a button, a drag or a question
/// standing for good.
fn ends_a_state(event: &InputEvent) -> bool {
    matches!(
        event,
        InputEvent::Mouse(MouseInput {
            kind: MouseKind::Up(_),
            ..
        }) | InputEvent::KeyUp(_)
            | InputEvent::CaptureLost
            | InputEvent::FocusLost
            | InputEvent::PointerLeft
    )
}

/// Whether two such events end the same thing, whenever and wherever.
fn same_end(a: &InputEvent, b: &InputEvent) -> bool {
    match (a, b) {
        (InputEvent::Mouse(a), InputEvent::Mouse(b)) => a.kind == b.kind,
        (InputEvent::KeyUp(a), InputEvent::KeyUp(b)) => {
            (a.vk, a.scancode, a.extended) == (b.vk, b.scancode, b.extended)
        }
        _ => a == b,
    }
}

/// What a press or release message of a mouse button says.
fn button_kind(message: u32) -> Option<MouseKind> {
    Some(match message {
        WM_LBUTTONDOWN => MouseKind::Down(MouseButton::Left),
        WM_MBUTTONDOWN => MouseKind::Down(MouseButton::Middle),
        WM_RBUTTONDOWN => MouseKind::Down(MouseButton::Right),
        WM_LBUTTONUP => MouseKind::Up(MouseButton::Left),
        WM_MBUTTONUP => MouseKind::Up(MouseButton::Middle),
        WM_RBUTTONUP => MouseKind::Up(MouseButton::Right),
        _ => return None,
    })
}

/// What a button message does to the mouse capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Capture {
    Take,
    Release,
    Keep,
}

/// `holds` says whether the window has the capture, `wparam` is that of the
/// message. Taking a capture that is already held would report it as changed,
/// and it goes only with the last button.
fn capture_step(kind: MouseKind, holds: bool, wparam: WPARAM) -> Capture {
    match kind {
        MouseKind::Down(_) if !holds => Capture::Take,
        MouseKind::Up(_) if wparam.0 & BUTTONS_HELD == 0 => Capture::Release,
        _ => Capture::Keep,
    }
}

/// Whether `WM_CAPTURECHANGED` says that the mouse went away: its `lparam` is
/// the window that has it now, which may be ours.
fn capture_lost(hwnd: HWND, lparam: LPARAM) -> bool {
    lparam.0 != hwnd.0 as isize
}

/// The signed coordinates in the `lparam` of a mouse message.
fn point_of(lparam: LPARAM) -> (i32, i32) {
    let signed = |word: u32| i32::from((word as u16).cast_signed());
    (signed(low_word(lparam.0)), signed(high_word(lparam.0)))
}

/// Fills the client area with the default background of the terminal, or with
/// `chosen`, for a window that has no frame yet: it would show whatever was
/// there. A failure leaves it at that.
fn fill_background(hwnd: HWND, dc: HDC, chosen: Option<u32>) {
    let [_, r, g, b] = chosen.map_or_else(
        || {
            let built_in = default_color(NamedColor::Background as usize);
            [0, built_in.r, built_in.g, built_in.b]
        },
        u32::to_be_bytes,
    );
    let [r, g, b] = [r, g, b].map(u32::from);
    let mut area = RECT::default();
    // SAFETY: our own window and the device context that came with its
    // WM_ERASEBKGND; `area` is a live local, and the brush is one of the
    // system's, which is never deleted.
    unsafe {
        if GetClientRect(hwnd, &mut area).is_ok() {
            SetDCBrushColor(dc, COLORREF(r | g << 8 | b << 16));
            FillRect(dc, &area, HBRUSH(GetStockObject(DC_BRUSH).0));
        }
    }
}

pub(super) fn is_modal_command(wparam: WPARAM) -> bool {
    // The low four bits are used by the system.
    let command = (wparam.0 & 0xFFF0) as u32;
    [SC_MOVE, SC_SIZE, SC_KEYMENU, SC_MOUSEMENU].contains(&command)
}

/// Passes what Windows says about the end of the logon session to the hub.
fn tell_session_end(state: &State, said: SessionEnd) {
    if let Some(hub) = &state.hub {
        hub.session_end(said);
    }
}

fn handle(hwnd: HWND, state: &State, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let events = &state.events;
    // Only reached if the window is destroyed other than by dropping it.
    if message == WM_DESTROY {
        state.drop_site.revoke(hwnd);
    }
    match message {
        // Taken off the queue and dropped, see `Window::ignore_pointer`.
        WM_MOUSEMOVE | WM_MOUSEWHEEL | WM_MOUSELEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP
        | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP
            if events.pointer_ignored.get() =>
        {
            return LRESULT(0);
        }
        WM_NCCREATE => events.nccreate.set(win32::ticks_now()),
        WM_CREATE => events.create.set(win32::ticks_now()),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: `paint` is a live local; BeginPaint and EndPaint are
            // paired and validate the update region.
            unsafe {
                BeginPaint(hwnd, &mut paint);
                let _ = EndPaint(hwnd, &paint);
            }
            events.paint.set(true);
            // In a modal loop the message loop does not run.
            if state.modal_loop_running() {
                run_modal(hwnd, state);
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => {
            if !state.has_content.get() {
                let dc = HDC(wparam.0 as *mut std::ffi::c_void);
                fill_background(hwnd, dc, state.background.get());
            }
            return LRESULT(1);
        }
        WM_SIZE => {
            events
                .size
                .set(Some((low_word(lparam.0), high_word(lparam.0))));
            if state.modal_loop_running() {
                // SAFETY: our own window.
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                // A hidden or minimised window gets no paint message, and the
                // timer of the hub may be stopped.
                if let Some(hub) = &state.hub {
                    hub.arm_timer();
                }
            }
        }
        WM_ENTERSIZEMOVE => {
            events.sizing.set(true);
            // One tick finds out whether anything already waits to be drawn.
            want_modal_frames(hwnd, state);
        }
        WM_EXITSIZEMOVE => {
            events.sizing.set(false);
            leave_modal(hwnd, state);
        }
        WM_ENTERMENULOOP => {
            events.menu.set(true);
            want_modal_frames(hwnd, state);
        }
        WM_EXITMENULOOP => {
            events.menu.set(false);
            events.menu_closed.set(true);
            leave_modal(hwnd, state);
        }
        WM_SYSCOMMAND if swallows_menu_key(wparam, lparam) => return LRESULT(0),
        // Holding the title bar, a border or a caption button, and the system
        // menu: the call below returns when the user lets go.
        WM_NCLBUTTONDOWN | WM_SYSCOMMAND
            if message == WM_NCLBUTTONDOWN || is_modal_command(wparam) =>
        {
            return modal_default(hwnd, state, message, wparam, lparam);
        }
        // Ours, so that it is not swallowed as that of a lone Alt is. The menu
        // is not opened for a window the user has left in the meantime.
        WM_OPEN_MENU => {
            // SAFETY: a getter without arguments.
            if state.activate && unsafe { GetForegroundWindow() } == hwnd {
                let command = WPARAM(SC_KEYMENU as usize);
                return modal_default(hwnd, state, WM_SYSCOMMAND, command, LPARAM(0));
            }
            return LRESULT(0);
        }
        // The high word says which of the menus of the system it is, if one.
        WM_INITMENUPOPUP if high_word(lparam.0) == 0 => {
            refresh_menu(state, HMENU(wparam.0 as *mut std::ffi::c_void));
        }
        // Only recorded. A menu sends zero in the high word and in lparam.
        WM_COMMAND if high_word(wparam.0 as isize) == 0 && lparam.0 == 0 => {
            if let Some(command) = menu_command(state, low_word(wparam.0 as isize) as u16) {
                events.push_command(command);
                return LRESULT(0);
            }
        }
        WM_SETCURSOR
            if low_word(lparam.0) == HTCLIENT && state.cursor.get() != CursorShape::Arrow =>
        {
            apply_cursor(state.cursor.get());
            return LRESULT(1);
        }
        WM_TIMER if wparam.0 == MODAL_TIMER => {
            if events.in_modal() {
                run_modal(hwnd, state);
            } else {
                set_modal_timer(hwnd, state, false);
            }
            return LRESULT(0);
        }
        // Characters of our own key presses are taken by `input::read_key`;
        // what arrives here came without a key: an input method, an Alt code.
        WM_CHAR => {
            events.push_input(InputEvent::Text {
                unit: low_word(wparam.0 as isize) as u16,
                repeat: low_word(lparam.0) as u16,
            });
            return LRESULT(0);
        }
        // Only the space of Alt+Space is for the window menu; the default
        // handling of any other would beep.
        WM_SYSCHAR if wparam.0 != usize::from(b' ') => return LRESULT(0),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let key = low_word(wparam.0 as isize) as u16;
            let mut mods = input::modifiers();
            // The Ctrl of AltGr is nothing that was pressed. The layout has
            // made the characters of the keys by now.
            if input::made_up_ctrl(hwnd, message, wparam, lparam) {
                events.made_up_ctrl.set(true);
                return LRESULT(0);
            }
            if events.made_up_ctrl.take() && key == keyboard::vk::MENU {
                mods.ctrl = input::right_ctrl_down();
            }
            // The input method and the two system keys need the default
            // handling.
            if key != keyboard::vk::PROCESSKEY && !keyboard::left_to_system(key, mods) {
                events.key_taken.set(Some(Instant::now()));
                events.push_input(InputEvent::Key(input::read_key(hwnd, wparam, lparam, mods)));
                return LRESULT(0);
            }
        }
        // Recorded whether a program wants releases or not, which only the
        // panes know; the message has woken the loop anyway. The default
        // handling follows as without this: it opens the menu for Alt and F10.
        WM_KEYUP | WM_SYSKEYUP => {
            if !input::made_up_ctrl(hwnd, message, wparam, lparam) {
                let release = input::read_release(wparam, lparam, input::modifiers());
                events.push_input(InputEvent::KeyUp(release));
            }
        }
        WM_LBUTTONDOWN | WM_MBUTTONDOWN | WM_RBUTTONDOWN | WM_LBUTTONUP | WM_MBUTTONUP
        | WM_RBUTTONUP => {
            if let Some(kind) = button_kind(message) {
                let step = capture_step(kind, input::has_capture(hwnd), wparam);
                if step == Capture::Take {
                    input::capture_mouse(hwnd);
                }
                let mods = mouse_mods(wparam, input::modifiers());
                mouse(events, kind, point_of(lparam), mods);
                // After the event: this sends WM_CAPTURECHANGED at once.
                if step == Capture::Release {
                    input::release_mouse();
                }
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            // Not during a drag: the moves of a captured mouse come from
            // outside the window too, where asking is answered at once, and
            // each answer would stand between two moves that could be merged.
            if !events.leave_asked.get() && !input::has_capture(hwnd) {
                events.leave_asked.set(input::ask_for_leave(hwnd));
            }
            let kind = MouseKind::Move;
            let mods = mouse_mods(wparam, input::modifiers());
            mouse(events, kind, point_of(lparam), mods);
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            let kind = MouseKind::Wheel {
                delta: (high_word(wparam.0 as isize) as u16).cast_signed(),
                lines: input::wheel_lines(),
            };
            // The position of this one message is on the screen.
            let (x, y) = point_of(lparam);
            let mods = mouse_mods(wparam, input::modifiers());
            mouse(events, kind, input::to_client(hwnd, x, y), mods);
            return LRESULT(0);
        }
        // Told once for each time it was asked for.
        WM_MOUSELEAVE => {
            events.leave_asked.set(false);
            events.push_input(InputEvent::PointerLeft);
            return LRESULT(0);
        }
        WM_CAPTURECHANGED if capture_lost(hwnd, lparam) => {
            events.push_input(InputEvent::CaptureLost);
        }
        WM_SETFOCUS => events.focus_changed(true),
        WM_KILLFOCUS => events.focus_changed(false),
        WM_DPICHANGED => {
            events.dpi.set(Some(low_word(wparam.0 as isize)));
            // SAFETY: for WM_DPICHANGED, lparam points to the suggested RECT,
            // valid for the duration of the message.
            let moved = unsafe {
                (lparam.0 as *const RECT).as_ref().map(|rect| {
                    SetWindowPos(
                        hwnd,
                        None,
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                })
            };
            if let Some(Err(error)) = moved {
                state.fail(format!("moving the window after a DPI change: {error}"));
            }
            return LRESULT(0);
        }
        WM_GETMINMAXINFO if state.oversize => {
            // SAFETY: lparam points to a MINMAXINFO that we may modify.
            unsafe {
                if let Some(info) = (lparam.0 as *mut MINMAXINFO).as_mut() {
                    info.ptMaxTrackSize.x = 16_384;
                    info.ptMaxTrackSize.y = 16_384;
                }
            }
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE if !state.activate => return LRESULT(MA_NOACTIVATE as isize),
        // Told at once, not recorded: the program may be stopped as soon as
        // the message is answered. The default answer agrees to the end.
        WM_QUERYENDSESSION => tell_session_end(state, SessionEnd::Asked),
        WM_ENDSESSION => {
            let said = if wparam.0 == 0 {
                SessionEnd::Stays
            } else {
                SessionEnd::Ends
            };
            tell_session_end(state, said);
            return LRESULT(0);
        }
        WM_CLOSE => {
            // The loop releases the renderer before the window goes.
            events.close.set(true);
            return LRESULT(0);
        }
        // A window of a hub is one of several: the application decides when
        // the loop ends.
        WM_DESTROY if state.hub.is_none() => {
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        // Only reached if the window is destroyed other than by dropping it.
        WM_NCDESTROY => {
            state.gone.set(true);
            state.sync_hub();
            // The system has destroyed the menu with the window.
            if let Ok(mut menu) = state.menu.try_borrow_mut()
                && let Some(bar) = menu.take()
            {
                bar.forget();
            }
            // SAFETY: the window is going away; forget the pointer.
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
        }
        _ => {}
    }
    // SAFETY: forwards the unchanged arguments.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use t3k_core::model::PaneId;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;

    use super::*;

    #[test]
    fn a_panic_does_not_leave_the_guard() {
        assert_eq!(guarded(|| 1, || 2), 1);
        let result = guarded(
            || -> u8 { std::panic::resume_unwind(Box::new("boom")) },
            || 2,
        );
        assert_eq!(result, 2);
    }

    fn text_event() -> InputEvent {
        InputEvent::Text { unit: 1, repeat: 1 }
    }

    fn move_to(x: i32, mods: Mods) -> InputEvent {
        InputEvent::Mouse(MouseInput {
            kind: MouseKind::Move,
            x,
            y: 0,
            mods,
            time: 0,
        })
    }

    #[test]
    fn the_input_queue_is_bounded() {
        let events = Events::default();
        for _ in 0..MAX_QUEUED_INPUT + 10 {
            events.push_input(text_event());
        }
        assert_eq!(events.take_input().len(), MAX_QUEUED_INPUT);
        assert!(events.take_input().is_empty());
        // Regression: the dropped ones were not reported.
        assert_eq!(events.take_lost_input(), 10);
        assert_eq!(events.take_lost_input(), 0);
    }

    /// What a maximized window gets is measured, and is more than what fits
    /// into the screen with its frame.
    #[test]
    fn a_maximized_window_has_more_room_than_one_that_lies_on_the_screen() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            // SAFETY: a query of this thread.
            let active = unsafe { GetActiveWindow() };
            let mut heights = Vec::new();
            for menu in [false, true] {
                let room = window.client_room(menu).expect("room");
                let full = window.maximized_client(menu).expect("measured");
                assert!(full.0 > room.0 && full.1 > room.1, "{full:?} {room:?}");
                heights.push(full.1);
            }
            assert!(heights[1] < heights[0], "the menu bar takes its share");
            // SAFETY: as above.
            assert_eq!(unsafe { GetActiveWindow() }, active);
        });
    }

    #[test]
    fn mouse_moves_in_a_row_are_merged() {
        let events = Events::default();
        let none = Mods::default();
        let shift = Mods {
            shift: true,
            ..none
        };
        for x in 0..10_000 {
            events.push_input(move_to(x, none));
        }
        events.push_input(move_to(1, shift));
        events.push_input(text_event());
        events.push_input(move_to(2, shift));
        assert_eq!(
            events.take_input(),
            [
                move_to(9999, none),
                move_to(1, shift),
                text_event(),
                move_to(2, shift)
            ]
        );
        assert_eq!(events.take_lost_input(), 0);
    }

    #[test]
    fn only_a_menu_command_without_a_key_is_swallowed() {
        for command in [0xF100_usize, 0xF101] {
            assert!(swallows_menu_key(WPARAM(command), LPARAM(0)));
            assert!(!swallows_menu_key(WPARAM(command), LPARAM(32)));
        }
        // Close (Alt+F4), move and the mouse menu.
        for command in [0xF060_usize, 0xF010, 0xF090] {
            assert!(!swallows_menu_key(WPARAM(command), LPARAM(0)));
        }
    }

    fn button_at(kind: MouseKind, x: i32) -> InputEvent {
        InputEvent::Mouse(MouseInput {
            kind,
            x,
            y: 0,
            mods: Mods::default(),
            time: 0,
        })
    }

    /// Regression: a full queue dropped the release of a button, and the drag
    /// with its scroll timer stayed.
    #[test]
    fn a_full_queue_still_takes_what_ends_a_state() {
        let events = Events::default();
        for _ in 0..MAX_QUEUED_INPUT {
            events.push_input(text_event());
        }
        let left = MouseKind::Up(MouseButton::Left);
        let right = MouseKind::Up(MouseButton::Right);
        events.push_input(button_at(MouseKind::Down(MouseButton::Left), 1));
        events.push_input(button_at(left, 2));
        events.push_input(InputEvent::CaptureLost);
        events.push_input(button_at(right, 3));
        // Again and again: one place each, so the queue stays bounded.
        for x in 0..100 {
            events.push_input(button_at(left, x));
            events.push_input(InputEvent::CaptureLost);
            events.focus_changed(false);
        }
        let queued = events.take_input();
        assert_eq!(
            queued[MAX_QUEUED_INPUT..],
            [
                button_at(left, 2),
                InputEvent::CaptureLost,
                button_at(right, 3),
                InputEvent::FocusLost,
            ]
        );
        assert_eq!(events.take_lost_input(), 1 + 300 - 1);
    }

    /// A lost release would leave a program with a key that stays down.
    #[test]
    fn a_full_queue_still_takes_the_release_of_a_key() {
        let release = |scancode, time| {
            InputEvent::KeyUp(crate::app::event::KeyStroke {
                scancode,
                time,
                ..Default::default()
            })
        };
        let events = Events::default();
        for _ in 0..MAX_QUEUED_INPUT {
            events.push_input(text_event());
        }
        for time in 0..100 {
            events.push_input(release(0x1E, time));
            events.push_input(release(0x2A, time));
        }
        let queued = events.take_input();
        assert_eq!(
            queued[MAX_QUEUED_INPUT..],
            [release(0x1E, 0), release(0x2A, 0)]
        );
    }

    /// Regression: the focus was back before the loop looked, so that nothing
    /// told of the loss.
    #[test]
    fn a_loss_of_focus_stays_among_the_input() {
        let events = Events::default();
        events.focus_changed(false);
        events.push_input(text_event());
        events.focus_changed(true);
        assert_eq!(events.focus.take(), Some(true));
        assert_eq!(events.take_input(), [InputEvent::FocusLost, text_event()]);
    }

    #[test]
    fn button_messages_name_the_button() {
        for (message, kind) in [
            (WM_LBUTTONDOWN, MouseKind::Down(MouseButton::Left)),
            (WM_MBUTTONDOWN, MouseKind::Down(MouseButton::Middle)),
            (WM_RBUTTONDOWN, MouseKind::Down(MouseButton::Right)),
            (WM_LBUTTONUP, MouseKind::Up(MouseButton::Left)),
            (WM_MBUTTONUP, MouseKind::Up(MouseButton::Middle)),
            (WM_RBUTTONUP, MouseKind::Up(MouseButton::Right)),
        ] {
            assert_eq!(button_kind(message), Some(kind), "{message:#x}");
        }
        assert_eq!(button_kind(WM_MOUSEMOVE), None);
    }

    /// Regression: a second button took the capture again, which reported it
    /// as lost and ended the drag of the first button.
    #[test]
    fn a_chord_takes_the_capture_once_and_releases_it_with_the_last_button() {
        let down = MouseKind::Down(MouseButton::Right);
        let up = MouseKind::Up(MouseButton::Right);
        assert_eq!(capture_step(down, false, WPARAM(0x0002)), Capture::Take);
        assert_eq!(capture_step(down, true, WPARAM(0x0003)), Capture::Keep);
        for held in [0x0001, 0x0002, 0x0010] {
            assert_eq!(capture_step(up, true, WPARAM(held)), Capture::Keep);
        }
        // Shift and Ctrl in the message are not buttons.
        assert_eq!(capture_step(up, true, WPARAM(0x000C)), Capture::Release);
        assert_eq!(
            capture_step(MouseKind::Move, true, WPARAM(0)),
            Capture::Keep
        );
    }

    /// The keys queued after these key messages have been posted and handled,
    /// as `(pressed, virtual key)`.
    fn keys_of(window: &Window, posted: &[(u32, u16, bool)], pause: Duration) -> Vec<(bool, u16)> {
        for &(message, vk, extended) in posted {
            std::thread::sleep(pause);
            let lparam = LPARAM(isize::from(extended) << 24 | 1);
            // SAFETY: our own window; no pointers are passed.
            unsafe { PostMessageW(Some(window.hwnd), message, WPARAM(usize::from(vk)), lparam) }
                .expect("posted");
        }
        assert!(pumped());
        let input = window.events().take_input();
        input
            .iter()
            .filter_map(|event| match event {
                InputEvent::Key(stroke) => Some((true, stroke.vk)),
                InputEvent::KeyUp(stroke) => Some((false, stroke.vk)),
                _ => None,
            })
            .collect()
    }

    /// Without this a program that asks for all keys saw a Ctrl with every
    /// letter of AltGr.
    #[test]
    fn the_ctrl_that_altgr_brings_is_not_queued() {
        const CTRL: u16 = 0x11;
        const ALT: u16 = 0x12;
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            let at_once = [
                (WM_KEYDOWN, CTRL, false),
                (WM_KEYDOWN, ALT, true),
                (WM_KEYUP, CTRL, false),
                (WM_KEYUP, ALT, true),
            ];
            let right_alt = [(true, ALT), (false, ALT)];
            // The clock of the messages can tick between two of them, which the
            // keyboard never lets happen: some attempts are allowed.
            let seen: Vec<_> = (0..10)
                .map(|_| keys_of(&window, &at_once, Duration::ZERO))
                .collect();
            assert!(seen.iter().any(|keys| keys[..] == right_alt), "{seen:?}");

            // A Ctrl that was really pressed, and AltGr afterwards.
            let apart = [(WM_KEYDOWN, CTRL, false), (WM_KEYDOWN, ALT, true)];
            assert_eq!(
                keys_of(&window, &apart, Duration::from_millis(50)),
                [(true, CTRL), (true, ALT)]
            );
        });
    }

    #[test]
    fn only_a_capture_that_left_the_window_is_lost() {
        let hwnd = HWND(0x1234 as *mut std::ffi::c_void);
        assert!(!capture_lost(hwnd, LPARAM(0x1234)));
        assert!(capture_lost(hwnd, LPARAM(0x5678)));
        assert!(capture_lost(hwnd, LPARAM(0)));
    }

    #[test]
    fn mouse_positions_are_signed() {
        assert_eq!(point_of(LPARAM(0x0010_0020)), (32, 16));
        assert_eq!(point_of(LPARAM(0xFFFF_FFFE_isize)), (-2, -1));
    }

    #[test]
    fn only_move_size_and_menu_commands_are_modal() {
        for command in [0xF010_usize, 0xF012, 0xF001, 0xF090, 0xF100] {
            assert!(is_modal_command(WPARAM(command)), "{command:#x}");
        }
        // Close, minimise, maximise, restore.
        for command in [0xF060_usize, 0xF020, 0xF030, 0xF120] {
            assert!(!is_modal_command(WPARAM(command)), "{command:#x}");
        }
    }

    #[test]
    fn the_first_failure_is_kept() {
        let events = Events::default();
        events.fail("first".to_owned());
        events.fail("second".to_owned());
        assert_eq!(events.take_failure(), Some("first".to_owned()));
        assert_eq!(events.take_failure(), None);
    }

    #[test]
    fn timeouts_round_up_and_never_mean_for_ever() {
        assert_eq!(milliseconds(Duration::ZERO), 0);
        assert_eq!(milliseconds(Duration::from_micros(1)), 1);
        assert_eq!(milliseconds(Duration::from_millis(5)), 5);
        assert_eq!(milliseconds(Duration::MAX), INFINITE - 1);
    }

    // The tests below make windows, and each test has a thread of its own, as
    // windows and their messages belong to one. No window is activated. None is
    // shown either, except that the one a test minimises without activating it
    // has a taskbar button until the test ends.

    use std::os::windows::io::AsHandle;

    use t3k_core::command::State as ItemState;
    use windows::Win32::Graphics::Gdi::{
        CreateBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetPixel, SelectObject, SetPixel,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CWPSTRUCT, CallNextHookEx, HHOOK, ICON_BIG, ICON_SMALL, PM_NOREMOVE, SetWindowsHookExW,
        UnhookWindowsHookEx, WH_CALLWNDPROC, WM_GETICON, WM_USER,
    };

    use crate::win32::icon::LoadingIcons;

    use crate::win32::hub::ModalDraw;
    use crate::win32::menu::tests::{MENUS, exists, info, item, shortcut, submenu};

    fn on_own_thread(test: impl FnOnce() + Send + 'static) {
        std::thread::spawn(test).join().expect("the test thread");
    }

    const UNATTENDED: WindowOptions = WindowOptions {
        activate: false,
        oversize: false,
    };

    fn hidden(class: &Class) -> Window {
        Window::create(class, UNATTENDED).expect("window")
    }

    fn of_hub(class: &Class, hub: &Hub) -> Window {
        Window::create_in(class, UNATTENDED, hub).expect("window")
    }

    fn send(window: &Window, message: u32, wparam: usize, lparam: isize) -> isize {
        // SAFETY: the messages of these tests carry no pointers.
        unsafe {
            SendMessageW(
                window.hwnd(),
                message,
                Some(WPARAM(wparam)),
                Some(LPARAM(lparam)),
            )
        }
        .0
    }

    fn destroy(window: &Window) {
        // SAFETY: a window of this thread.
        unsafe { DestroyWindow(window.hwnd()) }.expect("destroyed");
    }

    #[test]
    fn a_window_told_to_ignores_the_real_pointer() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            let at = 5 | (7 << 16);
            send(&window, WM_MOUSEMOVE, 0, at);
            assert_eq!(window.events().take_input().len(), 1);
            window.ignore_pointer();
            send(&window, WM_MOUSEMOVE, 0, at);
            send(&window, WM_LBUTTONDOWN, 1, at);
            assert!(window.events().take_input().is_empty());
            destroy(&window);
        });
    }

    /// Regression: Ctrl was read from the state of the keyboard, which can
    /// hold it after it was let go in another window.
    #[test]
    fn ctrl_of_a_mouse_message_is_what_the_message_says() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            let at = 5 | (7 << 16);
            let ctrl = |message, wparam| {
                send(&window, message, wparam, at);
                let events = window.events().take_input();
                let found = events.iter().find_map(|event| match event {
                    InputEvent::Mouse(mouse) => Some(mouse.mods.ctrl),
                    _ => None,
                });
                found.expect("a mouse event")
            };
            for message in [WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL] {
                assert!(ctrl(message, CONTROL_HELD), "{message}");
                assert!(!ctrl(message, 0), "{message}");
            }
            destroy(&window);
        });
    }

    /// Regression: a window that had no frame yet showed whatever was there.
    #[test]
    fn a_window_has_the_terminal_background_until_its_first_frame() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            // SAFETY: a memory context with its one-pixel bitmap; both are used
            // on this thread only and released below.
            let dc = unsafe { CreateCompatibleDC(None) };
            assert!(!dc.is_invalid());
            // SAFETY: as above.
            let pixel = || unsafe { GetPixel(dc, 0, 0) };
            let erase = || send(&window, WM_ERASEBKGND, dc.0 as usize, 0);
            let white = COLORREF(0x00FF_FFFF);
            let clear = || {
                // SAFETY: as above.
                unsafe { SetPixel(dc, 0, 0, white) };
            };

            // SAFETY: as above.
            let bitmap = unsafe { CreateBitmap(1, 1, 1, 32, None) };
            // SAFETY: as above.
            let before = unsafe { SelectObject(dc, bitmap.into()) };
            clear();
            assert_eq!(pixel(), white);
            assert_eq!(erase(), 1);
            assert_eq!(pixel(), COLORREF(0x000C_0C0C));
            clear();
            window.content_shown();
            assert_eq!(erase(), 1);
            assert_eq!(pixel(), white);
            // SAFETY: as above; the bitmap is taken out of the context first.
            unsafe {
                SelectObject(dc, before);
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
            }
        });
    }

    fn queued(window: &Window, message: u32) -> bool {
        let mut found = MSG::default();
        // SAFETY: `found` is a live local; nothing is removed.
        unsafe {
            PeekMessageW(
                &mut found,
                Some(window.hwnd()),
                message,
                message,
                PM_NOREMOVE,
            )
        }
        .as_bool()
    }

    fn pumped() -> bool {
        let mut messages = 0;
        pump(&mut messages)
    }

    fn menu_bar() -> MenuBar {
        MenuBar::build(MENUS, info, shortcut).expect("menu")
    }

    #[test]
    fn the_class_can_be_registered_twice() {
        on_own_thread(|| {
            let first = Class::register().expect("class");
            let second = Class::register().expect("class again");
            drop((hidden(&first), hidden(&second)));
        });
    }

    #[test]
    fn destroying_a_window_of_a_hub_leaves_the_loop_and_the_others() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let hub = Hub::create().expect("hub");
            let first = of_hub(&class, &hub);
            let second = of_hub(&class, &hub);

            destroy(&first);
            assert!(pumped(), "the loop ends");
            drop(first);
            assert!(pumped());
            send(&second, WM_CLOSE, 0, 0);
            assert!(second.events().close.get(), "the other window lives");
            drop(second);
            assert!(pumped());

            assert!(hub.waker().post(PaneId::new(1).expect("not zero")));
        });
    }

    /// The end of the session is not held up by the question before a window
    /// is closed: only `WM_CLOSE` asks the application.
    #[test]
    fn the_end_of_the_session_is_agreed_to_without_a_close_request() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            assert_eq!(send(&window, WM_QUERYENDSESSION, 0, 0), 1);
            assert!(!window.events().close.get());
        });
    }

    /// Each window of a hub passes on what it is told, with the answer that
    /// lets the session end.
    #[test]
    fn the_end_of_the_session_is_passed_on_at_once() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let hub = Hub::create().expect("hub");
            let heard = Rc::new(RefCell::new(Vec::new()));
            let into = Rc::clone(&heard);
            hub.set_end_handler(Box::new(move |said| into.borrow_mut().push(said)));
            let window = of_hub(&class, &hub);
            assert_eq!(send(&window, WM_QUERYENDSESSION, 0, 0), 1);
            assert_eq!(send(&window, WM_ENDSESSION, 0, 0), 0);
            assert_eq!(send(&window, WM_ENDSESSION, 1, 0), 0);
            use SessionEnd::{Asked, Ends, Stays};
            assert_eq!(*heard.borrow(), [Asked, Stays, Ends]);
            assert!(!window.events().close.get());

            // Posted, as the developer commands do it.
            heard.borrow_mut().clear();
            window.post_session_end(true).expect("posted");
            assert!(pumped());
            assert_eq!(*heard.borrow(), [Asked, Ends]);
        });
    }

    #[test]
    fn destroying_the_only_window_ends_the_loop() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            assert!(pumped());
            destroy(&window);
            assert!(!pumped());
        });
    }

    #[test]
    fn wait_any_says_which_handle_is_signalled() {
        on_own_thread(|| {
            // A thread handle is signalled once its thread has ended.
            let start = || {
                let (end, ends) = std::sync::mpsc::channel::<()>();
                (
                    end,
                    std::thread::spawn(move || {
                        let _ = ends.recv();
                    }),
                )
            };
            let (first_end, first) = start();
            let (second_end, second) = start();
            // Nothing that is queued may end the waits below.
            assert!(pumped());
            let short = Some(Duration::from_millis(20));
            let long = Some(Duration::from_secs(10));
            let handles = [first.as_handle(), second.as_handle()];

            let before = Instant::now();
            assert_eq!(wait_any(&handles, short), Ok(None));
            assert!(before.elapsed() >= Duration::from_millis(5), "too early");
            assert_eq!(wait_any(&[], short), Ok(None));

            drop(second_end);
            assert_eq!(wait_any(&handles, long), Ok(Some(1)));
            drop(first_end);
            wait_one(first.as_handle(), Duration::from_secs(10));
            assert_eq!(wait_any(&handles, long), Ok(Some(0)), "the lowest");

            let too_many = vec![first.as_handle(); MAX_WAIT_FRAMES + 1];
            assert!(wait_any(&too_many, short).is_err());
        });
    }

    #[test]
    fn wait_any_wakes_for_a_message() {
        on_own_thread(|| {
            let hub = Hub::create().expect("hub");
            let waker = hub.waker();
            let (end, ends) = std::sync::mpsc::channel::<()>();
            let busy = std::thread::spawn(move || {
                let _ = ends.recv();
            });
            assert!(pumped());
            let poster = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                waker.post(PaneId::new(7).expect("not zero"))
            });
            let before = Instant::now();
            let handles = [busy.as_handle()];
            assert_eq!(wait_any(&handles, Some(Duration::from_secs(60))), Ok(None));
            assert!(before.elapsed() < Duration::from_secs(30), "timed out");
            assert!(poster.join().expect("poster"));
            drop(end);
        });
    }

    #[test]
    fn the_hub_keeps_the_frames_coming_for_all_its_windows() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let hub = Hub::create().expect("hub");
            let calls = Rc::new(Cell::new(0));
            hub.set_modal_handler(Box::new({
                let calls = Rc::clone(&calls);
                move || {
                    calls.set(calls.get() + 1);
                    ModalDraw::Busy
                }
            }));
            let first = of_hub(&class, &hub);
            let second = of_hub(&class, &hub);

            send(&first, WM_ENTERSIZEMOVE, 0, 0);
            send(&second, WM_ENTERMENULOOP, 0, 0);
            assert!(hub.modal_timer_running() && second.modal_timer_running());
            assert!(!first.state.events.timer.get(), "no timer of its own");
            send(&first, WM_EXITSIZEMOVE, 0, 0);
            assert!(hub.in_modal() && hub.modal_timer_running());
            send(&second, WM_EXITMENULOOP, 0, 0);
            assert!(!hub.in_modal() && !hub.modal_timer_running());

            // The handler is called while nothing but messages is dispatched.
            // On a busy machine the first tick can take a while.
            let end = Instant::now() + Duration::from_secs(10);
            while calls.get() < 2 && Instant::now() < end {
                first
                    .simulate_modal_loop(Duration::from_millis(500))
                    .expect("modal loop");
                assert!(!hub.in_modal() && !hub.modal_timer_running());
            }
            assert!(calls.get() >= 2, "{} calls", calls.get());

            // A window that goes while it is modal takes its count along.
            send(&first, WM_ENTERSIZEMOVE, 0, 0);
            send(&second, WM_ENTERSIZEMOVE, 0, 0);
            destroy(&first);
            assert!(hub.in_modal());
            drop(second);
            assert!(!hub.in_modal() && !hub.modal_timer_running());
        });
    }

    /// The handler may close the window whose message is being handled.
    #[test]
    fn a_window_can_be_dropped_by_its_own_modal_handler() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let slot = Rc::new(RefCell::new(Some(hidden(&class))));
            let hwnd = {
                let slot_ref = slot.borrow();
                let window = slot_ref.as_ref().expect("window");
                window.set_modal_handler(Box::new({
                    let slot = Rc::clone(&slot);
                    move || {
                        drop(slot.borrow_mut().take());
                        true
                    }
                }));
                send(window, WM_ENTERSIZEMOVE, 0, 0);
                window.hwnd()
            };
            // SAFETY: a message without pointers to a window of this thread.
            unsafe {
                SendMessageW(hwnd, WM_TIMER, Some(WPARAM(MODAL_TIMER)), None);
            }
            assert!(slot.borrow().is_none());
            assert!(pumped());
        });
    }

    #[test]
    fn a_menu_bar_takes_room_from_the_client_area() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            window.set_client_size(500, 300).expect("size");
            assert_eq!(window.client_size(), Ok((500, 300)));
            assert!(!window.has_menu_bar());

            window.events().size.set(None);
            window.set_menu_bar(Some(menu_bar())).expect("attached");
            assert!(window.has_menu_bar());
            let (width, height) = window.client_size().expect("size");
            assert_eq!(width, 500);
            assert!(height < 300, "{height}");
            assert_eq!(window.events().size.get(), Some((500, height)));

            // With the bar there, the size asked for is that of the client.
            window.set_client_size(500, 300).expect("size");
            assert_eq!(window.client_size(), Ok((500, 300)));

            window.set_menu_bar(None).expect("detached");
            assert!(!window.has_menu_bar());
            let (width, height) = window.client_size().expect("size");
            assert_eq!(width, 500);
            assert!(height > 300, "{height}");
            window.set_client_size(500, 300).expect("size");
            assert_eq!(window.client_size(), Ok((500, 300)));
        });
    }

    #[test]
    fn a_wrapped_menu_bar_is_measured_and_made_up_for() {
        static TITLES: [&str; 8] = [
            "Alpha menu",
            "Bravo menu",
            "Charlie menu",
            "Delta menu",
            "Echo menu",
            "Foxtrot menu",
            "Golf menu",
            "Hotel menu",
        ];
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            let menus = TITLES.map(|title| t3k_core::command::Menu { title, items: &[] });
            let bar = MenuBar::build(&menus, info, shortcut).expect("menu");
            window.set_menu_bar(Some(bar)).expect("attached");
            window.set_client_size(300, 200).expect("size");
            assert_eq!(window.client_size(), Ok((300, 200)));
            // The bar has wrapped: the window is taller than one row asks for.
            let mut one_row = RECT {
                left: 0,
                top: 0,
                right: 300,
                bottom: 200,
            };
            let mut outer = RECT::default();
            // SAFETY: live locals and our own window.
            unsafe {
                AdjustWindowRectExForDpi(
                    &mut one_row,
                    WS_OVERLAPPEDWINDOW,
                    true,
                    ex_style(false),
                    window.dpi().expect("dpi"),
                )
                .expect("adjusted");
                GetWindowRect(window.hwnd(), &mut outer).expect("rect");
            }
            assert!(outer.bottom - outer.top > one_row.bottom - one_row.top);
        });
    }

    #[test]
    fn a_window_takes_its_menu_with_it() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let hub = Hub::create().expect("hub");
            let attached = |window: &Window| {
                let bar = menu_bar();
                let handle = bar.handle();
                window.set_menu_bar(Some(bar)).expect("attached");
                handle
            };

            let window = of_hub(&class, &hub);
            let old = attached(&window);
            let new = attached(&window);
            assert!(!exists(old), "the replaced bar");
            assert!(exists(new));
            drop(window);
            assert!(!exists(new), "after a drop");

            let window = of_hub(&class, &hub);
            let menu = attached(&window);
            destroy(&window);
            assert!(!exists(menu), "after the system destroyed the window");
            assert!(!window.has_menu_bar());
        });
    }

    #[test]
    fn a_chosen_menu_item_is_only_recorded() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            let bar = menu_bar();
            let copy = usize::from(bar.id(Command::Copy).expect("copy"));
            let paste = usize::from(bar.id(Command::Paste).expect("paste"));
            send(&window, WM_COMMAND, copy, 0);
            assert!(window.events().take_commands().is_empty(), "no bar yet");
            window.set_menu_bar(Some(bar)).expect("attached");

            send(&window, WM_COMMAND, copy, 0);
            send(&window, WM_COMMAND, paste, 0);
            // An accelerator, a control and a number that is no item.
            send(&window, WM_COMMAND, copy | 1 << 16, 0);
            send(&window, WM_COMMAND, copy, 1234);
            send(&window, WM_COMMAND, 0xEEEE, 0);
            assert_eq!(
                window.events().take_commands(),
                [Command::Copy, Command::Paste]
            );

            for _ in 0..MAX_QUEUED_COMMANDS + 3 {
                send(&window, WM_COMMAND, copy, 0);
            }
            assert_eq!(window.events().take_commands().len(), MAX_QUEUED_COMMANDS);
            assert_eq!(window.events().take_lost_input(), 3);
        });
    }

    #[test]
    fn a_menu_that_opens_asks_for_the_state_of_its_items() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            let bar = menu_bar();
            let root = bar.handle();
            window.set_menu_bar(Some(bar)).expect("attached");
            let edit = submenu(root, 0);
            let scroll = submenu(edit, 3);

            let asked = Rc::new(RefCell::new(Vec::new()));
            let busy = Rc::new(Cell::new(false));
            let enabled = Rc::new(Cell::new(false));
            window.set_menu_state(Box::new({
                let (asked, busy, enabled) =
                    (Rc::clone(&asked), Rc::clone(&busy), Rc::clone(&enabled));
                move |command| {
                    asked.borrow_mut().push(command);
                    (!busy.get()).then(|| ItemState {
                        enabled: command != Command::Paste || enabled.get(),
                        checked: command == Command::Copy && !enabled.get(),
                    })
                }
            }));
            let open = |menu: HMENU, system: isize| {
                send(&window, WM_INITMENUPOPUP, menu.0 as usize, system << 16);
            };

            open(edit, 1);
            assert!(asked.borrow().is_empty(), "a menu of the system");
            open(edit, 0);
            // Its own items only: those of the submenu wait until it opens.
            assert_eq!(*asked.borrow(), [Command::Copy, Command::Paste]);
            assert!(item(edit, 0).checked && !item(edit, 0).greyed);
            assert!(item(edit, 1).greyed);
            assert!(!item(scroll, 0).greyed);

            busy.set(true);
            open(edit, 0);
            assert!(item(edit, 1).greyed, "busy leaves the items");
            busy.set(false);
            enabled.set(true);
            open(edit, 0);
            assert!(!item(edit, 1).greyed && !item(edit, 0).checked);
        });
    }

    #[test]
    fn a_window_gets_the_icons_loaded_beside_the_start() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            LoadingIcons::start().give_to(&window);
            // Those made later have them from the start.
            for hwnd in [window.hwnd(), hidden(&class).hwnd()] {
                for which in [ICON_BIG, ICON_SMALL] {
                    // SAFETY: a query on our own window.
                    let icon = unsafe {
                        SendMessageW(hwnd, WM_GETICON, Some(WPARAM(which as usize)), None)
                    };
                    assert_ne!(icon.0, 0, "{which}");
                }
            }
        });
    }

    #[test]
    fn an_unattended_window_only_notes_a_request_to_be_raised() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            window.minimise();
            let minimised = window.is_minimised();
            assert_eq!(window.raise_requests(), 0);
            window.raise();
            window.raise();
            assert_eq!(window.raise_requests(), 2);
            assert_eq!(window.is_minimised(), minimised, "not restored");
            assert!(!window.is_foreground());

            // Nor does it open its menu.
            assert_eq!(window.open_menu_bar(), Ok(false));
            window.set_menu_bar(Some(menu_bar())).expect("attached");
            assert_eq!(window.open_menu_bar(), Ok(true));
            assert!(!queued(&window, WM_OPEN_MENU));
            // The check looks at the right queue.
            // SAFETY: our own window; no pointers are passed.
            unsafe { PostMessageW(Some(window.hwnd()), WM_USER, WPARAM(0), LPARAM(0)) }
                .expect("posted");
            assert!(queued(&window, WM_USER));
            send(&window, WM_OPEN_MENU, 0, 0);
            assert!(!window.events().in_modal());
        });
    }

    #[test]
    fn a_point_of_the_screen_is_found_in_the_client_area_and_not_beside_it() {
        on_own_thread(|| {
            let class = Class::register().expect("a class");
            let window = hidden(&class);
            let handle = window.hwnd().0 as isize;
            let (width, height) = window.client_size().expect("a size");
            let right = i32::try_from(width).expect("small") - 1;
            let bottom = i32::try_from(height).expect("small") - 1;
            for point in [(0, 0), (right, bottom)] {
                let screen = screen_point_of(handle, point);
                assert_eq!(client_point_within(handle, screen), Some(point));
            }
            for point in [(-1, 0), (0, -1), (right + 1, 0), (0, bottom + 1)] {
                let screen = screen_point_of(handle, point);
                assert_eq!(client_point_within(handle, screen), None, "{point:?}");
            }
            // Far off every monitor there is no window, and none is this one
            // once it is gone.
            assert_eq!(window_at((-30_000, -30_000)), None);
            drop(window);
            assert_eq!(client_point_within(handle, (0, 0)), None);
        });
    }

    #[test]
    fn a_resize_pointer_is_shown_over_the_client_area() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            let over_client = HTCLIENT as isize;
            for shape in [CursorShape::SizeWE, CursorShape::SizeNS] {
                // Hidden, so the pointer of the user is not touched by this.
                window.set_cursor(shape);
                assert!(!pointer_here(window.hwnd()));
                assert_eq!(window.state.cursor.get(), shape);
                let handled = send(&window, WM_SETCURSOR, window.hwnd().0 as usize, over_client);
                assert_eq!(handled, 1);
            }
        });
    }

    #[test]
    fn a_point_of_the_client_area_is_put_on_the_screen() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            let (x, y) = window.screen_point(0, 0);
            assert_eq!(window.screen_point(10, 20), (x + 10, y + 20));
            assert_eq!(input::to_client(window.hwnd(), x, y), (0, 0));
        });
    }

    /// Pumps until `done` or for ten seconds: on a busy machine a timer can
    /// take a while.
    fn pump_until(mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(10);
        while !done() && Instant::now() < end {
            wait(None, Some(Duration::from_millis(5))).expect("wait");
            assert!(pumped(), "the loop was told to quit");
        }
    }

    fn send_to(hwnd: HWND, message: u32, wparam: usize) {
        // SAFETY: the messages of these tests carry no pointers.
        unsafe {
            SendMessageW(hwnd, message, Some(WPARAM(wparam)), None);
        }
    }

    fn boom() -> ! {
        // Not `panic!`: the hook would print it.
        std::panic::resume_unwind(Box::new("boom"))
    }

    /// Regression: a modal loop of one window stops the loop for all, but a
    /// paint or a new size of another window was only recorded, so that it
    /// stayed blank or stale while the timer of the hub was stopped.
    #[test]
    fn a_paint_or_a_resize_is_drawn_while_another_window_is_modal() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let hub = Hub::create().expect("hub");
            let calls = Rc::new(Cell::new(0));
            let answer = Rc::new(Cell::new(ModalDraw::Idle));
            hub.set_modal_handler(Box::new({
                let (calls, answer) = (Rc::clone(&calls), Rc::clone(&answer));
                move || {
                    calls.set(calls.get() + 1);
                    answer.get()
                }
            }));
            let first = of_hub(&class, &hub);
            let second = of_hub(&class, &hub);
            send(&first, WM_ENTERSIZEMOVE, 0, 0);
            pump_until(|| !hub.modal_timer_running());
            assert!(calls.get() >= 1 && !hub.modal_timer_running());

            let before = calls.get();
            answer.set(ModalDraw::Again);
            send(&second, WM_PAINT, 0, 0);
            assert_eq!(calls.get(), before + 1);
            assert!(hub.modal_timer_running());

            answer.set(ModalDraw::Idle);
            pump_until(|| !hub.modal_timer_running());
            assert!(!hub.modal_timer_running());
            let before = calls.get();
            send(&second, WM_SIZE, 0, 200 << 16 | 300);
            assert!(hub.modal_timer_running(), "nothing will call");
            assert_eq!(second.events().size.get(), Some((300, 200)));
            pump_until(|| calls.get() > before);
            assert!(calls.get() > before);

            // With no window modal the loop of the application does it.
            send(&first, WM_EXITSIZEMOVE, 0, 0);
            let before = calls.get();
            send(&second, WM_PAINT, 0, 0);
            send(&second, WM_SIZE, 0, 200 << 16 | 300);
            assert_eq!(calls.get(), before);
            assert!(!hub.modal_timer_running());
        });
    }

    /// Regression: the window destroyed the bar, and the state destroyed it
    /// again.
    #[test]
    fn a_window_dropped_by_its_menu_state_handler_leaves_the_bar_to_the_state() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let window = hidden(&class);
            let bar = menu_bar();
            let root = bar.handle();
            window.set_menu_bar(Some(bar)).expect("attached");
            let (hwnd, edit) = (window.hwnd(), submenu(root, 0));
            let slot = Rc::new(RefCell::new(Some(window)));
            let alive = Rc::new(RefCell::new(Vec::new()));
            if let Some(window) = slot.borrow().as_ref() {
                window.set_menu_state(Box::new({
                    let (slot, alive) = (Rc::clone(&slot), Rc::clone(&alive));
                    move |_| {
                        let window = slot.borrow_mut().take();
                        drop(window);
                        alive.borrow_mut().push(exists(root));
                        Some(ItemState::default())
                    }
                }));
            }
            send_to(hwnd, WM_INITMENUPOPUP, edit.0 as usize);
            // Destroyed with the window it would be gone inside the handler.
            assert_eq!(*alive.borrow(), [true, true]);
            assert!(!exists(root), "not destroyed at all");
            assert!(slot.borrow().is_none());
            assert!(pumped());
        });
    }

    thread_local! {
        /// The window and the menu that `watch` looks at.
        static WATCHED: Cell<(isize, isize)> = const { Cell::new((0, 0)) };
        /// The messages of the end of that window, and whether the menu still
        /// existed then.
        static SEEN: RefCell<Vec<(u32, bool)>> = const { RefCell::new(Vec::new()) };
    }

    unsafe extern "system" fn watch(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            // SAFETY: for this hook lparam points to the message being sent.
            if let Some(sent) = unsafe { (lparam.0 as *const CWPSTRUCT).as_ref() } {
                let (window, menu) = WATCHED.get();
                if sent.hwnd.0 as isize == window
                    && [WM_CANCELMODE, WM_DESTROY, WM_NCDESTROY].contains(&sent.message)
                {
                    let menu = HMENU(menu as *mut std::ffi::c_void);
                    SEEN.with_borrow_mut(|seen| seen.push((sent.message, exists(menu))));
                }
            }
        }
        // SAFETY: passes the arguments on.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    /// A hook on the messages sent to windows of this thread.
    struct Watch(HHOOK);

    impl Watch {
        fn new() -> Self {
            // SAFETY: a hook of this thread only, with a function of the
            // required kind that stays in the program.
            let hook = unsafe {
                SetWindowsHookExW(WH_CALLWNDPROC, Some(watch), None, GetCurrentThreadId())
            };
            Self(hook.expect("hook"))
        }
    }

    impl Drop for Watch {
        fn drop(&mut self) {
            // SAFETY: our own hook. A failure leaves it to the end of the thread.
            let _ = unsafe { UnhookWindowsHookEx(self.0) };
        }
    }

    /// Regression: the bar of an open menu was destroyed under the menu loop.
    #[test]
    fn an_open_menu_is_cancelled_before_its_window_and_bar_go() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let _watch = Watch::new();
            let dropped = |in_menu: bool| {
                let window = hidden(&class);
                let bar = menu_bar();
                let root = bar.handle();
                window.set_menu_bar(Some(bar)).expect("attached");
                if in_menu {
                    send(&window, WM_ENTERMENULOOP, 0, 0);
                }
                WATCHED.set((window.hwnd().0 as isize, root.0 as isize));
                SEEN.with_borrow_mut(Vec::clear);
                drop(window);
                assert!(!exists(root));
                SEEN.with_borrow(Clone::clone)
            };
            // The bar outlives the window.
            assert_eq!(
                dropped(true),
                [
                    (WM_CANCELMODE, true),
                    (WM_DESTROY, true),
                    (WM_NCDESTROY, true)
                ]
            );
            // Without a menu loop there is nothing to cancel, and the capture
            // of another window is left alone.
            assert_eq!(dropped(false), [(WM_DESTROY, true), (WM_NCDESTROY, true)]);
        });
    }

    #[test]
    fn a_window_of_a_hub_can_be_dropped_by_the_handler_of_the_hub() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let hub = Hub::create().expect("hub");
            let slot = Rc::new(RefCell::new(None));
            hub.set_modal_handler(Box::new({
                let slot = Rc::clone(&slot);
                move || {
                    let window: Option<Window> = slot.borrow_mut().take();
                    drop(window);
                    ModalDraw::Busy
                }
            }));
            let other = of_hub(&class, &hub);
            let gone = |by_timer: bool| {
                let window = of_hub(&class, &hub);
                let hwnd = window.hwnd();
                send(&window, WM_ENTERSIZEMOVE, 0, 0);
                slot.borrow_mut().replace(window);
                if by_timer {
                    pump_until(|| slot.borrow().is_none());
                } else {
                    // A message of the very window that goes.
                    send_to(hwnd, WM_PAINT, 0);
                }
                assert!(slot.borrow().is_none());
                assert!(!hub.in_modal() && !hub.modal_timer_running());
                assert!(pumped());
            };
            gone(false);
            gone(true);
            send(&other, WM_CLOSE, 0, 0);
            assert!(other.events().close.get());
            assert_eq!(hub.take_failure(), None);
        });
    }

    /// Regression: the failure was recorded on the window, which was gone.
    #[test]
    fn a_panic_after_the_window_was_closed_is_kept_by_the_hub() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let hub = Hub::create().expect("hub");
            let window = of_hub(&class, &hub);
            let hwnd = window.hwnd();
            send(&window, WM_ENTERSIZEMOVE, 0, 0);
            let slot = Rc::new(RefCell::new(Some(window)));
            hub.set_modal_handler(Box::new({
                let slot = Rc::clone(&slot);
                move || {
                    let window = slot.borrow_mut().take();
                    drop(window);
                    boom()
                }
            }));
            send_to(hwnd, WM_PAINT, 0);
            assert!(slot.borrow().is_none());
            assert!(hub.take_failure().is_some(), "lost");
            assert!(!pumped(), "no quit was posted");
        });
    }

    #[test]
    fn a_panic_in_the_menu_state_handler_is_kept_and_ends_the_loop() {
        for of_a_hub in [false, true] {
            on_own_thread(move || {
                let class = Class::register().expect("class");
                let hub = Hub::create().expect("hub");
                let window = if of_a_hub {
                    of_hub(&class, &hub)
                } else {
                    hidden(&class)
                };
                let bar = menu_bar();
                let root = bar.handle();
                window.set_menu_bar(Some(bar)).expect("attached");
                window.set_menu_state(Box::new(|_| boom()));
                send(&window, WM_INITMENUPOPUP, submenu(root, 0).0 as usize, 0);
                // Each has one place to look.
                assert_eq!(window.events().take_failure().is_some(), !of_a_hub);
                assert_eq!(hub.take_failure().is_some(), of_a_hub);
                assert!(!pumped(), "no quit was posted");
                // The bar is free again.
                window.set_menu_bar(None).expect("detached");
            });
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_window_of_a_hub_takes_no_modal_handler_of_its_own() {
        let result = std::thread::spawn(|| {
            let class = Class::register().expect("class");
            let hub = Hub::create().expect("hub");
            of_hub(&class, &hub).set_modal_handler(Box::new(|| false));
        })
        .join();
        assert!(result.is_err());
    }
}
