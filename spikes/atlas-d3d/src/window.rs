//! The Win32 window, the message loop that paces frames with the swap chain's
//! waitable object, and the measurement modes.

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::Path;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    HINSTANCE, HWND, LPARAM, LRESULT, RECT, WAIT_EVENT, WAIT_FAILED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::Ime::ImmDisableIME;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetClientRect, GetForegroundWindow, GetWindowLongPtrW, IDC_ARROW, IsIconic,
    KillTimer, LoadCursorW, MA_NOACTIVATE, MINMAXINFO, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostQuitMessage, QS_ALLINPUT,
    RegisterClassExW, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOZORDER, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_ENTERSIZEMOVE, WM_ERASEBKGND, WM_EXITSIZEMOVE,
    WM_GETMINMAXINFO, WM_MOUSEACTIVATE, WM_NCCREATE, WM_PAINT, WM_QUIT, WM_SIZE, WM_TIMER,
    WNDCLASSEXW, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_OVERLAPPEDWINDOW,
};
use windows::core::{Error, Result, w};

use crate::args::{Blend, DeviceKind, Load, Mode, Options};
use crate::content::{Screen, Width};
use crate::damage::Damage;
use crate::font::Fonts;
use crate::gpu::{self, ATLAS_SIZE, Pipeline, SwapChain};
use crate::png;
use crate::process::{self, Sample};
use crate::renderer::Renderer;
use crate::stats::{Json, Summary};

const TIMER_SETTLED: usize = 1;
const TIMER_END: usize = 2;

/// The idle measurement starts this long after the first frame.
pub const IDLE_SETTLE_MS: u32 = 2000;
/// The paced measurement starts this long after the first frame.
const PACED_SETTLE: Duration = Duration::from_millis(1000);
/// Frames before the bench samples; the content repeats every 120 lines, so
/// every glyph is in the atlas afterwards.
const BENCH_WARMUP: u32 = 130;
/// Longest wait for the swap chain where the message loop cannot wait for it.
const FRAME_WAIT_MS: u32 = 100;

const NORMAL_GRID: (u32, u32) = (120, 30);
const LOAD_GRID: (u32, u32) = (200, 60);

/// Times taken before `run`.
pub struct Entry {
    pub main: u64,
    pub aware: u64,
}

/// Startup milestones in 100 ns units of system time.
#[derive(Default)]
struct Stamps {
    base: u64,
    created: u64,
    main: u64,
    aware: u64,
    class: u64,
    /// `WM_NCCREATE` and `WM_CREATE`, both inside `CreateWindowExW`.
    nccreate: u64,
    wm_create: u64,
    window: u64,
    dwrite: u64,
    shown: u64,
    create_start: u64,
    create_end: u64,
    device: u64,
    swapchain: u64,
    shaders: u64,
    atlas: u64,
}

/// What the window procedure reports. Only `Cell`s, so a re-entrant call can
/// always record what happened.
#[derive(Default)]
struct Events {
    size: Cell<Option<(u32, u32)>>,
    paint: Cell<bool>,
    dpi: Cell<Option<u32>>,
    settled: Cell<bool>,
    end: Cell<bool>,
    modal: Cell<bool>,
    nccreate: Cell<u64>,
    create: Cell<u64>,
}

struct Shared {
    events: Events,
    app: RefCell<Option<App>>,
    failure: RefCell<Option<String>>,
}

struct BenchState {
    frames: u32,
    build_ms: Vec<f64>,
    present_ms: Vec<f64>,
    start: Option<Sample>,
}

struct PacedState {
    first_frame: Option<Instant>,
    start: Option<(Sample, u64)>,
    deadline: Option<Instant>,
    build_ms: Vec<f64>,
    present_ms: Vec<f64>,
}

struct App {
    hwnd: HWND,
    options: Options,
    renderer: Renderer,
    screen: Screen,
    damage: Damage,
    dpi: u32,
    stamps: Stamps,
    feature_level: i32,
    modules_window: Vec<String>,
    modules_show: Vec<String>,
    frames: u64,
    /// The waitable object was signalled and no frame has used it yet.
    ready: bool,
    took_focus: bool,
    idle: Option<(Sample, u64, u64)>,
    messages: u64,
    bench: BenchState,
    paced: PacedState,
    done: bool,
}

struct FrameTime {
    build_ms: f64,
    present_ms: f64,
}

fn context<T>(result: Result<T>, what: &str) -> std::result::Result<T, String> {
    result.map_err(|e| format!("{what} failed: {e}"))
}

impl App {
    fn minimised(&self) -> bool {
        // SAFETY: a query on our own window.
        unsafe { IsIconic(self.hwnd) }.as_bool()
    }

