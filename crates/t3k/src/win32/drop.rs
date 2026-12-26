//! Files dragged onto a window: the OLE drop target, which turns what OLE says
//! about a drag into [`DragInput`] values for the handler of the window, see
//! [`Window::set_drop_handler`](crate::win32::window::Window::set_drop_handler).
//!
//! OLE calls the target on the thread of the window, while that thread
//! dispatches messages. The source of the drag waits for each answer. A
//! registered window that nothing is dragged over receives no messages for it.
//!
//! The target only ever offers to copy: after a move the source would delete
//! the files.
//!
//! For whoever takes a drop: the paths are passed on as the source sent them.
//! They can be relative, name devices, hold control characters or lone
//! surrogates, and need not exist. They go through the code that checks and
//! quotes file names before any use and are never pasted as they are. Fetching
//! them calls into the source (`GetData`), so a slow source blocks the thread of
//! the window until it has answered.

use std::cell::{Cell, OnceCell, RefCell};
use std::ffi::{OsString, c_void};
use std::fmt;
use std::marker::PhantomData;
use std::mem::offset_of;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Foundation::{E_INVALIDARG, HGLOBAL, HWND, POINT, POINTL, S_OK};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
    OleInitialize, OleUninitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::DROPFILES;
use windows_core::{Ref, implement};

use crate::win32::window::{WindowRef, guarded, window_ref};

/// The most paths one drop may carry.
const MAX_PATHS: usize = 10_000;
/// The longest a dropped path may be, in UTF-16 units: what Windows allows.
const MAX_PATH_UNITS: usize = 32_767;
/// The most UTF-16 units all paths of a drop may have together: [`MAX_PATHS`]
/// paths of 400 each.
const MAX_TOTAL_UNITS: usize = 4 * 1024 * 1024;

/// A point of the client area of a window, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// What happens to a drag over a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DragInput {
    /// A drag came over the window. `files` says whether it offers files; if it
    /// does not, it is refused whatever the answer.
    Enter { files: bool, at: Point },
    /// The pointer is somewhere else over the window.
    Over { at: Point },
    /// The drag is gone without anything dropped.
    Leave,
    /// Files were dropped. The answer goes back to the source.
    Drop { paths: Vec<PathBuf>, at: Point },
    /// Something was dropped that cannot be taken. The drag is over and the
    /// source is told that nothing was done; the answer is not used.
    Refused(DropError),
}

/// What the source of a drag is told. There is no move, see the module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropAnswer {
    /// Nothing can be dropped here.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the application takes no drops yet")
    )]
    None,
    /// The files are copied, or only their names are used.
    Copy,
}

/// Why dropped files cannot be taken. The text is for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropError {
    /// The source did not hand over a list of files that can be read.
    Unreadable(String),
    /// The list holds no file.
    Empty,
    /// More files than one drop may carry.
    TooManyPaths,
    /// One of the paths is too long.
    PathTooLong,
    /// The paths are too long together.
    ListTooLong,
}

impl fmt::Display for DropError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(reason) => write!(out, "the dropped files cannot be read: {reason}"),
            Self::Empty => write!(out, "the drop holds no file"),
            Self::TooManyPaths => {
                write!(out, "too many files dropped at once, at most {MAX_PATHS}")
            }
            Self::PathTooLong => write!(
                out,
                "a dropped path is too long, at most {MAX_PATH_UNITS} characters"
            ),
            Self::ListTooLong => write!(
                out,
                "the dropped paths are too long together, at most {MAX_TOTAL_UNITS} characters"
            ),
        }
    }
}

/// What a window does with drags, see the module.
pub(super) type DropHandler = Box<dyn FnMut(DragInput) -> DropAnswer>;

/// OLE on this thread for as long as the value lives. Registering a drop target
/// needs it; setting up COM alone is not enough.
pub(super) struct Ole {
    /// OLE is set up per thread, so the value must not leave its own.
    _thread: PhantomData<*const ()>,
}

impl Ole {
    fn initialise() -> Result<Self, String> {
        // SAFETY: the reserved argument is null; a successful call, also one
        // that finds OLE set up already, is undone by `drop` on this thread.
        unsafe { OleInitialize(None) }.map_err(|e| format!("setting up OLE failed: {e}"))?;
        Ok(Self {
            _thread: PhantomData,
        })
    }
}

impl Drop for Ole {
    fn drop(&mut self) {
        // SAFETY: balances the successful call of `initialise`, on the same
        // thread, which the value cannot leave.
        unsafe { OleUninitialize() };
    }
}

/// The part of a window's state that its drop target works with.
#[derive(Default)]
pub(super) struct DropSite {
    handler: RefCell<Option<DropHandler>>,
    /// The number of the registered target; zero while there is none.
    registration: Cell<u64>,
    /// The point last asked about and the answer. OLE asks again and again
    /// while the pointer rests.
    over: Cell<Option<(Point, DropAnswer)>>,
    /// Whether the drag over the window offers files.
    files: Cell<bool>,
    /// The drag ended while the handler was running, which has to be told.
    left: Cell<bool>,
    /// OLE for a window that has no hub to keep it, set up by the first
    /// registration.
    pub(super) ole: OnceCell<Ole>,
}

impl DropSite {
    /// Does nothing if the handler is running, which only itself can cause.
    pub(super) fn set_handler(&self, handler: DropHandler) {
        if let Ok(mut slot) = self.handler.try_borrow_mut() {
            *slot = Some(handler);
        }
    }

    /// Makes `hwnd`, the window of this site, a drop target, once. `ole` keeps
    /// OLE set up and has to live at least as long as the window.
    pub(super) fn register(&self, hwnd: HWND, ole: &OnceCell<Ole>) -> Result<(), String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);

        if self.registration.get() != 0 {
            return Ok(());
        }
        if ole.get().is_none() {
            // A value that found the cell taken would only undo its own call.
            let _ = ole.set(Ole::initialise()?);
        }
        let registration = NEXT.fetch_add(1, Ordering::Relaxed);
        let target: IDropTarget = Target::of_this_thread(hwnd, registration).into();
        // SAFETY: a window of this thread, on which OLE is set up; OLE takes its
        // own reference to the target.
        unsafe { RegisterDragDrop(hwnd, &target) }
            .map_err(|e| format!("registering the window as a drop target failed: {e}"))?;
        self.registration.set(registration);
        Ok(())
    }

    /// Ends the registration, if there is one. To be called while the window
    /// still exists.
    pub(super) fn revoke(&self, hwnd: HWND) {
        if self.registration.replace(0) != 0 {
            // SAFETY: the system checks the handle. A failure leaves nothing to
            // do: a target that stays answers that nothing can be dropped.
            let _ = unsafe { RevokeDragDrop(hwnd) };
        }
    }

    /// Whether the handler is there and not running.
    fn ready(&self) -> bool {
        self.handler
            .try_borrow_mut()
            .is_ok_and(|handler| handler.is_some())
    }

    /// `None` if there is no handler or it is running. The end of a drag that
    /// comes while it runs is not lost: the handler is told [`DragInput::Leave`]
    /// once it has returned, and a question that the end overtook has no answer.
    fn call(&self, input: DragInput) -> Option<DropAnswer> {
        let Ok(mut slot) = self.handler.try_borrow_mut() else {
            if matches!(input, DragInput::Leave | DragInput::Refused(_)) {
                self.left.set(true);
            }
            return None;
        };
        let handler = slot.as_mut()?;
        let asks = matches!(input, DragInput::Enter { .. } | DragInput::Over { .. });
        let ends = matches!(input, DragInput::Leave | DragInput::Refused(_));
        // Nothing is owed from a call that a panic cut short.
        self.left.set(false);
        let answer = handler(input);
        // Not for a window that was closed meanwhile, and not after a call that
        // already said the drag is over.
        if self.left.replace(false) && !ends && self.registration.get() != 0 {
            handler(DragInput::Leave);
            // Another end during that call says nothing new.
            self.left.set(false);
            if asks {
                return None;
            }
        }
        Some(answer)
    }

    /// Asks the handler and remembers what it says about `at`.
    fn ask(&self, at: Point, input: DragInput) -> Option<DropAnswer> {
        // A call from inside the handler must not get the answer to another
        // point.
        self.over.set(None);
        let answer = self.call(input)?;
        self.over.set(Some((at, answer)));
        Some(answer)
    }

    fn forget_drag(&self) {
        self.over.set(None);
        self.files.set(false);
    }
}

