//! The developer commands. `dev render`: a window with synthetic panes, and
//! the measurements of the renderer. `dev pane` (in `pane`): the real window
//! with a shell, driven by the program. Neither takes the keyboard focus.
//! `dev grid` (in `grid`): the window with several panes; it takes the focus
//! only when nothing is to be measured. `dev emit` (in `emit`): the test output
//! that such panes run. `dev workspace` (in `workspace`): the window with tabs
//! and splits, always without the focus. `dev far-end` (in `far_end`): the
//! other side of a send through a session, in a console.

mod args;
mod dropped;
mod emit;
mod far_end;
mod gestures;
mod grid;
mod latency;
mod pane;
mod picture_test;
mod png;
mod report;
mod scene;
mod script;
mod selftest;
mod workspace;

use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::cli::{IDLE_SETTLE_MS, Load, RenderMode, RenderOptions};
use crate::frame::CellFlags;
use crate::frame::pacing::{Pacer, Step};
use crate::frame::terminal::Screen;
use crate::platform;
use crate::platform::process::{self, Sample};
use crate::platform::types::WindowOptions;
use crate::platform::window::{self, Class, Window};
use crate::render::{
    DeviceThread, FontKey, Fonts, Redraw, RenderError, Renderer, last_input_age_ms, lean,
};
use report::{Json, Summary};
use scene::Scene;

/// The paced measurement starts this long after the first frame.
const PACED_SETTLE: Duration = Duration::from_millis(1000);
/// Frames before the bench samples; the content repeats every 120 lines, so
/// every glyph is in the atlas afterwards.
const BENCH_WARMUP: u32 = 130;
/// Longest wait for the swap chain where the message loop cannot wait for it.
const FRAME_WAIT: Duration = Duration::from_millis(100);

const NORMAL_GRID: (u32, u32) = (120, 30);
const LOAD_GRID: (u32, u32) = (200, 60);

/// Times taken before `run`, in 100 ns units of system time.
pub struct Entry {
    pub main: u64,
    pub aware: u64,
}

/// Startup milestones in 100 ns units of system time.
#[derive(Default)]
struct Stamps {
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

#[derive(Default)]
struct Bench {
    frames: u32,
    build_ms: Vec<f64>,
    present_ms: Vec<f64>,
    start: Option<Sample>,
}

#[derive(Default)]
struct Paced {
    first_frame: Option<Instant>,
    start: Option<(Sample, u64)>,
    deadline: Option<Instant>,
    build_ms: Vec<f64>,
    present_ms: Vec<f64>,
}

#[derive(Default)]
struct Idle {
    settle_at: Option<Instant>,
    end_at: Option<Instant>,
    /// The sample, frames and messages at the start of the interval.
    start: Option<(Sample, u64, u64)>,
}

/// Where a window of this program was first seen with the keyboard focus, which
/// none of them may ever have.
#[derive(Clone, Copy)]
struct FocusHit {
    step: &'static str,
    window: &'static str,
    when: &'static str,
    /// How long before that the user last pressed a key or used the mouse: a
    /// short time suggests that the user chose the window.
    input_age_ms: Option<u32>,
}

/// Shared with the windows of the self test.
#[derive(Default)]
struct FocusLog {
    /// What the self test is doing.
    step: Cell<&'static str>,
    hit: Cell<Option<FocusHit>>,
}

impl FocusLog {
    /// Looks whether `window` has the focus; the first time is kept.
    fn sample(&self, window: &Window, name: &'static str, when: &'static str) {
        if self.hit.get().is_none() && window.is_foreground() {
            self.hit.set(Some(FocusHit {
                step: self.step.get(),
                window: name,
                when,
                input_age_ms: last_input_age_ms(),
            }));
        }
    }