    /// Whether a frame should be drawn now or as soon as the chain allows.
    fn wants_frame(&self) -> bool {
        if self.done || self.minimised() {
            return false;
        }
        match self.options.mode {
            Mode::Bench { .. } | Mode::Paced { .. } => true,
            _ => self.damage.is_dirty(),
        }
    }

    /// Bench mode presents without waiting for anything.
    fn needs_waitable(&self) -> bool {
        !matches!(self.options.mode, Mode::Bench { .. }) || self.frames == 0
    }

    fn advance(&mut self, load: Load) {
        match load {
            Load::Full => {
                self.screen.scroll_one();
                self.damage.mark_all();
            }
            Load::Row => {
                let row = self.frames as usize % self.screen.rows;
                self.screen.change_row(row);
                self.damage.mark(row);
            }
        }
    }

    fn frame(&mut self, sync_interval: u32) -> std::result::Result<FrameTime, String> {
        let start = Instant::now();
        context(
            self.renderer.render(&self.screen, &mut self.damage),
            "drawing",
        )?;
        let built = Instant::now();
        context(
            self.renderer.present(&mut self.damage, sync_interval),
            "presenting",
        )?;
        let presented = Instant::now();
        self.frames += 1;
        self.ready = false;
        // SAFETY: a getter without arguments.
        self.took_focus |= unsafe { GetForegroundWindow() } == self.hwnd;
        Ok(FrameTime {
            build_ms: (built - start).as_secs_f64() * 1000.0,
            present_ms: (presented - built).as_secs_f64() * 1000.0,
        })
    }

    /// Waits for the swap chain where the message loop cannot.
    fn wait_ready(&mut self) {
        if !self.ready {
            // SAFETY: the waitable object is owned by the live swap chain.
            let result = unsafe { WaitForSingleObject(self.renderer.waitable(), FRAME_WAIT_MS) };
            self.ready = result == WAIT_OBJECT_0;
        }
    }

    /// Draws the next frame of the current mode and finishes the mode if due.
    fn step(&mut self) -> std::result::Result<(), String> {
        match self.options.mode {
            Mode::Bench { frames, load } => self.bench_step(frames, load),
            Mode::Paced { load, .. } => self.paced_step(load),
            mode => {
                let first = self.frames == 0;
                let time = self.frame(1)?;
                if !first {
                    return Ok(());
                }
                match mode {
                    Mode::ExitAfterFirstFrame => {
                        let presented = process::now();
                        self.print_startup(presented, &time)?;
                        self.capture()?;
                        self.done = true;
                    }
                    Mode::RunMs(ms) => {
                        set_timer(self.hwnd, TIMER_SETTLED, IDLE_SETTLE_MS)?;
                        set_timer(self.hwnd, TIMER_END, ms)?;
                    }
                    _ => {}
                }
                Ok(())
            }
        }
    }

    fn bench_step(&mut self, frames: u32, load: Load) -> std::result::Result<(), String> {
        let warmup = u64::from(BENCH_WARMUP);
        if self.frames > 0 {
            self.advance(load);
        }
        if self.frames == warmup {
            self.bench.start = Some(context(process::sample_start(), "sampling")?);
        }
        let time = self.frame(0)?;
        if self.frames <= warmup {
            return Ok(());
        }
        self.bench.build_ms.push(time.build_ms);
        self.bench.present_ms.push(time.present_ms);
        self.bench.frames += 1;
        if self.bench.frames < frames {
            return Ok(());
        }
        let end = context(process::sample_end(), "sampling")?;
        let Some(start) = self.bench.start.take() else {
            return Err("bench ended without a start sample".to_owned());
        };
        let usage = start.until(&end);
        let count = f64::from(frames);
        let mut json = self.header("bench")?;
        json.text("load", load_name(load))
            .raw("tearing", self.renderer.tearing())
            .raw("frames", frames)
            .raw("warmup_frames", BENCH_WARMUP)
            .raw("build_ms", summary(&mut self.bench.build_ms)?)
            .raw("present_ms", summary(&mut self.bench.present_ms)?)
            .ms("wall_ms_per_frame", usage.wall_ms / count)
            .ms("cpu_ms_per_frame", usage.process.ms / count)
            .ms("ui_cpu_ms_per_frame", usage.ui.ms / count)
            .ms("other_cpu_ms_per_frame", usage.others.ms / count)
            .raw("cycles_per_frame", usage.process.cycles / u64::from(frames))
            .raw("busy_other_threads", usage.busy_threads);
        if load == Load::Row {
            let matches = self.verify_partial()?;
            json.raw("partial_matches_full", matches);
        }
        self.finish_json(json)?;
        self.capture()?;
        self.done = true;
        Ok(())
    }