/// The effect for `answer`, if the source allows it.
fn effect_of(answer: DropAnswer, allowed: DROPEFFECT, files: bool) -> DROPEFFECT {
    if answer == DropAnswer::Copy && files && allows_copy(allowed) {
        DROPEFFECT_COPY
    } else {
        DROPEFFECT_NONE
    }
}

fn allows_copy(allowed: DROPEFFECT) -> bool {
    allowed.0 & DROPEFFECT_COPY.0 != 0
}

/// A point of the screen as one of the client area; `None` if the window is
/// gone.
fn client_point(hwnd: HWND, screen: &POINTL) -> Option<Point> {
    let mut point = POINT {
        x: screen.x,
        y: screen.y,
    };
    // SAFETY: `point` is a live local; the system checks the handle.
    unsafe { ScreenToClient(hwnd, &mut point) }
        .as_bool()
        .then_some(Point {
            x: point.x,
            y: point.y,
        })
}

/// The list of files as a global memory block, the form Explorer offers.
fn file_list_format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0.cast_unsigned(),
    }
}

/// Asks without fetching, which is quick.
fn offers_files(data: &IDataObject) -> bool {
    let format = file_list_format();
    // SAFETY: `format` is a live local that the call only reads.
    unsafe { data.QueryGetData(&format) == S_OK }
}

/// Data received from a data object, released when dropped.
struct Medium(STGMEDIUM);

impl Drop for Medium {
    fn drop(&mut self) {
        // SAFETY: the medium was filled by `GetData` and is released only here.
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

/// A global memory block while it is locked, unlocked when dropped.
struct Locked {
    memory: HGLOBAL,
    start: *const u8,
    size: usize,
}

impl Locked {
    /// `None` if the handle is not that of a block with something in it.
    fn new(memory: HGLOBAL) -> Option<Self> {
        // SAFETY: the handle is that of a global memory block or null, for which
        // the call reports no size.
        let size = unsafe { GlobalSize(memory) };
        if size == 0 {
            return None;
        }
        // SAFETY: as above; a successful lock is undone by `drop`.
        let start = unsafe { GlobalLock(memory) }.cast::<u8>().cast_const();
        (!start.is_null()).then(|| Self {
            memory,
            start,
            size,
        })
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the block is locked for as long as `self` lives, so it stays
        // where it is, and `size` is what the system says it holds.
        unsafe { std::slice::from_raw_parts(self.start, self.size) }
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // SAFETY: balances the lock of `new`. The error it reports when the
        // last lock goes means nothing.
        let _ = unsafe { GlobalUnlock(self.memory) };
    }
}

fn unreadable(reason: &str) -> DropError {
    DropError::Unreadable(reason.to_owned())
}

/// Fetches the paths of the files. The source may take its time, and messages
/// of this thread may be dispatched meanwhile: nothing may be borrowed.
fn read_paths(data: &IDataObject) -> Result<Vec<PathBuf>, DropError> {
    let format = file_list_format();
    // SAFETY: `format` is a live local that the call only reads.
    let medium = unsafe { data.GetData(&format) }
        .map(Medium)
        .map_err(|e| DropError::Unreadable(e.to_string()))?;
    if medium.0.tymed != format.tymed {
        return Err(unreadable("they came in a form that was not asked for"));
    }
    // SAFETY: `tymed` says that the union holds a global memory handle.
    let memory = unsafe { medium.0.u.hGlobal };
    // Unlocked before the medium is released, which was declared first.
    let block = Locked::new(memory).ok_or_else(|| unreadable("the list is missing"))?;
    parse_file_list(block.bytes())
}

/// The paths in `block`: a `DROPFILES` header and, where it says, a list of
/// NUL-terminated paths that ends with an empty one. The block comes from
/// another program, so nothing in it is taken on trust, and the limits are
/// checked before any path is made.
fn parse_file_list(block: &[u8]) -> Result<Vec<PathBuf>, DropError> {
    let header = size_of::<DROPFILES>();
    let field = |at: usize| {
        let bytes = block.get(at..)?.first_chunk()?;
        Some(u32::from_le_bytes(*bytes))
    };
    let (Some(start), Some(wide)) = (
        field(offset_of!(DROPFILES, pFiles)),
        field(offset_of!(DROPFILES, fWide)),
    ) else {
        return Err(unreadable("the list is shorter than its header"));
    };
    let start = start as usize;
    if start < header || start >= block.len() {
        return Err(unreadable("the list does not start where it says"));
    }
    // Explorer and whatever uses the shell's own data objects send Unicode. A
    // code page would have to be guessed, and a wrong guess names other files.
    if wide == 0 {
        return Err(unreadable("the source sent the names without Unicode"));
    }
    if start & 1 != 0 {
        return Err(unreadable("the list is not aligned"));
    }
    let list = block.get(start..).unwrap_or_default();
    let unit = |pair: &[u8; 2]| u16::from_le_bytes(*pair);

    // Where each path is in the list, in bytes.
    let mut found = Vec::new();
    let mut from = 0;
    let mut total = 0;
    // A byte left over at the end is half a unit, and no terminator.
    for (index, pair) in list.as_chunks().0.iter().enumerate() {
        let at = index * 2;
        if unit(pair) != 0 {
            if (at - from) / 2 >= MAX_PATH_UNITS {
                return Err(DropError::PathTooLong);
            }
            total += 1;
            if total > MAX_TOTAL_UNITS {
                return Err(DropError::ListTooLong);
            }
        } else if at > from {
            if found.len() == MAX_PATHS {
                return Err(DropError::TooManyPaths);
            }
            found.push(from..at);
            from = at + 2;
        } else if found.is_empty() {
            return Err(DropError::Empty);
        } else {
            let mut units = Vec::new();
            let paths = found.into_iter().map(|range| {
                units.clear();
                units.extend(list[range].as_chunks().0.iter().map(unit));
                PathBuf::from(OsString::from_wide(&units))
            });
            return Ok(paths.collect());
        }
    }
    Err(unreadable("the list has no end"))
}

/// The object OLE calls. It holds only numbers, so it keeps nothing alive, and
/// looks for its window on every call: it can outlive both the registration and
/// the window.
#[implement(IDropTarget, Agile = false)]
struct Target {
    /// The window handle as a number.
    hwnd: isize,
    /// The thread of the window.
    thread: u32,
    registration: u64,
}

#[cfg(test)]
thread_local! {
    /// How many targets of this thread are gone, for the tests.
    static TARGETS_GONE: Cell<u32> = const { Cell::new(0) };
}

#[cfg(test)]
impl std::ops::Drop for Target {
    fn drop(&mut self) {
        TARGETS_GONE.set(TARGETS_GONE.get() + 1);
    }
}

impl Target {
    fn of_this_thread(hwnd: HWND, registration: u64) -> Self {
        Self {
            hwnd: hwnd.0 as isize,
            // SAFETY: a getter without arguments.
            thread: unsafe { GetCurrentThreadId() },
            registration,
        }
    }

    /// The window, if this is its thread and the registration still stands.
    fn window(&self) -> Option<(HWND, WindowRef)> {
        // SAFETY: a getter without arguments.
        if unsafe { GetCurrentThreadId() } != self.thread {
            return None;
        }
        let hwnd = HWND(self.hwnd as *mut c_void);
        let window = window_ref(hwnd)?;
        (window.drop_site().registration.get() == self.registration).then_some((hwnd, window))
    }

    /// Runs `body` if the target still stands. A panic does not leave this
    /// function, which OLE calls: it is recorded as a failure of the window.
    fn with_window<T>(&self, body: impl FnOnce(HWND, &DropSite) -> Option<T>) -> Option<T> {
        let (hwnd, window) = self.window()?;
        guarded(
            || body(hwnd, window.drop_site()),
            || {
                window.fail(crate::log::panic_notice("the drop handler"));
                None
            },
        )
    }

    /// Answers a call that carries the effects the source allows and takes back
    /// the one chosen: none, unless `body` says otherwise.
    fn answer(
        &self,
        effect: *mut DROPEFFECT,
        body: impl FnOnce(HWND, &DropSite, DROPEFFECT) -> Option<DROPEFFECT>,
    ) -> windows_core::Result<()> {
        // SAFETY: OLE passes a pointer to a value that lives for the call, or
        // null.
        let Some(effect) = (unsafe { effect.as_mut() }) else {
            return Err(E_INVALIDARG.into());
        };
        let allowed = *effect;
        *effect = DROPEFFECT_NONE;
        if let Some(chosen) = self.with_window(|hwnd, site| body(hwnd, site, allowed)) {
            *effect = chosen;
        }
        Ok(())
    }
}

#[allow(non_snake_case)] // The names of the interface.
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        self.answer(effect, |hwnd, site, allowed| {
            site.forget_drag();
            // The files are not fetched: that can take long.
            let files = data.as_ref().is_some_and(offers_files);
            // Asking may have dispatched messages: the window may be closed.
            if site.registration.get() != self.registration {
                return None;
            }
            site.files.set(files);
            let at = client_point(hwnd, point)?;
            let answer = site.ask(at, DragInput::Enter { files, at })?;
            Some(effect_of(answer, allowed, files))
        })
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        self.answer(effect, |hwnd, site, allowed| {
            let at = client_point(hwnd, point)?;
            let answer = match site.over.get() {
                Some((last, answer)) if last == at => answer,
                _ => site.ask(at, DragInput::Over { at })?,
            };
            Some(effect_of(answer, allowed, site.files.get()))
        })
    }