    fn taken(&self) -> bool {
        self.hit.get().is_some()
    }
}

struct App {
    // Declared first: the swap chain must go before its window.
    renderer: Renderer,
    window: Rc<Window>,
    /// For the further windows of the self test.
    class: Class,
    options: RenderOptions,
    scene: Scene,
    pacer: Pacer,
    dpi: u32,
    stamps: Stamps,
    frames: u64,
    focus: Rc<FocusLog>,
    messages: u64,
    idle: Idle,
    bench: Bench,
    paced: Paced,
    done: bool,
}

struct FrameTime {
    build_ms: f64,
    present_ms: f64,
}

enum Turn {
    Quit,
    Draw,
    Wait {
        for_frame: bool,
        timeout: Option<Duration>,
    },
}

fn render_error(error: RenderError) -> String {
    error.to_string()
}

fn sampling<T>(result: windows::core::Result<T>) -> Result<T, String> {
    result.map_err(|e| format!("measuring the process failed: {e}"))
}

impl App {
    fn wants_frame(&self) -> bool {
        if self.done || self.window.is_minimised() {
            return false;
        }
        match self.options.mode {
            RenderMode::Bench { .. } | RenderMode::Paced { .. } => true,
            _ => self.renderer.needs_frame(&self.scene.panes),
        }
    }

    /// Bench mode presents without waiting for anything.
    fn paced_presents(&self) -> bool {
        !matches!(self.options.mode, RenderMode::Bench { .. }) || self.frames == 0
    }

    /// Draws and presents one frame. `None` means the device was lost and has
    /// been rebuilt, so the frame is still to be drawn.
    fn draw(&mut self, sync_interval: u32) -> Result<Option<FrameTime>, String> {
        let start = Instant::now();
        let mut built = start;
        let result = self
            .renderer
            .render(&self.scene.panes, Redraw::Damaged)
            .and_then(|()| {
                built = Instant::now();
                self.renderer.present(&mut self.scene.panes, sync_interval)
            });
        if let Err(error) = result {
            if error.is_device_lost() {
                crate::warn(&error.to_string());
            }
            self.renderer.recover(error).map_err(render_error)?;
            self.pacer.reset();
            return Ok(None);
        }
        let presented = Instant::now();
        self.frames += 1;
        self.window.content_shown();
        self.pacer.presented();
        self.focus.sample(&self.window, "main", "presented");
        Ok(Some(FrameTime {
            build_ms: (built - start).as_secs_f64() * 1000.0,
            present_ms: (presented - built).as_secs_f64() * 1000.0,
        }))
    }

    /// Waits for the swap chain where the message loop cannot.
    fn wait_ready(&mut self) {
        if !self.pacer.ready()
            && let Some(object) = self.renderer.waitable()
            && window::wait_one(object, FRAME_WAIT)
        {
            self.pacer.signalled();
        }
    }

    fn apply_events(&mut self) -> Result<(), String> {
        let window = Rc::clone(&self.window);
        let events = window.events();
        let mut relayout = false;
        if let Some(dpi) = events.dpi.take() {
            self.dpi = dpi;
            if let Err(error) = self.renderer.set_dpi(dpi) {
                self.renderer.recover(error).map_err(render_error)?;
                self.pacer.reset();
            }
            relayout = true;
        }
        // Zero means minimised: keep the old buffers.
        if let Some((width, height)) = events.size.take()
            && width != 0
            && height != 0
            && (width, height) != self.renderer.size()
        {
            if let Err(error) = self.renderer.resize((width, height)) {
                self.renderer.recover(error).map_err(render_error)?;
                self.pacer.reset();
            }
            relayout = true;
        }
        if relayout {
            self.scene
                .layout(self.renderer.size(), self.renderer.metrics());
        }
        // The flip model keeps the last frame for the compositor, so a paint
        // request only matters before the first frame and in modal loops.
        if events.paint.take() && (self.frames == 0 || events.in_modal()) {
            self.renderer.invalidate();
        }
        Ok(())
    }

    /// What happens inside a modal loop of the system. Returns whether a frame
    /// is still wanted.
    fn paint_in_modal_loop(&mut self) -> Result<bool, String> {
        self.apply_events()?;
        if self.wants_frame() {
            self.wait_ready();
            self.draw(1)?;
        }
        Ok(self.wants_frame())
    }

    fn deadline(&self) -> Option<Instant> {
        [self.paced.deadline, self.idle.settle_at, self.idle.end_at]
            .into_iter()
            .flatten()
            .min()
    }