    fn paced_step(&mut self, load: Load) -> std::result::Result<(), String> {
        if self.frames > 0 {
            self.advance(load);
        }
        let time = self.frame(1)?;
        let now = Instant::now();
        let first = *self.paced.first_frame.get_or_insert(now);
        if self.paced.start.is_some() {
            self.paced.build_ms.push(time.build_ms);
            self.paced.present_ms.push(time.present_ms);
        } else if now.duration_since(first) >= PACED_SETTLE {
            let Mode::Paced { ms, .. } = self.options.mode else {
                return Ok(());
            };
            let sample = context(process::sample_start(), "sampling")?;
            self.paced.start = Some((sample, self.frames));
            self.paced.deadline = Some(Instant::now() + Duration::from_millis(u64::from(ms)));
        }
        Ok(())
    }

    fn finish_paced(&mut self) -> std::result::Result<(), String> {
        let Mode::Paced { load, .. } = self.options.mode else {
            return Ok(());
        };
        let end = context(process::sample_end(), "sampling")?;
        let Some((start, first_frame)) = self.paced.start.take() else {
            return Ok(());
        };
        let usage = start.until(&end);
        let frames = self.frames - first_frame;
        let percent = |ms: f64| 100.0 * ms / usage.wall_ms;
        let mut json = self.header("paced")?;
        json.text("load", load_name(load))
            .ms("interval_ms", usage.wall_ms)
            .raw("frames", frames)
            .ms("fps", frames as f64 * 1000.0 / usage.wall_ms)
            .ms("cpu_ms", usage.process.ms)
            .ms("cpu_percent_of_core", percent(usage.process.ms))
            .ms("ui_cpu_percent", percent(usage.ui.ms))
            .ms("other_cpu_percent", percent(usage.others.ms))
            .raw("cycles", usage.process.cycles)
            .raw("ui_cycles", usage.ui.cycles)
            .raw("other_cycles", usage.others.cycles)
            .raw("busy_other_threads", usage.busy_threads)
            .raw("build_ms", summary(&mut self.paced.build_ms)?)
            .raw("present_ms", summary(&mut self.paced.present_ms)?);
        if load == Load::Row {
            let matches = self.verify_partial()?;
            json.raw("partial_matches_full", matches);
        }
        self.finish_json(json)?;
        self.capture()?;
        self.done = true;
        Ok(())
    }

    fn settled(&mut self) -> std::result::Result<(), String> {
        let sample = context(process::sample_start(), "sampling")?;
        self.idle = Some((sample, self.frames, self.messages));
        Ok(())
    }

    fn finish_idle(&mut self) -> std::result::Result<(), String> {
        let end = context(process::sample_end(), "sampling")?;
        let Some((start, frames, messages)) = self.idle.take() else {
            return Err("the idle interval never started".to_owned());
        };
        let usage = start.until(&end);
        let mut json = self.header("idle")?;
        json.raw("frames_drawn", self.frames)
            .raw("frames_in_interval", self.frames - frames)
            .raw("messages_in_interval", self.messages - messages)
            .ms("interval_ms", usage.wall_ms)
            .ms("cpu_ms", usage.process.ms)
            .ms("ui_cpu_ms", usage.ui.ms)
            .ms("other_cpu_ms", usage.others.ms)
            .raw("cycles", usage.process.cycles)
            .raw("ui_cycles", usage.ui.cycles)
            .raw("other_cycles", usage.others.cycles)
            .raw("other_threads", usage.other_threads)
            .raw("busy_other_threads", usage.busy_threads);
        self.finish_json(json)?;
        self.capture()?;
        self.done = true;
        Ok(())
    }

    /// The fields every line starts with.
    fn header(&self, kind: &str) -> std::result::Result<Json, String> {
        let (cols, rows) = self.renderer.grid();
        let (width, height) = self.renderer.size();
        let cell = self.renderer.fonts.cell;
        let device = match self.options.device {
            DeviceKind::Hardware => "hardware",
            DeviceKind::Warp => "warp",
        };
        let blend = match self.options.blend {
            Blend::Dual => "dual",
            Blend::Single => "single",
        };
        let mut json = Json::default();
        json.text("kind", kind)
            .text("device", device)
            .raw("lean", self.options.lean)
            .raw("parallel", self.options.parallel_device)
            .text("blend", blend)
            .text("adapter", self.renderer.adapter())
            .text("feature_level", &format!("0x{:x}", self.feature_level))
            .raw("cols", cols)
            .raw("rows", rows)
            .raw("width", width)
            .raw("height", height)
            .raw("dpi", self.dpi)
            .raw("cell_width", cell.width)
            .raw("cell_height", cell.height)
            .text("font", self.renderer.fonts.family);
        Ok(json)
    }

