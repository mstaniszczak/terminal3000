//! `dev grid`: several panes in one window. Without a measurement option it is
//! an ordinary window. With one, the window never takes the keyboard focus,
//! the program drives it, prints one line of JSON and ends.
//!
//! A measurement fails, after printing its line, when a pane was not running at
//! its start or end, and for `--idle-ms`, `--load` and `--latency` also when
//! the window was covered: the numbers would be those of less work. A script
//! only reports both, as a pane may end there on purpose.
//!
//! The CPU time and cycles are those of this process: the shells and the
//! console hosts of the panes are processes of their own and not counted.

use std::cell::RefCell;
use std::os::windows::io::{AsHandle, OwnedHandle};
use std::rc::Rc;
use std::time::{Duration, Instant};

use t3k_core::{PaneState, ShellCommand};

use super::emit::{self, FLOOD_LINE_BYTES};
use super::latency::{Gaps, Injector, Moments, PARTS, Typist};
use super::script::{self, Step};
use super::{print_line, render_error, report::Json, sampling, summary, write_png};
use crate::app::event::InputEvent;
use crate::app::preferences::{Editor, Preferences};
use crate::app::{self, App, ClipboardChoice, Serve, Settings, Tick, Watch};
use crate::cli::{GridMode, GridOptions};
use crate::platform;
use crate::platform::process::{self, Sample, Usage};
use crate::platform::window::{self, Window};

/// A pane whose program prints once counts as started after this long without
/// output.
pub(super) const QUIET: Duration = Duration::from_millis(700);
pub(super) const POLL: Duration = Duration::from_millis(50);
/// A measurement starts after this long whether or not every pane is ready;
/// the report says which it was.
pub(super) const START_LIMIT: Duration = Duration::from_secs(30);
/// From the last pane becoming ready to the start of the measurement.
pub(super) const SETTLE: Duration = Duration::from_secs(1);
/// The same under load, long enough for the first bursts to fill the atlas.
pub(super) const LOAD_SETTLE: Duration = Duration::from_secs(3);
/// Pause between two steps of a script.
pub(super) const STEP_GAP: Duration = Duration::from_millis(50);
/// A key whose echo is not on screen after this long is counted as missing.
const KEY_LIMIT: Duration = Duration::from_secs(2);
/// Longest wait for the processes of the panes after closing.
pub(super) const CHILD_WAIT: Duration = Duration::from_secs(5);
/// `dev emit lines` waits this long before printing, so that the memory of
/// empty panes can be read, and stays this long afterwards.
const FILL_DELAY_MS: u32 = 5000;
const FILL_HOLD_MS: u32 = 600_000;
const FILL_LIMIT: Duration = Duration::from_secs(180);
/// Lines printed beyond the history limit, so that every history is full.
const FILL_MARGIN: usize = 200;
/// The agent outlives the measurement by at least this, whatever the start took.
pub(super) const AGENT_MARGIN_S: u32 = 45;
/// Far more than any latency run lasts.
pub(super) const FLOOD_BYTES: u64 = 1_000_000_000_000;

/// The pane the latency probe types into, and the one that floods.
const ECHO_PANE: usize = 1;
const FLOOD_PANE: usize = 0;

