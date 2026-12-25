//! Questions 2, 3 and 4. They need a real user: modal loops, a real keyboard
//! and a real foreground. This mode takes the focus like any program and is
//! only to be started by hand.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CLIP_DEFAULT_PRECIS, COLOR_WINDOW, CreateFontW, DEFAULT_CHARSET, DEFAULT_QUALITY,
    DeleteObject, EndPaint, FF_DONTCARE, FW_NORMAL, FillRect, GetMonitorInfoW, GetSysColorBrush,
    HDC, HFONT, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, SelectObject, TextOutW,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DispatchMessageW, FLASHW_ALL, FLASHW_TIMERNOFG, FLASHWINFO, FlashWindowEx,
    GetClientRect, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowRect,
    GetWindowThreadProcessId, HWND_MESSAGE, IsIconic, KillTimer, MSG, PostMessageW,
    PostQuitMessage, SW_RESTORE, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow, SetTimer, SetWindowPos,
    ShowWindow, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_COMMAND, WM_ENTERMENULOOP,
    WM_ENTERSIZEMOVE, WM_ERASEBKGND, WM_EXITMENULOOP, WM_EXITSIZEMOVE, WM_INITMENUPOPUP,
    WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONUP, WM_TIMER, WS_OVERLAPPEDWINDOW,
};
use windows::core::Error;

use crate::json::Json;
use crate::output::Output;
use crate::recorder::{
    Recorder, Report, SC_KEYMENU, State, Variant, WM_CHAR, WM_KEYDOWN, WM_KEYUP, WM_SYSCHAR,
    WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_SYSKEYUP, passes,
};
use crate::window::{self, Menu, Window};

/// Posted to the hub by the other thread: `wparam` is the sequence number,
/// `lparam` when it was posted, in microseconds since the start.
const WM_HUB: u32 = WM_APP + 1;
const TIMER_HUB: usize = 1;
const TIMER_HUB_MS: u32 = 50;
/// Timers of the main window: the delayed foreground tests.
const TIMER_TEST: usize = 2;
const TIMER_AFTER: usize = 3;
const POST_EVERY: Duration = Duration::from_millis(10);
/// More messages than this never wait in the queue.
const MAX_OUTSTANDING: u64 = 2000;
const LINES_ON_SCREEN: usize = 16;
const MAX_LOGGED: u64 = 50_000;
const LOG_QUEUE: usize = 4096;