    fn DragLeave(&self) -> windows_core::Result<()> {
        self.with_window(|_, site| {
            site.forget_drag();
            site.call(DragInput::Leave)
        });
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows_core::Result<()> {
        self.answer(effect, |hwnd, site, allowed| {
            site.forget_drag();
            // Without somebody to take them the files are not fetched. A handler
            // that is running hears of the end of the drag when it returns.
            if !site.ready() {
                site.call(DragInput::Leave);
                return None;
            }
            let at = client_point(hwnd, point)?;
            let offered = data
                .as_ref()
                .filter(|data| allows_copy(allowed) && offers_files(data));
            // Asking may have dispatched messages: the window may be closed.
            if site.registration.get() != self.registration {
                return None;
            }
            let Some(data) = offered else {
                site.call(DragInput::Leave);
                return None;
            };
            let read = read_paths(data);
            // Fetching may have dispatched messages too.
            if site.registration.get() != self.registration {
                return None;
            }
            match read {
                Ok(paths) => {
                    let answer = site.call(DragInput::Drop { paths, at })?;
                    Some(effect_of(answer, allowed, true))
                }
                Err(error) => {
                    site.call(DragInput::Refused(error));
                    None
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::mem::ManuallyDrop;
    use std::path::Path;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU32;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{
        DRAGDROP_E_ALREADYREGISTERED, DV_E_FORMATETC, E_FAIL, E_NOTIMPL, GlobalFree, LPARAM,
        LRESULT, WPARAM,
    };
    use windows::Win32::System::Com::{
        IAdviseSink, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, STGMEDIUM_0,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc};
    use windows::Win32::System::Ole::{DROPEFFECT_LINK, DROPEFFECT_MOVE};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GWLP_WNDPROC, HWND_MESSAGE,
        SetWindowLongPtrW, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows_core::{BOOL, HRESULT, IUnknown, w};

    use super::*;
    use crate::win32::hub::Hub;
    use crate::win32::window::{Class, Window, WindowOptions, pump_each, wait};

    /// Windows, OLE and messages belong to a thread, so every test has one of
    /// its own.
    fn on_own_thread(test: impl FnOnce() + Send + 'static) {
        std::thread::spawn(test).join().expect("the test thread");
    }

    /// Never shown and never activated.
    const UNATTENDED: WindowOptions = WindowOptions {
        activate: false,
        oversize: false,
    };

    fn hidden() -> Window {
        let class = Class::register().expect("class");
        Window::create(&class, UNATTENDED).expect("window")
    }

    fn site(window: &Window) -> WindowRef {
        window_ref(window.hwnd()).expect("a window of the program")
    }

    fn register(window: &Window) {
        let window_of = site(window);
        window_of
            .drop_site()
            .register(window.hwnd(), &window_of.drop_site().ole)
            .expect("registered");
    }

    /// An object like the one OLE holds for the registration of `window`.
    fn target(window: &Window) -> IDropTarget {
        let registration = site(window).drop_site().registration.get();
        assert_ne!(registration, 0, "not registered");
        Target::of_this_thread(window.hwnd(), registration).into()
    }

    fn revoke(window: &Window) {
        site(window).drop_site().revoke(window.hwnd());
    }

    type Seen = Rc<RefCell<Vec<DragInput>>>;

    /// A handler that records what it is told and always answers `answer`.
    fn recording(window: &Window, answer: DropAnswer) -> Seen {
        let seen = Seen::default();
        let record = Rc::clone(&seen);
        window.set_drop_handler(Box::new(move |input| {
            record.borrow_mut().push(input);
            answer
        }));
        seen
    }

    fn ready_window(answer: DropAnswer) -> (Window, IDropTarget, Seen) {
        let window = hidden();
        register(&window);
        let seen = recording(&window, answer);
        let target = target(&window);
        (window, target, seen)
    }

    fn screen(window: &Window, x: i32, y: i32) -> POINTL {
        let (x, y) = window.screen_point(x, y);
        POINTL { x, y }
    }

    fn at(x: i32, y: i32) -> Point {
        Point { x, y }
    }

    fn enter(
        target: &IDropTarget,
        data: &IDataObject,
        point: POINTL,
        allowed: DROPEFFECT,
    ) -> DROPEFFECT {
        let mut effect = allowed;
        // SAFETY: the data object and the effect live for the call.
        unsafe { target.DragEnter(data, MODIFIERKEYS_FLAGS(0), point, &mut effect) }
            .expect("enter");
        effect
    }

    fn over(target: &IDropTarget, point: POINTL, allowed: DROPEFFECT) -> DROPEFFECT {
        let mut effect = allowed;
        // SAFETY: the effect lives for the call.
        unsafe { target.DragOver(MODIFIERKEYS_FLAGS(0), point, &mut effect) }.expect("over");
        effect
    }

    fn drop_on(
        target: &IDropTarget,
        data: &IDataObject,
        point: POINTL,
        allowed: DROPEFFECT,
    ) -> DROPEFFECT {
        let mut effect = allowed;
        // SAFETY: the data object and the effect live for the call.
        unsafe { target.Drop(data, MODIFIERKEYS_FLAGS(0), point, &mut effect) }.expect("drop");
        effect
    }

    fn leave(target: &IDropTarget) {
        // SAFETY: a call without arguments.
        unsafe { target.DragLeave() }.expect("leave");
    }

    /// How often the data object was used.
    #[derive(Default)]
    struct Counts {
        asked: AtomicU32,
        fetched: AtomicU32,
        released: AtomicU32,
    }

    impl Counts {
        fn fetched(&self) -> u32 {
            self.fetched.load(Ordering::Relaxed)
        }

        fn released(&self) -> u32 {
            self.released.load(Ordering::Relaxed)
        }
    }

    enum Offer {
        Files(Vec<PathBuf>),
        Text,
        /// Says that it has files and then fails to hand them over.
        Broken,
        /// Destroys the window while the files are fetched.
        Closing(Vec<PathBuf>, isize),
        /// Destroys the window while being asked, and has no files.
        ClosingWhenAsked(isize),
        /// A block of these bytes, whatever they say.
        Block(Vec<u8>),
        /// Data in another form than the one asked for.
        WrongForm,
        /// A global memory handle that is null.
        NoHandle,
    }

    #[implement(IDataObject, Agile = false)]
    struct Data {
        offer: Offer,
        counts: Arc<Counts>,
    }

    /// Owns the memory handed out: `ReleaseStgMedium` lets go of it.
    #[implement()]
    struct Lent {
        memory: isize,
        counts: Arc<Counts>,
    }

    impl Drop for Lent {
        fn drop(&mut self) {
            // SAFETY: the block was allocated for this value and nothing else
            // frees it.
            let _ = unsafe { GlobalFree(Some(HGLOBAL(self.memory as *mut c_void))) };
            self.counts.released.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn data(offer: Offer) -> (IDataObject, Arc<Counts>) {
        let counts = Arc::new(Counts::default());
        let data = Data {
            offer,
            counts: Arc::clone(&counts),
        };
        (data.into(), counts)
    }

    fn files(paths: &[PathBuf]) -> (IDataObject, Arc<Counts>) {
        data(Offer::Files(paths.to_vec()))
    }

    /// A `DROPFILES` header with these fields, followed by `rest`.
    fn block(start: u32, wide: u32, rest: &[u8]) -> Vec<u8> {
        let mut bytes = vec![0; size_of::<DROPFILES>()];
        bytes[offset_of!(DROPFILES, pFiles)..][..4].copy_from_slice(&start.to_le_bytes());
        bytes[offset_of!(DROPFILES, fWide)..][..4].copy_from_slice(&wide.to_le_bytes());
        bytes.extend_from_slice(rest);
        bytes
    }

    const HEADER: u32 = size_of::<DROPFILES>() as u32;

    fn bytes_of(units: impl IntoIterator<Item = u16>) -> Vec<u8> {
        units.into_iter().flat_map(u16::to_le_bytes).collect()
    }

    /// The block Explorer makes for these paths.
    fn list_of(paths: &[PathBuf]) -> Vec<u8> {
        use std::os::windows::ffi::OsStrExt;

        let mut units = Vec::new();
        for path in paths {
            units.extend(path.as_os_str().encode_wide());
            units.push(0);
        }
        units.push(0);
        block(HEADER, 1, &bytes_of(units))
    }

    /// A global memory block that holds `bytes`.
    fn global(bytes: &[u8]) -> HGLOBAL {
        // SAFETY: the block is as large as what is written into it, and stays
        // locked while it is.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()).expect("memory");
            let start = GlobalLock(memory).cast::<u8>();
            assert!(!start.is_null());
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), start, bytes.len());
            // Reports an error when the lock count reaches zero.
            let _ = GlobalUnlock(memory);
            memory
        }
    }

    /// Hands out `memory`, which is let go of when the medium is released.
    fn medium(tymed: u32, memory: HGLOBAL, counts: &Arc<Counts>) -> STGMEDIUM {
        let owner: IUnknown = Lent {
            memory: memory.0 as isize,
            counts: Arc::clone(counts),
        }
        .into();
        STGMEDIUM {
            tymed,
            u: STGMEDIUM_0 { hGlobal: memory },
            pUnkForRelease: ManuallyDrop::new(Some(owner)),
        }
    }

    fn format_of_files() -> u32 {
        TYMED_HGLOBAL.0.cast_unsigned()
    }

    fn destroy(hwnd: isize) {
        // SAFETY: a window of this thread.
        unsafe { DestroyWindow(HWND(hwnd as *mut c_void)) }.expect("destroyed");
    }

    #[allow(non_snake_case)] // The names of the interface.
    impl IDataObject_Impl for Data_Impl {
        fn GetData(&self, format: *const FORMATETC) -> windows_core::Result<STGMEDIUM> {
            self.counts.fetched.fetch_add(1, Ordering::Relaxed);
            if self.QueryGetData(format) != S_OK {
                return Err(DV_E_FORMATETC.into());
            }
            let bytes = match &self.offer {
                Offer::Files(paths) => list_of(paths),
                Offer::Closing(paths, hwnd) => {
                    destroy(*hwnd);
                    list_of(paths)
                }
                Offer::Block(bytes) => bytes.clone(),
                Offer::WrongForm => {
                    // `TYMED_NULL`.
                    return Ok(medium(0, HGLOBAL::default(), &self.counts));
                }
                Offer::NoHandle => {
                    return Ok(medium(format_of_files(), HGLOBAL::default(), &self.counts));
                }
                Offer::Text | Offer::Broken | Offer::ClosingWhenAsked(_) => {
                    return Err(E_FAIL.into());
                }
            };
            Ok(medium(format_of_files(), global(&bytes), &self.counts))
        }

        fn QueryGetData(&self, format: *const FORMATETC) -> HRESULT {
            self.counts.asked.fetch_add(1, Ordering::Relaxed);
            // SAFETY: the caller passes a live format or null.
            let wanted = unsafe { format.as_ref() };
            if let Offer::ClosingWhenAsked(hwnd) = self.offer {
                destroy(hwnd);
                return DV_E_FORMATETC;
            }
            let has_files = !matches!(self.offer, Offer::Text);
            if has_files && wanted.is_some_and(|wanted| wanted.cfFormat == CF_HDROP.0) {
                S_OK
            } else {
                DV_E_FORMATETC
            }
        }

        fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> windows_core::Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, _: *mut FORMATETC) -> HRESULT {
            E_NOTIMPL
        }

        fn SetData(
            &self,
            _: *const FORMATETC,
            _: *const STGMEDIUM,
            _: BOOL,
        ) -> windows_core::Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn EnumFormatEtc(&self, _: u32) -> windows_core::Result<IEnumFORMATETC> {
            Err(E_NOTIMPL.into())
        }

        fn DAdvise(
            &self,
            _: *const FORMATETC,
            _: u32,
            _: Ref<IAdviseSink>,
        ) -> windows_core::Result<u32> {
            Err(E_NOTIMPL.into())
        }

        fn DUnadvise(&self, _: u32) -> windows_core::Result<()> {
            Err(E_NOTIMPL.into())
        }

        fn EnumDAdvise(&self) -> windows_core::Result<IEnumSTATDATA> {
            Err(E_NOTIMPL.into())
        }
    }

    fn some_paths() -> Vec<PathBuf> {
        let long = format!(r"C:\project-a\{}\notes.txt", "deep-folder\\".repeat(30));
        assert!(long.len() > 260);
        [
            r"C:\project-a\with some spaces.txt",
            r"C:\project-a\zażółć gęślą.md",
            r"C:\project-a\🚀 launch.log",
            &long,
            r"\\server\share\project-a",
        ]
        .iter()
        .map(|path| Path::new(path).to_path_buf())
        .collect()
    }

    #[test]
    fn a_drag_reaches_the_handler_with_client_points_and_whole_paths() {
        on_own_thread(|| {
            let (window, target, seen) = ready_window(DropAnswer::Copy);
            let paths = some_paths();
            let (data, counts) = files(&paths);
            let all = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);

            let effect = enter(&target, &data, screen(&window, 3, 4), all);
            assert_eq!(effect, DROPEFFECT_COPY);
            assert_eq!(over(&target, screen(&window, 10, 20), all), DROPEFFECT_COPY);
            assert_eq!(counts.fetched(), 0, "fetched before the drop");
            let effect = drop_on(&target, &data, screen(&window, 11, 21), all);
            assert_eq!(effect, DROPEFFECT_COPY);

            assert_eq!(
                seen.take(),
                [
                    DragInput::Enter {
                        files: true,
                        at: at(3, 4)
                    },
                    DragInput::Over { at: at(10, 20) },
                    DragInput::Drop {
                        paths,
                        at: at(11, 21)
                    },
                ]
            );
            assert_eq!(counts.fetched(), 1);
            assert_eq!(counts.released(), 1, "the medium was not released");
        });
    }

    #[test]
    fn a_resting_pointer_asks_the_handler_once() {
        on_own_thread(|| {
            let (window, target, seen) = ready_window(DropAnswer::Copy);
            let (data, _) = files(&some_paths());
            let here = screen(&window, 5, 5);
            enter(&target, &data, here, DROPEFFECT_COPY);
            for _ in 0..100 {
                assert_eq!(over(&target, here, DROPEFFECT_COPY), DROPEFFECT_COPY);
            }
            assert_eq!(seen.borrow().len(), 1, "only the entry");
            // What the source allows can change while the pointer rests.
            assert_eq!(over(&target, here, DROPEFFECT_MOVE), DROPEFFECT_NONE);
            let there = screen(&window, 6, 5);
            over(&target, there, DROPEFFECT_COPY);
            over(&target, there, DROPEFFECT_COPY);
            over(&target, here, DROPEFFECT_COPY);
            assert_eq!(
                seen.borrow()[1..],
                [
                    DragInput::Over { at: at(6, 5) },
                    DragInput::Over { at: at(5, 5) }
                ]
            );
            leave(&target);
            assert_eq!(seen.borrow().last(), Some(&DragInput::Leave));
            // A new drag at the old point is asked about again.
            enter(&target, &data, here, DROPEFFECT_COPY);
            assert_eq!(seen.borrow().len(), 5);
        });
    }

    #[test]
    fn a_drag_that_left_is_forgotten() {
        on_own_thread(|| {
            let (window, target, seen) = ready_window(DropAnswer::Copy);
            let (data, _) = files(&some_paths());
            let here = screen(&window, 5, 5);
            enter(&target, &data, here, DROPEFFECT_COPY);
            leave(&target);
            seen.borrow_mut().clear();
            // No entry in between, which would forget by itself.
            assert_eq!(over(&target, here, DROPEFFECT_COPY), DROPEFFECT_NONE);
            assert_eq!(seen.borrow()[..], [DragInput::Over { at: at(5, 5) }]);
        });
    }

    #[test]
    fn a_source_that_allows_no_copy_gets_nothing() {
        on_own_thread(|| {
            let (window, target, seen) = ready_window(DropAnswer::Copy);
            let (data, counts) = files(&some_paths());
            let here = screen(&window, 1, 1);
            let not_copy = DROPEFFECT(DROPEFFECT_MOVE.0 | DROPEFFECT_LINK.0);
            assert_eq!(enter(&target, &data, here, not_copy), DROPEFFECT_NONE);
            assert_eq!(over(&target, here, not_copy), DROPEFFECT_NONE);
            assert_eq!(drop_on(&target, &data, here, not_copy), DROPEFFECT_NONE);
            assert_eq!(counts.fetched(), 0);
            assert_eq!(seen.borrow().last(), Some(&DragInput::Leave));
        });
    }

    #[test]
    fn a_handler_that_wants_nothing_gets_nothing_dropped() {
        on_own_thread(|| {
            let (window, target, _) = ready_window(DropAnswer::None);
            let (data, _) = files(&some_paths());
            let here = screen(&window, 1, 1);
            assert_eq!(
                enter(&target, &data, here, DROPEFFECT_COPY),
                DROPEFFECT_NONE
            );
            assert_eq!(over(&target, here, DROPEFFECT_COPY), DROPEFFECT_NONE);
            assert_eq!(
                drop_on(&target, &data, here, DROPEFFECT_COPY),
                DROPEFFECT_NONE
            );
        });
    }

    #[test]
    fn a_drag_without_files_is_refused() {
        on_own_thread(|| {
            let (window, target, seen) = ready_window(DropAnswer::Copy);
            let (data, counts) = data(Offer::Text);
            let here = screen(&window, 2, 2);
            assert_eq!(
                enter(&target, &data, here, DROPEFFECT_COPY),
                DROPEFFECT_NONE
            );
            let there = screen(&window, 3, 2);
            assert_eq!(over(&target, there, DROPEFFECT_COPY), DROPEFFECT_NONE);
            assert_eq!(
                drop_on(&target, &data, there, DROPEFFECT_COPY),
                DROPEFFECT_NONE
            );
            assert_eq!(counts.fetched(), 0);
            assert_eq!(
                seen.take(),
                [
                    DragInput::Enter {
                        files: false,
                        at: at(2, 2)
                    },
                    DragInput::Over { at: at(3, 2) },
                    DragInput::Leave,
                ]
            );
        });
    }

    #[test]
    fn a_drop_that_cannot_be_taken_is_reported_to_the_handler() {
        on_own_thread(|| {
            let (window, target, seen) = ready_window(DropAnswer::Copy);
            let here = screen(&window, 0, 0);
            let refused = |offer: Offer| {
                let (data, counts) = data(offer);
                let effect = drop_on(&target, &data, here, DROPEFFECT_COPY);
                assert_eq!(effect, DROPEFFECT_NONE);
                let Some(DragInput::Refused(error)) = seen.borrow_mut().pop() else {
                    panic!("not refused");
                };
                (error, counts.released())
            };
            let too_many = vec![PathBuf::from(r"C:\a"); MAX_PATHS + 1];
            assert_eq!(
                refused(Offer::Files(too_many)),
                (DropError::TooManyPaths, 1)
            );
            let (error, _) = refused(Offer::Broken);
            assert!(matches!(error, DropError::Unreadable(_)), "{error:?}");
            assert!(error.to_string().contains("cannot be read"), "{error}");
            assert_eq!(
                refused(Offer::WrongForm),
                (unreadable("they came in a form that was not asked for"), 1)
            );
            assert_eq!(
                refused(Offer::NoHandle),
                (unreadable("the list is missing"), 1)
            );
            // A header that points far outside its block.
            assert_eq!(
                refused(Offer::Block(block(u32::MAX, 1, &[0; 4]))),
                (unreadable("the list does not start where it says"), 1)
            );
            assert_eq!(
                refused(Offer::Block(vec![0; 3])),
                (unreadable("the list is shorter than its header"), 1)
            );
        });
    }

    /// The block comes from another program: nothing in it is believed beyond
    /// its own size.
    #[test]
    fn a_block_that_does_not_hold_what_it_says_is_refused() {
        let reason = |bytes: &[u8]| match parse_file_list(bytes) {
            Err(DropError::Unreadable(reason)) => reason,
            other => panic!("{other:?} for {bytes:?}"),
        };
        let one = bytes_of([u16::from(b'a'), 0, 0]);
        let short = "the list is shorter than its header";
        assert_eq!(reason(&[]), short);
        assert_eq!(
            reason(&block(HEADER, 1, &one)[..HEADER as usize - 1]),
            short
        );

        let outside = "the list does not start where it says";
        let past = HEADER + one.len() as u32;
        for start in [0, 4, HEADER - 2, past, past + 2, u32::MAX - 1, u32::MAX] {
            assert_eq!(reason(&block(start, 1, &one)), outside, "{start}");
        }
        // A header with nothing behind it.
        assert_eq!(reason(&block(HEADER, 1, &[])), outside);

        let mut shifted = vec![0];
        shifted.extend(&one);
        assert_eq!(
            reason(&block(HEADER + 1, 1, &shifted)),
            "the list is not aligned"
        );

        let no_end = "the list has no end";
        let name = bytes_of("C:\\a".encode_utf16());
        assert_eq!(reason(&block(HEADER, 1, &name)), no_end);
        let ended_once = bytes_of("C:\\a\0".encode_utf16());
        assert_eq!(reason(&block(HEADER, 1, &ended_once)), no_end);
        // Half a unit where the second NUL would be.
        let mut half = ended_once;
        half.push(0);
        assert_eq!(reason(&block(HEADER, 1, &half)), no_end);

        assert_eq!(
            reason(&block(HEADER, 0, b"C:\\a\0\0")),
            "the source sent the names without Unicode"
        );
    }

    #[test]
    fn a_list_is_read_where_the_header_says() {
        let gap = [
            bytes_of([7, 7]),
            bytes_of("a\0bc\0\0rubbish".encode_utf16()),
        ]
        .concat();
        assert_eq!(
            parse_file_list(&block(HEADER + 4, 1, &gap)),
            Ok(vec![PathBuf::from("a"), PathBuf::from("bc")])
        );
        for empty in [[0].as_slice(), &[0, 0]] {
            let bytes = block(HEADER, 1, &bytes_of(empty.iter().copied()));
            assert_eq!(parse_file_list(&bytes), Err(DropError::Empty));
        }
        // A surrogate without its pair is passed on as it is.
        let lone = block(HEADER, 1, &bytes_of([0xD800, 0, 0]));
        assert_eq!(
            parse_file_list(&lone),
            Ok(vec![PathBuf::from(OsString::from_wide(&[0xD800]))])
        );
    }

    #[test]
    fn the_limits_are_allowed_themselves_and_nothing_above_them() {
        let of_length = |units: usize| PathBuf::from("x".repeat(units));
        let read = |paths: &[PathBuf]| parse_file_list(&list_of(paths));
        let taken = |paths: Vec<PathBuf>| assert_eq!(read(&paths), Ok(paths.clone()));

        taken(vec![of_length(1); MAX_PATHS]);
        assert_eq!(
            read(&vec![of_length(1); MAX_PATHS + 1]),
            Err(DropError::TooManyPaths)
        );

        taken(vec![of_length(1), of_length(MAX_PATH_UNITS)]);
        assert_eq!(
            read(&[of_length(1), of_length(MAX_PATH_UNITS + 1)]),
            Err(DropError::PathTooLong)
        );

        let mut most = vec![of_length(MAX_PATH_UNITS); MAX_TOTAL_UNITS / MAX_PATH_UNITS];
        most.push(of_length(MAX_TOTAL_UNITS % MAX_PATH_UNITS));
        taken(most.clone());
        most.push(of_length(1));
        assert_eq!(read(&most), Err(DropError::ListTooLong));

        for error in [
            DropError::TooManyPaths,
            DropError::PathTooLong,
            DropError::ListTooLong,
        ] {
            assert!(error.to_string().contains("at most"), "{error}");
        }
    }

    /// The list is walked once, whatever the number of paths.
    #[test]
    fn a_full_drop_of_long_paths_is_read_quickly() {
        on_own_thread(|| {
            let (window, target, seen) = ready_window(DropAnswer::Copy);
            let paths: Vec<PathBuf> = (0..MAX_PATHS)
                .map(|number| format!(r"C:\project-a\{number:0>187}").into())
                .collect();
            let (data, _) = files(&paths);
            let here = screen(&window, 0, 0);
            let started = Instant::now();
            let effect = drop_on(&target, &data, here, DROPEFFECT_COPY);
            let took = started.elapsed();
            assert_eq!(effect, DROPEFFECT_COPY);
            assert!(took < Duration::from_secs(10), "{took:?}");
            let Some(DragInput::Drop { paths: taken, .. }) = seen.borrow_mut().pop() else {
                panic!("not dropped");
            };
            assert_eq!(taken, paths);
        });
    }

    #[test]
    fn without_a_handler_nothing_is_fetched_or_taken() {
        on_own_thread(|| {
            let window = hidden();
            register(&window);
            let target = target(&window);
            let (data, counts) = files(&some_paths());
            let here = screen(&window, 1, 1);
            assert_eq!(
                enter(&target, &data, here, DROPEFFECT_COPY),
                DROPEFFECT_NONE
            );
            assert_eq!(over(&target, here, DROPEFFECT_COPY), DROPEFFECT_NONE);
            assert_eq!(
                drop_on(&target, &data, here, DROPEFFECT_COPY),
                DROPEFFECT_NONE
            );
            leave(&target);
            assert_eq!(counts.fetched(), 0);
        });
    }

    #[test]
    fn a_panic_of_the_handler_stays_inside_and_is_recorded() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let hub = Hub::create().expect("hub");
            let alone = Window::create(&class, UNATTENDED).expect("window");
            let of_hub = Window::create_in(&class, UNATTENDED, &hub).expect("window");
            for window in [&alone, &of_hub] {
                register(window);
                window.set_drop_handler(Box::new(|_| std::panic::resume_unwind(Box::new("boom"))));
                let target = target(window);
                let (data, _) = files(&some_paths());
                let here = screen(window, 1, 1);
                let effect = enter(&target, &data, here, DROPEFFECT_COPY);
                assert_eq!(effect, DROPEFFECT_NONE);
                let effect = drop_on(&target, &data, here, DROPEFFECT_COPY);
                assert_eq!(effect, DROPEFFECT_NONE);
                leave(&target);
                // The handler is free again.
                assert!(site(window).drop_site().ready());
            }
            let failure = alone.events().take_failure().expect("recorded");
            assert!(failure.contains("drop handler panicked"), "{failure}");
            let failure = hub.take_failure().expect("recorded");
            assert!(failure.contains("drop handler panicked"), "{failure}");
        });
    }