    fn turn(&mut self) -> Result<Turn, String> {
        if self.window.events().close.get() {
            return if self.options.mode == RenderMode::Interactive {
                Ok(Turn::Quit)
            } else {
                Err("the window was closed before the run ended".to_owned())
            };
        }
        self.apply_events()?;
        let now = Instant::now();
        if self.idle.settle_at.is_some_and(|at| now >= at) {
            self.idle.settle_at = None;
            let sample = sampling(process::sample_start())?;
            self.idle.start = Some((sample, self.frames, self.messages));
        }
        if self.idle.end_at.is_some_and(|at| now >= at) {
            self.idle.end_at = None;
            self.finish_idle()?;
        }
        if self.paced.deadline.is_some_and(|at| now >= at) {
            self.paced.deadline = None;
            self.finish_paced()?;
        }
        if self.done {
            return Ok(Turn::Quit);
        }
        let (wanted, paced) = (self.wants_frame(), self.paced_presents());
        Ok(match self.pacer.step(wanted, paced, now) {
            Step::Draw => Turn::Draw,
            Step::Wait { for_frame } => {
                let deadline = self
                    .deadline()
                    .map(|at| at.saturating_duration_since(Instant::now()));
                Turn::Wait {
                    for_frame: for_frame.is_some(),
                    timeout: [deadline, for_frame].into_iter().flatten().min(),
                }
            }
        })
    }

    /// Sleeps until there is something to do.
    fn sleep(&mut self, for_frame: bool, timeout: Option<Duration>) -> Result<(), String> {
        let object = if for_frame {
            self.renderer.waitable()
        } else {
            None
        };
        if window::wait(object, timeout)? {
            self.pacer.signalled();
        }
        Ok(())
    }

    /// Draws the next frame of the current mode and finishes the mode if due.
    fn step(&mut self) -> Result<(), String> {
        match self.options.mode {
            RenderMode::Bench { frames, load } => self.bench_step(frames, load),
            RenderMode::Paced { load, .. } => self.paced_step(load),
            mode => {
                let first = self.frames == 0;
                let Some(time) = self.draw(1)? else {
                    return Ok(());
                };
                if !first {
                    return Ok(());
                }
                match mode {
                    RenderMode::ExitAfterFirstFrame => {
                        self.finish_startup(platform::ticks_now(), &time)?;
                    }
                    RenderMode::RunMs(ms) => {
                        let now = Instant::now();
                        self.idle.settle_at =
                            Some(now + Duration::from_millis(u64::from(IDLE_SETTLE_MS)));
                        self.idle.end_at = Some(now + Duration::from_millis(u64::from(ms)));
                    }
                    RenderMode::Interactive => self.capture_after_first_frame()?,
                    _ => {}
                }
                Ok(())
            }
        }
    }

    /// An interactive run captures once the put-off glyphs are there too.
    fn capture_after_first_frame(&mut self) -> Result<(), String> {
        if self.options.capture.is_some() {
            self.wait_ready();
            self.draw(1)?;
            self.capture()?;
        }
        Ok(())
    }

    fn bench_step(&mut self, frames: u32, load: Load) -> Result<(), String> {
        let warmup = u64::from(BENCH_WARMUP);
        if self.frames > 0 {
            self.scene.advance(load, self.frames);
        }
        if self.frames == warmup {
            self.bench.start = Some(sampling(process::sample_start())?);
        }
        let Some(time) = self.draw(0)? else {
            return Ok(());
        };
        if self.frames <= warmup {
            return Ok(());
        }
        self.bench.build_ms.push(time.build_ms);
        self.bench.present_ms.push(time.present_ms);
        self.bench.frames += 1;
        if self.bench.frames < frames {
            return Ok(());
        }
        let end = sampling(process::sample_end())?;
        let start = self
            .bench
            .start
            .take()
            .ok_or("the bench ended without a start sample")?;
        let usage = start.until(&end);
        let count = f64::from(frames);
        let mut json = self.header("bench")?;
        json.text("load", load.name())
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
            let matches = selftest::verify_partial(self)?;
            json.raw("partial_matches_full", matches);
        }
        self.finish_json(json)?;
        self.capture()?;
        self.done = true;
        Ok(())
    }

    fn paced_step(&mut self, load: Load) -> Result<(), String> {
        if self.frames > 0 {
            self.scene.advance(load, self.frames);
        }
        let Some(time) = self.draw(1)? else {
            return Ok(());
        };
        let now = Instant::now();
        let first = *self.paced.first_frame.get_or_insert(now);
        if self.paced.start.is_some() {
            self.paced.build_ms.push(time.build_ms);
            self.paced.present_ms.push(time.present_ms);
        } else if now.duration_since(first) >= PACED_SETTLE {
            let RenderMode::Paced { ms, .. } = self.options.mode else {
                return Ok(());
            };
            let sample = sampling(process::sample_start())?;
            self.paced.start = Some((sample, self.frames));
            self.paced.deadline = Some(Instant::now() + Duration::from_millis(u64::from(ms)));
        }
        Ok(())
    }