/// What the program of a pane has to show before it counts as ready.
#[derive(Debug, Clone, Copy)]
enum Expect {
    /// Something, and then nothing more for a while.
    Quiet,
    /// Something: it never stops printing.
    Streaming,
    /// This text, and then nothing more for a while.
    Marker(&'static str),
}

/// The moment a measured interval begins or ends.
struct Mark {
    sample: Sample,
    frames: u64,
    messages: u64,
    occluded: u64,
    /// Copies of each pane that changed the screen.
    changes: Vec<u64>,
}

struct Pending {
    /// When the latest moment the key can have been posted passes.
    limit: Instant,
    posted: Option<Instant>,
}

/// The keys of a latency run and the moments of those that were shown.
pub(super) struct Keys {
    injector: Injector,
    typist: Typist,
    gaps: Gaps,
    total: u32,
    sent: u32,
    pending: Option<Pending>,
    moments: Vec<Moments>,
    /// The number of the line of the flood at the start.
    pub(super) flood: Option<u64>,
}

impl Keys {
    pub(super) fn new(window: &Window, total: u32, flood: Option<u64>) -> Result<Self, String> {
        Ok(Self {
            injector: Injector::new(window.waker())?,
            typist: Typist::default(),
            gaps: Gaps::default(),
            total,
            sent: 0,
            pending: None,
            moments: Vec::with_capacity(total as usize),
            flood,
        })
    }
}

enum Phase {
    Starting,
    Settling(Instant),
    Idle(Instant),
    Load(Instant),
    Keys(Box<Keys>),
    /// Waiting for every pane to have printed, at most until the given time.
    Filling(Instant),
    /// The given step of the script is next, not before the given time.
    Playing(usize, Instant),
    /// The script is done; the run ends at the given time.
    Watching,
    Done,
}

struct Driver<'a> {
    options: &'a GridOptions,
    window: Rc<Window>,
    phase: Phase,
    started: Instant,
    /// Whether every pane was ready before [`START_LIMIT`].
    ready_in_time: bool,
    start: Option<Mark>,
    end: Option<Mark>,
    /// Results of the mode, added to the report.
    results: Vec<(&'static str, String)>,
    /// Memory of the process before the panes printed, and whether none had.
    baseline: Option<(usize, bool)>,
    steps: Vec<Step>,
    /// The pane whose cells the mouse steps of the script mean.
    pointer_pane: usize,
    /// [`Mark::changes`] at the start, for the snapshots.
    base_changes: Vec<u64>,
    snaps: Vec<String>,
    /// Panes that were not running at the start or end of the measured
    /// interval, with the state they were first seen in.
    stopped: Vec<(usize, String)>,
    /// Whether the window was covered at the start or end of it.
    covered: bool,
    /// Why the numbers cannot be used, if they cannot.
    refusal: Option<String>,
}

/// Adds the panes that are not running to `stopped`, each once.
pub(super) fn note_stopped(
    stopped: &mut Vec<(usize, String)>,
    states: impl IntoIterator<Item = Option<PaneState>>,
) {
    for (pane, state) in states.into_iter().enumerate() {
        if state != Some(PaneState::Running) && stopped.iter().all(|(at, _)| *at != pane) {
            let name = state.map_or_else(|| "gone".to_owned(), |state| state_name(&state));
            stopped.push((pane, name));
        }
    }
}

/// Why a measurement of this mode fails, if it does.
fn refusal(
    mode: &GridMode,
    stopped: &[(usize, String)],
    occluded: u64,
    covered: bool,
) -> Option<String> {
    let (needs_panes, needs_screen) = match mode {
        GridMode::Interactive | GridMode::Script { .. } => (false, false),
        GridMode::FillScrollback => (true, false),
        GridMode::Idle { .. } | GridMode::Load { .. } | GridMode::Latency { .. } => (true, true),
    };
    why_refused(needs_panes, needs_screen, stopped, occluded, covered)
}

/// Why the numbers of a measurement that needs its panes running, or its window
/// seen, cannot be used, if they cannot.
pub(super) fn why_refused(
    needs_panes: bool,
    needs_screen: bool,
    stopped: &[(usize, String)],
    occluded: u64,
    covered: bool,
) -> Option<String> {
    if needs_panes && !stopped.is_empty() {
        let panes: Vec<String> = stopped
            .iter()
            .map(|(pane, state)| format!("pane {pane} is {state}"))
            .collect();
        return Some(format!(
            "the measurement is not valid: not all panes were running ({})",
            panes.join(", ")
        ));
    }
    (needs_screen && (occluded > 0 || covered)).then(|| {
        format!(
            "the measurement is not valid: the window was covered ({occluded} presents showed \
             nothing)"
        )
    })
}

pub(super) fn state_name(state: &PaneState) -> String {
    match state {
        PaneState::Starting => "starting".to_owned(),
        PaneState::Running => "running".to_owned(),
        PaneState::Exited(Some(code)) => format!("exited {code}"),
        PaneState::Exited(None) => "exited".to_owned(),
        PaneState::Dead(reason) => format!("dead: {reason}"),
    }
}

/// The rows of a pane without the empty ones at the bottom.
fn lines_of(app: &App, pane: usize) -> Vec<String> {
    let mut lines = app
        .pane(pane)
        .map(|info| info.screen.lines())
        .unwrap_or_default();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

fn shows(app: &App, pane: usize, text: &str) -> bool {
    lines_of(app, pane).iter().any(|line| line.contains(text))
}

/// The number of the lowest line of the flood that a pane shows.
fn flood_line(app: &App, pane: usize) -> Option<u64> {
    lines_of(app, pane)
        .iter()
        .rev()
        .find_map(|line| emit::flood_line_number(line))
}

/// Orders the next key, or takes the moments of the one on its way. `echo` is
/// the place of the pane that echoes. Returns when to look again, or `None`
/// once all keys are done.
pub(super) fn type_keys(
    window: &Window,
    echo: usize,
    app: &mut App,
    keys: &mut Keys,
    now: Instant,
) -> Result<Option<Instant>, String> {
    if let Some(pending) = &mut keys.pending {
        if pending.posted.is_none() {
            pending.posted = keys.injector.posted()?;
        }
        let watch = app.watch();
        let presented = watch.and_then(|watch| watch.presented);
        if let (Some(posted), Some(presented)) = (pending.posted, presented) {
            let after = |at: &Instant| *at >= posted;
            let taken = window.events().key_taken.get().filter(after);
            let written = app.pane(echo).and_then(|info| info.written);
            let echoed = watch.and_then(|watch| watch.received.zip(watch.copied));
            if let (Some(taken), Some(written), Some((received, copied))) =
                (taken, written.filter(after), echoed)
            {
                keys.moments.push(Moments {
                    posted,
                    taken,
                    written,
                    received,
                    copied,
                    presented,
                });
            } else {
                keys.typist.lost();
            }
            keys.pending = None;
        } else if now >= pending.limit {
            keys.typist.lost();
            keys.pending = None;
        } else {
            // The thread for keys posts before it reports.
            let soon = presented.map(|_| now + Duration::from_millis(1));
            return Ok(Some(soon.unwrap_or(pending.limit)));
        }
    }
    // Without the program that echoes, every further key would only wait
    // out its limit; the report counts them as missing.
    let echo_gone = app.pane(echo).is_none_or(|info| info.state.is_finished());
    if keys.sent == keys.total || echo_gone {
        app.set_watch(None);
        return Ok(None);
    }
    let (vk, text) = keys.typist.key();
    app.set_watch(Some(Watch {
        pane: echo,
        text: text.to_owned(),
        received: None,
        copied: None,
        presented: None,
    }));
    let gap = keys.gaps.next_gap();
    window.events().key_taken.set(None);
    keys.injector.send(vk, gap)?;
    keys.sent += 1;
    let limit = now + gap + KEY_LIMIT;
    keys.pending = Some(Pending {
        limit,
        posted: None,
    });
    Ok(Some(limit))
}

/// The times of the keys of a latency run.
pub(super) fn latency_report(keys: &Keys) -> Result<String, String> {
    let mut json = Json::default();
    let shown = keys.moments.len();
    json.raw("keys", keys.total)
        .raw("shown", shown)
        .raw("missing", keys.total as usize - shown);
    if shown > 0 {
        for (index, name) in PARTS.iter().enumerate() {
            let mut samples: Vec<f64> = keys.moments.iter().map(|m| m.parts()[index]).collect();
            json.raw(&format!("{name}_ms"), summary(&mut samples)?);
        }
    }
    Ok(json.finish())
}

/// How far a flood got between the start of the keys and their end.
pub(super) fn flood_report(first: Option<u64>, last: Option<u64>) -> String {
    let lines = first
        .zip(last)
        .map_or(0, |(first, last)| last.saturating_sub(first));
    let mut part = Json::default();
    part.raw("first_line", first.unwrap_or(0))
        .raw("last_line", last.unwrap_or(0))
        .raw("lines_during_keys", lines)
        .raw("bytes_during_keys", lines * FLOOD_LINE_BYTES);
    part.finish()
}

impl Driver<'_> {
    fn expect(&self, pane: usize) -> Expect {
        match self.options.mode {
            GridMode::Load { .. } => Expect::Streaming,
            GridMode::FillScrollback => Expect::Marker(emit::LINES_START),
            GridMode::Latency { flood, .. } => match pane {
                ECHO_PANE => Expect::Marker(emit::ECHO_READY),
                FLOOD_PANE if flood => Expect::Streaming,
                _ => Expect::Quiet,
            },
            GridMode::Interactive | GridMode::Script { .. } | GridMode::Idle { .. } => {
                Expect::Quiet
            }
        }
    }

    fn ready(&self, app: &App, pane: usize, now: Instant) -> bool {
        let Some(info) = app.pane(pane) else {
            return true;
        };
        let quiet = || {
            info.last_output
                .is_some_and(|at| now.saturating_duration_since(at) >= QUIET)
        };
        match info.state {
            PaneState::Exited(_) | PaneState::Dead(_) => true,
            PaneState::Starting => false,
            PaneState::Running => match self.expect(pane) {
                Expect::Quiet => quiet() && !lines_of(app, pane).is_empty(),
                Expect::Streaming => !lines_of(app, pane).is_empty(),
                Expect::Marker(marker) => quiet() && shows(app, pane, marker),
            },
        }
    }

    fn mark(&self, app: &App, sample: Sample) -> Mark {
        Mark {
            sample,
            frames: app.counters.frames,
            messages: app.counters.messages,
            occluded: app.counters.occluded_presents,
            changes: (0..app.pane_count())
                .filter_map(|pane| app.pane(pane).map(|info| info.changes))
                .collect(),
        }
    }

    /// Begins the measurement of the mode.
    fn begin(&mut self, app: &mut App, now: Instant) -> Result<(), String> {
        app.counters.longest_busy = Duration::ZERO;
        let until = |ms: u64| now + Duration::from_millis(ms);
        self.phase = match &self.options.mode {
            GridMode::Interactive => Phase::Done,
            GridMode::Script { keys, .. } => {
                if keys.is_some() {
                    Phase::Playing(0, now)
                } else {
                    Phase::Watching
                }
            }
            GridMode::Idle { ms } => Phase::Idle(until(u64::from(*ms))),
            GridMode::Load { seconds } => {
                // Ten minutes at 165 Hz at the most.
                app.record_frame_times((*seconds as usize * 170).min(100_000));
                Phase::Load(until(u64::from(*seconds) * 1000))
            }
            GridMode::Latency { keys, flood } => {
                app.focus_pane(ECHO_PANE);
                let first = flood.then(|| flood_line(app, FLOOD_PANE)).flatten();
                Phase::Keys(Box::new(Keys::new(&self.window, *keys, first)?))
            }
            GridMode::FillScrollback => {
                let clean = (0..app.pane_count()).all(|pane| flood_line(app, pane).is_none());
                let memory = sampling(process::memory())?;
                self.baseline = Some((memory.private_bytes, clean));
                Phase::Filling(now + FILL_LIMIT)
            }
        };
        self.check(app);
        // Last, so that setting up the mode is not counted.
        let mark = self.mark(app, sampling(process::sample_start())?);
        self.base_changes.clone_from(&mark.changes);
        self.start = Some(mark);
        Ok(())
    }

    /// Looks, at either end of the measured interval, at what would make it
    /// worthless.
    fn check(&mut self, app: &App) {
        let states = (0..app.pane_count()).map(|pane| app.current_state(pane));
        note_stopped(&mut self.stopped, states);
        self.covered |= app.covered();
    }

    fn finish(&mut self, app: &App) -> Result<Tick, String> {
        self.check(app);
        self.end = Some(self.mark(app, sampling(process::sample_end())?));
        self.phase = Phase::Done;
        Ok(Tick::Stop)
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
                let origin = app
                    .pane(self.pointer_pane)
                    .map(|info| info.screen.frame().rect)
                    .ok_or("--keys: there is no such pane")?;
                for pointer in pointers {
                    let mut event = pointer.event(cell.width, cell.height);
                    if let InputEvent::Mouse(mouse) = &mut event {
                        let add = |to: i32, by: u32| {
                            to.saturating_add(i32::try_from(by).unwrap_or(i32::MAX))
                        };
                        mouse.x = add(mouse.x, origin.x);
                        mouse.y = add(mouse.y, origin.y);
                    }
                    self.window.inject(event);
                }
            }
            Some(Step::Post {
                vk,
                extended,
                system,
            }) => self.window.post_key(*vk, *extended, *system)?,
            Some(Step::Wait(ms)) => return Ok(Duration::from_millis(u64::from(*ms))),
            Some(Step::Pane(pane)) => {
                if *pane >= app.pane_count() {
                    return Err(format!("--keys: there is no pane {pane}"));
                }
                self.pointer_pane = *pane;
                return Ok(Duration::ZERO);
            }
            Some(Step::Focus(focused)) => self.window.events().focus.set(Some(*focused)),
            Some(Step::Snap) => {
                let snap = self.snap(app);
                self.snaps.push(snap);
                return Ok(Duration::ZERO);
            }
            None => {}
        }
        Ok(STEP_GAP)
    }

    /// What the panes show now, and how often each changed since the start of
    /// the script.
    fn snap(&self, app: &App) -> String {
        let panes: Vec<String> = (0..app.pane_count())
            .filter_map(|pane| {
                let info = app.pane(pane)?;
                let before = self.base_changes.get(pane).copied().unwrap_or(0);
                let lines = lines_of(app, pane);
                let mut part = Json::default();
                part.raw("pane", pane)
                    .raw("changes", info.changes - before)
                    .text("state", &state_name(info.state))
                    .text("overlay", info.screen.overlay().unwrap_or(""))
                    .list("lines", lines.iter().map(String::as_str));
                Some(part.finish())
            })
            .collect();
        let view = app.view_state();
        let mut json = Json::default();
        json.raw("focus", app.focus())
            .text("title", app.title())
            .text("selection", view.selection.as_deref().unwrap_or(""))
            .text("copied", view.copied.as_deref().unwrap_or(""))
            .raw("display_offset", view.display_offset)
            .raw("panes", format_args!("[{}]", panes.join(",")));
        json.finish()
    }

    fn tick(&mut self, app: &mut App) -> Result<Tick, String> {
        let now = Instant::now();
        let next = match std::mem::replace(&mut self.phase, Phase::Done) {
            Phase::Starting => {
                let all = (0..app.pane_count()).all(|pane| self.ready(app, pane, now));
                if all || now >= self.started + START_LIMIT {
                    self.ready_in_time = all;
                    let settle = match self.options.mode {
                        GridMode::Load { .. } => LOAD_SETTLE,
                        _ => SETTLE,
                    };
                    self.phase = Phase::Settling(now + settle);
                    now + settle
                } else {
                    self.phase = Phase::Starting;
                    now + POLL
                }
            }
            Phase::Settling(at) if now < at => {
                self.phase = Phase::Settling(at);
                at
            }
            Phase::Settling(_) => {
                self.begin(app, now)?;
                // Nothing is measured with a pane that is already gone.
                if refusal(&self.options.mode, &self.stopped, 0, false).is_some() {
                    return self.finish(app);
                }
                now
            }
            Phase::Idle(end) | Phase::Load(end) if now >= end => return self.finish(app),
            phase @ (Phase::Idle(end) | Phase::Load(end)) => {
                self.phase = phase;
                end
            }
            Phase::Keys(mut keys) => match type_keys(&self.window, ECHO_PANE, app, &mut keys, now)?
            {
                Some(next) => {
                    self.phase = Phase::Keys(keys);
                    next
                }
                None => {
                    let flood = matches!(self.options.mode, GridMode::Latency { flood: true, .. });
                    let tick = self.finish(app)?;
                    self.results.push(("latency", latency_report(&keys)?));
                    if flood {
                        let last = flood_line(app, FLOOD_PANE);
                        self.results.push(("flood", flood_report(keys.flood, last)));
                    }
                    return Ok(tick);
                }
            },
            Phase::Filling(limit) => {
                let panes =
                    || (0..app.pane_count()).filter_map(|pane| Some((pane, app.pane(pane)?)));
                // A pane that ended will not print the rest.
                let ended = panes().any(|(_, info)| info.state.is_finished());
                let printed = !ended
                    && panes().all(|(pane, info)| {
                        shows(app, pane, emit::LINES_END)
                            && info
                                .last_output
                                .is_some_and(|at| now.saturating_duration_since(at) >= QUIET)
                    });
                if ended || printed || now >= limit {
                    self.results.push(("printed_in_time", printed.to_string()));
                    return self.finish(app);
                }
                self.phase = Phase::Filling(limit);
                now + POLL
            }
            Phase::Playing(step, due) if now >= due => {
                if step < self.steps.len() {
                    let next = now + self.play(step, app)?;
                    self.phase = Phase::Playing(step + 1, next);
                    next
                } else {
                    self.phase = Phase::Watching;
                    now
                }
            }
            Phase::Playing(step, due) => {
                self.phase = Phase::Playing(step, due);
                due
            }
            Phase::Watching => {
                self.phase = Phase::Watching;
                let end = self.run_end();
                if now >= end {
                    return self.finish(app);
                }
                end
            }
            Phase::Done => return Ok(Tick::Stop),
        };
        // A script is cut short by the end of the run, wherever it is.
        if matches!(self.options.mode, GridMode::Script { .. }) {
            let end = self.run_end();
            if now >= end && self.start.is_some() {
                return self.finish(app);
            }
            return Ok(Tick::Continue(Some(next.min(end.max(now + POLL)))));
        }
        Ok(Tick::Continue(Some(next)))
    }

    /// When a script run ends.
    fn run_end(&self) -> Instant {
        let ms = match self.options.mode {
            GridMode::Script { run_ms, .. } => run_ms,
            _ => 0,
        };
        self.started + Duration::from_millis(u64::from(ms))
    }
}

