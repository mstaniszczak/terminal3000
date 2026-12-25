//! The Win32 window, its message loop and the measurement modes.

use std::cell::RefCell;
use std::io::Write;
use std::time::Instant;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA,
    GetClientRect, GetMessageW, GetWindowLongPtrW, IDC_ARROW, KillTimer, LoadCursorW, MINMAXINFO,
    MSG, PostQuitMessage, RegisterClassExW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOZORDER, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_PAINT, WM_SIZE, WM_TIMER,
    WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW,
};
use windows::core::{Error, Result, w};

use crate::args::Mode;
use crate::content::Screen;
use crate::process;
use crate::renderer::{Font, Renderer};
use crate::stats::Summary;

const TIMER_ID: usize = 1;

/// Grid requested in normal and in bench mode.
const NORMAL_GRID: (usize, usize) = (120, 30);
const BENCH_GRID: (usize, usize) = (200, 60);

struct App {
    mode: Mode,
    font: Font,
    renderer: Renderer,
    screen: Screen,
    dpi: u32,
    frames_drawn: u64,
    /// Process creation, then the startup milestones, in 100 ns units.
    created: u64,
    entered_main: u64,
    window_created: u64,
    devices_ready: u64,
    cpu_ms_first_frame: f64,
    draw_ms: Vec<f64>,
    present_ms: Vec<f64>,
    bench_start: Option<Instant>,
    failure: Option<String>,
}

/// What the window procedure must do once it no longer borrows the app, since
/// these calls send messages that re-enter it.
enum After {
    Nothing,
    Repaint,
    Close,
}

impl App {
    fn paint(&mut self) -> std::result::Result<After, String> {
        // Vsync for normal frames; none while measuring throughput.
        let sync = u32::from(!matches!(self.mode, Mode::Bench(_)));
        let times = self
            .renderer
            .draw(&self.font, &self.screen, sync)
            .map_err(|e| format!("drawing failed: {e}"))?;
        self.frames_drawn += 1;

        if self.frames_drawn == 1 {
            let presented = process::now();
            self.cpu_ms_first_frame = process::times()
                .map_err(|e| format!("GetProcessTimes failed: {e}"))?
                .cpu_ms;
            if self.mode == Mode::ExitAfterFirstFrame {
                self.print_startup(presented)?;
                return Ok(After::Close);
            }
        }

        let Mode::Bench(frames) = self.mode else {
            return Ok(After::Nothing);
        };
        // The first frame warms up the glyph caches and is not sampled.
        if self.frames_drawn > 1 {
            self.draw_ms.push(times.draw.as_secs_f64() * 1000.0);
            self.present_ms.push(times.present.as_secs_f64() * 1000.0);
        }
        if self.draw_ms.len() >= frames as usize {
            self.print_bench()?;
            return Ok(After::Close);
        }
        self.bench_start.get_or_insert_with(Instant::now);
        self.screen.scroll_one();
        Ok(After::Repaint)
    }

    fn resize(&mut self, width: u32, height: u32) -> std::result::Result<After, String> {
        // Zero means minimised: keep the old buffers.
        if width == 0 || height == 0 || (width, height) == self.renderer.size {
            return Ok(After::Nothing);
        }
        self.renderer
            .resize(width, height)
            .map_err(|e| format!("resizing the swap chain failed: {e}"))?;
        self.rebuild_screen();
        Ok(After::Repaint)
    }

    fn rebuild_screen(&mut self) {
        let (cols, rows) = self.font.grid(self.renderer.size.0, self.renderer.size.1);
        self.screen = Screen::new(cols, rows);
    }

    fn print_startup(&self, presented: u64) -> std::result::Result<(), String> {
        let ms = |at: u64| at.saturating_sub(self.created) as f64 / 10_000.0;
        print_line(&format!(
            "{{\"main_ms\":{:.1},\"window_ms\":{:.1},\"devices_ms\":{:.1},\
             \"first_present_ms\":{:.1},\"cpu_ms\":{:.1},\"dpi\":{},\"cols\":{},\"rows\":{},\
             \"font\":\"{}\"}}",
            ms(self.entered_main),
            ms(self.window_created),
            ms(self.devices_ready),
            ms(presented),
            self.cpu_ms_first_frame,
            self.dpi,
            self.screen.cols,
            self.screen.rows,
            self.font.family,
        ))
    }