    /// Adds the fields every line ends with and prints it.
    fn finish_json(&self, mut json: Json) -> std::result::Result<(), String> {
        let memory = context(process::memory(), "GetProcessMemoryInfo")?;
        let threads = context(process::thread_count(), "counting threads")?;
        let stats = &self.renderer.stats;
        json.raw("threads", threads)
            .raw("private_bytes", memory.private_bytes)
            .raw("working_set", memory.working_set)
            .raw("peak_working_set", memory.peak_working_set)
            .raw("atlas_bytes", ATLAS_SIZE * ATLAS_SIZE * 4)
            .raw("atlas_glyphs", self.renderer.glyphs())
            .raw("rasterized", stats.rasterized)
            .raw("fallback_glyphs", stats.fallback)
            .raw("color_glyphs", stats.color)
            .raw("missing_glyphs", stats.missing)
            .raw("clipped_glyphs", stats.clipped)
            .raw("atlas_resets", stats.atlas_resets)
            .raw("atlas_overflows", stats.overflowed)
            .raw("took_focus", self.took_focus);
        print_line(&json.finish())
    }

    fn print_startup(&self, presented: u64, frame: &FrameTime) -> std::result::Result<(), String> {
        let stamps = &self.stamps;
        let ms = |at: u64| at.saturating_sub(stamps.base) as f64 / 10_000.0;
        let cpu_ms = context(process::times(), "GetProcessTimes")?.cpu_ms;
        let mut json = self.header("startup")?;
        json.ms("created_ms", ms(stamps.created))
            .ms("main_ms", ms(stamps.main))
            .ms("dpi_aware_ms", ms(stamps.aware))
            .ms("class_ms", ms(stamps.class))
            .ms("nccreate_ms", ms(stamps.nccreate))
            .ms("wm_create_ms", ms(stamps.wm_create))
            .ms("window_ms", ms(stamps.window))
            .ms("dwrite_ms", ms(stamps.dwrite))
            .ms("shown_ms", ms(stamps.shown))
            .ms("device_ms", ms(stamps.device))
            .ms("d3d11_start_ms", ms(stamps.create_start))
            .ms("d3d11_end_ms", ms(stamps.create_end))
            .ms(
                "d3d11_create_ms",
                ms(stamps.create_end) - ms(stamps.create_start),
            )
            .ms("swapchain_ms", ms(stamps.swapchain))
            .ms("shaders_ms", ms(stamps.shaders))
            .ms("atlas_ms", ms(stamps.atlas))
            .ms("first_present_ms", ms(presented))
            .ms("first_frame_build_ms", frame.build_ms)
            .ms("first_frame_present_ms", frame.present_ms)
            .ms("fallback_lookup_ms", self.renderer.stats.fallback_ms)
            .ms("rasterize_ms", self.renderer.stats.rasterize_ms)
            .ms("color_draw_ms", self.renderer.stats.color_ms)
            .ms("d2d_init_ms", self.renderer.stats.d2d_init_ms)
            .ms("cpu_ms", cpu_ms);
        if self.options.trace_modules {
            json.list(
                "modules_loaded_by_window",
                self.modules_window.iter().map(String::as_str),
            )
            .list(
                "modules_loaded_by_show",
                self.modules_show.iter().map(String::as_str),
            );
        }
        self.finish_json(json)
    }

    /// Changes one row, draws only the damage, and compares the back buffer
    /// with a complete redraw of the same screen. Presents the result.
    fn verify_partial(&mut self) -> std::result::Result<bool, String> {
        let mut equal = true;
        for row in [3, 7] {
            self.screen.change_row(row);
            self.damage.mark(row);
            self.wait_ready();
            context(
                self.renderer.render(&self.screen, &mut self.damage),
                "drawing",
            )?;
            let partial = context(self.renderer.read_back(), "reading the back buffer")?;
            self.damage.invalidate();
            context(
                self.renderer.render(&self.screen, &mut self.damage),
                "drawing",
            )?;
            let full = context(self.renderer.read_back(), "reading the back buffer")?;
            equal &= partial == full;
            context(self.renderer.present(&mut self.damage, 1), "presenting")?;
            self.ready = false;
            // Both buffers must be complete again before the next partial draw.
            self.damage.invalidate();
            for _ in 0..2 {
                self.wait_ready();
                self.frame(1)?;
            }
        }
        Ok(equal)
    }