    #[test]
    fn a_call_while_the_handler_runs_gets_nothing() {
        on_own_thread(|| {
            let (window, target, _) = ready_window(DropAnswer::Copy);
            let first = screen(&window, 4, 4);
            let second = screen(&window, 8, 4);
            let inner = Rc::new(RefCell::new(Vec::new()));
            let (data, counts) = files(&some_paths());
            window.set_drop_handler(Box::new({
                let (inner, target, data) = (Rc::clone(&inner), target.clone(), data.clone());
                move |input| {
                    if matches!(input, DragInput::Over { .. }) {
                        inner.borrow_mut().extend([
                            // The point answered before this call.
                            over(&target, first, DROPEFFECT_COPY),
                            enter(&target, &data, first, DROPEFFECT_COPY),
                        ]);
                    }
                    DropAnswer::Copy
                }
            }));
            assert_eq!(
                enter(&target, &data, first, DROPEFFECT_COPY),
                DROPEFFECT_COPY
            );
            assert_eq!(over(&target, second, DROPEFFECT_COPY), DROPEFFECT_COPY);
            assert_eq!(*inner.borrow(), [DROPEFFECT_NONE; 2]);
            assert_eq!(counts.fetched(), 0);
            // The handler holds the object and the data; let go of both.
            window.set_drop_handler(Box::new(|_| DropAnswer::None));
        });
    }

