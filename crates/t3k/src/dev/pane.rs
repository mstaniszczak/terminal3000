//! `dev pane`: the real window with one shell, driven by the program, and a
//! report of what the screen held at the end. The window never takes the
//! keyboard focus.

use std::fs::File;
use std::io::Read;
use std::os::windows::io::{AsHandle, OwnedHandle};
use std::rc::Rc;
use std::time::{Duration, Instant};

use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::{PaneState, ShellCommand};

use super::script::{self, Step};
use super::workspace::cursor_name;
use super::{print_line, render_error, report::Json, sampling, underlined, write_png};
use crate::app::preferences::{Editor, Preferences};
use crate::app::{self, App, ClipboardChoice, Serve, Settings, Tick};
use crate::cli::PaneOptions;
use crate::frame::recovery::DeviceKind;
use crate::platform::process::{self, Sample};
use crate::platform::window::{self, Window};

/// The shell counts as started once its screen has been still for this long.
const QUIET: Duration = Duration::from_millis(700);
/// How often the start is checked for.
const POLL: Duration = Duration::from_millis(100);
/// A shell that never settles is typed into anyway after this long.
const START_LIMIT: Duration = Duration::from_secs(15);
/// The settled interval starts this long after the last thing that was done.
const SETTLE: Duration = Duration::from_secs(1);
/// Pause between two steps of the script, so that each is handled on its own.
const STEP_GAP: Duration = Duration::from_millis(50);
/// Largest file read for `--clipboard-file`; above the limit of a paste, so
/// that its refusal can be seen.
const MAX_CLIPBOARD_FILE: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy)]
enum Phase {
    Starting,
    Resized,
    /// The given step of the script is next, not before the given time.
    Playing(usize, Instant),
    /// Everything was done at the given time.
    Watching(Instant),
}

/// The measurement of `--until`.
struct Found {
    ms: f64,
    frames: u64,
    cpu_ms: f64,
    ui_cpu_ms: f64,
}

struct Script<'a> {
    options: &'a PaneOptions,
    window: Rc<Window>,
    phase: Phase,
    started: Instant,
    start: Sample,
    /// The sample and frame count at which the settled interval began.
    settled: Option<(Sample, u64)>,
    typed: Option<(Sample, u64)>,
    checked_frames: u64,
    found: Option<Found>,
    /// Frames drawn while behaving like a modal loop.
    modal: Option<u64>,
    modal_frames: Option<u64>,
    child: Option<OwnedHandle>,
    steps: Vec<Step>,
    /// The view at each `snap` of the script, as JSON.
    snaps: Vec<String>,
}