    /// Writes a complete redraw of the current screen to the `--capture` path.
    fn capture(&mut self) -> std::result::Result<(), String> {
        let Some(path) = self.options.capture.clone() else {
            return Ok(());
        };
        self.damage.invalidate();
        context(
            self.renderer.render(&self.screen, &mut self.damage),
            "drawing",
        )?;
        let (width, height, pixels) =
            context(self.renderer.read_back(), "reading the back buffer")?;
        write_png(&path, width, height, &pixels)
    }

    fn apply_events(&mut self, events: &Events) -> std::result::Result<(), String> {
        if let Some(dpi) = events.dpi.take() {
            self.dpi = dpi;
            let fonts = context(Fonts::new(dpi), "rebuilding the font")?;
            context(self.renderer.set_fonts(fonts), "rebuilding the atlas")?;
            self.rebuild_screen();
        }
        if let Some((width, height)) = events.size.take() {
            // Zero means minimised: keep the old buffers.
            if width != 0 && height != 0 && (width, height) != self.renderer.size() {
                context(
                    self.renderer.resize(width, height),
                    "resizing the swap chain",
                )?;
                self.rebuild_screen();
            }
        }
        // The flip model keeps the last frame for the compositor, so a paint
        // request only matters before the first frame and in modal loops.
        if events.paint.take() && (self.frames == 0 || events.modal.get()) {
            self.damage.invalidate();
        }
        if events.settled.take() {
            self.settled()?;
        }
        if events.end.take() {
            self.finish_idle()?;
        }
        Ok(())
    }

    fn rebuild_screen(&mut self) {
        let (cols, rows) = self.renderer.grid();
        self.screen = Screen::new(cols as usize, rows as usize);
        self.damage = Damage::new(rows as usize);
    }
}

fn load_name(load: Load) -> &'static str {
    match load {
        Load::Full => "full",
        Load::Row => "row",
    }
}

fn summary(samples: &mut [f64]) -> std::result::Result<String, String> {
    Summary::of(samples)
        .map(|summary| summary.json())
        .ok_or_else(|| "no samples".to_owned())
}

fn write_png(
    path: &Path,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> std::result::Result<(), String> {
    let png = png::encode_bgra(width, height, pixels).ok_or("nothing to capture")?;
    let failed = |e: std::io::Error| format!("writing {}: {e}", path.display());
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(failed)?;
    }
    std::fs::write(path, png).map_err(failed)
}

/// `println!` would panic on a closed pipe.
fn print_line(line: &str) -> std::result::Result<(), String> {
    writeln!(std::io::stdout(), "{line}").map_err(|e| format!("writing to stdout failed: {e}"))
}

fn set_timer(hwnd: HWND, id: usize, ms: u32) -> std::result::Result<(), String> {
    // SAFETY: a timer on our own window without a callback.
    if unsafe { SetTimer(Some(hwnd), id, ms, None) } == 0 {
        return Err(format!("SetTimer failed: {}", Error::from_thread()));
    }
    Ok(())
}

/// Destroys the window when dropped, after detaching it from the shared state.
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

fn register_class() -> Result<HINSTANCE> {
    // SAFETY: the class name is a static NUL-terminated string, the window
    // procedure has the required signature and the struct is fully initialised.
    unsafe {
        let instance = HINSTANCE::from(GetModuleHandleW(None)?);
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("t3k-atlas-d3d-spike"),
            ..Default::default()
        };
        if RegisterClassExW(&class) == 0 {
            return Err(Error::from_thread());
        }
        Ok(instance)
    }
}

/// `shared` must outlive the returned window.
fn create_window(instance: HINSTANCE, shared: &Shared) -> Result<Window> {
    // SAFETY: the class was registered by `register_class`; the create
    // parameter is the pointer the window procedure stores, and the caller
    // keeps `shared` alive longer than the window.
    let hwnd = unsafe {
        // WS_EX_NOACTIVATE: the spike must never take the keyboard focus.
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_APPWINDOW,
            w!("t3k-atlas-d3d-spike"),
            w!("t3k spike: glyph atlas"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(instance),
            Some(std::ptr::from_ref(shared).cast()),
        )?
    };
    Ok(Window(hwnd))
}