    #[derive(Debug, Clone, Copy)]
    enum End {
        Left,
        Dropped,
        Refused,
    }

    /// Otherwise a highlight could stay, as the handler would never hear that
    /// the drag was over.
    #[test]
    fn a_drag_that_ends_while_the_handler_runs_is_told_afterwards() {
        for end in [End::Left, End::Dropped, End::Refused] {
            on_own_thread(move || {
                let (window, target, _) = ready_window(DropAnswer::Copy);
                let here = screen(&window, 4, 4);
                let there = screen(&window, 8, 4);
                let hwnd = window.hwnd();
                let seen = Seen::default();
                let inner = Rc::new(Cell::new(DROPEFFECT_COPY));
                let (data, counts) = files(&some_paths());
                window.set_drop_handler(Box::new({
                    let (seen, inner) = (Rc::clone(&seen), Rc::clone(&inner));
                    let (target, data) = (target.clone(), data.clone());
                    let mut ended = false;
                    move |input| {
                        let over = matches!(input, DragInput::Over { .. });
                        seen.borrow_mut().push(input);
                        if over && !std::mem::replace(&mut ended, true) {
                            match end {
                                End::Left => leave(&target),
                                End::Dropped => {
                                    inner.set(drop_on(&target, &data, here, DROPEFFECT_COPY));
                                }
                                End::Refused => {
                                    let window = window_ref(hwnd).expect("window");
                                    let refused = DragInput::Refused(DropError::Empty);
                                    window.drop_site().call(refused);
                                }
                            }
                        }
                        DropAnswer::Copy
                    }
                }));
                enter(&target, &data, here, DROPEFFECT_COPY);
                let effect = over(&target, there, DROPEFFECT_COPY);
                assert_eq!(effect, DROPEFFECT_NONE, "{end:?}");
                assert_eq!(seen.borrow()[2..], [DragInput::Leave], "{end:?}");
                assert_eq!(counts.fetched(), 0);
                if matches!(end, End::Dropped) {
                    assert_eq!(inner.get(), DROPEFFECT_NONE);
                }
                // Nothing is remembered and nothing more is owed.
                over(&target, there, DROPEFFECT_COPY);
                assert_eq!(seen.borrow()[3..], [DragInput::Over { at: at(8, 4) }]);
                window.set_drop_handler(Box::new(|_| DropAnswer::None));
            });
        }
    }

