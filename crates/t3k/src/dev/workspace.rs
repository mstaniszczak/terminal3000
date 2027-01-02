//! `dev workspace`: the window with tabs and splits, driven by the program. It
//! never takes the keyboard focus, prints one line of JSON and ends.
//!
//! The script and its report: `--keys` takes the tokens of `dev grid` and those
//! of [`script::parse_workspace`]. `cmd:ID` runs a command as the menu does,
//! `tab:N` shows a tab, `pane:N` names the pane of the visible tab the mouse
//! tokens are for. Keys and text go to the focused pane, keys through the
//! shortcuts as pressed ones do. A tab that does not exist is noted among the
//! commands and the script goes on, as is a mouse gesture on something that is
//! not there.
//!
//! A scripted pointer is taken to be over the window that is addressed, which
//! holds the mouse during a drag, whatever covers it on the screen; the tokens
//! with `@` take it over another window, or off all of them. In `windows` each
//! window has the outline of a dragged header as `drop_aim` and the pointer it
//! shows as `cursor`, the family of the font of its panes as `font`, and the
//! colours of the settings its focused pane draws with as `colors`.
//!
//! A drop that was not on a zone that copies types the paths of `--drop-file`,
//! and the run is from then on refused a line end that a shell would get: the
//! script fails instead of running them, see `dev/dropped.rs`. Where the folder
//! of no dropped path is there, nothing can be opened and nothing is refused.
//!
//! `win:N` names the window all the tokens after it are for, counted from 1
//! among the windows there are, in the order they were opened. At first it is
//! the first window, and again when the named one has closed. In a snapshot
//! `windows` has the state of every window; the entries outside of it are those
//! of the named one, as are the picture of `--capture` and the sizes in the
//! report. `window_reports` counts the frames and messages of each window;
//! `window_messages` also has those of the hub, which belong to none.
//!
//! `--settings PATH` applies a settings file; without it the built-in defaults
//! are used, so that nothing of the user is read, and whatever is closed closes
//! at once: the built-in `confirm_close` is `never`. With a file that says
//! `alive`, closing something that runs asks first; `snap` records the question
//! and the end of the run closes without one. The report says what is in
//! force and what was wrong with the file. `settings.open` starts no editor:
//! the file it would open is listed. `menu:NAME` lists how the items of a menu
//! would look.
//!
//! `--session PATH` keeps the session in that file, as the program keeps its
//! own, and opens what the file holds in place of `--windows`, `--tabs` and
//! `--grid`; `restore_session` of the settings file decides as it does for the
//! program, and a run that a command started has no session here either. The
//! folder of the user's settings is refused. The report has
//! `session`: whether it was restored, why not, and the text that would be
//! written now. `endsession` posts to the window what Windows sends as the
//! logon session ends, `endsession:cancel` the same for one that goes on.
//!
//! `about` in a snapshot says whether the About window is open (`cmd:help.about`
//! opens it, without the focus), and if so which window owns it, its client
//! size, whether the logo or the name is shown and its lines. It is not in the
//! picture of `--capture`.
//!
//! `snap` and `--capture` show the tab bar and the headers as they are drawn;
//! a title that changed within the last half second may not be in them yet.
//! The report of a script says how many of its steps ran before `--run-ms`
//! ran out.
//!
//! A script waits until every shell is ready. With `--at-once` it begins with
//! the first turn of the loop, before the first frame, and the steps up to a
//! `wait:` run in one turn: `tab:2 text:dir\r` types into a pane whose shell is
//! not launched yet.
//!
//! `startup` in the report is counted from the creation of the process. Its
//! `last_launch_ms` and `all_running_ms` are about the panes of all windows.
//!
//! A measurement fails, after printing its line, when a pane was not running at
//! its start or end or the window was covered.
//!
//! The CPU time and cycles are those of this process: the shells and the
//! console hosts of the panes are processes of their own and not counted.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use t3k_core::alacritty_terminal::vte::ansi::NamedColor;
use t3k_core::alerts::Status;
use t3k_core::command::Command;
use t3k_core::input::Mods;
use t3k_core::model::{PaneId, WindowId};
use t3k_core::transfer::Phase as CopyPhase;
use t3k_core::{COLOR_NAMES, Palette, PaneState, ShellCommand};

use super::dropped::DroppedPaths;
use super::emit;
use super::gestures;
use super::grid::{
    AGENT_MARGIN_S, FLOOD_BYTES, Keys, LOAD_SETTLE, POLL, QUIET, SETTLE, START_LIMIT, STEP_GAP,
    close_panes, flood_report, latency_report, note_stopped, state_name, type_keys, usage_fields,
    why_refused,
};
use super::script::{self, DragAct, Pointer, Step, WorkspaceStep};
use super::{print_line, render_error, report::Json, sampling, summary, underlined, write_png};
use crate::app::event::{InputEvent, MouseKind};
use crate::app::instance;
use crate::app::preferences::{Editor, Preferences};
use crate::app::{
    self, App, ClipboardChoice, CopyView, DragView, EventRecord, Executed, LaunchFacts, MenuRecord,
    PointerOn, SearchView, SendView, Serve, SessionFound, Settings, StartTimes, Tick,
};
use crate::cli::InstanceStart;
use crate::cli::{WorkspaceMode, WorkspaceOptions, layout_files};
use crate::frame::chrome::Zone;
use crate::frame::terminal::{packed, selection_colors};
use crate::platform;
use crate::platform::pipe;
use crate::platform::process::{self, Sample};
use crate::platform::types::PointerShape;
use crate::platform::types::{DragInput, DropAnswer, Point};

/// The place of the pane the latency probe types into: the first of the first
/// tab.
const ECHO_PLACE: usize = 0;
/// From the frame of one switch to the next.
const SWITCH_GAP: Duration = Duration::from_millis(100);
/// A switch that shows no frame for this long ends the run.
const SWITCH_LIMIT: Duration = Duration::from_secs(5);
/// How long `untilcopy` waits. A pane is looked at once for a drag, and that
/// look gives up long before this.
const COPY_LIMIT: Duration = Duration::from_secs(30);
/// How long a script waits for a send: for its zone, its bytes and its end.
const SEND_LIMIT: Duration = Duration::from_secs(60);
/// How long `untilprompt` and `untilexit` wait, and how long `ticks` waits while
/// nothing blinks.
const SHELL_LIMIT: Duration = Duration::from_secs(30);
const STILL_LIMIT: Duration = Duration::from_secs(10);

/// What a pane runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// The shell that was asked for.
    Shell,
    /// `dev emit agent`.
    Agent,
    /// `dev emit flood`.
    Flood,
    /// `dev emit echo`.
    Echo,
}

/// What the pane at `pane` of tab `tab` of window `window` runs, all counted
/// from 0.
fn role(mode: &WorkspaceMode, window: usize, tab: usize, pane: usize) -> Role {
    // The one pane that floods, if one does: the first of the second tab.
    let flooding = (window, tab, pane) == (0, 1, 0);
    match *mode {
        WorkspaceMode::HiddenLoad {
            hidden_flood: false,
            ..
        } if tab > 0 => Role::Agent,
        WorkspaceMode::HiddenLoad {
            hidden_flood: true, ..
        }
        | WorkspaceMode::Latency {
            hidden_flood: true, ..
        } if flooding => Role::Flood,
        WorkspaceMode::Latency { .. } if (window, tab, pane) == (0, 0, ECHO_PLACE) => Role::Echo,
        _ => Role::Shell,
    }
}

/// A pane and where it is.
struct Spot {
    window: WindowId,
    /// The numbers of the window and of the tab in it, counted from 0.
    place: (usize, usize),
    id: PaneId,
}

/// The panes of every window, tab by tab in reading order.
fn all_panes(app: &App) -> Vec<Spot> {
    let mut all = Vec::new();
    for (at, window) in app.workspace().windows().iter().enumerate() {
        for (tab_at, tab) in window.tabs.iter().enumerate() {
            all.extend(tab.tree.panes().map(|id| Spot {
                window: window.id,
                place: (at, tab_at),
                id,
            }));
        }
    }
    all
}

/// The rows of the last copy of a pane without the empty ones at the bottom. A
/// hidden pane keeps the copy made when it was last shown.
fn lines_of(app: &App, id: PaneId) -> Vec<String> {
    let mut lines = app
        .record(id)
        .map(|record| record.info.screen.lines())
        .unwrap_or_default();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// The number of the lowest line of the flood that a pane holds.
fn flood_line(app: &App, id: PaneId) -> Option<u64> {
    app.terminal_lines(id)
        .iter()
        .rev()
        .find_map(|line| emit::flood_line_number(line))
}

/// The pane that floods: the first of the second tab.
fn flood_pane(app: &App) -> Option<PaneId> {
    all_panes(app)
        .into_iter()
        .find(|spot| spot.place == (0, 1))
        .map(|spot| spot.id)
}

/// The copy of dropped files of a pane, or `null`.
fn copy_json(view: Option<CopyView>) -> String {
    let Some(view) = view else {
        return "null".to_owned();
    };
    let status = view.status;
    let phase = match status.phase {
        CopyPhase::Planning => "planning",
        CopyPhase::Asking => "asking",
        CopyPhase::Copying => "copying",
        CopyPhase::Finished => "finished",
    };
    let mut json = Json::default();
    json.text("phase", phase)
        .raw("files", status.files)
        .raw("existing", status.existing.len())
        .raw("files_done", status.files_done)
        .raw("cancelling", status.cancelling)
        .text("folder", &view.folder)
        .text("line", view.line.as_deref().unwrap_or(""));
    json.finish()
}

/// What became of the events of hooks: how many were delivered and dropped,
/// and the last ones delivered.
fn events_json(record: &EventRecord) -> String {
    let recent: Vec<String> = record
        .recent()
        .map(|(pane, at, line)| {
            let mut event = Json::default();
            event
                .text("pane", &pane.to_string())
                .raw("at", at)
                .text("line", line);
            event.finish()
        })
        .collect();
    let mut json = Json::default();
    json.raw("delivered", record.delivered)
        .raw("unknown_pane", record.unknown_pane)
        .raw("wrong_token", record.wrong_token)
        .raw("wrong_instance", record.wrong_instance)
        .raw("unreadable", record.unreadable)
        .raw("overflowed", record.overflowed)
        .raw("recent", format_args!("[{}]", recent.join(",")));
    json.finish()
}

/// The About window: `{"open":false}`, or what it shows and whose it is.
fn about_json(app: &App) -> String {
    let mut json = Json::default();
    let Some((owner, view)) = app.about_view() else {
        json.raw("open", false);
        return json.finish();
    };
    json.raw("open", true);
    match owner {
        Some(owner) => json.text("owner", &owner.to_string()),
        None => json.raw("owner", "null"),
    };
    json.raw("size", format_args!("[{},{}]", view.size.0, view.size.1))
        .raw("dpi", view.dpi)
        .text("logo", if view.logo { "picture" } else { "text" })
        .list("lines", view.lines.iter().map(String::as_str))
        .raw("raise_requests", view.raise_requests)
        .raw("foreground", view.foreground);
    json.finish()
}

/// The zones over a pane while files are dragged, or `null`.
fn drag_json(view: Option<DragView>) -> String {
    let Some(view) = view else {
        return "null".to_owned();
    };
    let hot = match view.hot {
        Some(Zone::Copy) => "copy",
        Some(Zone::Paste) => "paste",
        None => "",
    };
    let mut json = Json::default();
    json.text("pane", &view.pane.to_string())
        .text("hot", hot)
        .raw("sends", view.sends)
        .text("words", &view.words);
    match view.hint {
        Some((rect, words)) => {
            let mut hint = Json::default();
            hint.raw("x", rect.x)
                .raw("y", rect.y)
                .raw("width", rect.width)
                .raw("height", rect.height)
                .text("words", &words);
            json.raw("hint", hint.finish())
        }
        None => json.raw("hint", "null"),
    };
    json.finish()
}

/// The moment a measured interval begins or ends.
struct Mark {
    sample: Sample,
    frames: u64,
    messages: u64,
    occluded: u64,
    hidden_looks: u64,
    pty_resizes: u64,
    /// Frames and messages of each window.
    windows: BTreeMap<WindowId, (u64, u64)>,
    /// Copies of each pane that changed its screen.
    changes: BTreeMap<PaneId, u64>,
}

/// How long after a change of the blinking tabs its frame is surely out.
const TICK_DRAWN: Duration = Duration::from_millis(50);

/// A `ticks:` step under way.
struct TickWait {
    /// The count of changes that is waited for.
    until: u64,
    /// The count whose frame is being waited for.
    drawn: Option<u64>,
    /// Where the measured span began, once it has.
    from: Option<TickStart>,
}

struct TickStart {
    ticks: u64,
    presents: [u64; 3],
    sample: Sample,
}

/// Whether `text` is on the screen of the focused pane. Its rows are joined,
/// so that what wraps is found.
fn shows(app: &App, text: &str) -> bool {
    app.focused_pane()
        .is_some_and(|id| app.terminal_lines(id).concat().contains(text))
}

/// While `step` waits for the shells of the panes: what is wrong if it never
/// comes.
fn shell_awaited(step: &WorkspaceStep, app: &App) -> Option<&'static str> {
    match *step {
        WorkspaceStep::Prompted(prompts) => {
            (app.shown_prompts() < prompts).then_some("untilprompt: no prompt came")
        }
        WorkspaceStep::Noticed(notices) => {
            (app.shown_notices() < notices).then_some("untilnotice: no notification came")
        }
        WorkspaceStep::Exited => {
            (!app.focused_ended()).then_some("untilexit: the program did not end")
        }
        WorkspaceStep::TextShown(ref text) => {
            (!shows(app, text)).then_some("untiltext: the text did not show")
        }
        _ => None,
    }
}