/// Adds what the process used between two samples, also as a share of one core
/// and of the machine.
pub(super) fn usage_fields(json: &mut Json, usage: &Usage, logical: usize) {
    let share = |part: f64, whole: f64| {
        if whole > 0.0 {
            100.0 * part / whole
        } else {
            0.0
        }
    };
    let core = share(usage.process.ms, usage.wall_ms);
    // Thread cycles and the time stamp counter run at the same rate.
    let core_by_cycles = share(usage.process.cycles as f64, usage.stamps as f64);
    let machine = logical.max(1) as f64;
    json.ms("wall_ms", usage.wall_ms)
        .ms("cpu_ms", usage.process.ms)
        .raw("cpu_cycles", usage.process.cycles)
        .ms("ui_cpu_ms", usage.ui.ms)
        .raw("ui_cycles", usage.ui.cycles)
        .ms("other_threads_cpu_ms", usage.others.ms)
        .raw("other_threads_cycles", usage.others.cycles)
        .raw("other_threads", usage.other_threads)
        .raw("busy_other_threads", usage.busy_threads)
        .raw("logical_processors", logical)
        .ms("cpu_percent_of_core", core)
        .ms("cpu_percent_of_machine", core / machine)
        .ms("cpu_percent_of_core_by_cycles", core_by_cycles)
        .ms("cpu_percent_of_machine_by_cycles", core_by_cycles / machine);
}