    fn print_bench(&mut self) -> std::result::Result<(), String> {
        let frames = self.draw_ms.len();
        let wall_ms = self
            .bench_start
            .map_or(0.0, |start| start.elapsed().as_secs_f64() * 1000.0);
        let (Some(draw), Some(present)) = (
            Summary::of(&mut self.draw_ms),
            Summary::of(&mut self.present_ms),
        ) else {
            return Err("no bench samples".to_owned());
        };
        let memory = process::memory().map_err(|e| format!("GetProcessMemoryInfo failed: {e}"))?;
        print_line(&format!(
            "{{\"frames\":{frames},\"cols\":{},\"rows\":{},\"width\":{},\"height\":{},\
             \"dpi\":{},\"font\":\"{}\",\"draw_ms\":{},\"present_ms\":{},\
             \"wall_ms_per_frame\":{:.3},\"peak_working_set\":{},\"private_bytes\":{}}}",
            self.screen.cols,
            self.screen.rows,
            self.renderer.size.0,
            self.renderer.size.1,
            self.dpi,
            self.font.family,
            draw.json(),
            present.json(),
            wall_ms / frames as f64,
            memory.peak_working_set,
            memory.private_bytes,
        ))
    }

    fn print_run(&self) -> std::result::Result<(), String> {
        let times = process::times().map_err(|e| format!("GetProcessTimes failed: {e}"))?;
        let memory = process::memory().map_err(|e| format!("GetProcessMemoryInfo failed: {e}"))?;
        let threads =
            process::thread_count().map_err(|e| format!("counting threads failed: {e}"))?;
        print_line(&format!(
            "{{\"frames_drawn\":{},\"cpu_ms\":{:.1},\"cpu_ms_at_first_frame\":{:.1},\
             \"peak_working_set\":{},\"working_set\":{},\"private_bytes\":{},\
             \"threads\":{threads},\"cols\":{},\"rows\":{},\"dpi\":{}}}",
            self.frames_drawn,
            times.cpu_ms,
            self.cpu_ms_first_frame,
            memory.peak_working_set,
            memory.working_set,
            memory.private_bytes,
            self.screen.cols,
            self.screen.rows,
            self.dpi,
        ))
    }
}

/// `println!` would panic on a closed pipe.
fn print_line(line: &str) -> std::result::Result<(), String> {
    writeln!(std::io::stdout(), "{line}").map_err(|e| format!("writing to stdout failed: {e}"))
}

/// Destroys the window when dropped, after detaching it from the app state.
struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: clearing the pointer first keeps the window procedure away
        // from the state while it is torn down. Destroying an already destroyed
        // window only returns an error, which needs no handling here.
        unsafe {
            SetWindowLongPtrW(self.0, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.0);
        }
    }
}

fn create_window() -> Result<Window> {
    // SAFETY: the class name is a static NUL-terminated string, the window
    // procedure has the required signature and the struct is fully initialised.
    let hwnd = unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None)?);
        let class = w!("t3k-window-d2d-spike");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(Error::from_thread());
        }
        // WS_EX_NOACTIVATE: the spike must never take the keyboard focus.
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_APPWINDOW,
            class,
            w!("t3k spike: Direct2D"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(instance),
            None,
        )?
    };
    Ok(Window(hwnd))
}

fn set_client_size(hwnd: HWND, dpi: u32, width: i32, height: i32) -> Result<()> {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: width,
        bottom: height,
    };
    // SAFETY: `rect` is a live local and `hwnd` is our own window.
    unsafe {
        AdjustWindowRectExForDpi(
            &mut rect,
            WS_OVERLAPPEDWINDOW,
            false,
            WS_EX_NOACTIVATE | WS_EX_APPWINDOW,
            dpi,
        )?;
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    }
}

fn client_size(hwnd: HWND) -> Result<(u32, u32)> {
    let mut rect = RECT::default();
    // SAFETY: `rect` is a live local and `hwnd` is our own window.
    unsafe { GetClientRect(hwnd, &mut rect)? };
    Ok((
        (rect.right - rect.left).max(0) as u32,
        (rect.bottom - rect.top).max(0) as u32,
    ))
}