fn set_client_size(hwnd: HWND, dpi: u32, width: u32, height: u32) -> Result<()> {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: width as i32,
        bottom: height as i32,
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

type DeviceThread = JoinHandle<Result<gpu::Device>>;

/// The helper thread only creates the device and ends; it is joined before the
/// swap chain is made, or by the end of the process if setup fails earlier.
fn spawn_device(options: &Options) -> std::result::Result<Option<DeviceThread>, String> {
    if !options.parallel_device {
        return Ok(None);
    }
    let (kind, lean) = (options.device, options.lean);
    std::thread::Builder::new()
        .name("d3d11-device".to_owned())
        .spawn(move || gpu::create_device(kind, lean))
        .map(Some)
        .map_err(|e| format!("starting the device thread failed: {e}"))
}

struct Setup {
    window: Window,
    app: App,
}

/// Creates the window and everything needed to draw into it, timing each step.
fn set_up(options: Options, entry: Entry, shared: &Shared) -> std::result::Result<Setup, String> {
    let created = context(process::times(), "GetProcessTimes")?.created;
    let mut stamps = Stamps {
        base: options.t0.unwrap_or(created),
        created,
        main: entry.main,
        aware: entry.aware,
        ..Default::default()
    };
    if options.no_ime {
        // SAFETY: -1 means every thread of this process; no window exists yet.
        if !unsafe { ImmDisableIME(u32::MAX) }.as_bool() {
            return Err("ImmDisableIME failed".to_owned());
        }
    }
    let device_thread = spawn_device(&options)?;

    let instance = context(register_class(), "registering the window class")?;
    stamps.class = process::now();
    let trace = |on: bool| -> std::result::Result<Vec<String>, String> {
        if on {
            context(process::modules(), "listing modules")
        } else {
            Ok(Vec::new())
        }
    };
    let before_window = trace(options.trace_modules)?;
    let window = context(create_window(instance, shared), "creating the window")?;
    stamps.window = process::now();
    stamps.nccreate = shared.events.nccreate.get();
    stamps.wm_create = shared.events.create.get();
    let after_window = trace(options.trace_modules)?;
    let hwnd = window.0;

    // SAFETY: `hwnd` is our own live window.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        return Err("GetDpiForWindow failed".to_owned());
    }
    let fonts = context(Fonts::new(dpi), "setting up DirectWrite")?;
    stamps.dwrite = process::now();

    let grid = match options.mode {
        Mode::Bench { .. } | Mode::Paced { .. } => LOAD_GRID,
        _ => NORMAL_GRID,
    };
    let (width, height) = fonts.cell.client_size(grid.0, grid.1);
    context(
        set_client_size(hwnd, dpi, width, height),
        "sizing the window",
    )?;
    // SAFETY: our own window; the return value is the previous visibility.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    stamps.shown = process::now();
    let after_show = trace(options.trace_modules)?;
    let (width, height) = context(client_size(hwnd), "GetClientRect")?;

    let device = match device_thread {
        Some(thread) => thread
            .join()
            .map_err(|_| "the device thread panicked".to_owned())?,
        None => gpu::create_device(options.device, options.lean),
    };
    let device = context(device, "D3D11CreateDevice")?;
    stamps.device = process::now();
    stamps.create_start = device.started;
    stamps.create_end = device.finished;
    // Only the bench wants presents that nothing holds back.
    let tearing = matches!(options.mode, Mode::Bench { .. }) && !options.no_tearing;
    let chain = context(
        SwapChain::new(&device.device, hwnd, width, height, tearing),
        "creating the swap chain",
    )?;
    stamps.swapchain = process::now();
    let pipeline = context(Pipeline::new(&device.device), "creating the pipeline")?;
    stamps.shaders = process::now();
    let renderer = context(
        Renderer::new(pipeline, chain, fonts, options.blend),
        "creating the atlas",
    )?;
    stamps.atlas = process::now();

    // The resize message of set_client_size is already reflected.
    shared.events.size.set(None);
    let (cols, rows) = renderer.grid();
    let new_in = |after: &[String], before: &[String]| {
        after
            .iter()
            .filter(|name| !before.contains(name))
            .cloned()
            .collect::<Vec<_>>()
    };
    let samples = match options.mode {
        Mode::Bench { frames, .. } => frames as usize,
        // Ten minutes at 165 Hz; longer runs grow the vectors.
        Mode::Paced { ms, .. } => (ms as usize / 6).min(100_000),
        _ => 0,
    };
    let app = App {
        hwnd,
        renderer,
        screen: Screen::new(cols as usize, rows as usize),
        damage: Damage::new(rows as usize),
        dpi,
        stamps,
        feature_level: device.level.0,
        modules_window: new_in(&after_window, &before_window),
        modules_show: new_in(&after_show, &after_window),
        frames: 0,
        ready: false,
        took_focus: false,
        idle: None,
        messages: 0,
        bench: BenchState {
            frames: 0,
            build_ms: Vec::with_capacity(samples),
            present_ms: Vec::with_capacity(samples),
            start: None,
        },
        paced: PacedState {
            first_frame: None,
            start: None,
            deadline: None,
            build_ms: Vec::with_capacity(samples),
            present_ms: Vec::with_capacity(samples),
        },
        done: false,
        options,
    };
    Ok(Setup { window, app })
}