/// Everything that has to be read before the panes are closed.
fn report(app: &mut App, driver: &mut Driver<'_>) -> Result<Json, String> {
    let options = driver.options;
    let (Some(start), Some(end)) = (driver.start.take(), driver.end.take()) else {
        return Err("the window was closed before the run ended".to_owned());
    };
    let usage = start.sample.until(&end.sample);
    let memory = sampling(process::memory())?;
    let threads = sampling(process::thread_count())?;
    let handles = sampling(process::handle_count())?;
    let children = sampling(process::children())?;
    let logical = std::thread::available_parallelism().map_or(1, usize::from);
    let took_focus = app.counters.took_focus || driver.window.is_foreground();
    let (width, height) = driver.window.client_size()?;
    let cell = app.cell();

    let mut json = Json::default();
    json.text("kind", "grid").text(
        "mode",
        match options.mode {
            GridMode::Interactive => "interactive",
            GridMode::Script { .. } => "script",
            GridMode::Idle { .. } => "idle",
            GridMode::Load { .. } => "load",
            GridMode::Latency { flood: false, .. } => "latency",
            GridMode::Latency { flood: true, .. } => "latency_flood",
            GridMode::FillScrollback => "fill_scrollback",
        },
    );
    let (device, adapter) = app.device().ok_or("there is no graphics device")?;
    json.text("device", device.name()).text("adapter", adapter);
    // First, so that a run that cannot be used is seen to be one.
    let occluded = end.occluded - start.occluded;
    driver.refusal = refusal(&options.mode, &driver.stopped, occluded, driver.covered);
    json.raw("all_panes_running", driver.stopped.is_empty())
        .raw("occluded_presents", occluded)
        .raw("window_covered", driver.covered);
    let mut panes = Vec::new();
    for index in 0..app.pane_count() {
        let history = app.pane_history(index);
        let info = app.pane(index).ok_or("a pane is gone")?;
        let frame = info.screen.frame();
        let changes = end.changes.get(index).copied().unwrap_or(0)
            - start.changes.get(index).copied().unwrap_or(0);
        let mut part = Json::default();
        part.raw("cols", frame.cols())
            .raw("rows", frame.rows())
            .text("state", &state_name(info.state))
            .raw("copies_with_changes", changes);
        match history {
            Some(history) => part.raw("history", history),
            None => part.raw("history", "null"),
        };
        panes.push(part.finish());
    }
    let frames = end.frames - start.frames;
    json.raw("panes", app.pane_count())
        .raw("width", width)
        .raw("height", height)
        .raw("dpi", driver.window.dpi()?)
        .raw("cell_width", cell.width)
        .raw("cell_height", cell.height)
        .raw("ready_in_time", driver.ready_in_time)
        .raw("frames", frames)
        .raw("frames_total", app.counters.frames)
        .raw("window_messages", end.messages - start.messages);
    usage_fields(&mut json, &usage, logical);
    json.ms(
        "longest_busy_ms",
        app.counters.longest_busy.as_secs_f64() * 1000.0,
    );
    if frames > 0 && usage.wall_ms > 0.0 {
        json.ms("fps", frames as f64 * 1000.0 / usage.wall_ms)
            .raw("cycles_per_frame", usage.process.cycles / frames)
            .raw("ui_cycles_per_frame", usage.ui.cycles / frames);
    }
    let mut times = app.take_frame_times();
    if !times.is_empty() {
        json.raw("ui_frame_ms", summary(&mut times)?);
    }
    json.raw("private_bytes", memory.private_bytes)
        .raw("working_set", memory.working_set)
        .raw("peak_working_set", memory.peak_working_set)
        .raw("threads", threads)
        .raw("handles", handles)
        .raw("child_processes", children.len());
    if let Some((baseline, clean)) = driver.baseline {
        let added = memory.private_bytes.saturating_sub(baseline);
        let mut part = Json::default();
        part.raw("scrollback_limit", app.scrollback_limit())
            .raw("baseline_private_bytes", baseline)
            .raw("baseline_before_output", clean)
            .raw("filled_private_bytes", memory.private_bytes)
            .raw("added_bytes", added)
            .raw("added_bytes_per_pane", added / app.pane_count());
        json.raw("scrollback", part.finish());
    }
    for (key, value) in &driver.results {
        json.raw(key, value);
    }
    json.raw("pane_reports", format_args!("[{}]", panes.join(",")));
    if !driver.snaps.is_empty() {
        json.raw("snaps", format_args!("[{}]", driver.snaps.join(",")));
        json.raw("final", driver.snap(app));
    }
    json.raw("took_focus", took_focus);
    if let Some(path) = &options.capture {
        let image = app.capture().map_err(render_error)?;
        write_png(path, image.width, image.height, &image.pixels)?;
    }
    Ok(json)
}