    #[test]
    fn registering_is_done_once_and_ends_with_revoking() {
        on_own_thread(|| {
            let (window, old, seen) = ready_window(DropAnswer::Copy);
            let first = site(&window).drop_site().registration.get();
            register(&window);
            assert_eq!(site(&window).drop_site().registration.get(), first);
            // OLE has the registration.
            let other: IDropTarget = Target::of_this_thread(window.hwnd(), 0).into();
            // SAFETY: a window of this thread with OLE set up.
            let again = unsafe { RegisterDragDrop(window.hwnd(), &other) };
            assert_eq!(
                again.expect_err("registered").code(),
                DRAGDROP_E_ALREADYREGISTERED
            );

            let (data, _) = files(&some_paths());
            let here = screen(&window, 1, 1);
            revoke(&window);
            revoke(&window);
            assert_eq!(enter(&old, &data, here, DROPEFFECT_COPY), DROPEFFECT_NONE);
            // A new registration does not revive the old object.
            register(&window);
            assert_eq!(enter(&old, &data, here, DROPEFFECT_COPY), DROPEFFECT_NONE);
            assert_eq!(seen.borrow().len(), 0);
            let new = target(&window);
            assert_eq!(enter(&new, &data, here, DROPEFFECT_COPY), DROPEFFECT_COPY);
            assert_eq!(seen.borrow().len(), 1);

            revoke(&window);
            drop(window);
            assert_eq!(enter(&new, &data, here, DROPEFFECT_COPY), DROPEFFECT_NONE);
            assert_eq!(over(&new, here, DROPEFFECT_COPY), DROPEFFECT_NONE);
            assert_eq!(drop_on(&new, &data, here, DROPEFFECT_COPY), DROPEFFECT_NONE);
            leave(&new);
            assert_eq!(seen.borrow().len(), 1);
        });
    }