impl Script<'_> {
    fn ready(&self, app: &App, now: Instant) -> bool {
        let over = now >= self.started + START_LIMIT;
        match app.state() {
            PaneState::Exited(_) | PaneState::Dead(_) => true,
            PaneState::Starting => over,
            PaneState::Running => {
                over || app
                    .counters
                    .last_output
                    .is_some_and(|at| now.saturating_duration_since(at) >= QUIET)
                    && app.screen().lines().iter().any(|line| !line.is_empty())
            }
        }
    }

    /// Types `--type` and returns the phase that follows.
    fn type_text(&mut self, app: &App, now: Instant) -> Result<Phase, String> {
        if self.options.type_text.is_some() || !self.steps.is_empty() {
            self.typed = Some((sampling(process::sample_start())?, app.counters.frames));
        }
        if let Some(text) = &self.options.type_text {
            for unit in text.encode_utf16() {
                self.window.post_char(unit)?;
            }
        }
        Ok(if self.steps.is_empty() {
            Phase::Watching(now)
        } else {
            Phase::Playing(0, now + STEP_GAP)
        })
    }

    /// Does one step of the script and returns how long to wait after it.
    fn play(&mut self, step: usize, app: &mut App) -> Result<Duration, String> {
        match self.steps.get(step) {
            Some(Step::Keys(events)) => {
                for event in events {
                    self.window.inject(event.clone());
                }
            }
            Some(Step::Mouse(pointers)) => {
                let cell = app.cell();
                for pointer in pointers {
                    self.window.inject(pointer.event(cell.width, cell.height));
                }
            }
            Some(Step::Post {
                vk,
                extended,
                system,
            }) => self.window.post_key(*vk, *extended, *system)?,
            Some(Step::Wait(ms)) => return Ok(Duration::from_millis(u64::from(*ms))),
            Some(Step::Pane(_)) => return Err("--keys: 'pane:' is for dev grid".to_owned()),
            Some(Step::Focus(focused)) => self.window.events().focus.set(Some(*focused)),
            Some(Step::Snap) => {
                let mut part = Json::default();
                view_fields(&mut part, app);
                let lines = app.screen().lines();
                part.raw("frames", app.counters.frames)
                    .list("lines", lines.iter().map(String::as_str));
                self.snaps.push(part.finish());
                return Ok(Duration::ZERO);
            }
            None => {}
        }
        Ok(STEP_GAP)
    }

    fn look_for_text(&mut self, app: &App) -> Result<(), String> {
        let Some(until) = &self.options.until else {
            return Ok(());
        };
        let Some((from, frames)) = &self.typed else {
            return Ok(());
        };
        if self.found.is_some() || app.counters.frames == self.checked_frames {
            return Ok(());
        }
        self.checked_frames = app.counters.frames;
        if app.screen().lines().iter().any(|line| line.contains(until)) {
            let usage = from.until(&sampling(process::sample_end())?);
            self.found = Some(Found {
                ms: usage.wall_ms,
                frames: app.counters.frames - frames,
                cpu_ms: usage.process.ms,
                ui_cpu_ms: usage.ui.ms,
            });
        }
        Ok(())
    }

    fn tick(&mut self, app: &mut App) -> Result<Tick, String> {
        let now = Instant::now();
        let end = self.started + Duration::from_millis(u64::from(self.options.run_ms));
        if self.child.is_none() {
            self.child = app.child_pid().and_then(process::open_to_wait);
        }
        self.look_for_text(app)?;
        if now >= end {
            return Ok(Tick::Stop);
        }
        let next = match self.phase {
            Phase::Starting if self.ready(app, now) => {
                if let Some((cols, rows)) = self.options.resize {
                    let (width, height) = app.cell().client_size(u32::from(cols), u32::from(rows));
                    self.window.set_client_size(width, height)?;
                    self.phase = Phase::Resized;
                    self.started = self
                        .started
                        .max(now.checked_sub(START_LIMIT).unwrap_or(now));
                } else {
                    self.phase = self.type_text(app, now)?;
                }
                now
            }
            Phase::Starting => now + POLL,
            Phase::Resized if self.ready(app, now) => {
                self.phase = self.type_text(app, now)?;
                now
            }
            Phase::Resized => now + POLL,
            Phase::Playing(step, due) if now >= due => {
                if step < self.steps.len() {
                    let waits = |step: &Step| matches!(step, Step::Wait(_));
                    if !waits(&self.steps[step]) && self.steps[..step].iter().all(waits) {
                        // From the first step that does something: how long
                        // input can wait, not how long the start took.
                        app.counters.longest_busy = Duration::ZERO;
                    }
                    let next = now + self.play(step, app)?;
                    self.phase = Phase::Playing(step + 1, next);
                    next
                } else {
                    self.phase = Phase::Watching(now);
                    now
                }
            }
            Phase::Playing(_, due) => due,
            Phase::Watching(since) => {
                if let Some(ms) = self.options.modal_ms
                    && self.modal.is_none()
                {
                    self.modal = Some(app.counters.frames);
                    return Ok(Tick::Modal(Duration::from_millis(u64::from(ms))));
                }
                if let Some(before) = self.modal
                    && self.modal_frames.is_none()
                {
                    self.modal_frames = Some(app.counters.frames - before);
                }
                if self.settled.is_some() {
                    end
                } else if now >= since + SETTLE {
                    self.settled = Some((sampling(process::sample_start())?, app.counters.frames));
                    end
                } else {
                    since + SETTLE
                }
            }
        };
        Ok(Tick::Continue(Some(next.min(end))))
    }
}