/// Frames shown so far: of the whole window, of the tab bar alone, of parts.
fn presents(app: &App) -> [u64; 3] {
    let counters = &app.counters;
    [
        counters.whole_presents,
        counters.bar_presents,
        counters.part_presents,
    ]
}

/// The alerts as `snap` reports them.
fn alerts_json(app: &mut App) -> String {
    let view = app.alert_view();
    let panes: Vec<String> = view
        .panes
        .iter()
        .map(|&(id, status)| {
            let (name, why) = match status {
                Status::Empty => ("empty", None),
                Status::Idle => ("idle", None),
                Status::Working => ("working", None),
                Status::Background => ("background", None),
                Status::Done => ("done", None),
                Status::Waiting { why, .. } => ("waiting", Some(format!("{why:?}"))),
                Status::Failed { .. } => ("failed", None),
            };
            let mut json = Json::default();
            json.text("id", &id.to_string()).text("status", name);
            match why {
                Some(why) => json.text("why", &why.to_lowercase()),
                None => json.raw("why", "null"),
            };
            match status.since() {
                Some(since) => json.raw("since", since),
                None => json.raw("since", "null"),
            };
            json.finish()
        })
        .collect();
    let tabs: Vec<String> = view
        .tabs
        .iter()
        .map(|&(id, mark, blinks)| {
            let mut json = Json::default();
            json.text("tab", &id.to_string())
                .text("mark", &format!("{mark:?}").to_lowercase())
                .raw("bold", mark.wants_user())
                .raw("blinks", blinks);
            json.finish()
        })
        .collect();
    let focus = view.focus.iter();
    let focus: Vec<String> = focus
        .map(|(window, pane)| format!(r#""{window}":"{pane}""#))
        .collect();
    let [whole, bar, part] = presents(app);
    let mut json = Json::default();
    json.raw("focus", format_args!("{{{}}}", focus.join(",")))
        .raw("timer", view.timer)
        .raw("dimmed", view.dimmed)
        .raw("ticks", app.counters.blink_ticks)
        .raw("whole_presents", whole)
        .raw("bar_presents", bar)
        .raw("part_presents", part)
        .raw("tabs", format_args!("[{}]", tabs.join(",")))
        .raw("panes", format_args!("[{}]", panes.join(",")));
    json.finish()
}

/// Where a run of `--switch` is.
struct Switching {
    /// How long each switch took to reach the screen, in milliseconds.
    times: Vec<f64>,
    /// When the latest switch was asked for, and the frames shown by then,
    /// until a frame has followed it.
    waiting: Option<(Instant, u64)>,
    next: Instant,
}

enum Phase {
    Starting,
    Settling(Instant),
    /// Idle, or under the load of hidden panes, until the given time.
    Waiting(Instant),
    Keys(Box<Keys>),
    Switching(Switching),
    /// The given step of the script is next, not before the given time.
    Playing(usize, Instant),
    /// The script is done; the run ends at the given time.
    Watching,
    Done,
}

struct Driver<'a> {
    options: &'a WorkspaceOptions,
    phase: Phase,
    started: Instant,
    /// Whether every pane was ready before the start limit.
    ready_in_time: bool,
    start: Option<Mark>,
    end: Option<Mark>,
    /// Results of the mode, added to the report.
    results: Vec<(&'static str, String)>,
    steps: Vec<WorkspaceStep>,
    /// How many of them have run.
    steps_run: usize,
    tick_wait: Option<TickWait>,
    /// What each `ticks:` step took.
    ticked: Vec<String>,
    /// The messages of a mouse gesture that are still to be sent, each with
    /// what is on top at its pointer.
    gesture: VecDeque<(InputEvent, PointerOn)>,
    /// The pane of the visible tab whose cells the mouse steps mean.
    pointer_pane: usize,
    /// The window and the point of its client area where the dragged files
    /// were last.
    drag_at: Option<(WindowId, Point)>,
    /// What the drops of the script have typed.
    dropped: DroppedPaths,
    /// Since when a step has waited for something that may never come.
    waited_since: Option<Instant>,
    /// [`Mark::changes`] at the start, for the snapshots.
    base_changes: BTreeMap<PaneId, u64>,
    snaps: Vec<String>,
    /// What became of the commands and of the tokens that did not run.
    commands: Vec<String>,
    /// The menus the script asked about and the popups it would have opened.
    menus: Vec<String>,
    /// The popup recorded last, until a command is chosen in it.
    popup: Option<MenuRecord>,
    stopped: Vec<(usize, String)>,
    covered: bool,
    refusal: Option<String>,
}

impl Driver<'_> {
    fn ready(&self, app: &App, spot: &Spot, place: usize, now: Instant) -> bool {
        let id = spot.id;
        let Some(record) = app.record(id) else {
            return true;
        };
        let quiet = record
            .info
            .last_output
            .is_some_and(|at| now.saturating_duration_since(at) >= QUIET);
        let printed = || app.terminal_lines(id).iter().any(|line| !line.is_empty());
        match record.info.state {
            PaneState::Exited(_) | PaneState::Dead(_) => true,
            PaneState::Starting => false,
            PaneState::Running => match role(&self.options.mode, spot.place.0, spot.place.1, place)
            {
                Role::Shell => quiet && printed(),
                Role::Agent | Role::Flood => printed(),
                Role::Echo => {
                    quiet
                        && app
                            .terminal_lines(id)
                            .iter()
                            .any(|line| line.contains(emit::ECHO_READY))
                }
            },
        }
    }

    fn all_ready(&self, app: &App, now: Instant) -> bool {
        let per_tab = usize::from(self.options.grid.0) * usize::from(self.options.grid.1);
        all_panes(app)
            .into_iter()
            .enumerate()
            .all(|(at, spot)| self.ready(app, &spot, at % per_tab.max(1), now))
    }

    fn mark(&self, app: &mut App, sample: Sample) -> Mark {
        Mark {
            sample,
            frames: app.counters.frames,
            messages: app.counters.messages,
            occluded: app.counters.occluded_presents,
            hidden_looks: app.counters.hidden_looks,
            pty_resizes: app.counters.pty_resizes,
            windows: window_ids(app)
                .into_iter()
                .filter_map(|id| Some((id, app.in_window(id, |app| app.window_counts())?)))
                .collect(),
            changes: all_panes(app)
                .into_iter()
                .filter_map(|spot| Some((spot.id, app.record(spot.id)?.info.changes)))
                .collect(),
        }
    }

    /// Looks, at either end of the measured interval, at what would make it
    /// worthless.
    fn check(&mut self, app: &App) {
        let states = all_panes(app).into_iter().map(|spot| app.state_of(spot.id));
        note_stopped(&mut self.stopped, states);
        self.covered |= app.covered();
    }

    /// Why the numbers of this mode cannot be used, if they cannot.
    fn why_refused(&self, occluded: u64) -> Option<String> {
        let measures = !matches!(self.options.mode, WorkspaceMode::Script { .. });
        why_refused(measures, measures, &self.stopped, occluded, self.covered)
    }

    /// Begins the measurement of the mode.
    fn begin(&mut self, app: &mut App, now: Instant) -> Result<(), String> {
        app.counters.longest_busy = Duration::ZERO;
        if let Some(on) = scripted_pointer(&self.options.mode) {
            app.script_pointer(on);
        }
        let until = |ms: u64| now + Duration::from_millis(ms);
        self.phase = match &self.options.mode {
            WorkspaceMode::Script { keys, .. } => {
                if keys.is_some() {
                    Phase::Playing(0, now)
                } else {
                    Phase::Watching
                }
            }
            WorkspaceMode::Idle { ms } => Phase::Waiting(until(u64::from(*ms))),
            WorkspaceMode::HiddenLoad { seconds, .. } => {
                Phase::Waiting(until(u64::from(*seconds) * 1000))
            }
            WorkspaceMode::Switch { times } => Phase::Switching(Switching {
                times: Vec::with_capacity(*times as usize),
                waiting: None,
                next: now,
            }),
            WorkspaceMode::Latency { keys, hidden_flood } => {
                app.focus_pane(ECHO_PLACE);
                let first = hidden_flood
                    .then(|| flood_pane(app).and_then(|id| flood_line(app, id)))
                    .flatten();
                Phase::Keys(Box::new(Keys::new(&app.window(), *keys, first)?))
            }
        };
        self.check(app);
        // Last, so that setting up the mode is not counted.
        let mark = self.mark(app, sampling(process::sample_start())?);
        self.base_changes.clone_from(&mark.changes);
        self.start = Some(mark);
        Ok(())
    }

    fn finish(&mut self, app: &mut App) -> Result<Tick, String> {
        self.check(app);
        self.end = Some(self.mark(app, sampling(process::sample_end())?));
        self.phase = Phase::Done;
        Ok(Tick::Stop)
    }

    fn note(&mut self, command: &str, result: &str) {
        let mut json = Json::default();
        json.text("command", command).text("result", result);
        self.commands.push(json.finish());
    }

    /// Takes a popup that would have opened since the last step.
    fn collect_menu(&mut self, app: &mut App) {
        if let Some(record) = app.take_menu_record() {
            self.menus.push(settings_report::popup(&record));
            self.popup = Some(record);
        }
    }

    /// Chooses a command in the popup recorded last, which closes it.
    fn choose(&mut self, app: &mut App, command: Command) -> String {
        let Some(record) = self.popup.take() else {
            return "there is no menu".to_owned();
        };
        match record.lines.iter().find(|line| line.command == command) {
            None => "not in the menu".to_owned(),
            Some(line) if !line.state.enabled => "greyed".to_owned(),
            Some(_) => match app.run_chosen(record.popup, command) {
                Some(result) => outcome(result),
                None => "dropped: what the menu was about is gone".to_owned(),
            },
        }
    }

    /// Waits for `ticks` changes of the blinking tabs after their next one, and
    /// for the frame of the last, so that what is counted holds the frames of
    /// just those changes. Returns whether that is done and when to look again.
    fn await_ticks(
        &mut self,
        ticks: u32,
        app: &mut App,
        now: Instant,
    ) -> Result<(bool, Instant), String> {
        let counted = app.counters.blink_ticks;
        let wait = self.tick_wait.get_or_insert_with(|| TickWait {
            until: counted + 1,
            drawn: None,
            from: None,
        });
        if app.blink_deadline().is_some() {
            self.waited_since = None;
        } else if now.duration_since(*self.waited_since.get_or_insert(now)) > STILL_LIMIT {
            return Err("--keys: ticks: nothing blinks".to_owned());
        }
        if counted < wait.until {
            // Once for each change, so that waiting costs next to nothing.
            let next = app.blink_deadline().map(|at| at + TICK_DRAWN);
            return Ok((false, next.filter(|&at| at > now).unwrap_or(now + POLL)));
        }
        if wait.drawn.replace(counted) != Some(counted) {
            return Ok((false, now + TICK_DRAWN));
        }
        let Some(from) = wait.from.take() else {
            app.record_frame_times(ticks as usize);
            wait.until = counted + u64::from(ticks);
            wait.from = Some(TickStart {
                ticks: counted,
                presents: presents(app),
                sample: sampling(process::sample_start())?,
            });
            return Ok((false, now + POLL));
        };
        self.tick_wait = None;
        let usage = from.sample.until(&sampling(process::sample_end())?);
        let after = presents(app);
        let mut times = app.take_frame_times();
        let mut json = Json::default();
        json.raw("ticks", counted - from.ticks)
            .raw("whole_presents", after[0] - from.presents[0])
            .raw("bar_presents", after[1] - from.presents[1])
            .raw("part_presents", after[2] - from.presents[2])
            .ms("wall_ms", usage.wall_ms)
            .ms("cpu_ms", usage.process.ms)
            .raw("cycles", usage.process.cycles)
            .raw("ui_cycles", usage.ui.cycles);
        if !times.is_empty() {
            json.raw("frame_ms", summary(&mut times)?);
        }
        self.ticked.push(json.finish());
        Ok((true, now + STEP_GAP))
    }

    /// Does one step of the script and returns how long to wait after it.
    fn play(&mut self, step: usize, app: &mut App) -> Result<Duration, String> {
        self.collect_menu(app);
        let Some(step) = self.steps.get(step).cloned() else {
            return Ok(STEP_GAP);
        };
        match step {
            // These are seen to by the turn, which does not come here for them.
            WorkspaceStep::Served(_)
            | WorkspaceStep::Events(_)
            | WorkspaceStep::Asked
            | WorkspaceStep::CopyOffered
            | WorkspaceStep::SendOffered
            | WorkspaceStep::Sending(_)
            | WorkspaceStep::Sent
            | WorkspaceStep::Ticks(_)
            | WorkspaceStep::Prompted(_)
            | WorkspaceStep::Noticed(_)
            | WorkspaceStep::Exited
            | WorkspaceStep::TextShown(_)
            | WorkspaceStep::Quit => {}
            WorkspaceStep::SendWait(ms) => {
                app.shorten_sends(Duration::from_millis(u64::from(ms)));
            }
            WorkspaceStep::SlowLook(ms) => app.delay_looks(Duration::from_millis(u64::from(ms))),
            WorkspaceStep::Alert {
                pane,
                offset_ms,
                count,
                inputs,
            } => {
                if let Err(error) = app.script_alert(pane, offset_ms, count, &inputs) {
                    self.note("alert", &format!("refused: {error}"));
                }
            }
            WorkspaceStep::Input(step) => return self.play_input(step, app),
            WorkspaceStep::Command(id) => {
                let command =
                    Command::parse(&id).map_err(|e| format!("--keys: 'cmd:{id}': {e}"))?;
                let result = outcome(app.run_command(command));
                self.note(&id, &result);
            }
            WorkspaceStep::Choose(id) => {
                let command =
                    Command::parse(&id).map_err(|e| format!("--keys: 'choose:{id}': {e}"))?;
                let result = self.choose(app, command);
                self.note(&format!("choose:{id}"), &result);
            }
            WorkspaceStep::Menu(name) => {
                let lines = app
                    .menu_lines(&name)
                    .ok_or_else(|| format!("--keys: there is no menu '{name}'"))?;
                self.menus.push(settings_report::menu(&name, &lines));
            }
            WorkspaceStep::Tab(tab) => {
                if let Err(error) = app.show_tab(tab.saturating_sub(1)) {
                    self.note(&format!("tab:{tab}"), &format!("refused: {error}"));
                }
            }
            WorkspaceStep::Drag { act, col, row } => self.drag(act, col, row, app)?,
            WorkspaceStep::DragLeave => {
                app.drag_input(DragInput::Leave);
            }
            // As `WM_CLOSE` leaves it.
            WorkspaceStep::CloseWindow => app.window().events().close.set(true),
            WorkspaceStep::EndSession(ends) => app.window().post_session_end(ends)?,
            WorkspaceStep::Minimise(true) => app.window().minimise(),
            // Without activating it: the window of a driver never is.
            WorkspaceStep::Minimise(false) => app.window().show(),
            WorkspaceStep::Window(number) => {
                if let Err(error) = app.address(number) {
                    self.note(&format!("win:{number}"), &format!("refused: {error}"));
                }
                return Ok(Duration::ZERO);
            }
            gesture @ (WorkspaceStep::TabClick { .. }
            | WorkspaceStep::TabClose { .. }
            | WorkspaceStep::TabNew { .. }
            | WorkspaceStep::Find { .. }
            | WorkspaceStep::Point { .. }
            | WorkspaceStep::Leave
            | WorkspaceStep::HeaderDrag { .. }
            | WorkspaceStep::Divider { .. }) => match gestures::events(&gesture, app) {
                Ok(events) => {
                    let here = events.into_iter().map(|event| (event, PointerOn::Source));
                    self.gesture.extend(here);
                    return Ok(Duration::ZERO);
                }
                Err(error) => {
                    let token = gestures::token(&gesture).unwrap_or_default();
                    self.note(&token, &format!("refused: {error}"));
                }
            },
            across @ WorkspaceStep::Across { pointer, there } => {
                match gestures::across(app, self.pointer_pane, &pointer, there) {
                    Ok(message) => {
                        self.gesture.push_back(message);
                        return Ok(Duration::ZERO);
                    }
                    Err(error) => {
                        let token = gestures::token(&across).unwrap_or_default();
                        self.note(&token, &format!("refused: {error}"));
                    }
                }
            }
        }
        Ok(STEP_GAP)
    }

    /// Tells the application what the drop target of a window would: the files
    /// of `--drop-file` at a cell of the pane the mouse tokens are for. The
    /// answers to a drag that begins and to a drop are noted.
    fn drag(&mut self, act: DragAct, col: i32, row: i32, app: &mut App) -> Result<(), String> {
        if self.options.drop_files.is_empty() {
            return Err("--keys: dragging files needs --drop-file".to_owned());
        }
        let pointer = Pointer {
            kind: MouseKind::Move,
            col,
            row,
            right_half: false,
            mods: Mods::default(),
            time: 0,
        };
        let InputEvent::Mouse(mouse) = gestures::over_pane(app, self.pointer_pane, &pointer)?
        else {
            return Err("--keys: there is no point to drag to".to_owned());
        };
        let at = Point {
            x: mouse.x,
            y: mouse.y,
        };
        let (token, input) = match act {
            DragAct::Enter => ("dragenter", DragInput::Enter { files: true, at }),
            DragAct::Over => ("dragover", DragInput::Over { at }),
            DragAct::Drop => (
                "drop",
                DragInput::Drop {
                    paths: self.options.drop_files.clone(),
                    at,
                },
            ),
        };
        match act {
            DragAct::Enter | DragAct::Over => self.drag_at = Some((app.window_id(), at)),
            DragAct::Drop => {
                // Seen before the drop, which takes the zones away.
                // A drop on the zone that sends types no path either.
                let on_copy_zone = (copy_offered(app) || send_offered(app))
                    && self.drag_at == Some((app.window_id(), at));
                self.dropped.dropped(on_copy_zone, &self.options.drop_files);
            }
        }
        let answer = app.drag_input(input);
        if act != DragAct::Over {
            let answer = match answer {
                DropAnswer::Copy => "taken",
                DropAnswer::None => "not taken",
            };
            self.note(&format!("{token}:{col},{row}"), answer);
        }
        Ok(())
    }

    fn play_input(&mut self, step: Step, app: &mut App) -> Result<Duration, String> {
        match step {
            Step::Keys(events) => {
                // All of a step or none of it.
                if self.dropped.typed() {
                    let asked = app.view_state().prompt.is_some() || app.close_question().is_some();
                    for event in &events {
                        self.dropped.check(event, asked)?;
                    }
                }
                for mut event in events {
                    // As a key pressed now would have it.
                    if let InputEvent::Key(stroke) = &mut event {
                        stroke.time = platform::input::tick_count();
                    }
                    app.window().inject(event);
                }
            }
            Step::Mouse(pointers) => {
                app.script_pointer(PointerOn::Source);
                for pointer in pointers {
                    let event = gestures::over_pane(app, self.pointer_pane, &pointer)?;
                    app.window().inject(event);
                }
            }
            Step::Post {
                vk,
                extended,
                system,
            } => {
                self.dropped.check_posted(vk)?;
                app.window().post_key(vk, extended, system)?;
            }
            Step::Wait(ms) => return Ok(Duration::from_millis(u64::from(ms))),
            Step::Pane(pane) => {
                if pane >= app.pane_count() {
                    return Err(format!("--keys: there is no pane {pane}"));
                }
                self.pointer_pane = pane;
                return Ok(Duration::ZERO);
            }
            // The way the window tells it, so that what a loss of the focus
            // ends does end.
            Step::Focus(focused) => app.window().events().focus_changed(focused),
            Step::Snap => {
                let snap = self.snap(app)?;
                self.snaps.push(snap);
                return Ok(Duration::ZERO);
            }
        }
        Ok(STEP_GAP)
    }

    /// The layout, what every pane shows and how often each changed since the
    /// start of the script. With `--capture`, also whether what has been drawn
    /// is what a complete redraw shows.
    fn snap(&self, app: &mut App) -> Result<String, String> {
        app.refresh_chrome();
        let panes: Vec<String> = all_panes(app)
            .into_iter()
            .filter_map(|Spot { id, .. }| {
                let lines = lines_of(app, id);
                let record = app.record(id)?;
                let before = self.base_changes.get(&id).copied().unwrap_or(0);
                let mut part = Json::default();
                part.text("id", &id.to_string())
                    .raw("changes", record.info.changes.saturating_sub(before))
                    .text("state", &state_name(record.info.state))
                    .text("overlay", record.info.screen.overlay().unwrap_or(""))
                    .raw("unseen", record.unseen);
                match &record.directory {
                    Some(directory) => part.text("directory", directory),
                    None => part.raw("directory", "null"),
                };
                match record.far_end {
                    Some(shell) => part.text("far_end", shell),
                    None => part.raw("far_end", "null"),
                };
                if let Some(search) = app.search_view(id) {
                    part.raw("search", search_json(&search));
                }
                part.raw("copy", copy_json(app.copy_view(id)));
                part.raw("send", send_json(app.send_view(id)));
                let underlines = underlined(record.info.screen);
                part.raw("launch", launch_json(&record.launch))
                    .list("underlined", underlines.iter().map(String::as_str))
                    .list("lines", lines.iter().map(String::as_str));
                Some(part.finish())
            })
            .collect();
        let view = app.view_state();
        let mut json = Json::default();
        let alerts = alerts_json(app);
        json.raw("layout", layout_report(app).json());
        json.raw("alerts", alerts);
        let mut windows = Vec::new();
        for id in window_ids(app) {
            if let Some(window) = app.in_window(id, |app| self.snap_window(app)) {
                windows.push(window?);
            }
        }
        json.raw("windows", format_args!("[{}]", windows.join(",")))
            .text("addressed", &app.window_id().to_string())
            .raw("about", about_json(app));
        user_state(&mut json, app);
        json.text("title", app.title())
            .text("selection", view.selection.as_deref().unwrap_or(""))
            .text("copied", view.copied.as_deref().unwrap_or(""))
            .raw("display_offset", view.display_offset)
            .raw("closing", app.closing())
            .raw("frames", app.counters.frames)
            .raw("pty_resizes", app.counters.pty_resizes)
            .text("cursor", cursor_name(app.cursor()))
            .text("link", app.hovered_link().map_or("", |link| &link.address))
            .list("opened", app.opened_links().iter().map(String::as_str))
            .raw("drop_aim", layout::rect_or_null(app.drop_aim().as_ref()))
            .raw("drag", drag_json(app.drag_view()))
            .raw("drop_waits", app.drop_waits())
            .raw("events", events_json(app.event_record()))
            .raw("panes", format_args!("[{}]", panes.join(",")));
        if self.options.capture.is_some() && !app.is_closed() {
            json.raw("drawn_is_current", drawn_is_current(app)?);
        }
        Ok(json.finish())
    }

    /// The state of the window being served.
    fn snap_window(&self, app: &mut App) -> Result<String, String> {
        app.refresh_chrome();
        let (frames, messages) = app.window_counts();
        let cell = app.cell();
        let mut json = Json::default();
        json.text("id", &app.window_id().to_string());
        user_state(&mut json, app);
        json.text("title", app.title())
            .raw("keyboard", app.has_keyboard())
            .raw("frames", frames)
            .raw("messages", messages)
            .raw("raise_requests", app.window().raise_requests())
            .raw("background_shows", app.window().background_shows())
            .raw("flash_requests", app.window().flash_requests())
            .raw("flashing", app.window().is_flashing())
            .raw("drop_aim", layout::rect_or_null(app.drop_aim().as_ref()))
            .text("cursor", cursor_name(app.cursor()))
            // The size of the text in this window, which zooming changes.
            .raw("cell_width", cell.width)
            .raw("cell_height", cell.height)
            .text("font", app.font_family())
            .raw("colors", colors_json(&app.palette()));
        if self.options.capture.is_some() {
            json.raw("drawn_is_current", drawn_is_current(app)?);
        }
        Ok(json.finish())
    }

    /// Asks for the next tab and waits for the frame that shows it. Returns
    /// when to look again, or `None` once all switches are done.
    fn switch(
        &mut self,
        app: &mut App,
        switching: &mut Switching,
        times: usize,
        now: Instant,
    ) -> Result<Option<Instant>, String> {
        if let Some((asked, frames)) = switching.waiting {
            match app.counters.last_present {
                Some(shown) if app.counters.frames > frames => {
                    let took = shown.saturating_duration_since(asked);
                    switching.times.push(took.as_secs_f64() * 1000.0);
                    switching.waiting = None;
                    switching.next = now + SWITCH_GAP;
                }
                _ if now >= asked + SWITCH_LIMIT => {
                    return Err("--switch: no frame followed a switch".to_owned());
                }
                _ => return Ok(Some(asked + SWITCH_LIMIT)),
            }
        }
        if now < switching.next {
            return Ok(Some(switching.next));
        }
        if switching.times.len() >= times {
            return Ok(None);
        }
        let asked = Instant::now();
        let frames = app.counters.frames;
        if app.run_command(Command::TabNext)? != Executed::Done {
            return Err("--switch: the next tab could not be shown".to_owned());
        }
        switching.waiting = Some((asked, frames));
        Ok(Some(asked + SWITCH_LIMIT))
    }

    fn tick(&mut self, app: &mut App) -> Result<Tick, String> {
        let now = Instant::now();
        let next = match std::mem::replace(&mut self.phase, Phase::Done) {
            // The panes need not have started, and those that wait for the
            // first frame have not.
            Phase::Starting if self.options.at_once => {
                self.begin(app, now)?;
                now
            }
            Phase::Starting => {
                let all = self.all_ready(app, now);
                if all || now >= self.started + START_LIMIT {
                    self.ready_in_time = all;
                    let settle = match self.options.mode {
                        WorkspaceMode::HiddenLoad { .. } => LOAD_SETTLE,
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
                if self.why_refused(0).is_some() {
                    return self.finish(app);
                }
                now
            }
            Phase::Waiting(end) if now >= end => return self.finish(app),
            Phase::Waiting(end) => {
                self.phase = Phase::Waiting(end);
                end
            }
            Phase::Keys(mut keys) => {
                match type_keys(&app.window(), ECHO_PLACE, app, &mut keys, now)? {
                    Some(next) => {
                        self.phase = Phase::Keys(keys);
                        next
                    }
                    None => {
                        let tick = self.finish(app)?;
                        self.results.push(("latency", latency_report(&keys)?));
                        if let WorkspaceMode::Latency {
                            hidden_flood: true, ..
                        } = self.options.mode
                        {
                            let last = flood_pane(app).and_then(|id| flood_line(app, id));
                            self.results.push(("flood", flood_report(keys.flood, last)));
                        }
                        return Ok(tick);
                    }
                }
            }
            Phase::Switching(mut switching) => {
                let times = match self.options.mode {
                    WorkspaceMode::Switch { times } => times as usize,
                    _ => 0,
                };
                match self.switch(app, &mut switching, times, now)? {
                    Some(next) => {
                        self.phase = Phase::Switching(switching);
                        next
                    }
                    None => {
                        let tick = self.finish(app)?;
                        let mut json = Json::default();
                        json.raw("switches", switching.times.len());
                        if !switching.times.is_empty() {
                            json.raw("present_ms", summary(&mut switching.times)?);
                        }
                        self.results.push(("switch", json.finish()));
                        return Ok(tick);
                    }
                }
            }
            Phase::Playing(step, due) if now >= due => {
                if let Some((event, on_top)) = self.gesture.pop_front() {
                    app.script_pointer(on_top);
                    app.window().inject(event);
                    let next = now + STEP_GAP;
                    self.phase = Phase::Playing(step, next);
                    next
                } else if matches!(self.steps.get(step), Some(WorkspaceStep::Quit)) {
                    self.steps_run = step + 1;
                    return self.finish(app);
                } else if let Some(&WorkspaceStep::Ticks(ticks)) = self.steps.get(step) {
                    let (done, next) = self.await_ticks(ticks, app, now)?;
                    let step = step + usize::from(done);
                    self.steps_run = step;
                    self.phase = Phase::Playing(step, next);
                    next
                } else if let Some(late) = self
                    .steps
                    .get(step)
                    .and_then(|step| send_awaited(step, app))
                {
                    let since = *self.waited_since.get_or_insert(now);
                    if now.duration_since(since) > SEND_LIMIT {
                        return Err(format!("--keys: {late}"));
                    }
                    self.phase = Phase::Playing(step, now + POLL);
                    now + POLL
                } else if let Some(late) = self
                    .steps
                    .get(step)
                    .and_then(|step| shell_awaited(step, app))
                {
                    let since = *self.waited_since.get_or_insert(now);
                    if now.duration_since(since) > SHELL_LIMIT {
                        return Err(format!("--keys: {late}"));
                    }
                    self.phase = Phase::Playing(step, now + POLL);
                    now + POLL
                } else if matches!(
                    self.steps.get(step),
                    Some(&WorkspaceStep::Served(n)) if app.counters.requests < n
                ) || matches!(
                    self.steps.get(step),
                    Some(&WorkspaceStep::Events(n)) if app.event_record().delivered < n
                ) || matches!(self.steps.get(step), Some(WorkspaceStep::Asked))
                    && app.view_state().prompt.is_none()
                    || matches!(self.steps.get(step), Some(WorkspaceStep::CopyOffered))
                        && !copy_offered(app)
                {
                    if matches!(self.steps.get(step), Some(WorkspaceStep::CopyOffered)) {
                        let since = *self.waited_since.get_or_insert(now);
                        if now.duration_since(since) > COPY_LIMIT {
                            return Err("--keys: untilcopy: no zone that copies came".to_owned());
                        }
                    }
                    self.phase = Phase::Playing(step, now + POLL);
                    now + POLL
                } else if step < self.steps.len() {
                    self.waited_since = None;
                    let mut pause = self.play(step, app)?;
                    let mut step = step + 1;
                    // At once means in one turn, up to the first pause: the
                    // turn after this one draws the first frame.
                    while self.options.at_once
                        // What is injected is read after the turn, and the
                        // check of a key is of what is on the screen now.
                        && !self.dropped.typed()
                        && pause <= STEP_GAP
                        && self.gesture.is_empty()
                        && !matches!(
                            self.steps.get(step),
                            None | Some(
                                WorkspaceStep::Served(_)
                                    | WorkspaceStep::Events(_)
                                    | WorkspaceStep::Asked
                                    | WorkspaceStep::CopyOffered
                                    | WorkspaceStep::SendOffered
                                    | WorkspaceStep::Sending(_)
                                    | WorkspaceStep::Sent
                                    | WorkspaceStep::Ticks(_)
                                    | WorkspaceStep::Prompted(_)
                                    | WorkspaceStep::Noticed(_)
                                    | WorkspaceStep::Exited
                                    | WorkspaceStep::TextShown(_)
                                    | WorkspaceStep::Quit
                            )
                        )
                    {
                        pause = self.play(step, app)?;
                        step += 1;
                    }
                    let next = now + pause;
                    self.steps_run = step;
                    self.phase = Phase::Playing(step, next);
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
        if matches!(self.options.mode, WorkspaceMode::Script { .. }) {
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
            WorkspaceMode::Script { run_ms, .. } => run_ms,
            _ => 0,
        };
        self.started + Duration::from_millis(u64::from(ms))
    }
}

/// Whether a drag over the window being served is on a zone that copies.
fn copy_offered(app: &App) -> bool {
    app.drag_view()
        .is_some_and(|view| view.hot == Some(Zone::Copy) && !view.checking && !view.sends)
}

/// Whether a drag over the window being served is on a zone that sends.
fn send_offered(app: &App) -> bool {
    app.drag_view()
        .is_some_and(|view| view.hot == Some(Zone::Copy) && view.sends)
}

/// What to say of a step that waits for a send, if it has to wait on.
fn send_awaited(step: &WorkspaceStep, app: &App) -> Option<&'static str> {
    let send = || app.focused_pane().and_then(|pane| app.send_view(pane));
    let (waits, late) = match *step {
        WorkspaceStep::SendOffered => (!send_offered(app), "untilsend: no zone that sends came"),
        WorkspaceStep::Sending(bytes) => (
            send().is_none_or(|send| send.bytes_done < bytes),
            "untilsending: so much was not sent",
        ),
        // There is a send from the drop on, through the question, the second
        // look and the run, until its result is shown; a drop that is still
        // looked at may turn into one.
        WorkspaceStep::Sent => (
            send().is_some() || app.drop_waits(),
            "untilsent: the send did not end",
        ),
        _ => return None,
    };
    waits.then_some(late)
}

/// The search bar of a pane.
fn search_json(view: &SearchView) -> String {
    let marks: Vec<String> = view
        .marks
        .iter()
        .map(|&(row, first, end, current)| {
            let mark = if current { "*" } else { "" };
            format!("{row},{first},{end}{mark}")
        })
        .collect();
    let mut json = Json::default();
    json.text("text", &view.text)
        .raw("selected", view.selected)
        .raw("keys", view.has_keys)
        .text("status", &view.status)
        .raw("matches", view.matches)
        .raw("partial", view.partial)
        .raw("offset", view.offset)
        .raw("history", view.history)
        .list("marks", marks.iter().map(String::as_str));
    match view.current {
        Some(current) => json.raw("current", current),
        None => json.raw("current", "null"),
    };
    match &view.bar {
        Some((rect, says)) => {
            json.raw("bar", layout::rect_or_null(Some(rect)))
                .text("says", says);
        }
        None => {
            json.raw("bar", "null");
        }
    }
    json.finish()
}

/// The send of dropped files of a pane, or `null`.
fn send_json(view: Option<SendView>) -> String {
    let Some(view) = view else {
        return "null".to_owned();
    };
    let mut json = Json::default();
    json.raw("running", view.running)
        .raw("files_done", view.files_done)
        .raw("bytes_done", view.bytes_done)
        .text("line", view.line.as_deref().unwrap_or(""));
    json.finish()
}

/// The windows that are open, in the order they were opened.
fn window_ids(app: &App) -> Vec<WindowId> {
    let windows = app.workspace().windows().iter();
    windows.map(|window| window.id).collect()
}

/// The focus of the window being served, the name being typed in it and the
/// question that waits there.
fn user_state(json: &mut Json, app: &App) {
    match app.focused_pane() {
        Some(pane) => json.text("focus", &pane.to_string()),
        None => json.raw("focus", "null"),
    };
    match app.naming_view() {
        Some((kind, id, text)) => {
            let mut naming = Json::default();
            naming.text(kind, &id).text("text", text);
            json.raw("naming", naming.finish())
        }
        None => json.raw("naming", "null"),
    };
    match app.close_question() {
        Some((pane, text, about)) => {
            let mut question = Json::default();
            question
                .text("pane", &pane.to_string())
                .text("text", text)
                .text("about", &about);
            json.raw("question", question.finish())
        }
        None => json.raw("question", "null"),
    };
}

/// The colours in force for a palette: `null` for a selection that swaps the
/// two colours of a cell.
fn colors_json(palette: &Palette) -> String {
    let hex = |color: u32| format!("#{color:06x}");
    let mut json = Json::default();
    let selection = selection_colors(palette);
    for (index, &name) in COLOR_NAMES.iter().enumerate() {
        let color = match name {
            "foreground" => Some(packed(palette.foreground)),
            "background" => Some(packed(palette.background)),
            "cursor" => Some(packed(palette.color(NamedColor::Cursor as usize))),
            "selection_foreground" => selection.map(|(text, _)| text),
            "selection_background" => selection.map(|(_, behind)| behind),
            // The ANSI colours are the last names.
            _ => (index + palette.ansi.len())
                .checked_sub(COLOR_NAMES.len())
                .map(|ansi| packed(palette.color(ansi))),
        };
        match color {
            Some(color) => json.text(name, &hex(color)),
            None => json.raw(name, "null"),
        };
    }
    json.finish()
}

/// Whether what has been drawn of the window being served is what a complete
/// redraw shows.
fn drawn_is_current(app: &mut App) -> Result<bool, String> {
    let drawn = app.capture_drawn().map_err(render_error)?;
    let whole = app.capture().map_err(render_error)?;
    Ok(drawn == whole)
}

/// The layout of everything that is open, as the report has it.
fn layout_report(app: &mut App) -> layout::LayoutReport {
    let windows = window_ids(app)
        .into_iter()
        .filter_map(|id| app.in_window(id, |app| window_report(app)).flatten())
        .collect();
    layout::LayoutReport { windows }
}

/// The layout of the window being served.
fn window_report(app: &App) -> Option<layout::WindowReport> {
    app.workspace()
        .window(app.window_id())
        .map(|window| layout::WindowReport {
            id: window.id,
            active_tab: window.active,
            activation_requests: app.activation_requests(),
            tab_bar: app.tab_bar(),
            tabs: window
                .tabs
                .iter()
                .map(|tab| layout::TabReport {
                    id: tab.id,
                    name: tab.name.clone(),
                    color: tab.color.map(|color| color.to_string()),
                    focus: tab.focus,
                    zoomed: tab.zoomed,
                    broadcast: tab.broadcast,
                    tree: tab.tree.root().clone(),
                    panes: tab.tree.panes().map(|id| pane_report(app, id)).collect(),
                })
                .collect(),
            dividers: app.dividers().to_vec(),
            present: app.presented_rects(),
        })
}

fn pane_report(app: &App, id: PaneId) -> layout::PaneReport {
    let entry = app.workspace().pane(id);
    let record = app.record(id);
    let visible = record.as_ref().is_some_and(|record| record.visible);
    let header = record.as_ref().and_then(|record| record.header.clone());
    let (header, header_text) = header.unzip();
    layout::PaneReport {
        id,
        name: entry.and_then(|entry| entry.name.clone()),
        color: entry.and_then(|entry| entry.color.map(|color| color.to_string())),
        jump: entry.and_then(|entry| entry.jump),
        header,
        header_text,
        body: record
            .as_ref()
            .filter(|record| record.visible)
            .map(|record| record.info.screen.frame().rect),
        cells: record.map_or((0, 0), |record| (record.grid.columns, record.grid.rows)),
        visible,
    }
}

/// What a pane was started with.
fn launch_json(launch: &LaunchFacts) -> String {
    let mut json = Json::default();
    json.text("program", &launch.program);
    json.list("args", launch.args.iter().map(String::as_str));
    json.raw("instead_of_shell", launch.instead_of_shell);
    for (key, value) in [
        ("profile", &launch.profile),
        ("cwd", &launch.cwd),
        ("run", &launch.run),
    ] {
        match value {
            Some(value) => json.text(key, value),
            None => json.raw(key, "null"),
        };
    }
    match launch.cwd_from {
        Some(from) => json.text("cwd_from", from),
        None => json.raw("cwd_from", "null"),
    };
    json.finish()
}

pub(super) fn cursor_name(cursor: PointerShape) -> &'static str {
    match cursor {
        PointerShape::Arrow => "arrow",
        PointerShape::SizeWE => "size_we",
        PointerShape::SizeNS => "size_ns",
        PointerShape::Move => "move",
        PointerShape::Text => "text",
        PointerShape::No => "no",
        PointerShape::Hand => "hand",
    }
}

/// What the report says became of a command.
fn outcome(result: Result<Executed, String>) -> String {
    match result {
        Ok(Executed::Done) => "done".to_owned(),
        Ok(Executed::Nothing) => "nothing".to_owned(),
        Ok(Executed::Disabled) => "disabled".to_owned(),
        Err(error) => format!("refused: {error}"),
    }
}

/// Everything that has to be read before the panes are closed.
fn report(app: &mut App, driver: &mut Driver<'_>) -> Result<Json, String> {
    driver.collect_menu(app);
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
    let about_took_it = app.about_view().is_some_and(|(_, about)| about.foreground);
    let took_focus = app.counters.took_focus || app.is_foreground() || about_took_it;
    let (width, height) = app.window().client_size()?;
    let cell = app.cell();

    let mut json = Json::default();
    json.text("kind", "workspace").text(
        "mode",
        match options.mode {
            WorkspaceMode::Script { .. } => "script",
            WorkspaceMode::Idle { .. } => "idle",
            WorkspaceMode::HiddenLoad {
                hidden_flood: false,
                ..
            } => "hidden_load",
            WorkspaceMode::HiddenLoad {
                hidden_flood: true, ..
            } => "hidden_flood",
            WorkspaceMode::Switch { .. } => "switch",
            WorkspaceMode::Latency {
                hidden_flood: false,
                ..
            } => "latency",
            WorkspaceMode::Latency {
                hidden_flood: true, ..
            } => "latency_hidden_flood",
        },
    );
    let (device, adapter) = app.device().ok_or("there is no graphics device")?;
    json.text("device", device.name()).text("adapter", adapter);
    // First, so that a run that cannot be used is seen to be one.
    let occluded = end.occluded - start.occluded;
    driver.refusal = driver.why_refused(occluded);
    json.raw("all_panes_running", driver.stopped.is_empty())
        .raw("occluded_presents", occluded)
        .raw("window_covered", driver.covered)
        .raw("startup", startup_report(app.start_times())?);

    let mut panes = Vec::new();
    for Spot { window, place, id } in all_panes(app) {
        let history = app.history_of(id);
        let record = app.record(id).ok_or("a pane is gone")?;
        let changes = end.changes.get(&id).copied().unwrap_or(0)
            - start.changes.get(&id).copied().unwrap_or(0);
        let mut part = Json::default();
        part.text("id", &id.to_string())
            .text("window", &window.to_string())
            .raw("tab", place.1 + 1)
            .raw("cols", record.grid.columns)
            .raw("rows", record.grid.rows)
            .text("state", &state_name(record.info.state))
            .raw("copies_with_changes", changes);
        match history {
            Some(history) => part.raw("history", history),
            None => part.raw("history", "null"),
        };
        panes.push(part.finish());
    }
    let mut windows = Vec::new();
    for (id, &(frames, messages)) in &end.windows {
        // One that was opened in between began with nothing.
        let (frames_before, messages_before) = start.windows.get(id).copied().unwrap_or((0, 0));
        let present = app.in_window(*id, |app| app.presented_rects()).flatten();
        let mut part = Json::default();
        part.text("id", &id.to_string())
            .raw("frames", frames - frames_before)
            .raw("window_messages", messages - messages_before)
            .raw("present", layout::rects_or_null(present.as_deref()));
        windows.push(part.finish());
    }
    let frames = end.frames - start.frames;
    json.raw("windows", options.windows)
        .raw("window_reports", format_args!("[{}]", windows.join(",")))
        .raw("tabs", options.tabs)
        .raw("panes", panes.len())
        .raw("width", width)
        .raw("height", height)
        .raw("dpi", app.window().dpi()?)
        .raw("cell_width", cell.width)
        .raw("cell_height", cell.height)
        .raw("ready_in_time", driver.ready_in_time)
        .raw("frames", frames)
        .raw("frames_total", app.counters.frames)
        .raw("window_messages", end.messages - start.messages)
        .raw("hidden_looks", end.hidden_looks - start.hidden_looks)
        .raw("pty_resizes", end.pty_resizes - start.pty_resizes);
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
    json.raw("private_bytes", memory.private_bytes)
        .raw("working_set", memory.working_set)
        .raw("peak_working_set", memory.peak_working_set)
        .raw("threads", threads)
        .raw("handles", handles)
        .raw("child_processes", children.len());
    for (key, value) in &driver.results {
        json.raw(key, value);
    }
    json.raw("pane_reports", format_args!("[{}]", panes.join(",")));
    if !driver.commands.is_empty() {
        json.raw("commands", format_args!("[{}]", driver.commands.join(",")));
    }
    settings_report::add(&mut json, app);
    if !driver.menus.is_empty() {
        json.raw("menus", format_args!("[{}]", driver.menus.join(",")));
    }
    if matches!(options.mode, WorkspaceMode::Script { .. }) {
        // Fewer run than there are when `--run-ms` ran out first.
        let unsent = usize::from(!driver.gesture.is_empty());
        json.raw("steps_total", driver.steps.len())
            .raw("steps_run", driver.steps_run.saturating_sub(unsent));
        if !driver.ticked.is_empty() {
            json.raw("ticked", format_args!("[{}]", driver.ticked.join(",")));
        }
        if !driver.snaps.is_empty() {
            json.raw("snaps", format_args!("[{}]", driver.snaps.join(",")));
        }
        json.raw("final", driver.snap(app)?);
    }
    json.raw("took_focus", took_focus);
    if let Some(path) = &options.capture
        && !app.is_closed()
    {
        // What is on screen, not a redraw of it: the picture shows a change
        // that was missed.
        let drawn = app.capture_drawn().map_err(render_error)?;
        write_png(path, drawn.width, drawn.height, &drawn.pixels)?;
        let whole = app.capture().map_err(render_error)?;
        json.raw("capture_is_current", drawn == whole);
    }
    Ok(json)
}

/// The moments of the start, in milliseconds since the process was created;
/// `null` for what has not happened.
fn startup_report(times: StartTimes) -> Result<String, String> {
    let created = sampling(process::times())?.created;
    Ok(startup_json(times, created))
}

fn startup_json(times: StartTimes, created: u64) -> String {
    let since = |at: u64| at.saturating_sub(created) as f64 / 10_000.0;
    let mut json = Json::default();
    json.ms("window_ms", since(times.window));
    for (key, value) in [
        ("device_ms", times.device.map(since)),
        ("surface_ms", times.surface.map(since)),
        ("first_frame_ms", times.first_frame.map(since)),
        ("first_frame_cpu_ms", times.first_frame_cpu_ms),
        ("filled_frame_ms", times.filled_frame.map(since)),
        ("last_launch_ms", times.last_launch.map(since)),
        ("all_running_ms", times.all_running.map(since)),
    ] {
        match value {
            Some(value) => json.ms(key, value),
            None => json.raw(key, "null"),
        };
    }
    json.finish()
}

/// The settings of a run and the shell of its panes. Only a file that is named
/// is read: never that of the user. No editor is ever started.
fn preferences(options: &WorkspaceOptions, system: &Path) -> (Preferences, ShellCommand) {
    let editor = Editor::Recorded(Vec::new());
    let mut preferences = match &options.settings {
        Some(path) => Preferences::load(Some(path.clone()), editor, system),
        None => Preferences::built_in(editor, system),
    };
    if let Some(path) = &options.shell {
        preferences.force_shell(ShellCommand::new(path.clone(), options.args.clone()));
    }
    let shell = preferences.shell().clone();
    (preferences, shell)
}

/// What each pane of the start runs, window by window and tab by tab in reading
/// order.
fn shells(options: &WorkspaceOptions, base: &ShellCommand, own: &Path) -> Vec<ShellCommand> {
    let emit = |args: &[&str]| {
        let all = ["dev", "emit"]
            .iter()
            .chain(args)
            .map(|&arg| arg.to_owned());
        ShellCommand::new(own, all.collect::<Vec<_>>())
    };
    let per_tab = usize::from(options.grid.0) * usize::from(options.grid.1);
    let seconds = match options.mode {
        WorkspaceMode::HiddenLoad { seconds, .. } => seconds + AGENT_MARGIN_S,
        _ => 0,
    };
    (0..options.windows as usize)
        .flat_map(|window| (0..options.tabs as usize).map(move |tab| (window, tab)))
        .flat_map(|(window, tab)| (0..per_tab).map(move |pane| (window, tab, pane)))
        .map(
            |(window, tab, pane)| match role(&options.mode, window, tab, pane) {
                Role::Shell => base.clone(),
                Role::Agent => emit(&["agent", "--seconds", &seconds.to_string()]),
                Role::Flood => emit(&["flood", "--bytes", &FLOOD_BYTES.to_string()]),
                Role::Echo => emit(&["echo"]),
            },
        )
        .collect()
}

/// Refuses the session file of the user, and anything else in the folder of
/// their settings: a developer run keeps its session elsewhere.
fn check_session_file(named: &Path, users: Option<PathBuf>) -> Result<PathBuf, String> {
    let file = std::path::absolute(named).map_err(|e| format!("--session: {e}"))?;
    let lower = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    let within = |path: &Path, folder: &Path| lower(path).starts_with(lower(folder));
    // As the file system names a path, which sees through links and short
    // names: the nearest part of it that is there, with the rest as written.
    let real = |path: &Path| {
        path.ancestors().find_map(|there| {
            let rest = path.strip_prefix(there).ok()?;
            Some(there.canonicalize().ok()?.join(rest))
        })
    };
    let inside = users
        .as_deref()
        .and_then(Path::parent)
        .is_some_and(|folder| {
            within(&file, folder)
                || real(&file)
                    .zip(real(folder))
                    .is_some_and(|(file, folder)| within(&file, &folder))
        });
    if inside {
        return Err("--session: the folder of your settings is not for developer runs".to_owned());
    }
    Ok(file)
}

pub fn run(options: WorkspaceOptions) -> Result<(), String> {
    let session_file = options
        .session
        .as_deref()
        .map(|file| check_session_file(file, app::settings_file()))
        .transpose()?;
    // What cannot be done is said before anything is started.
    let steps = match &options.mode {
        WorkspaceMode::Script {
            keys: Some(keys), ..
        } => script::parse_workspace(keys)?,
        _ => Vec::new(),
    };
    let layout = options
        .layout
        .as_deref()
        .map(layout_files::read_hand_written)
        .transpose()?;
    let (preferences, base) = preferences(&options, &platform::system_directory()?);
    let own = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
    let settings = Settings {
        shells: shells(&options, &base, &own),
        cells: options.cells,
        device: options.device,
        activate: false,
        clipboard: ClipboardChoice::Private(None),
        trace_input: false,
        preferences,
        serve: match &options.pipe {
            Some(name) => {
                pipe::check_name(name).map_err(|e| format!("--pipe: {e}"))?;
                Serve::Named(name.clone())
            }
            None => Serve::Nobody,
        },
    };
    let started = Instant::now();
    let tabs = options.tabs as usize;
    let windows = options.windows as usize;
    let mut settings = settings;
    let mut claim_time = None;
    // As the program does: a start that a command asked for opens nothing of
    // the last run, and one beside another program leaves the session alone.
    let mut holds = true;
    if let Some(start) = options.instance {
        // The same decisions as those of a start of the program.
        let name = options.pipe.clone().unwrap_or_default();
        claim_time = Some(instance::claim_time()?);
        settings.serve = match start {
            InstanceStart::Bare => match instance::bare_start(Ok(name.clone()), false)? {
                instance::Bare::HandedOver => return say(&options, "sent"),
                instance::Bare::Run(serve) => {
                    holds = instance::holds(&serve, &name);
                    serve
                }
            },
            InstanceStart::Started => {
                let preferences = &settings.preferences;
                let begin = instance::await_start(
                    &name,
                    preferences.settings(),
                    &base,
                    |shell| preferences.resolve_shell(shell),
                    instance::FIRST_REQUEST,
                )?;
                match begin {
                    instance::Begin::Start(serve) => serve,
                    instance::Begin::Yielded => return say(&options, "yielded"),
                    instance::Begin::Ended(how) => return say(&options, how),
                }
            }
        };
    }
    // As in the program, a run that a command started has no session.
    let plain = options.instance != Some(InstanceStart::Started);
    let session = session_file.filter(|_| holds && plain);
    let mut session_found = None;
    let started_app = match session {
        Some(session) => {
            app::start_with_session(settings, windows, tabs, options.grid, base, session).map(
                |(app, found)| {
                    session_found = Some(found);
                    app
                },
            )
        }
        None => app::start_tabs(settings, windows, tabs, options.grid, base),
    };
    let app = match started_app {
        Ok(app) => app,
        Err(error) => {
            if options.instance.is_some() {
                say(&options, "failed")?;
            }
            return Err(error);
        }
    };
    // The run ends by its own rules, also when a script closed every tab.
    // What a script does with the mouse does not come through the window.
    app::with_app(&app, App::ignore_pointer)?;
    app::with_app(&app, App::keep_running)?;
    app::with_app(&app, App::time_start)?;
    if let Some(text) = &layout {
        let opened = app::with_app(&app, |app| app.open_layout_text(text))?;
        if let Err(error) = opened {
            // No shell must outlive the failed start.
            app::with_app(&app, App::close)?;
            return Err(error);
        }
    }
    let mut driver = Driver {
        options: &options,
        phase: Phase::Starting,
        started,
        ready_in_time: false,
        start: None,
        end: None,
        results: Vec::new(),
        steps,
        steps_run: 0,
        tick_wait: None,
        ticked: Vec::new(),
        gesture: VecDeque::new(),
        pointer_pane: 0,
        drag_at: None,
        dropped: DroppedPaths::default(),
        waited_since: None,
        base_changes: BTreeMap::new(),
        snaps: Vec::new(),
        commands: Vec::new(),
        menus: Vec::new(),
        popup: None,
        stopped: Vec::new(),
        covered: false,
        refusal: None,
    };
    let result = app::message_loop(&app, |app| driver.tick(app));
    // The panes are closed on every way out.
    let reported = app::with_app(&app, |app| {
        let mut report = report(app, &mut driver)?;
        if let Some(found) = &session_found {
            report.raw("session", session_json(app, found)?);
        }
        Ok::<_, String>(report)
    });
    let closing = close_panes(&app);
    drop(app);
    result?;
    let mut json = reported??;
    closing?.add_to(&mut json);
    if let Some(claim) = claim_time {
        json.raw("claim_us", claim.as_micros());
    }
    write_report(&options, &json.finish())?;
    driver.refusal.map_or(Ok(()), Err)
}

/// What the start found in the session file, and what would be written to it
/// now, with how long that took to describe.
fn session_json(app: &App, found: &SessionFound) -> Result<String, String> {
    let mut json = Json::default();
    json.raw("restored", found.restored);
    match &found.problem {
        Some(problem) => json.text("problem", problem),
        None => json.raw("problem", "null"),
    };
    let described = Instant::now();
    let text = app.session_text()?;
    json.ms("describe_ms", described.elapsed().as_secs_f64() * 1000.0);
    match text {
        Some(text) => json.text("open", &text),
        None => json.raw("open", "null"),
    };
    Ok(json.finish())
}

/// Writes the report where the options say.
fn write_report(options: &WorkspaceOptions, report: &str) -> Result<(), String> {
    match &options.report {
        Some(path) => std::fs::write(path, report)
            .map_err(|e| format!("writing {} failed: {e}", path.display())),
        None => print_line(report),
    }
}

/// The report of a start that opened no window.
fn say(options: &WorkspaceOptions, role: &str) -> Result<(), String> {
    write_report(options, &format!(r#"{{"role":"{role}"}}"#))
}

/// What the report says about the settings and the menus.
mod settings_report {
    use super::super::report::Json;
    use crate::app::{App, MenuLine, MenuRecord};

    /// The settings in force, what was wrong with their file and what the
    /// editor was asked to open.
    pub fn add(json: &mut Json, app: &App) {
        let preferences = app.preferences();
        let settings = preferences.settings();
        let mut part = Json::default();
        match preferences.summary() {
            Some(summary) => part.text("summary", summary),
            None => part.raw("summary", "null"),
        };
        part.list(
            "problems",
            preferences.log_lines().iter().map(String::as_str),
        )
        .text("tab_bar", &format!("{:?}", settings.tab_bar))
        .text("pane_header", &format!("{:?}", settings.pane_header))
        .raw("menu_bar", settings.menu_bar)
        .raw("restore_session", settings.restore_session)
        .raw("scrollback", preferences.scrollback())
        .raw("font_size", settings.font_size);
        match preferences.font_family() {
            Some(family) => part.text("font_family", family),
            None => part.raw("font_family", "null"),
        };
        part.text("shell", &preferences.shell().program.to_string_lossy());
        json.raw("settings", part.finish())
            .raw("menu_bar_shown", app.has_menu_bar());
        let requests: Vec<_> = preferences
            .editor_requests()
            .iter()
            .map(|path| path.to_string_lossy())
            .collect();
        json.list("editor_requests", requests.iter().map(|path| path.as_ref()));
    }

    /// A popup that would have opened, with where.
    pub fn popup(record: &MenuRecord) -> String {
        let mut json = Json::default();
        json.text("menu", &record.popup.name())
            .raw("at", format_args!("[{},{}]", record.at.0, record.at.1))
            .raw("items", items(&record.lines));
        json.finish()
    }

    /// The items of a menu with their shortcut and state.
    pub fn menu(name: &str, lines: &[MenuLine]) -> String {
        let mut json = Json::default();
        json.text("menu", name).raw("items", items(lines));
        json.finish()
    }

    fn items(lines: &[MenuLine]) -> String {
        let items: Vec<String> = lines
            .iter()
            .map(|line| {
                let mut part = Json::default();
                part.text("command", &format!("{}{}", line.path, line.command.id()))
                    .text("shortcut", line.shortcut.as_deref().unwrap_or(""))
                    .raw("enabled", line.state.enabled)
                    .raw("checked", line.state.checked);
                part.finish()
            })
            .collect();
        format!("[{}]", items.join(","))
    }
}

/// What `snap` says about the layout, as plain values that whoever owns the
/// windows fills in, and the JSON of it.
pub mod layout {
    use t3k_core::model::{Axis, DividerPlace, Node, PaneId, Rect, TabId, WindowId};

    use super::super::report::Json;
    use crate::app::TabBarView;
    use crate::frame::chrome::TabHit;

    /// Everything that is open.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct LayoutReport {
        pub windows: Vec<WindowReport>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct WindowReport {
        pub id: WindowId,
        pub active_tab: TabId,
        /// How often the window asked to be brought to the front; a window of
        /// `dev workspace` only counts these requests.
        pub activation_requests: u32,
        /// `None` without one.
        pub tab_bar: Option<TabBarView>,
        /// In the order of the tab bar.
        pub tabs: Vec<TabReport>,
        /// Those of the visible tab, in the order of `Solved::dividers`, which
        /// is the order `divider:N` counts in.
        pub dividers: Vec<DividerPlace>,
        /// The rectangles of the last present; empty when it was of the whole
        /// window, `None` when there was none yet.
        pub present: Option<Vec<Rect>>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct TabReport {
        pub id: TabId,
        /// The name the user gave.
        pub name: Option<String>,
        /// A palette name or `#rrggbb`.
        pub color: Option<String>,
        pub focus: PaneId,
        pub zoomed: Option<PaneId>,
        /// What is typed into one pane of the tab goes to all of them.
        pub broadcast: bool,
        /// The root of the tab's tree.
        pub tree: Node,
        /// In reading order, which is the order `pane:N` counts in.
        pub panes: Vec<PaneReport>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct PaneReport {
        pub id: PaneId,
        /// The name the user gave.
        pub name: Option<String>,
        /// A palette name or `#rrggbb`.
        pub color: Option<String>,
        /// The quick jump slot, 1 to 9.
        pub jump: Option<u8>,
        /// `None` without a header, or when the pane is not placed.
        pub header: Option<Rect>,
        /// What the header says.
        pub header_text: Option<String>,
        /// `None` when the pane is not placed: in a tab that has not been laid
        /// out, or behind a zoomed pane.
        pub body: Option<Rect>,
        /// Columns and rows of the pane's grid, which it keeps while hidden.
        pub cells: (u16, u16),
        pub visible: bool,
    }

    impl LayoutReport {
        /// One line of JSON. Identifiers are written like `w1`, `t3`, `p12`
        /// and `s4`, rectangles in pixels of the client area.
        pub fn json(&self) -> String {
            let mut json = Json::default();
            json.raw("windows", array(&self.windows, window));
            json.finish()
        }
    }

    pub fn rects_or_null(rects: Option<&[Rect]>) -> String {
        rects.map_or_else(|| "null".to_owned(), |rects| array(rects, rect))
    }

    fn array<T>(items: &[T], write: impl Fn(&T) -> String) -> String {
        let items: Vec<String> = items.iter().map(write).collect();
        format!("[{}]", items.join(","))
    }

    fn text_or_null(json: &mut Json, key: &str, value: Option<&str>) {
        match value {
            Some(value) => json.text(key, value),
            None => json.raw(key, "null"),
        };
    }

    fn rect(rect: &Rect) -> String {
        let mut json = Json::default();
        json.raw("x", rect.x)
            .raw("y", rect.y)
            .raw("width", rect.width)
            .raw("height", rect.height);
        json.finish()
    }

    pub(super) fn rect_or_null(value: Option<&Rect>) -> String {
        value.map_or_else(|| "null".to_owned(), rect)
    }

    fn axis(axis: Axis) -> &'static str {
        match axis {
            Axis::Row => "row",
            Axis::Column => "column",
        }
    }

    /// Adds a node of the tree to the object `json`, which for a child of a
    /// split holds its weight already. The depth is bounded by the number of
    /// panes of a tab.
    fn node(json: &mut Json, tree: &Node) {
        match tree {
            Node::Pane(pane) => {
                json.text("pane", &pane.to_string());
            }
            Node::Split(split) => {
                let children = array(&split.children, |child| {
                    let mut json = Json::default();
                    json.raw("weight", child.weight);
                    node(&mut json, &child.node);
                    json.finish()
                });
                json.text("split", &split.id.to_string())
                    .text("axis", axis(split.axis))
                    .raw("children", children);
            }
        }
    }

    /// What is under the pointer, such as `tab:t2` or `close:t2`.
    fn hover_name(hit: TabHit) -> String {
        match hit {
            TabHit::Tab(id) => format!("tab:{id}"),
            TabHit::Close(id) => format!("close:{id}"),
            TabHit::New => "new".to_owned(),
            TabHit::ScrollLeft => "scroll-left".to_owned(),
            TabHit::ScrollRight => "scroll-right".to_owned(),
            TabHit::Menu => "menu".to_owned(),
            TabHit::Empty => "empty".to_owned(),
        }
    }

    fn window(window: &WindowReport) -> String {
        let present = rects_or_null(window.present.as_deref());
        let tab_bar = window.tab_bar.as_ref().map_or_else(
            || "null".to_owned(),
            |bar| {
                let areas = array(&bar.tabs, |(id, area)| {
                    let mut json = Json::default();
                    json.text("id", &id.to_string()).raw("rect", rect(area));
                    json.finish()
                });
                let mut json = Json::default();
                json.raw("rect", rect(&bar.rect))
                    .text("text", &bar.text)
                    .raw("tabs", areas);
                text_or_null(&mut json, "hover", bar.hover.map(hover_name).as_deref());
                json.finish()
            },
        );
        let mut json = Json::default();
        json.text("id", &window.id.to_string())
            .text("active_tab", &window.active_tab.to_string())
            .raw("activation_requests", window.activation_requests)
            .raw("tab_bar", tab_bar)
            .raw("tabs", array(&window.tabs, tab))
            .raw("dividers", array(&window.dividers, divider))
            .raw("present", present);
        json.finish()
    }

    fn tab(tab: &TabReport) -> String {
        let mut tree = Json::default();
        node(&mut tree, &tab.tree);
        let zoomed = tab.zoomed.map(|pane| pane.to_string());
        let mut json = Json::default();
        json.text("id", &tab.id.to_string());
        text_or_null(&mut json, "name", tab.name.as_deref());
        text_or_null(&mut json, "color", tab.color.as_deref());
        json.text("focus", &tab.focus.to_string());
        text_or_null(&mut json, "zoomed", zoomed.as_deref());
        json.raw("broadcast", tab.broadcast)
            .raw("tree", tree.finish())
            .raw("panes", array(&tab.panes, pane));
        json.finish()
    }

    fn pane(pane: &PaneReport) -> String {
        let mut cells = Json::default();
        cells.raw("cols", pane.cells.0).raw("rows", pane.cells.1);
        let mut json = Json::default();
        json.text("id", &pane.id.to_string());
        text_or_null(&mut json, "name", pane.name.as_deref());
        text_or_null(&mut json, "color", pane.color.as_deref());
        match pane.jump {
            Some(slot) => json.raw("jump", slot),
            None => json.raw("jump", "null"),
        };
        json.raw("header", rect_or_null(pane.header.as_ref()));
        text_or_null(&mut json, "header_text", pane.header_text.as_deref());
        json.raw("body", rect_or_null(pane.body.as_ref()))
            .raw("cells", cells.finish())
            .raw("visible", pane.visible);
        json.finish()
    }

    fn divider(divider: &DividerPlace) -> String {
        let mut json = Json::default();
        json.text("split", &divider.split.to_string())
            .raw("index", divider.index)
            .text("axis", axis(divider.axis))
            .raw("rect", rect(&divider.rect));
        json.finish()
    }
}

#[cfg(test)]
mod start_tests {
    use super::*;

    #[test]
    fn the_start_is_reported_from_the_creation_of_the_process() {
        let mut times = StartTimes::default();
        times.window = 1_000_000 + 125_000;
        assert_eq!(
            startup_json(times, 1_000_000),
            r#"{"window_ms":12.500,"device_ms":null,"surface_ms":null,"first_frame_ms":null,"first_frame_cpu_ms":null,"filled_frame_ms":null,"last_launch_ms":null,"all_running_ms":null}"#
        );
        times.device = Some(1_000_000 + 600_000);
        times.surface = Some(1_000_000 + 650_000);
        times.first_frame = Some(1_000_000 + 900_000);
        times.first_frame_cpu_ms = Some(31.25);
        times.filled_frame = Some(1_000_000 + 4_000_000);
        times.last_launch = Some(1_000_000 + 1_200_000);
        times.all_running = Some(1_000_000 + 1_201_000);
        assert_eq!(
            startup_json(times, 1_000_000),
            r#"{"window_ms":12.500,"device_ms":60.000,"surface_ms":65.000,"first_frame_ms":90.000,"first_frame_cpu_ms":31.250,"filled_frame_ms":400.000,"last_launch_ms":120.000,"all_running_ms":120.100}"#
        );
    }
}

/// What the driver says is on top from the start. The windows of a script lie
/// under whatever is on the screen; whoever only watches uses the real pointer,
/// and the system is asked what is under it.
fn scripted_pointer(mode: &WorkspaceMode) -> Option<PointerOn> {
    matches!(mode, WorkspaceMode::Script { keys: Some(_), .. }).then_some(PointerOn::Source)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use t3k_core::model::{
        Axis, Child, DividerPlace, Node, PaneId, Rect, Split, SplitId, TabId, WindowId,
    };

    use super::layout::{LayoutReport, PaneReport, TabReport, WindowReport};
    use super::*;

    use crate::app::TabBarView;
    use crate::cli::{self, Command};
    use crate::frame::chrome::TabHit;

    #[test]
    fn only_a_script_says_what_is_under_the_pointer() {
        let script = |keys: Option<&str>| WorkspaceMode::Script {
            keys: keys.map(str::to_owned),
            run_ms: 1,
        };
        assert_eq!(
            scripted_pointer(&script(Some("snap"))),
            Some(PointerOn::Source)
        );
        assert_eq!(scripted_pointer(&script(None)), None);
        assert_eq!(scripted_pointer(&WorkspaceMode::Idle { ms: 1 }), None);
    }

    fn options(args: &[&str]) -> WorkspaceOptions {
        let all = ["dev", "workspace"].iter().chain(args);
        match cli::parse(all.map(OsString::from)) {
            Ok(Command::DevWorkspace(options)) => options,
            other => panic!("not a workspace command: {other:?}"),
        }
    }

    /// Only what fails before anything is started: a test opens no window.
    #[test]
    fn what_cannot_be_done_is_said_before_anything_starts() {
        let why = "--keys: 'tab:0': expected tab:N with N from 1 to 256";
        let result = run(options(&["--keys", "snap tab:0"]));
        assert_eq!(result, Err(why.to_owned()));
    }

    #[test]
    fn a_developer_run_cannot_keep_its_session_where_the_users_is() {
        let users = || {
            Some(PathBuf::from(
                r"C:\Users\a\AppData\Roaming\app\settings.json",
            ))
        };
        for theirs in [
            r"C:\Users\a\AppData\Roaming\app\session.json",
            r"c:\users\A\appdata\roaming\APP\other\s.json",
            r"C:\Users\a\AppData\Roaming\x\..\app\session.json",
        ] {
            let named = check_session_file(Path::new(theirs), users());
            assert!(named.is_err(), "{theirs}");
        }
        let elsewhere = Path::new(r"C:\Temp\run\session.json");
        assert_eq!(
            check_session_file(elsewhere, users()),
            Ok(elsewhere.to_path_buf())
        );
    }

    /// Regression: only the folder right above the file was looked up, so that
    /// a link to the settings folder with folders to be made below it passed.
    #[test]
    fn a_link_to_the_users_folder_does_not_get_around_that() {
        let name = format!("t3k-workspace-link-{}", std::process::id());
        let scratch = std::env::temp_dir().join(name);
        let theirs = scratch.join("settings-folder");
        std::fs::create_dir_all(&theirs).expect("a folder");
        let link = scratch.join("link");
        // A junction, which needs no rights: both ends are in the folder of
        // the test.
        let system = crate::platform::system_directory().expect("the system");
        let made = std::process::Command::new(system.join("cmd.exe"))
            .args(["/d", "/c", "mklink", "/j"])
            .args([&link, &theirs])
            .stdout(std::process::Stdio::null())
            .status()
            .expect("cmd");
        assert!(made.success());
        let users = || Some(theirs.join("settings.json"));
        for file in [
            link.join("session.json"),
            link.join("new").join("deeper").join("s.json"),
        ] {
            let named = check_session_file(&file, users());
            assert!(named.is_err(), "{}", file.display());
        }
        let elsewhere = scratch.join("new").join("session.json");
        assert!(check_session_file(&elsewhere, users()).is_ok());
        // The link alone first, and nothing it leads to.
        std::fs::remove_dir(&link).expect("unlinked");
        std::fs::remove_dir_all(&scratch).expect("removed");
    }

    #[test]
    fn settings_are_read_only_from_a_named_file() {
        let system = Path::new(r"C:\Windows\System32");
        let (built_in, shell) = preferences(&options(&[]), system);
        assert_eq!(shell, app::default_shell(system));
        assert_eq!(built_in.summary(), None);

        // A file that is not there is the defaults, and nothing is created.
        let missing = std::env::temp_dir().join(format!(
            "t3k-workspace-test-{}-no-such.json",
            std::process::id()
        ));
        let missing = missing.to_str().expect("a path in UTF-8");
        let (read, shell) = preferences(&options(&["--settings", missing]), system);
        assert_eq!(shell, app::default_shell(system));
        assert_eq!(read.summary(), None);
        assert!(!Path::new(missing).exists());

        // The shell of the command line goes before that of the settings.
        let forced = options(&["--shell", r"C:\a.exe", "--arg", "/d"]);
        let (_, shell) = preferences(&forced, system);
        assert_eq!(shell, ShellCommand::new(r"C:\a.exe", ["/d"]));
    }

    #[test]
    fn each_mode_puts_its_programs_into_their_panes() {
        let roles = |args: &[&str]| {
            let options = options(args);
            let per_tab = usize::from(options.grid.0) * usize::from(options.grid.1);
            (0..options.tabs as usize)
                .flat_map(|tab| (0..per_tab).map(move |pane| (tab, pane)))
                .map(|(tab, pane)| role(&options.mode, 0, tab, pane))
                .collect::<Vec<_>>()
        };
        use Role::{Agent, Echo, Flood, Shell};
        let two = ["--tabs", "3", "--grid", "2x1"];
        let with = |more: &[&'static str]| roles(&[&two[..], more].concat());
        assert_eq!(with(&[]), [Shell; 6]);
        assert_eq!(
            with(&["--hidden-load", "--seconds", "1"]),
            [Shell, Shell, Agent, Agent, Agent, Agent]
        );
        assert_eq!(
            with(&["--hidden-load", "--seconds", "1", "--hidden-flood"]),
            [Shell, Shell, Flood, Shell, Shell, Shell]
        );
        // Only the first window floods and echoes; agents run in all.
        let second = |args: &[&str]| role(&options(&[&two[..], args].concat()).mode, 1, 1, 0);
        assert_eq!(second(&["--hidden-load", "--seconds", "1"]), Agent);
        assert_eq!(
            second(&["--hidden-load", "--seconds", "1", "--hidden-flood"]),
            Shell
        );
        assert_eq!(
            with(&["--latency", "--keys", "1"]),
            [Echo, Shell, Shell, Shell, Shell, Shell]
        );
        assert_eq!(
            with(&["--latency", "--keys", "1", "--hidden-flood"]),
            [Echo, Shell, Flood, Shell, Shell, Shell]
        );
    }

    #[test]
    fn the_generators_are_this_program() {
        let base = ShellCommand::new(r"C:\shell.exe", Vec::<String>::new());
        let options = options(&["--tabs", "2", "--hidden-load", "--seconds", "5"]);
        let shells = shells(&options, &base, Path::new(r"C:\t.exe"));
        assert_eq!(shells[0].program, Path::new(r"C:\shell.exe"));
        assert_eq!(shells[1].program, Path::new(r"C:\t.exe"));
        let seconds = (5 + AGENT_MARGIN_S).to_string();
        assert_eq!(
            shells[1].args,
            ["dev", "emit", "agent", "--seconds", &seconds]
        );
    }

    fn pane_id(raw: u32) -> PaneId {
        PaneId::new(raw).expect("not zero")
    }

    fn split_id(raw: u32) -> SplitId {
        SplitId::new(raw).expect("not zero")
    }

    fn tab_id(raw: u32) -> TabId {
        TabId::new(raw).expect("not zero")
    }

    fn rect(x: u32, y: u32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn child(weight: u32, node: Node) -> Child {
        Child { weight, node }
    }

    /// A pane without anything a user gave it, not placed.
    fn hidden(id: u32) -> PaneReport {
        PaneReport {
            id: pane_id(id),
            name: None,
            color: None,
            jump: None,
            header: None,
            header_text: None,
            body: None,
            cells: (80, 24),
            visible: false,
        }
    }

    fn placed(id: u32, header: Rect, body: Rect, cells: (u16, u16)) -> PaneReport {
        PaneReport {
            header: Some(header),
            body: Some(body),
            cells,
            visible: true,
            ..hidden(id)
        }
    }

    /// Two tabs: the visible one with a column inside a row, the hidden one
    /// with a single zoomed pane and a name that needs escaping.
    fn two_tabs() -> LayoutReport {
        let nested = Node::Split(Split {
            id: split_id(1),
            axis: Axis::Row,
            children: vec![
                child(1, Node::Pane(pane_id(1))),
                child(
                    2,
                    Node::Split(Split {
                        id: split_id(2),
                        axis: Axis::Column,
                        children: vec![
                            child(3, Node::Pane(pane_id(3))),
                            child(1, Node::Pane(pane_id(2))),
                        ],
                    }),
                ),
            ],
        });
        let first = TabReport {
            id: tab_id(1),
            name: None,
            color: Some("blue".to_owned()),
            focus: pane_id(3),
            zoomed: None,
            broadcast: false,
            tree: nested,
            panes: vec![
                PaneReport {
                    name: Some("build".to_owned()),
                    header_text: Some(" 1 build".to_owned()),
                    color: Some("#3d7dd8".to_owned()),
                    jump: Some(1),
                    ..placed(1, rect(1, 21, 100, 20), rect(1, 41, 100, 200), (10, 10))
                },
                placed(3, rect(102, 21, 200, 20), rect(102, 41, 200, 140), (20, 7)),
                placed(2, rect(102, 182, 200, 20), rect(102, 202, 200, 39), (20, 1)),
            ],
        };
        let second = TabReport {
            id: tab_id(4),
            name: Some("a \"b\"\\c".to_owned()),
            color: None,
            focus: pane_id(4),
            zoomed: Some(pane_id(4)),
            broadcast: true,
            tree: Node::Pane(pane_id(4)),
            panes: vec![hidden(4)],
        };
        LayoutReport {
            windows: vec![WindowReport {
                id: WindowId::new(1).expect("not zero"),
                active_tab: tab_id(1),
                activation_requests: 2,
                tab_bar: Some(TabBarView {
                    rect: rect(0, 0, 303, 20),
                    text: " a \"b\" + ".to_owned(),
                    tabs: vec![(tab_id(1), rect(4, 0, 90, 20))],
                    hover: Some(TabHit::Close(tab_id(1))),
                }),
                tabs: vec![first, second],
                dividers: vec![
                    DividerPlace {
                        split: split_id(1),
                        index: 0,
                        axis: Axis::Row,
                        rect: rect(101, 21, 1, 220),
                    },
                    DividerPlace {
                        split: split_id(2),
                        index: 0,
                        axis: Axis::Column,
                        rect: rect(102, 181, 200, 1),
                    },
                ],
                present: Some(vec![rect(0, 0, 303, 20)]),
            }],
        }
    }

    #[test]
    fn the_layout_is_written_as_json() {
        let expected = concat!(
            r#"{"windows":[{"id":"w1","active_tab":"t1","activation_requests":2,"#,
            r#""tab_bar":{"rect":{"x":0,"y":0,"width":303,"height":20},"text":" a \"b\" + ","#,
            r#""tabs":[{"id":"t1","rect":{"x":4,"y":0,"width":90,"height":20}}],"#,
            r#""hover":"close:t1"},"#,
            r#""tabs":["#,
            // The first tab.
            r#"{"id":"t1","name":null,"color":"blue","focus":"p3","zoomed":null,"broadcast":false,"#,
            r#""tree":{"split":"s1","axis":"row","children":["#,
            r#"{"weight":1,"pane":"p1"},"#,
            r#"{"weight":2,"split":"s2","axis":"column","children":["#,
            r#"{"weight":3,"pane":"p3"},{"weight":1,"pane":"p2"}]}]},"#,
            r##""panes":[{"id":"p1","name":"build","color":"#3d7dd8","jump":1,"##,
            r#""header":{"x":1,"y":21,"width":100,"height":20},"header_text":" 1 build","#,
            r#""body":{"x":1,"y":41,"width":100,"height":200},"#,
            r#""cells":{"cols":10,"rows":10},"visible":true},"#,
            r#"{"id":"p3","name":null,"color":null,"jump":null,"#,
            r#""header":{"x":102,"y":21,"width":200,"height":20},"header_text":null,"#,
            r#""body":{"x":102,"y":41,"width":200,"height":140},"#,
            r#""cells":{"cols":20,"rows":7},"visible":true},"#,
            r#"{"id":"p2","name":null,"color":null,"jump":null,"#,
            r#""header":{"x":102,"y":182,"width":200,"height":20},"header_text":null,"#,
            r#""body":{"x":102,"y":202,"width":200,"height":39},"#,
            r#""cells":{"cols":20,"rows":1},"visible":true}]},"#,
            // The second tab.
            r#"{"id":"t4","name":"a \"b\"\\c","color":null,"focus":"p4","zoomed":"p4","broadcast":true,"#,
            r#""tree":{"pane":"p4"},"#,
            r#""panes":[{"id":"p4","name":null,"color":null,"jump":null,"#,
            r#""header":null,"header_text":null,"body":null,"#,
            r#""cells":{"cols":80,"rows":24},"visible":false}]}],"#,
            // The window again.
            r#""dividers":[{"split":"s1","index":0,"axis":"row","#,
            r#""rect":{"x":101,"y":21,"width":1,"height":220}},"#,
            r#"{"split":"s2","index":0,"axis":"column","#,
            r#""rect":{"x":102,"y":181,"width":200,"height":1}}],"#,
            r#""present":[{"x":0,"y":0,"width":303,"height":20}]}]}"#,
        );
        assert_eq!(two_tabs().json(), expected);
    }

    #[test]
    fn a_present_may_be_missing_or_of_the_whole_window() {
        let mut report = two_tabs();
        report.windows[0].present = None;
        assert!(report.json().ends_with(r#""present":null}]}"#));
        report.windows[0].present = Some(Vec::new());
        assert!(report.json().ends_with(r#""present":[]}]}"#));
        report.windows.clear();
        assert_eq!(report.json(), r#"{"windows":[]}"#);
    }
}