fn shells(options: &GridOptions) -> Result<Vec<ShellCommand>, String> {
    let shell = match &options.shell {
        Some(path) => ShellCommand::new(path.clone(), options.args.clone()),
        None => app::default_shell(&platform::system_directory()?),
    };
    let own = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
    let emit = |args: &[&str]| {
        let all = ["dev", "emit"]
            .iter()
            .chain(args)
            .map(|&arg| arg.to_owned());
        ShellCommand::new(own.clone(), all.collect::<Vec<_>>())
    };
    let count = usize::from(options.panes);
    Ok((0..count)
        .map(|pane| match options.mode {
            GridMode::Load { seconds } => emit(&[
                "agent",
                "--seconds",
                &(seconds + AGENT_MARGIN_S).to_string(),
            ]),
            GridMode::FillScrollback => {
                let limit = t3k_core::PaneConfig::new(shell.clone()).scrollback;
                emit(&[
                    "lines",
                    "--count",
                    &(limit + FILL_MARGIN).to_string(),
                    "--delay-ms",
                    &FILL_DELAY_MS.to_string(),
                    "--hold-ms",
                    &FILL_HOLD_MS.to_string(),
                ])
            }
            GridMode::Latency { .. } if pane == ECHO_PANE => emit(&["echo"]),
            GridMode::Latency { flood: true, .. } if pane == FLOOD_PANE => {
                emit(&["flood", "--bytes", &FLOOD_BYTES.to_string()])
            }
            _ => shell.clone(),
        })
        .collect())
}