    fn finish_paced(&mut self) -> Result<(), String> {
        let RenderMode::Paced { load, .. } = self.options.mode else {
            return Ok(());
        };
        let end = sampling(process::sample_end())?;
        let Some((start, first_frame)) = self.paced.start.take() else {
            return Ok(());
        };
        let usage = start.until(&end);
        let frames = self.frames - first_frame;
        let percent = |ms: f64| 100.0 * ms / usage.wall_ms;
        let mut json = self.header("paced")?;
        json.text("load", load.name())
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
            let matches = selftest::verify_partial(self)?;
            json.raw("partial_matches_full", matches);
        }
        self.finish_json(json)?;
        self.capture()?;
        self.done = true;
        Ok(())
    }

    fn finish_idle(&mut self) -> Result<(), String> {
        let end = sampling(process::sample_end())?;
        let Some((start, frames, messages)) = self.idle.start.take() else {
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

    /// Prints the startup line. Colour glyphs left out of the first frame are
    /// drawn first, so both moments are reported.
    fn finish_startup(&mut self, presented: u64, frame: &FrameTime) -> Result<(), String> {
        let mut complete = presented;
        if self.renderer.needs_frame(&self.scene.panes) {
            self.wait_ready();
            if self.draw(1)?.is_some() {
                complete = platform::ticks_now();
            }
        }
        let cpu_ms = sampling(process::times())?.cpu_ms;
        let stamps = &self.stamps;
        let glyphs = self.renderer.stats();
        let ms = |at: u64| at.saturating_sub(stamps.created) as f64 / 10_000.0;
        let mut json = self.header("startup")?;
        json.ms("created_ms", 0.0)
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
            .ms("complete_present_ms", ms(complete))
            .ms("first_frame_build_ms", frame.build_ms)
            .ms("first_frame_present_ms", frame.present_ms)
            .ms("fallback_lookup_ms", glyphs.fallback_ms)
            .ms("rasterize_ms", glyphs.rasterize_ms)
            .ms("color_draw_ms", glyphs.color_ms)
            .ms("d2d_init_ms", glyphs.d2d_init_ms)
            .raw("deferred_color_glyphs", glyphs.deferred_color)
            .ms("cpu_ms", cpu_ms);
        self.finish_json(json)?;
        self.capture()?;
        self.done = true;
        Ok(())
    }

    /// The fields every line starts with.
    fn header(&self, kind: &str) -> Result<Json, String> {
        let (device, level, adapter, fallback) = self
            .renderer
            .device()
            .ok_or("there is no graphics device")?;
        let (cols, rows) = self
            .scene
            .panes
            .first()
            .map_or((0, 0), |pane| (pane.cols(), pane.rows()));
        let (width, height) = self.renderer.size();
        let cell = self.renderer.metrics();
        let mut json = Json::default();
        json.text("kind", kind)
            .text("device", device.name())
            .raw("lean", lean(device))
            .raw("parallel", true)
            .text("blend", "single")
            .text("adapter", adapter)
            .text("feature_level", &format!("0x{level:x}"))
            .raw("cols", cols)
            .raw("rows", rows)
            .raw("width", width)
            .raw("height", height)
            .raw("dpi", self.dpi)
            .raw("cell_width", cell.width)
            .raw("cell_height", cell.height)
            .text("font", self.renderer.font_family())
            .raw("panes", self.scene.panes.len())
            .raw("fallback", fallback.is_some());
        Ok(json)
    }

    /// Adds the fields every line ends with and prints it.
    fn finish_json(&self, mut json: Json) -> Result<(), String> {
        let memory = sampling(process::memory())?;
        let threads = sampling(process::thread_count())?;
        let stats = self.renderer.stats();
        let edge = u64::from(self.renderer.atlas_size());
        json.raw("threads", threads)
            .raw("private_bytes", memory.private_bytes)
            .raw("working_set", memory.working_set)
            .raw("peak_working_set", memory.peak_working_set)
            .raw("atlas_bytes", edge * edge * 4)
            .raw("atlas_glyphs", self.renderer.atlas_glyphs())
            .raw("rasterized", stats.rasterized)
            .raw("fallback_glyphs", stats.fallback)
            .raw("color_glyphs", stats.color)
            .raw("missing_glyphs", stats.missing)
            .raw("clipped_glyphs", stats.clipped)
            .raw("atlas_growths", stats.atlas_growths)
            .raw("atlas_resets", stats.atlas_resets)
            .raw("atlas_overflows", stats.overflowed)
            .raw("device_rebuilds", self.renderer.rebuilds())
            .raw("took_focus", self.focus.taken());
        if let Some(hit) = self.focus.hit.get() {
            let age = hit.input_age_ms.map(|age| age.to_string());
            let mut at = Json::default();
            at.text("step", hit.step)
                .text("window", hit.window)
                .text("when", hit.when)
                .raw("input_age_ms", age.as_deref().unwrap_or("null"));
            json.raw("focus_hit", at.finish());
        }
        print_line(&json.finish())
    }

    /// Writes a complete redraw of the current content to the `--capture` path.
    fn capture(&mut self) -> Result<(), String> {
        let Some(path) = self.options.capture.clone() else {
            return Ok(());
        };
        self.renderer
            .render(&self.scene.panes, Redraw::All)
            .map_err(render_error)?;
        let image = self.renderer.read_back().map_err(render_error)?;
        write_png(&path, image.width, image.height, &image.pixels)
    }
}

fn summary(samples: &mut [f64]) -> Result<String, String> {
    Summary::of(samples)
        .map(|summary| summary.json())
        .ok_or_else(|| "no samples".to_owned())
}

fn write_png(path: &Path, width: u32, height: u32, pixels: &[u8]) -> Result<(), String> {
    let png = png::encode_bgra(width, height, pixels).ok_or("nothing to capture")?;
    let failed = |e: std::io::Error| format!("writing {}: {e}", path.display());
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(failed)?;
    }
    std::fs::write(path, png).map_err(failed)
}