/// The text a paste of this run takes.
fn clipboard(options: &PaneOptions) -> Result<Option<String>, String> {
    if let Some(path) = &options.clipboard_file {
        let failed = |why: String| format!("--clipboard-file {}: {why}", path.display());
        let file = File::open(path).map_err(|e| failed(e.to_string()))?;
        let mut text = String::new();
        let read = file
            .take(MAX_CLIPBOARD_FILE + 1)
            .read_to_string(&mut text)
            .map_err(|e| failed(e.to_string()))?;
        if read as u64 > MAX_CLIPBOARD_FILE {
            return Err(failed(format!("larger than {MAX_CLIPBOARD_FILE} bytes")));
        }
        return Ok(Some(text));
    }
    Ok(options.clipboard_text.as_deref().map(script::unescape))
}

/// Adds where the view is and what the input left behind.
fn view_fields(json: &mut Json, app: &App) {
    let view = app.view_state();
    let optional = |json: &mut Json, key: &str, value: Option<&str>| {
        match value {
            Some(value) => json.text(key, value),
            None => json.raw(key, "null"),
        };
    };
    json.raw("display_offset", view.display_offset)
        .raw("history", view.history)
        .text("cursor", cursor_name(app.cursor()));
    // What Ctrl underlines, the cells that are drawn underlined, and what
    // clicks would have opened.
    optional(
        json,
        "link",
        app.hovered_link().map(|link| link.address.as_str()),
    );
    let cells = underlined(app.screen());
    json.list("underlined", cells.iter().map(String::as_str))
        .list("opened", app.opened_links().iter().map(String::as_str));
    optional(json, "selection", view.selection.as_deref());
    optional(json, "copied", view.copied.as_deref());
    optional(json, "prompt", view.prompt.as_deref());
    optional(json, "overlay", app.screen().overlay());
    let modes = [
        (TermMode::BRACKETED_PASTE, "bracketed_paste"),
        (TermMode::APP_CURSOR, "app_cursor"),
        (TermMode::MOUSE_REPORT_CLICK, "mouse_click"),
        (TermMode::MOUSE_DRAG, "mouse_drag"),
        (TermMode::MOUSE_MOTION, "mouse_motion"),
        (TermMode::SGR_MOUSE, "sgr_mouse"),
        (TermMode::ALT_SCREEN, "alt_screen"),
        (TermMode::FOCUS_IN_OUT, "focus_events"),
    ];
    json.list(
        "modes",
        modes
            .into_iter()
            .filter(|(mode, _)| view.mode.contains(*mode))
            .map(|(_, name)| name),
    )
    .raw("scrolling_timer", view.scrolling_timer);
    if let Some(trace) = app.trace() {
        json.raw("input_bytes", trace.total())
            .text("input_hex", &trace.head_hex())
            .text("input_tail_hex", &trace.tail_hex());
    }
}

pub fn run(options: PaneOptions) -> Result<(), String> {
    let steps = match &options.keys {
        Some(keys) => script::parse(keys)?,
        None => Vec::new(),
    };
    let settings = Settings {
        shells: vec![ShellCommand::new(
            options.shell.clone(),
            options.args.clone(),
        )],
        cells: app::START_GRID,
        device: options.device,
        activate: false,
        clipboard: ClipboardChoice::Private(clipboard(&options)?),
        trace_input: options.trace_input,
        serve: Serve::Nobody,
        // Built in: a developer command reads no file and starts no editor.
        preferences: Preferences::built_in(
            Editor::Recorded(Vec::new()),
            &crate::platform::system_directory()?,
        ),
    };
    let start = sampling(process::sample_start())?;
    let started = Instant::now();
    let app = app::start(settings)?;
    let window = app::with_app(&app, |app| app.window())?;
    let mut script = Script {
        options: &options,
        window,
        phase: Phase::Starting,
        started,
        start,
        settled: None,
        typed: None,
        checked_frames: 0,
        found: None,
        modal: None,
        modal_frames: None,
        child: None,
        steps,
        snaps: Vec::new(),
    };
    let result = app::message_loop(&app, |app| script.tick(app));
    // The pane is closed on every way out.
    let reported = app::with_app(&app, |app| report(app, &mut script));
    let closing = Instant::now();
    let closed = app::with_app(&app, App::close);
    let close_ms = closing.elapsed().as_secs_f64() * 1000.0;
    let child_exited = script
        .child
        .as_ref()
        .map(|child| window::wait_one(child.as_handle(), Duration::from_secs(2)));
    drop(app);
    result?;
    let mut json = reported??;
    json.raw("closed_in_time", closed?)
        .ms("close_ms", close_ms)
        .raw(
            "child_exited_after_close",
            child_exited.map_or_else(|| "null".to_owned(), |exited| exited.to_string()),
        );
    print_line(&json.finish())
}