/// What closing the panes of a run did.
pub(super) struct Closing {
    in_time: bool,
    ms: f64,
    /// The processes that were there before, and those still running after.
    waited: Vec<String>,
    left: Vec<String>,
}

impl Closing {
    pub(super) fn add_to(&self, json: &mut Json) {
        json.raw("closed_in_time", self.in_time)
            .ms("close_ms", self.ms)
            .raw(
                "child_pids_before_close",
                format_args!("[{}]", self.waited.join(",")),
            )
            .raw(
                "children_running_after_close",
                format_args!("[{}]", self.left.join(",")),
            );
    }
}

/// Closes the panes and waits for the processes they started.
pub(super) fn close_panes(app: &RefCell<App>) -> Result<Closing, String> {
    // Opened now: after the close their ids may be gone. A failure to list them
    // is reported once the panes are closed.
    let listed = sampling(process::children()).map(|ids| {
        ids.into_iter()
            .filter_map(|id| process::open_to_wait(id).map(|handle| (id, handle)))
            .collect::<Vec<(u32, OwnedHandle)>>()
    });
    let closing = Instant::now();
    let closed = app::with_app(app, App::close);
    let ms = closing.elapsed().as_secs_f64() * 1000.0;
    let processes = listed?;
    let deadline = Instant::now() + CHILD_WAIT;
    let left = processes
        .iter()
        .filter(|(_, handle)| {
            let time_left = deadline.saturating_duration_since(Instant::now());
            !window::wait_one(handle.as_handle(), time_left)
        })
        .map(|(id, _)| id.to_string())
        .collect();
    Ok(Closing {
        in_time: closed?,
        ms,
        waited: processes.iter().map(|(id, _)| id.to_string()).collect(),
        left,
    })
}