/// Dispatches every queued message. Returns false at `WM_QUIT`.
fn pump(count: &mut u64) -> bool {
    let mut message = MSG::default();
    // SAFETY: `message` is a live local, filled in before it is used.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            if message.message == WM_QUIT {
                return false;
            }
            *count += 1;
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    true
}

/// Runs `action` on the app. The borrow ends with the call, so messages can be
/// dispatched afterwards.
fn with_app<T>(
    shared: &Shared,
    action: impl FnOnce(&mut App) -> std::result::Result<T, String>,
) -> std::result::Result<T, String> {
    let mut slot = shared
        .app
        .try_borrow_mut()
        .map_err(|_| "the application state is busy".to_owned())?;
    let app = slot.as_mut().ok_or("the application state is gone")?;
    action(app)
}

enum Next {
    Draw,
    Wait { waitable: bool, timeout: u32 },
    Quit,
}

fn message_loop(shared: &Shared) -> std::result::Result<(), String> {
    loop {
        let mut messages = 0;
        if !pump(&mut messages) {
            return Err("the window was closed before the run ended".to_owned());
        }
        if let Some(failure) = shared.failure.borrow_mut().take() {
            return Err(failure);
        }
        let (next, waitable) = with_app(shared, |app| {
            app.messages += messages;
            app.apply_events(&shared.events)?;
            if app.paced.deadline.is_some_and(|at| Instant::now() >= at) {
                app.finish_paced()?;
            }
            let wants = app.wants_frame();
            let next = if app.done {
                Next::Quit
            } else if wants && (app.ready || !app.needs_waitable()) {
                Next::Draw
            } else {
                let timeout = app.paced.deadline.map_or(INFINITE, |at| {
                    let left = at.saturating_duration_since(Instant::now());
                    u32::try_from(left.as_millis() + 1).unwrap_or(INFINITE)
                });
                Next::Wait {
                    waitable: wants,
                    timeout,
                }
            };
            Ok((next, app.renderer.waitable()))
        })?;
        match next {
            Next::Quit => return Ok(()),
            Next::Draw => with_app(shared, App::step)?,
            Next::Wait {
                waitable: wanted,
                timeout,
            } => {
                let handles = [waitable];
                let handles = if wanted { &handles[..] } else { &handles[..0] };
                // SAFETY: the handle, if passed, is owned by the live swap
                // chain.
                let result = unsafe {
                    MsgWaitForMultipleObjectsEx(
                        Some(handles),
                        timeout,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    )
                };
                if result == WAIT_FAILED {
                    return Err(format!("waiting failed: {}", Error::from_thread()));
                }
                if wanted && result == WAIT_EVENT(WAIT_OBJECT_0.0) {
                    with_app(shared, |app| {
                        app.ready = true;
                        Ok(())
                    })?;
                }
            }
        }
    }
}