/// The runs of underlined cells on a screen, each as `row:first-last`.
fn underlined(screen: &Screen) -> Vec<String> {
    let frame = screen.frame();
    let mut runs = Vec::new();
    for (number, row) in (0..frame.rows()).filter_map(|row| Some((row, frame.row(row)?))) {
        let mut first = None;
        // One cell past the last, which ends a run at the edge.
        let cells = row.cells().iter().map(Some).chain([None]);
        for (col, cell) in cells.enumerate() {
            let line = cell.is_some_and(|cell| cell.flags.contains(CellFlags::UNDERLINE));
            match (first, line) {
                (None, true) => first = Some(col),
                (Some(from), false) => {
                    runs.push(format!("{number}:{from}-{}", col - 1));
                    first = None;
                }
                _ => {}
            }
        }
    }
    runs
}

/// `println!` would panic on a closed pipe.
fn print_line(line: &str) -> Result<(), String> {
    writeln!(std::io::stdout(), "{line}").map_err(|e| format!("writing to stdout failed: {e}"))
}

/// Creates the window and everything needed to draw into it, timing each step.
fn set_up(options: RenderOptions, entry: Entry) -> Result<App, String> {
    let mut stamps = Stamps {
        created: sampling(process::times())?.created,
        main: entry.main,
        aware: entry.aware,
        ..Stamps::default()
    };
    // The device needs no window, so both are made at once.
    let device_thread = DeviceThread::spawn(options.device)?;

    let class = Class::register()?;
    stamps.class = platform::ticks_now();
    let window_options = WindowOptions {
        activate: false,
        oversize: true,
    };
    let window = Rc::new(Window::create(&class, window_options)?);
    stamps.window = platform::ticks_now();
    stamps.nccreate = window.events().nccreate.get();
    stamps.wm_create = window.events().create.get();

    let dpi = window.dpi()?;
    let fonts =
        Fonts::new(FontKey::new(dpi)).map_err(|e| format!("setting up DirectWrite failed: {e}"))?;
    stamps.dwrite = platform::ticks_now();

    let grid = match options.mode {
        RenderMode::Bench { .. } | RenderMode::Paced { .. } => LOAD_GRID,
        _ => NORMAL_GRID,
    };
    let (width, height) = fonts.cell.client_size(grid.0, grid.1);
    window.set_client_size(width, height)?;
    window.show();
    stamps.shown = platform::ticks_now();
    let size = window.client_size()?;

    let device = device_thread.join()?;
    stamps.device = platform::ticks_now();
    stamps.create_start = device.started;
    stamps.create_end = device.finished;
    if let Some(reason) = &device.fallback {
        crate::warn(&format!("using the WARP device instead: {reason}"));
    }
    // Only the bench wants presents that nothing holds back.
    let tearing = matches!(options.mode, RenderMode::Bench { .. });
    let (renderer, times) =
        Renderer::new(device, window.hwnd(), size, fonts, tearing).map_err(render_error)?;
    stamps.swapchain = times.swapchain;
    stamps.shaders = times.shaders;
    stamps.atlas = times.atlas;

    // The resize message of set_client_size is already reflected.
    window.events().size.set(None);
    let mut scene = Scene::new(options.panes);
    scene.layout(renderer.size(), renderer.metrics());

    let samples = match options.mode {
        RenderMode::Bench { frames, .. } => frames as usize,
        // Ten minutes at 165 Hz; longer runs grow the vectors.
        RenderMode::Paced { ms, .. } => (ms as usize / 6).min(100_000),
        _ => 0,
    };
    let buffer = || Vec::with_capacity(samples);
    Ok(App {
        renderer,
        window,
        class,
        scene,
        pacer: Pacer::default(),
        dpi,
        stamps,
        frames: 0,
        focus: Rc::default(),
        messages: 0,
        idle: Idle::default(),
        bench: Bench {
            build_ms: buffer(),
            present_ms: buffer(),
            ..Bench::default()
        },
        paced: Paced {
            build_ms: buffer(),
            present_ms: buffer(),
            ..Paced::default()
        },
        done: false,
        options,
    })
}