const INSTRUCTIONS: [&str; 24] = [
    "Question 2 (hub messages in modal loops): results appear when you LEAVE a state.",
    "  a) drag this window's border for 3 s, then drag the title bar for 3 s",
    "  b) also: press and HOLD the title bar without moving for 3 s",
    "  c) click a menu bar entry and leave it open for 3 s, then press Esc",
    "  d) right-click inside this window and leave the popup open for 3 s, then Esc",
    "",
    "Question 3 (keys and the menu bar): choose a variant with the keys 1 2 3 4, and in EACH:",
    "  press and release Alt alone, note whether the bar gets highlighted (Esc leaves it)",
    "  press F10 (Esc leaves it); press Alt+F and Alt+X; press Alt+Space (Esc leaves it)",
    "  press Ctrl+Shift+F10, release all keys, wait 2 s: does the menu stay? arrows work?",
    "  release AltGr alone; type AltGr+A",
    "",
    "Question 4 (SetForegroundWindow to window B):",
    "  F5  B is normal          F6  B is minimised      F7  B on another monitor",
    "  F8  from the background: press F8, then within 5 s click another program",
    "  F9  the same with B minimised",
    "  In B press Enter to come back (that is a test too). Watch the taskbar after F8/F9.",
    "",
    "Ctrl+Shift+Q or closing this window ends the run and writes the summary.",
    "Do not click into the console while testing.",
    "All keys pressed in these windows are written to the result file: type nothing private.",
    "",
    "Current variant:",
    "",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Test {
    Normal,
    Minimised,
    OtherMonitor,
    Background,
    BackgroundMinimised,
}

impl Test {
    fn name(self) -> &'static str {
        match self {
            Test::Normal => "normal",
            Test::Minimised => "minimised",
            Test::OtherMonitor => "other_monitor",
            Test::Background => "from_background",
            Test::BackgroundMinimised => "from_background_minimised",
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Windows {
    main: isize,
    second: isize,
    hub: isize,
}

fn hwnd(value: isize) -> HWND {
    HWND(value as *mut std::ffi::c_void)
}

struct App {
    began: Instant,
    recorder: Recorder,
    posted: Arc<AtomicU64>,
    received: Arc<AtomicU64>,
    variant: Variant,
    /// The next `SC_KEYMENU` is ours.
    requested: bool,
    menu_loops: u64,
    lines: VecDeque<String>,
    log: SyncSender<String>,
    logged: u64,
    dropped: u64,
    pending: Option<Test>,
    checked: Option<Test>,
}

impl App {
    fn now_ms(&self) -> f64 {
        self.began.elapsed().as_secs_f64() * 1000.0
    }

    fn log(&mut self, line: String) {
        if self.logged >= MAX_LOGGED || self.log.try_send(line.clone()).is_err() {
            self.dropped += 1;
        } else {
            self.logged += 1;
        }
        if self.lines.len() == LINES_ON_SCREEN {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static WINDOWS: Cell<Windows> = const { Cell::new(Windows { main: 0, second: 0, hub: 0 }) };
}

/// Runs `action` on the state. It must not call anything that sends a message.
/// `None` before the state exists.
fn with_app<T>(action: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(action))
}

fn repaint() {
    let main = WINDOWS.get().main;
    if main != 0 {
        // SAFETY: our own window; only marks it as needing a paint.
        unsafe {
            let _ = InvalidateRect(Some(hwnd(main)), None, false);
        }
    }
}

fn log(line: String) {
    with_app(|app| app.log(line));
    repaint();
}

fn note(kind: &str, text: &str) {
    let mut json = Json::kind(kind);
    json.text("note", text);
    log(json.finish());
}

fn enter(state: State) {
    let report = with_app(|app| {
        let (now, posted) = (app.now_ms(), app.posted.load(Ordering::Relaxed));
        app.recorder.enter(state, now, posted)
    })
    .flatten();
    report_hub(report);
}

fn leave(state: State) {
    let report = with_app(|app| {
        let (now, posted) = (app.now_ms(), app.posted.load(Ordering::Relaxed));
        app.recorder.leave(state, now, posted)
    })
    .flatten();
    report_hub(report);
}

fn report_hub(report: Option<Report>) {
    if let Some(report) = report {
        log(report.json());
    }
}

fn key_down(key: i32) -> bool {
    // SAFETY: a query of the keyboard state of this thread.
    unsafe { GetKeyState(key) < 0 }
}

fn log_key(message: u32, wparam: WPARAM, lparam: LPARAM, passed: bool) {
    let name = match message {
        WM_KEYDOWN => "WM_KEYDOWN",
        WM_KEYUP => "WM_KEYUP",
        WM_SYSKEYDOWN => "WM_SYSKEYDOWN",
        WM_SYSKEYUP => "WM_SYSKEYUP",
        WM_CHAR => "WM_CHAR",
        WM_SYSCHAR => "WM_SYSCHAR",
        _ => "WM_SYSCOMMAND",
    };
    let variant = with_app(|app| app.variant.name()).unwrap_or("?");
    let mut json = Json::kind("key");
    json.text("variant", variant)
        .text("message", name)
        .text("wparam", &format!("0x{:x}", wparam.0))
        .text("lparam", &format!("0x{:x}", lparam.0 as u32))
        .raw("ctrl", key_down(0x11))
        .raw("shift", key_down(0x10))
        .raw("alt", key_down(0x12))
        .raw("to_def_window_proc", passed);
    log(json.finish());
}

fn second_is_iconic() -> bool {
    // SAFETY: a query on our own window.
    unsafe { IsIconic(hwnd(WINDOWS.get().second)) }.as_bool()
}

fn is_ours(window: HWND) -> bool {
    let mut owner = 0;
    // SAFETY: a live out pointer; the call fails for no window.
    unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
    // SAFETY: the function takes no input.
    owner == unsafe { GetCurrentProcessId() }
}

fn set_timer(target: HWND, id: usize, ms: u32) {
    // SAFETY: our own window, no callback.
    if unsafe { SetTimer(Some(target), id, ms, None) } == 0 {
        note(
            "error",
            &format!("SetTimer failed: {}", Error::from_thread()),
        );
    }
}

/// `SetForegroundWindow` to `target`, with what was true before and after.
fn foreground(test: &str, target: HWND, flash_if_refused: bool) {
    // SAFETY: getters and queries on our own window.
    let (before, minimised) = unsafe { (GetForegroundWindow(), IsIconic(target).as_bool()) };
    // SAFETY: our own window.
    let returned = unsafe { SetForegroundWindow(target) }.as_bool();
    // SAFETY: a getter without arguments.
    let is_target = unsafe { GetForegroundWindow() } == target;
    let flash = (flash_if_refused && !(returned && is_target)).then(|| {
        let info = FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd: target,
            dwFlags: FLASHW_ALL | FLASHW_TIMERNOFG,
            uCount: 0,
            dwTimeout: 0,
        };
        // SAFETY: a fully initialised struct naming our own window.
        unsafe { FlashWindowEx(&info) }.as_bool()
    });
    let mut json = Json::kind("foreground");
    json.text("test", test)
        .raw("we_were_foreground", is_ours(before))
        .raw("target_was_minimised", minimised)
        .raw("returned", returned)
        .raw("target_is_foreground_after", is_target);
    match flash {
        Some(was_active) => json.raw("flash_window_ex_returned", was_active),
        None => json.raw("flash_window_ex_returned", "null"),
    };
    log(json.finish());
}

/// Moves window B to a monitor the main window is not on.
fn to_other_monitor() -> bool {
    let windows = WINDOWS.get();
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: our own window and a live out struct.
    let found = unsafe {
        let monitor = MonitorFromWindow(hwnd(windows.main), MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).as_bool()
    };
    let Ok(monitors) = window::monitors() else {
        return false;
    };
    let current = (info.rcMonitor.left, info.rcMonitor.top);
    let other = monitors
        .iter()
        .find(|m| found && (m.rect.left, m.rect.top) != current);
    let Some(other) = other else {
        return false;
    };
    // SAFETY: our own window; neither call activates it.
    unsafe {
        let _ = ShowWindow(hwnd(windows.second), SW_SHOWNOACTIVATE);
        SetWindowPos(
            hwnd(windows.second),
            None,
            other.work.left + 60,
            other.work.top + 60,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .is_ok()
    }
}

fn start_test(test: Test) {
    let windows = WINDOWS.get();
    let (main, second) = (hwnd(windows.main), hwnd(windows.second));
    with_app(|app| app.checked = Some(test));
    let delay = match test {
        Test::Normal => {
            // SAFETY: our own window.
            unsafe {
                let _ = ShowWindow(second, SW_SHOWNOACTIVATE);
            }
            foreground(test.name(), second, false);
            set_timer(main, TIMER_AFTER, 500);
            return;
        }
        Test::OtherMonitor => {
            if to_other_monitor() {
                foreground(test.name(), second, false);
                set_timer(main, TIMER_AFTER, 500);
            } else {
                note(
                    "skipped",
                    "F7: no second monitor, or moving window B failed",
                );
            }
            return;
        }
        Test::Minimised => 1000,
        Test::Background | Test::BackgroundMinimised => 5000,
    };
    // SAFETY: our own window.
    unsafe {
        let _ = ShowWindow(
            second,
            if test == Test::Background {
                SW_SHOWNOACTIVATE
            } else {
                SW_SHOWMINNOACTIVE
            },
        );
    }
    with_app(|app| app.pending = Some(test));
    set_timer(main, TIMER_TEST, delay);
    note("armed", test.name());
}

/// The delayed half of a foreground test.
fn run_pending() {
    let Some(test) = with_app(|app| app.pending.take()).flatten() else {
        return;
    };
    let second = hwnd(WINDOWS.get().second);
    if second_is_iconic() {
        // SAFETY: a getter without arguments.
        let before = unsafe { GetForegroundWindow() };
        // SAFETY: our own window.
        unsafe {
            let _ = ShowWindow(second, SW_RESTORE);
        }
        let mut json = Json::kind("restore");
        json.text("test", test.name())
            .raw("we_were_foreground", is_ours(before))
            // SAFETY: a getter without arguments.
            .raw("target_is_foreground_after_restore", unsafe {
                GetForegroundWindow() == second
            });
        log(json.finish());
    }
    let background = matches!(test, Test::Background | Test::BackgroundMinimised);
    foreground(test.name(), second, background);
    set_timer(hwnd(WINDOWS.get().main), TIMER_AFTER, 500);
}

fn check_after() {
    let second = hwnd(WINDOWS.get().second);
    let test = with_app(|app| app.checked.take()).flatten();
    let mut json = Json::kind("foreground_500ms_later");
    json.text("test", test.map_or("?", Test::name))
        // SAFETY: a getter without arguments.
        .raw("target_is_foreground", unsafe {
            GetForegroundWindow() == second
        })
        .raw("target_is_minimised", second_is_iconic());
    log(json.finish());
}

fn set_variant(variant: Variant) {
    with_app(|app| app.variant = variant);
    note("variant", variant.name());
}

fn command(id: u16) {
    match id {
        105 => start_test(Test::Normal),
        106 => start_test(Test::Minimised),
        107 => start_test(Test::OtherMonitor),
        108 => start_test(Test::Background),
        109 => start_test(Test::BackgroundMinimised),
        201 => set_variant(Variant::PassAll),
        202 => set_variant(Variant::DropCommand),
        203 => set_variant(Variant::DropKeys),
        204 => set_variant(Variant::DropBoth),
        // SAFETY: ends the loop of this thread.
        900 => unsafe { PostQuitMessage(0) },
        _ => note("menu", &format!("item {id} chosen")),
    }
}

fn main_menu() -> Result<Menu, String> {
    let bar = Menu::empty()?;
    let tests = Menu::popup()?;
    for (id, text) in [
        (105, "Foreground: normal\tF5"),
        (106, "Foreground: minimised\tF6"),
        (107, "Foreground: other monitor\tF7"),
        (108, "Foreground: from background\tF8"),
        (109, "Foreground: from background, minimised\tF9"),
        (201, "Variant: pass all\t1"),
        (202, "Variant: drop SC_KEYMENU\t2"),
        (203, "Variant: drop Alt and F10 keys\t3"),
        (204, "Variant: drop both\t4"),
        (900, "&Quit and write the summary\tCtrl+Shift+Q"),
    ] {
        tests.item(id, text)?;
    }
    bar.submenu("&Tests", tests)?;
    for title in ["&File", "&Pane", "&Window", "&Help"] {
        let popup = Menu::popup()?;
        popup.item(1, "First item")?;
        popup.item(2, "Second item")?;
        bar.submenu(title, popup)?;
    }
    Ok(bar)
}

fn show_popup(window: HWND) {
    let built = Menu::popup().and_then(|menu| {
        for (id, text) in [(11, "Popup item A"), (12, "Popup item B")] {
            menu.item(id, text)?;
        }
        Ok(menu)
    });
    let menu = match built {
        Ok(menu) => menu,
        Err(error) => return note("error", &error),
    };
    let mut at = POINT::default();
    // SAFETY: reads the cursor position without moving it.
    if unsafe { GetCursorPos(&mut at) }.is_err() {
        return;
    }
    // SAFETY: our own menu and window; the menu outlives the call.
    let chosen = unsafe {
        TrackPopupMenuEx(
            menu.handle(),
            (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
            at.x,
            at.y,
            window,
            None,
        )
    };
    note("popup", &format!("closed, chose {}", chosen.0));
}

struct Font(HFONT);

impl Drop for Font {
    fn drop(&mut self) {
        // SAFETY: the font is ours and selected into no context any more.
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}

fn font(height: i32) -> Font {
    // SAFETY: the face name is a static string.
    Font(unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            u32::from(FF_DONTCARE.0),
            windows::core::w!("Segoe UI"),
        )
    })
}

fn text(dc: HDC, x: i32, y: i32, line: &str) {
    let wide: Vec<u16> = line.encode_utf16().collect();
    // SAFETY: a device context of the current paint and a live slice.
    unsafe {
        let _ = TextOutW(dc, x, y, &wide);
    }
}

fn paint(window: HWND) {
    let is_main = window.0 as isize == WINDOWS.get().main;
    let (lines, variant) = with_app(|app| (app.lines.clone(), app.variant.name()))
        .unwrap_or_else(|| (VecDeque::new(), "?"));
    // SAFETY: a query on our own window.
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(window) }.max(96);
    let step = window::scaled(19, dpi) as i32;
    let font = font(window::scaled(15, dpi) as i32);
    let mut paint = PAINTSTRUCT::default();
    let mut client = RECT::default();
    // SAFETY: paired BeginPaint and EndPaint with live structs; the previous
    // font is selected back before ours is deleted.
    unsafe {
        let dc = BeginPaint(window, &mut paint);
        let _ = GetClientRect(window, &mut client);
        FillRect(dc, &client, GetSysColorBrush(COLOR_WINDOW));
        let previous = SelectObject(dc, font.0.into());
        let mut y = step / 2;
        if is_main {
            for line in INSTRUCTIONS {
                text(dc, step, y, line);
                if line == "Current variant:" {
                    text(dc, step * 8, y, variant);
                }
                y += step;
            }
            for line in &lines {
                text(dc, step, y, line);
                y += step;
            }
        } else {
            text(
                dc,
                step,
                y,
                "This is window B. Press Enter to return to the main window.",
            );
        }
        SelectObject(dc, previous);
        let _ = EndPaint(window, &paint);
    }
}

/// A key press the program itself acts on; it never goes to `DefWindowProc`.
#[derive(Clone, Copy)]
enum Action {
    OpenMenu,
    Back,
    Command(u16),
}

fn action(window: HWND, message: u32, key: usize, lparam: LPARAM) -> Option<Action> {
    let repeat = lparam.0 & (1 << 30) != 0;
    if repeat || !matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN) {
        return None;
    }
    let (ctrl, shift, alt) = (key_down(0x11), key_down(0x10), key_down(0x12));
    // VK_F10
    if key == 0x79 && ctrl && shift {
        return Some(Action::OpenMenu);
    }
    // Ctrl+Shift+Q. Not Escape, which also closes menus.
    if key == 0x51 && ctrl && shift {
        return Some(Action::Command(900));
    }
    if message != WM_KEYDOWN || ctrl || alt {
        return None;
    }
    if window.0 as isize != WINDOWS.get().main {
        // VK_RETURN
        return (key == 0x0D).then_some(Action::Back);
    }
    match key {
        // 1 to 4, then F5 to F9.
        0x31..=0x34 => Some(Action::Command(201 + (key - 0x31) as u16)),
        0x74..=0x78 => Some(Action::Command(105 + (key - 0x74) as u16)),
        _ => None,
    }
}

fn act(window: HWND, action: Action) {
    match action {
        Action::OpenMenu => {
            with_app(|app| app.requested = true);
            // SAFETY: our own window; no pointers.
            let posted =
                unsafe { PostMessageW(Some(window), WM_SYSCOMMAND, WPARAM(SC_KEYMENU), LPARAM(0)) };
            note(
                "open_menu",
                if posted.is_ok() {
                    "Ctrl+Shift+F10: SC_KEYMENU posted"
                } else {
                    "Ctrl+Shift+F10: posting failed"
                },
            );
        }
        Action::Back => foreground("back_from_b", hwnd(WINDOWS.get().main), false),
        Action::Command(id) => command(id),
    }
}

/// Keys and system commands: logged, then passed on or not by the variant.
fn keyboard(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let requested = message == WM_SYSCOMMAND
        && wparam.0 & 0xFFF0 == SC_KEYMENU
        && with_app(|app| std::mem::take(&mut app.requested)).unwrap_or(false);
    let variant = with_app(|app| app.variant).unwrap_or(Variant::PassAll);
    let own = (message != WM_SYSCOMMAND)
        .then(|| action(window, message, wparam.0, lparam))
        .flatten();
    let passed = own.is_none() && passes(variant, message, wparam.0, lparam.0, requested);
    let command = (wparam.0 & 0xFFF0) as u32;
    // SC_SIZE, SC_MOVE, SC_MOUSEMENU and SC_KEYMENU run a modal loop.
    let modal = message == WM_SYSCOMMAND && [0xF000, 0xF010, 0xF090, 0xF100].contains(&command);
    if message != WM_SYSCOMMAND || modal || !passed {
        log_key(message, wparam, lparam, passed);
    }
    if let Some(own) = own {
        act(window, own);
    }
    if !passed {
        return LRESULT(0);
    }
    let loops = with_app(|app| app.menu_loops).unwrap_or(0);
    let began = Instant::now();
    if modal {
        enter(State::NcCall);
    }
    // SAFETY: forwards the unchanged arguments.
    let result = unsafe { DefWindowProcW(window, message, wparam, lparam) };
    if modal {
        leave(State::NcCall);
    }
    if requested {
        let mut json = Json::kind("open_menu_result");
        json.text("variant", variant.name())
            .raw(
                "menu_loop_entered",
                with_app(|app| app.menu_loops > loops).unwrap_or(false),
            )
            .ms("returned_after_ms", began.elapsed().as_secs_f64() * 1000.0);
        log(json.finish());
    }
    result
}

extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let windows = WINDOWS.get();
    let is_hub = window.0 as isize == windows.hub;
    match message {
        WM_HUB if is_hub => {
            with_app(|app| {
                app.received.fetch_add(1, Ordering::Relaxed);
                let now = app.now_ms();
                let latency = now - lparam.0 as f64 / 1000.0;
                app.recorder.message(now, latency.max(0.0));
            });
            return LRESULT(0);
        }
        WM_TIMER if is_hub && wparam.0 == TIMER_HUB => {
            with_app(|app| {
                let now = app.now_ms();
                app.recorder.tick(now);
            });
            return LRESULT(0);
        }
        WM_TIMER if wparam.0 == TIMER_TEST || wparam.0 == TIMER_AFTER => {
            // SAFETY: kills a one-shot timer of our own window.
            unsafe {
                let _ = KillTimer(Some(window), wparam.0);
            }
            if wparam.0 == TIMER_TEST {
                run_pending();
            } else {
                check_after();
            }
            return LRESULT(0);
        }
        WM_ENTERSIZEMOVE => enter(State::SizeMove),
        WM_EXITSIZEMOVE => leave(State::SizeMove),
        WM_ENTERMENULOOP => {
            with_app(|app| app.menu_loops += 1);
            note(
                "menu_loop",
                if wparam.0 == 0 {
                    "entered (bar or window menu)"
                } else {
                    "entered (popup)"
                },
            );
            enter(if wparam.0 == 0 {
                State::MenuBar
            } else {
                State::Popup
            });
        }
        WM_EXITMENULOOP => {
            leave(if wparam.0 == 0 {
                State::MenuBar
            } else {
                State::Popup
            });
            note("menu_loop", "left");
        }
        WM_INITMENUPOPUP => note("menu_loop", "a popup list opens"),
        WM_NCLBUTTONDOWN => {
            enter(State::NcCall);
            // SAFETY: forwards the unchanged arguments.
            let result = unsafe { DefWindowProcW(window, message, wparam, lparam) };
            leave(State::NcCall);
            return result;
        }
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR
        | WM_SYSCOMMAND => return keyboard(window, message, wparam, lparam),
        WM_COMMAND => {
            command((wparam.0 & 0xFFFF) as u16);
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            show_popup(window);
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            let name = if window.0 as isize == windows.main {
                "main"
            } else {
                "B"
            };
            let mut json = Json::kind("activate");
            json.text("window", name).raw("state", wparam.0 & 0xFFFF);
            log(json.finish());
        }
        WM_PAINT => {
            paint(window);
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_CLOSE => {
            if window.0 as isize == windows.main {
                // SAFETY: ends the loop of this thread; the windows are
                // destroyed by their owners afterwards.
                unsafe { PostQuitMessage(0) };
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: forwards the unchanged arguments.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// Posts to the hub until told to stop.
fn poster(
    hub: isize,
    began: Instant,
    stop: Arc<AtomicBool>,
    posted: Arc<AtomicU64>,
    received: Arc<AtomicU64>,
) {
    while !stop.load(Ordering::Relaxed) {
        let sent = posted.load(Ordering::Relaxed);
        if sent.saturating_sub(received.load(Ordering::Relaxed)) < MAX_OUTSTANDING {
            let at = isize::try_from(began.elapsed().as_micros()).unwrap_or(isize::MAX);
            // SAFETY: a message without pointers; the system checks the handle.
            let ok =
                unsafe { PostMessageW(Some(hwnd(hub)), WM_HUB, WPARAM(sent as usize), LPARAM(at)) }
                    .is_ok();
            if ok {
                posted.fetch_add(1, Ordering::Relaxed);
            }
        }
        std::thread::sleep(POST_EVERY);
    }
}

/// Writes the lines so that a blocked console never blocks the windows. Ends
/// when the sender is dropped.
fn writer(lines: Receiver<String>, mut out: Output) -> Result<(), String> {
    for line in lines {
        out.line(&line)?;
    }
    Ok(())
}

fn join(thread: JoinHandle<Result<(), String>>) -> Result<(), String> {
    thread
        .join()
        .map_err(|_| "the writer thread panicked".to_owned())?
}

pub fn run(mut out: Output) -> Result<(), String> {
    let class = window::register_class("t3k-m2-windows-interactive", Some(procedure))?;
    let hub = Window::create(
        &class,
        "t3k spike hub",
        WINDOW_EX_STYLE(0),
        WINDOW_STYLE(0),
        (0, 0),
        Some(HWND_MESSAGE),
    )?;
    let main = Window::create(
        &class,
        "t3k spike: M2 interactive checks",
        WINDOW_EX_STYLE(0),
        WS_OVERLAPPEDWINDOW,
        (60, 40),
        None,
    )?;
    let second = Window::create(
        &class,
        "t3k spike: window B",
        WINDOW_EX_STYLE(0),
        WS_OVERLAPPEDWINDOW,
        (200, 200),
        None,
    )?;
    main_menu()?.attach(main.0)?;
    let dpi = main.dpi();
    let mut outer = RECT::default();
    // SAFETY: our own windows and a live out struct.
    unsafe {
        SetWindowPos(
            main.0,
            None,
            60,
            40,
            window::scaled(1600, dpi) as i32,
            window::scaled(880, dpi) as i32,
            SWP_NOZORDER,
        )
        .map_err(|e| format!("placing the window: {e}"))?;
        GetWindowRect(main.0, &mut outer).map_err(|e| format!("GetWindowRect: {e}"))?;
        SetWindowPos(
            second.0,
            None,
            outer.left + window::scaled(500, dpi) as i32,
            outer.top + window::scaled(100, dpi) as i32,
            window::scaled(520, dpi) as i32,
            window::scaled(260, dpi) as i32,
            SWP_NOZORDER | SWP_NOACTIVATE,
        )
        .map_err(|e| format!("placing window B: {e}"))?;
    }
    WINDOWS.set(Windows {
        main: main.0.0 as isize,
        second: second.0.0 as isize,
        hub: hub.0.0 as isize,
    });

    let began = Instant::now();
    let posted = Arc::new(AtomicU64::new(0));
    let received = Arc::new(AtomicU64::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    // Into the file and the console only: the window already shows them.
    for line in INSTRUCTIONS {
        let mut json = Json::kind("instructions");
        json.text("note", line);
        out.line(&json.finish())?;
    }
    let (sender, receiver) = sync_channel(LOG_QUEUE);
    let writing = std::thread::Builder::new()
        .name("result-writer".to_owned())
        .spawn(move || writer(receiver, out))
        .map_err(|e| format!("starting the writer thread: {e}"))?;
    APP.with(|app| {
        if let Ok(mut app) = app.try_borrow_mut() {
            *app = Some(App {
                began,
                recorder: Recorder::new(0.0, 0),
                posted: posted.clone(),
                received: received.clone(),
                variant: Variant::PassAll,
                requested: false,
                menu_loops: 0,
                lines: VecDeque::new(),
                log: sender,
                logged: 0,
                dropped: 0,
                pending: None,
                checked: None,
            });
        }
    });
    set_timer(hub.0, TIMER_HUB, TIMER_HUB_MS);
    let posting = {
        let (hub, stop, posted, received) = (
            hub.0.0 as isize,
            stop.clone(),
            posted.clone(),
            received.clone(),
        );
        std::thread::Builder::new()
            .name("hub-poster".to_owned())
            .spawn(move || poster(hub, began, stop, posted, received))
            .map_err(|e| format!("starting the posting thread: {e}"))?
    };
    // SAFETY: our own windows. The first is shown as any program's window is.
    unsafe {
        let _ = ShowWindow(second.0, SW_SHOWNOACTIVATE);
        let _ = ShowWindow(main.0, SW_SHOWNORMAL);
    }

    let mut message = MSG::default();
    let result = loop {
        // SAFETY: `message` is a live local, filled in before it is used.
        let got = unsafe { GetMessageW(&mut message, None, 0, 0) };
        match got.0 {
            0 => break Ok(()),
            -1 => break Err(format!("GetMessageW failed: {}", Error::from_thread())),
            // SAFETY: the message just received.
            _ => unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            },
        }
    };

    stop.store(true, Ordering::Relaxed);
    let posting = posting
        .join()
        .map_err(|_| "the posting thread panicked".to_owned());
    let reports = with_app(|app| {
        let (now, posted) = (app.now_ms(), app.posted.load(Ordering::Relaxed));
        app.recorder.finish(now, posted)
    })
    .unwrap_or_default();
    for report in reports {
        log(report.json());
    }
    let mut json = Json::kind("summary");
    json.raw("posted", posted.load(Ordering::Relaxed))
        .raw("received", received.load(Ordering::Relaxed))
        .raw("lines_dropped", with_app(|app| app.dropped).unwrap_or(0));
    log(json.finish());
    // Dropping the state closes the channel, which ends the writer.
    let app = APP.with(|app| app.try_borrow_mut().ok().and_then(|mut app| app.take()));
    drop(app);
    WINDOWS.set(Windows::default());
    let written = join(writing);
    result.and(posting).and(written)
}