    #[test]
    fn a_window_that_goes_takes_its_registration_along() {
        on_own_thread(|| {
            let (dropped, of_dropped, _) = ready_window(DropAnswer::Copy);
            let (destroyed, of_destroyed, seen) = ready_window(DropAnswer::Copy);
            let kept = site(&destroyed);
            let (data, _) = files(&some_paths());
            let here = screen(&dropped, 1, 1);

            let handler_alive = Rc::new(());
            dropped.set_drop_handler(Box::new({
                let alive = Rc::clone(&handler_alive);
                move |_| {
                    let _ = &alive;
                    DropAnswer::Copy
                }
            }));
            drop(dropped);
            // Neither OLE nor the object keeps the window's state.
            assert_eq!(Rc::strong_count(&handler_alive), 1);
            assert_eq!(
                enter(&of_dropped, &data, here, DROPEFFECT_COPY),
                DROPEFFECT_NONE
            );

            // Destroyed by other means than dropping the owner.
            // SAFETY: a window of this thread.
            unsafe { DestroyWindow(destroyed.hwnd()) }.expect("destroyed");
            assert_eq!(kept.drop_site().registration.get(), 0);
            assert_eq!(
                enter(&of_destroyed, &data, here, DROPEFFECT_COPY),
                DROPEFFECT_NONE
            );
            assert!(seen.borrow().is_empty());
            let window_of = window_ref(destroyed.hwnd());
            assert!(window_of.is_none());
        });
    }