/// Runs `action` on the app. The borrow ends with the call, so that messages
/// can be dispatched afterwards.
fn with_app<T>(
    app: &RefCell<App>,
    action: impl FnOnce(&mut App) -> Result<T, String>,
) -> Result<T, String> {
    let mut app = app
        .try_borrow_mut()
        .map_err(|_| "the application state is busy".to_owned())?;
    action(&mut app)
}

/// Handles the queued messages and what they report.
fn pump(app: &RefCell<App>, window: &Window) -> Result<(), String> {
    let mut messages = 0;
    let open = window::pump(&mut messages);
    if let Some(failure) = window.events().take_failure() {
        return Err(failure);
    }
    if !open {
        return Err("the window was closed before the run ended".to_owned());
    }
    with_app(app, |app| {
        app.messages += messages;
        Ok(())
    })
}

fn message_loop(app: &RefCell<App>, window: &Window) -> Result<(), String> {
    loop {
        pump(app, window)?;
        match with_app(app, App::turn)? {
            Turn::Quit => return Ok(()),
            Turn::Draw => with_app(app, App::step)?,
            // Nothing is dispatched during the wait, so the borrow is safe.
            Turn::Wait { for_frame, timeout } => {
                with_app(app, |app| app.sleep(for_frame, timeout))?;
            }
        }
    }
}

pub use args::{run_args, run_detach_test, run_sleep};
pub use emit::run as run_emit;
pub use far_end::{Args as FarEndArgs, parse as parse_far_end, run as run_far_end};
pub use grid::run as run_grid;
pub use pane::run as run_pane;
pub use workspace::run as run_workspace;

pub fn run(options: RenderOptions, entry: Entry) -> Result<(), String> {
    let mode = options.mode;
    let app = set_up(options, entry)?;
    let window = Rc::clone(&app.window);
    let app = Rc::new(RefCell::new(app));
    let weak = Rc::downgrade(&app);
    window.set_modal_handler(Box::new(move || {
        let Some(app) = weak.upgrade() else {
            return false;
        };
        let Ok(mut app) = app.try_borrow_mut() else {
            return false;
        };
        app.paint_in_modal_loop().unwrap_or_else(|error| {
            app.window.events().fail(error);
            false
        })
    }));

    let result = match mode {
        RenderMode::SelfTest => selftest::run(&app, &window),
        _ => message_loop(&app, &window),
    };
    // The swap chain goes before its window.
    drop(app);
    drop(window);
    result
}