pub fn run(options: GridOptions) -> Result<(), String> {
    let measured = options.mode != GridMode::Interactive;
    let steps = match &options.mode {
        GridMode::Script {
            keys: Some(keys), ..
        } => script::parse(keys)?,
        _ => Vec::new(),
    };
    let settings = Settings {
        shells: shells(&options)?,
        cells: options.cells,
        device: options.device,
        activate: !measured,
        clipboard: if measured {
            ClipboardChoice::Private(None)
        } else {
            ClipboardChoice::System
        },
        trace_input: false,
        serve: Serve::Nobody,
        // Built in: a developer command reads no file and starts no editor.
        preferences: Preferences::built_in(
            Editor::Recorded(Vec::new()),
            &crate::platform::system_directory()?,
        ),
    };
    if !measured {
        return app::run_until_closed(settings);
    }
    let started = Instant::now();
    let app = app::start(settings)?;
    let window = app::with_app(&app, |app| app.window())?;
    let mut driver = Driver {
        options: &options,
        window,
        phase: Phase::Starting,
        started,
        ready_in_time: false,
        start: None,
        end: None,
        results: Vec::new(),
        baseline: None,
        steps,
        pointer_pane: 0,
        base_changes: Vec::new(),
        snaps: Vec::new(),
        stopped: Vec::new(),
        covered: false,
        refusal: None,
    };
    let result = app::message_loop(&app, |app| driver.tick(app));
    // The panes are closed on every way out.
    let reported = app::with_app(&app, |app| report(app, &mut driver));
    let closing = close_panes(&app);
    drop(app);
    result?;
    let mut json = reported??;
    closing?.add_to(&mut json);
    print_line(&json.finish())?;
    driver.refusal.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEASUREMENTS: [GridMode; 4] = [
        GridMode::Idle { ms: 1 },
        GridMode::Load { seconds: 1 },
        GridMode::Latency {
            keys: 1,
            flood: true,
        },
        GridMode::FillScrollback,
    ];

    fn script() -> GridMode {
        GridMode::Script {
            run_ms: 1,
            keys: None,
        }
    }

    #[test]
    fn only_a_running_pane_counts_as_running() {
        let mut stopped = Vec::new();
        let states = [
            Some(PaneState::Running),
            Some(PaneState::Starting),
            Some(PaneState::Exited(Some(3))),
            Some(PaneState::Dead("no shell".to_owned())),
            None,
        ];
        note_stopped(&mut stopped, states.clone());
        let expected = [
            (1, "starting"),
            (2, "exited 3"),
            (3, "dead: no shell"),
            (4, "gone"),
        ]
        .map(|(pane, state)| (pane, state.to_owned()));
        assert_eq!(stopped, expected);
        // Seen again at the end, and one more that ended meanwhile.
        note_stopped(&mut stopped, [Some(PaneState::Exited(None))]);
        note_stopped(&mut stopped, states);
        assert_eq!(stopped.len(), 5);
        assert_eq!(stopped[4], (0, "exited".to_owned()));
    }

    /// Regression: a measurement with a pane that never started succeeded.
    #[test]
    fn a_measurement_with_a_stopped_pane_fails() {
        let stopped = [(1, "dead: no shell".to_owned())];
        for mode in MEASUREMENTS {
            let why = refusal(&mode, &stopped, 0, false).expect("refused");
            assert!(why.contains("pane 1 is dead: no shell"), "{why}");
            assert_eq!(refusal(&mode, &[], 0, false), None, "{mode:?}");
        }
        assert_eq!(refusal(&script(), &stopped, 5, true), None);
    }

    #[test]
    fn a_covered_window_fails_the_measurements_of_drawing() {
        let fails =
            |mode: &GridMode, occluded, covered| refusal(mode, &[], occluded, covered).is_some();
        for mode in &MEASUREMENTS[..3] {
            assert!(fails(mode, 1, false), "{mode:?}");
            // Covered all along, with nothing to present.
            assert!(fails(mode, 0, true), "{mode:?}");
        }
        // Memory does not depend on what is seen.
        assert!(!fails(&GridMode::FillScrollback, 1, true));
        assert!(!fails(&script(), 1, true));
    }
}