/// Everything about the run that has to be read before the pane is closed.
fn report(app: &mut App, script: &mut Script<'_>) -> Result<Json, String> {
    let now = Instant::now();
    let end = sampling(process::sample_end())?;
    let usage = script.start.until(&end);
    let memory = sampling(process::memory())?;
    let threads = sampling(process::thread_count())?;
    let frames_last_second = app.counters.frames_in_last_second(now);
    let took_focus = app.counters.took_focus || script.window.is_foreground();
    let options = script.options;

    let mut json = Json::default();
    json.text("kind", "pane").text(
        "device",
        match options.device {
            DeviceKind::Hardware => "hardware",
            DeviceKind::Warp => "warp",
        },
    );
    match app.state() {
        PaneState::Starting => json.text("state", "starting"),
        PaneState::Running => json.text("state", "running"),
        PaneState::Exited(code) => json.text("state", "exited").raw(
            "exit_code",
            code.map_or_else(|| "null".to_owned(), |code| code.to_string()),
        ),
        PaneState::Dead(reason) => json.text("state", "dead").text("reason", reason),
    };
    let (cols, rows) = (app.screen().frame().cols(), app.screen().frame().rows());
    let lines = app.screen().lines();
    json.raw("cols", cols)
        .raw("rows", rows)
        .text("title", app.title())
        .list("lines", lines.iter().map(String::as_str))
        .raw("frames_total", app.counters.frames)
        .raw("frames_last_second", frames_last_second)
        .raw("window_messages", app.counters.messages)
        .ms("wall_ms", usage.wall_ms)
        .ms("cpu_ms", usage.process.ms)
        .ms("ui_cpu_ms", usage.ui.ms);
    if let Some((from, frames)) = &script.settled {
        let settled = from.until(&end);
        let mut part = Json::default();
        part.ms("wall_ms", settled.wall_ms)
            .raw("frames", app.counters.frames - frames)
            .ms("cpu_ms", settled.process.ms)
            .raw("cpu_cycles", settled.process.cycles)
            .ms("ui_cpu_ms", settled.ui.ms)
            .raw("ui_cycles", settled.ui.cycles)
            .raw("other_threads", settled.other_threads)
            .raw("busy_other_threads", settled.busy_threads);
        json.raw("settled", part.finish());
    }
    if options.until.is_some() {
        match &script.found {
            Some(found) => {
                let mut part = Json::default();
                part.ms("ms", found.ms)
                    .raw("frames", found.frames)
                    .ms("cpu_ms", found.cpu_ms)
                    .ms("ui_cpu_ms", found.ui_cpu_ms);
                json.raw("until", part.finish())
            }
            None => json.raw("until", "null"),
        };
    }
    if let Some(frames) = script.modal_frames {
        let mut part = Json::default();
        part.raw("frames", frames)
            .raw("timer_running_after", script.window.modal_timer_running());
        json.raw("modal", part.finish());
    }
    view_fields(&mut json, app);
    json.ms(
        "longest_busy_ms",
        app.counters.longest_busy.as_secs_f64() * 1000.0,
    );
    if !script.snaps.is_empty() {
        json.raw("snaps", format_args!("[{}]", script.snaps.join(",")));
    }
    json.raw("private_bytes", memory.private_bytes)
        .raw("working_set", memory.working_set)
        .raw("threads", threads)
        .raw("took_focus", took_focus);
    if let Some(path) = &options.capture {
        let image = app.capture().map_err(render_error)?;
        write_png(path, image.width, image.height, &image.pixels)?;
    }
    Ok(json)
}