    #[test]
    fn a_window_closed_while_the_files_are_fetched_gets_none() {
        on_own_thread(|| {
            let (window, target, seen) = ready_window(DropAnswer::Copy);
            let hwnd = window.hwnd().0 as isize;
            let (data, counts) = data(Offer::Closing(some_paths(), hwnd));
            let here = screen(&window, 1, 1);
            assert_eq!(
                drop_on(&target, &data, here, DROPEFFECT_COPY),
                DROPEFFECT_NONE
            );
            assert!(seen.borrow().is_empty());
            assert_eq!((counts.fetched(), counts.released()), (1, 1));
        });
    }

    #[test]
    fn a_window_closed_while_being_asked_about_files_hears_nothing() {
        on_own_thread(|| {
            for dropping in [false, true] {
                let (window, target, seen) = ready_window(DropAnswer::Copy);
                let hwnd = window.hwnd().0 as isize;
                let (data, _) = data(Offer::ClosingWhenAsked(hwnd));
                let here = screen(&window, 1, 1);
                let effect = if dropping {
                    drop_on(&target, &data, here, DROPEFFECT_COPY)
                } else {
                    enter(&target, &data, here, DROPEFFECT_COPY)
                };
                assert_eq!(effect, DROPEFFECT_NONE);
                assert!(seen.borrow().is_empty(), "{:?}", seen.borrow());
            }
        });
    }

    /// OLE holds a reference until the registration is revoked, so a target that
    /// is gone was revoked.
    #[test]
    fn closing_a_window_lets_go_of_its_target() {
        on_own_thread(|| {
            let dropped = hidden();
            register(&dropped);
            assert_eq!(TARGETS_GONE.get(), 0, "OLE holds it");
            drop(dropped);
            assert_eq!(TARGETS_GONE.get(), 1);

            let destroyed = hidden();
            register(&destroyed);
            destroy(destroyed.hwnd().0 as isize);
            assert_eq!(TARGETS_GONE.get(), 2);
        });
    }

    #[test]
    fn a_handler_may_close_its_window() {
        on_own_thread(|| {
            let window = hidden();
            register(&window);
            let target = target(&window);
            let here = screen(&window, 1, 1);
            let slot = Rc::new(RefCell::new(None));
            window.set_drop_handler(Box::new({
                let slot = Rc::clone(&slot);
                move |_| {
                    drop(slot.borrow_mut().take());
                    DropAnswer::Copy
                }
            }));
            *slot.borrow_mut() = Some(window);
            let (data, _) = files(&some_paths());
            assert_eq!(
                drop_on(&target, &data, here, DROPEFFECT_COPY),
                DROPEFFECT_COPY
            );
            assert!(slot.borrow().is_none());
            assert_eq!(over(&target, here, DROPEFFECT_COPY), DROPEFFECT_NONE);
        });
    }

    #[test]
    fn only_the_thread_of_the_window_is_answered() {
        on_own_thread(|| {
            let (window, _, seen) = ready_window(DropAnswer::Copy);
            let elsewhere: IDropTarget = Target {
                hwnd: window.hwnd().0 as isize,
                thread: 0,
                registration: site(&window).drop_site().registration.get(),
            }
            .into();
            let (data, _) = files(&some_paths());
            let here = screen(&window, 1, 1);
            assert_eq!(
                enter(&elsewhere, &data, here, DROPEFFECT_COPY),
                DROPEFFECT_NONE
            );
            assert!(seen.borrow().is_empty());
        });
    }

    #[test]
    fn a_subclassed_window_still_takes_drops() {
        extern "system" fn other(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            // SAFETY: forwards the unchanged arguments.
            unsafe { DefWindowProcW(hwnd, message, w, l) }
        }
        on_own_thread(|| {
            let (window, target, _) = ready_window(DropAnswer::Copy);
            // SAFETY: a window of this thread; the procedure is put back below.
            let before = unsafe {
                SetWindowLongPtrW(window.hwnd(), GWLP_WNDPROC, other as *const () as isize)
            };
            let (data, _) = files(&some_paths());
            let here = screen(&window, 1, 1);
            let effect = enter(&target, &data, here, DROPEFFECT_COPY);
            // SAFETY: as above.
            unsafe { SetWindowLongPtrW(window.hwnd(), GWLP_WNDPROC, before) };
            assert_eq!(effect, DROPEFFECT_COPY);
        });
    }

    /// A handle can be taken over by another window, such as one of the system,
    /// which keeps something else in the place of our state.
    #[test]
    fn only_a_window_of_the_program_is_looked_into() {
        on_own_thread(|| {
            // SAFETY: a class of the system; the window is destroyed below.
            let foreign = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    None,
                    WINDOW_STYLE::default(),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )
            }
            .expect("window");
            // SAFETY: the value is never followed if the check works.
            unsafe { SetWindowLongPtrW(foreign, GWLP_USERDATA, 1) };
            assert!(window_ref(foreign).is_none());
            assert!(window_ref(HWND::default()).is_none());
            // SAFETY: a window of this thread.
            unsafe { DestroyWindow(foreign) }.expect("destroyed");
        });
    }

    #[test]
    fn the_windows_of_a_hub_share_its_ole() {
        on_own_thread(|| {
            let class = Class::register().expect("class");
            let hub = Hub::create().expect("hub");
            let windows: Vec<Window> = (0..2)
                .map(|_| Window::create_in(&class, UNATTENDED, &hub).expect("window"))
                .collect();
            assert!(hub.shared().ole.get().is_none(), "set up before it is used");
            for window in &windows {
                window.register_drop_target().expect("registered");
                window.register_drop_target().expect("registered");
                assert!(site(window).drop_site().ole.get().is_none());
            }
            assert!(hub.shared().ole.get().is_some());
        });
    }

    /// A registered window nobody drags over must not wake the program.
    #[test]
    fn a_registered_window_receives_no_messages() {
        on_own_thread(|| {
            let window = hidden();
            let mut before = Vec::new();
            // What creating the window left behind.
            let settled = Instant::now() + Duration::from_millis(200);
            while Instant::now() < settled {
                wait(None, Some(Duration::from_millis(20))).expect("wait");
                assert!(pump_each(|window| before.push(window)));
            }

            let started = Instant::now();
            window.register_drop_target().expect("registered");
            let registering = started.elapsed();

            let start = Instant::now();
            let end = start + Duration::from_secs(2);
            let mut at_registration = 0;
            let mut later = 0;
            let mut wakes = 0;
            loop {
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                wait(None, Some(left)).expect("wait");
                wakes += 1;
                let early = start.elapsed() < Duration::from_millis(200);
                assert!(pump_each(|_| {
                    if early {
                        at_registration += 1;
                    } else {
                        later += 1;
                    }
                }));
            }
            println!(
                "set up and registration: {registering:?}; messages in the first 200 ms: \
                 {at_registration}, later: {later}; returns of the wait: {wakes}"
            );
            assert_eq!(later, 0);
        });
    }
}