/// Lets the loop settle: handles messages and draws what is damaged.
fn settle(shared: &Shared) -> std::result::Result<(), String> {
    for _ in 0..5 {
        let mut messages = 0;
        if !pump(&mut messages) {
            return Err("the window was closed during the self test".to_owned());
        }
        with_app(shared, |app| {
            app.apply_events(&shared.events)?;
            if app.wants_frame() {
                app.wait_ready();
                app.frame(1)?;
            }
            Ok(())
        })?;
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// Resizes, minimises and restores the window from the program and checks that
/// drawing follows. None of it activates the window.
fn self_test(shared: &Shared, hwnd: HWND) -> std::result::Result<(), String> {
    settle(shared)?;
    let mut json = with_app(shared, |app| app.header("self_test"))?;
    let mut resized = true;
    for (cols, rows) in [(100, 30), (200, 60), (80, 24), (120, 30)] {
        let (dpi, width, height) = with_app(shared, |app| {
            let (width, height) = app.renderer.fonts.cell.client_size(cols, rows);
            Ok((app.dpi, width, height))
        })?;
        context(
            set_client_size(hwnd, dpi, width, height),
            "resizing the window",
        )?;
        settle(shared)?;
        resized &= with_app(shared, |app| {
            Ok(app.renderer.size() == (width, height)
                && app.renderer.grid() == (cols, rows)
                && !app.damage.is_dirty())
        })?;
    }
    json.raw("resize_ok", resized);

    // SAFETY: our own window; minimises without activating another one.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
    }
    settle(shared)?;
    let before = with_app(shared, |app| {
        app.screen.change_row(0);
        app.damage.mark(0);
        Ok(app.frames)
    })?;
    settle(shared)?;
    let (while_minimised, minimised) = with_app(shared, |app| Ok((app.frames, app.minimised())))?;
    // SAFETY: our own window; restores without activating it.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    settle(shared)?;
    let after = with_app(shared, |app| Ok(app.frames))?;
    json.raw("was_minimised", minimised)
        .raw("frames_while_minimised", while_minimised - before)
        .raw("frames_after_restore", after - while_minimised);

    with_app(shared, |app| {
        let matches = app.verify_partial()?;
        // A wide and a fallback glyph are on screen, so the check covers them.
        let wide = app.screen.row(2).iter().any(|c| c.width == Width::Wide);
        json.raw("partial_matches_full", matches)
            .raw("has_wide_cells", wide);
        app.finish_json(std::mem::take(&mut json))?;
        app.capture()?;
        app.done = true;
        Ok(())
    })
}

pub fn run(options: Options, entry: Entry) -> std::result::Result<(), String> {
    let shared = Shared {
        events: Events::default(),
        app: RefCell::new(None),
        failure: RefCell::new(None),
    };
    let mode = options.mode;
    let Setup { window, app } = set_up(options, entry, &shared)?;
    let hwnd = window.0;
    *shared.app.borrow_mut() = Some(app);

    let result = match mode {
        Mode::SelfTest => self_test(&shared, hwnd),
        _ => match message_loop(&shared) {
            // Closing an interactive window is the normal way out.
            Err(_) if mode == Mode::Interactive && shared.failure.borrow().is_none() => Ok(()),
            result => result,
        },
    };
    // The swap chain goes before its window, and both before `shared`.
    drop(shared.app.borrow_mut().take());
    drop(window);
    result
}

fn low_word(value: isize) -> u32 {
    (value & 0xFFFF) as u32
}

fn high_word(value: isize) -> u32 {
    ((value >> 16) & 0xFFFF) as u32
}

extern "system" fn wndproc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if message == WM_NCCREATE {
        // SAFETY: for WM_NCCREATE, lparam points to the CREATESTRUCTW whose
        // create parameter is the `Shared` passed to CreateWindowExW.
        unsafe {
            if let Some(create) = (lparam.0 as *const CREATESTRUCTW).as_ref() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
            }
        }
    }
    // SAFETY: the slot holds either zero or the pointer set above.
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Shared;
    // SAFETY: a non-null pointer refers to the `Shared` in `run`, which
    // outlives the window's use of it (see the `Window` guard).
    let Some(shared) = (unsafe { pointer.as_ref() }) else {
        // SAFETY: forwards the unchanged arguments.
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    };
    let events = &shared.events;
    match message {
        WM_NCCREATE => events.nccreate.set(process::now()),
        WM_CREATE => events.create.set(process::now()),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            // SAFETY: `paint` is a live local; BeginPaint and EndPaint are
            // paired and validate the update region.
            unsafe {
                BeginPaint(hwnd, &mut paint);
                let _ = EndPaint(hwnd, &paint);
            }
            events.paint.set(true);
            // In a modal size or move loop the message loop does not run.
            if events.modal.get()
                && let Ok(mut slot) = shared.app.try_borrow_mut()
                && let Some(app) = slot.as_mut()
            {
                let drawn = app.apply_events(events).and_then(|()| {
                    if app.wants_frame() {
                        app.wait_ready();
                        app.frame(1)?;
                    }
                    Ok(())
                });
                if let Err(error) = drawn {
                    shared.failure.borrow_mut().get_or_insert(error);
                }
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => {
            events
                .size
                .set(Some((low_word(lparam.0), high_word(lparam.0))));
            if events.modal.get() {
                // SAFETY: our own window.
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
        }
        WM_ENTERSIZEMOVE => events.modal.set(true),
        WM_EXITSIZEMOVE => events.modal.set(false),
        WM_DPICHANGED => {
            events.dpi.set(Some(low_word(wparam.0 as isize)));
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
                    shared
                        .failure
                        .borrow_mut()
                        .get_or_insert(format!("moving after a DPI change: {error}"));
                }
            }
            return LRESULT(0);
        }
        WM_GETMINMAXINFO => {
            // SAFETY: lparam points to a MINMAXINFO that we may modify. This
            // lets the load test window be larger than the screen.
            unsafe {
                if let Some(info) = (lparam.0 as *mut MINMAXINFO).as_mut() {
                    info.ptMaxTrackSize.x = 16_384;
                    info.ptMaxTrackSize.y = 16_384;
                }
            }
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER => {
            // SAFETY: kills a one-shot timer of our own window.
            unsafe {
                let _ = KillTimer(Some(hwnd), wparam.0);
            }
            match wparam.0 {
                TIMER_SETTLED => events.settled.set(true),
                TIMER_END => events.end.set(true),
                _ => {}
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: forwards the unchanged arguments.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}