pub fn run(mode: Mode, entered_main: u64) -> std::result::Result<(), String> {
    let created = process::times()
        .map_err(|e| format!("GetProcessTimes failed: {e}"))?
        .created;
    let window = create_window().map_err(|e| format!("creating the window failed: {e}"))?;
    let window_created = process::now();
    let hwnd = window.0;

    // SAFETY: `hwnd` is our own live window.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        return Err("GetDpiForWindow failed".to_owned());
    }
    let font = Font::new(dpi).map_err(|e| format!("setting up DirectWrite failed: {e}"))?;

    let (cols, rows) = match mode {
        Mode::Bench(_) => BENCH_GRID,
        _ => NORMAL_GRID,
    };
    let (width, height) = font.client_size(cols, rows);
    set_client_size(hwnd, dpi, width, height)
        .map_err(|e| format!("sizing the window failed: {e}"))?;
    let (width, height) = client_size(hwnd).map_err(|e| format!("GetClientRect failed: {e}"))?;

    let renderer = Renderer::new(hwnd, width, height)
        .map_err(|e| format!("setting up Direct3D / Direct2D failed: {e}"))?;
    let devices_ready = process::now();

    let (cols, rows) = font.grid(width, height);
    let samples = match mode {
        Mode::Bench(frames) => frames as usize,
        _ => 0,
    };
    let app = RefCell::new(App {
        mode,
        font,
        renderer,
        screen: Screen::new(cols, rows),
        dpi,
        frames_drawn: 0,
        created,
        entered_main,
        window_created,
        devices_ready,
        cpu_ms_first_frame: 0.0,
        draw_ms: Vec::with_capacity(samples),
        present_ms: Vec::with_capacity(samples),
        bench_start: None,
        failure: None,
    });
    // Declared after `app`, so it is dropped (and detached) before it.
    let window = window;

    // SAFETY: `app` lives until `window` has reset the pointer in its Drop, and
    // the window procedure only ever creates shared references to the RefCell.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&raw const app) as isize);
        // The return value is the previous visibility, not an error.
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    if let Mode::RunMs(ms) = mode {
        // SAFETY: a timer on our own window without a callback.
        if unsafe { SetTimer(Some(hwnd), TIMER_ID, ms, None) } == 0 {
            return Err(format!("SetTimer failed: {}", Error::from_thread()));
        }
    }

    let mut message = MSG::default();
    loop {
        // SAFETY: `message` is a live local.
        match unsafe { GetMessageW(&mut message, None, 0, 0) }.0 {
            0 => break,
            -1 => return Err(format!("GetMessageW failed: {}", Error::from_thread())),
            // SAFETY: `message` was filled in by GetMessageW.
            _ => unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            },
        }
    }

    let result = {
        let app = app.borrow();
        match &app.failure {
            Some(failure) => Err(failure.clone()),
            None if matches!(app.mode, Mode::RunMs(_)) => app.print_run(),
            None => Ok(()),
        }
    };
    drop(window);
    result
}

/// Runs `action` on the app, if it is attached and free, and then performs what
/// it asked for with the borrow released.
fn with_app(hwnd: HWND, action: impl FnOnce(&mut App) -> std::result::Result<After, String>) {
    // SAFETY: the slot holds either zero or the pointer set in `run`.
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<App>;
    // SAFETY: a non-null pointer refers to the RefCell in `run`, which outlives
    // the window's use of it (see the `Window` guard).
    let Some(app) = (unsafe { pointer.as_ref() }) else {
        return;
    };
    let after = {
        let Ok(mut app) = app.try_borrow_mut() else {
            return;
        };
        match action(&mut app) {
            Ok(after) => after,
            Err(failure) => {
                app.failure = Some(failure);
                After::Close
            }
        }
    };
    // SAFETY: calls on our own window from its thread.
    unsafe {
        match after {
            After::Nothing => {}
            After::Repaint => {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            After::Close => {
                if DestroyWindow(hwnd).is_err() {
                    PostQuitMessage(1);
                }
            }
        }
    }
}

fn low_word(value: isize) -> u32 {
    (value & 0xFFFF) as u32
}

fn high_word(value: isize) -> u32 {
    ((value >> 16) & 0xFFFF) as u32
}

extern "system" fn wndproc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: `paint` is a live local; BeginPaint and EndPaint are
            // paired and validate the update region.
            unsafe {
                BeginPaint(hwnd, &mut paint);
            }
            let mut repaint = false;
            with_app(hwnd, |app| {
                let after = app.paint()?;
                repaint = matches!(after, After::Repaint);
                Ok(if repaint { After::Nothing } else { after })
            });
            // SAFETY: as above.
            unsafe {
                let _ = EndPaint(hwnd, &paint);
                // Invalidating before EndPaint would be validated away.
                if repaint {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            with_app(hwnd, |app| {
                app.resize(low_word(lparam.0), high_word(lparam.0))
            });
            LRESULT(0)
        }
        WM_DPICHANGED => {
            with_app(hwnd, |app| {
                app.dpi = low_word(wparam.0 as isize);
                app.font
                    .set_dpi(app.dpi)
                    .map_err(|e| format!("rebuilding the font failed: {e}"))?;
                app.rebuild_screen();
                Ok(After::Repaint)
            });
            // SAFETY: for WM_DPICHANGED, lparam points to the suggested RECT,
            // valid for the duration of the message.
            unsafe {
                if let Some(rect) = (lparam.0 as *const RECT).as_ref()
                    && let Err(error) = SetWindowPos(
                        hwnd,
                        None,
                        rect.left,
                        rect.top,
                        rect.right - rect.left,
                        rect.bottom - rect.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                {
                    with_app(hwnd, |_| Err(format!("moving after a DPI change: {error}")));
                }
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            // SAFETY: lparam points to a MINMAXINFO that we may modify. This
            // lets the bench window be larger than the screen.
            unsafe {
                if let Some(info) = (lparam.0 as *mut MINMAXINFO).as_mut() {
                    info.ptMaxTrackSize.x = 16_384;
                    info.ptMaxTrackSize.y = 16_384;
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_ID => {
            // SAFETY: kills the one-shot timer of our own window.
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_ID);
            }
            with_app(hwnd, |_| Ok(After::Close));
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: forwards the unchanged arguments.
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}
