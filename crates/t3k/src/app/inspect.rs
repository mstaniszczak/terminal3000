//! What the developer commands read from the running application, and the
//! counts and probes they measure with. They name a pane by its place in the
//! reading order of the visible tab, or by its identifier.

use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use t3k_core::alacritty_terminal::grid::Dimensions;
use t3k_core::alacritty_terminal::index::{Column, Line};
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::directory::Directory;
use t3k_core::model::{DividerPlace, PaneId, Rect, TabId, WindowId, Workspace};
use t3k_core::{Palette, PaneSize, PaneState, PaneTimes, StartDirectory};

use super::App;
use super::clipboard::Clipboard;
use super::panes::{Slot, start_of};
use super::requests::{Folder, PaneLaunch};
use super::selection::copy_text;
use super::trace::InputTrace;
use crate::frame::PaneFrame;
use crate::frame::chrome::TabHit;
use crate::frame::geometry::CellMetrics;
use crate::frame::recovery::DeviceKind;
use crate::frame::terminal::Screen;
use crate::platform::window::Window;
use crate::platform::{self, process};
use crate::render::{Image, Redraw, RenderError};

/// What happened since the start, for the developer command.
#[derive(Debug, Default)]
pub struct Counters {
    pub frames: u64,
    pub messages: u64,
    /// Requests of other programs that were carried out and answered.
    pub requests: u64,
    pub took_focus: bool,
    /// Presents that showed nothing because the window was covered, the ones
    /// that only test for that included.
    pub occluded_presents: u64,
    /// When a pane last had something new.
    pub last_output: Option<Instant>,
    /// The longest the application kept the UI thread between two waits: how
    /// long input or output can have gone unanswered.
    pub longest_busy: Duration,
    /// When the latest of them had been presented.
    pub last_present: Option<Instant>,
    /// Turns in which panes that are not shown were looked at.
    pub hidden_looks: u64,
    /// New sizes asked of the panes.
    pub pty_resizes: u64,
    /// Phase changes of the blinking tabs.
    pub blink_ticks: u64,
    /// Frames shown by what they covered: the whole window, parts of the tab
    /// bar alone, or other parts.
    pub whole_presents: u64,
    pub bar_presents: u64,
    pub part_presents: u64,
    /// Frames of the last second.
    recent: VecDeque<Instant>,
}

impl Counters {
    /// Sorts a frame that was shown: `rects` are its dirty rectangles, none for
    /// all of the window, `bar` is where the tab bar is.
    pub(super) fn presented(&mut self, rects: impl Iterator<Item = Rect>, bar: Option<Rect>) {
        let mut inside = None;
        for rect in rects {
            let in_bar = bar.is_some_and(|bar| {
                rect.x >= bar.x
                    && rect.y >= bar.y
                    && rect.x + rect.width <= bar.x + bar.width
                    && rect.y + rect.height <= bar.y + bar.height
            });
            inside = Some(inside.unwrap_or(true) && in_bar);
        }
        match inside {
            None => self.whole_presents += 1,
            Some(true) => self.bar_presents += 1,
            Some(false) => self.part_presents += 1,
        }
    }

    pub(super) fn frame(&mut self, now: Instant) {
        self.frames += 1;
        self.last_present = Some(now);
        self.recent.push_back(now);
        self.forget(now);
    }

    fn forget(&mut self, now: Instant) {
        while self
            .recent
            .front()
            .is_some_and(|&at| now.saturating_duration_since(at) >= Duration::from_secs(1))
        {
            self.recent.pop_front();
        }
    }

    pub fn frames_in_last_second(&mut self, now: Instant) -> usize {
        self.forget(now);
        self.recent.len()
    }
}

/// How long after the first frame a pane that shows nothing is still waited
/// for, in ticks of 100 ns. After it no frame counts as the filled one.
const FILL_LIMIT_TICKS: u64 = 2 * 10_000_000;

/// The moments of the start, as ticks of `platform::ticks_now`, for the developer
/// command that reports them. Only the first window is looked at, but all panes.
#[derive(Debug, Default, Clone, Copy)]
pub struct StartTimes {
    /// The first window existed.
    pub window: u64,
    /// The graphics device had been made, beside everything else.
    pub device: Option<u64>,
    /// The first window could be drawn into.
    pub surface: Option<u64>,
    /// Its first frame was presented.
    pub first_frame: Option<u64>,
    /// The CPU time of the process at `first_frame`, in milliseconds.
    pub first_frame_cpu_ms: Option<f64>,
    /// The first frame was presented that had something of every shown pane;
    /// `None` if there was none within [`FILL_LIMIT_TICKS`] of the first.
    pub filled_frame: Option<u64>,
    /// The process of the last shell had been created, and the last pane had
    /// left its starting state; `None` while one is still starting.
    pub last_launch: Option<u64>,
    pub all_running: Option<u64>,
    /// The window whose frames are timed, while they are.
    pub(super) timing: Option<WindowId>,
}

impl StartTimes {
    /// Takes note of a frame presented at `now`; `filled` says that every pane
    /// shows something in it. Returns whether nothing is left to take.
    fn presented(&mut self, now: u64, filled: bool) -> bool {
        let first = *self.first_frame.get_or_insert(now);
        if filled {
            self.filled_frame.get_or_insert(now);
        }
        self.filled_frame.is_some() || now.saturating_sub(first) >= FILL_LIMIT_TICKS
    }
}

/// When the last shell was launched and the last pane was settled; nothing while
/// one of them is not.
fn last_of(panes: impl Iterator<Item = PaneTimes>) -> (Option<Instant>, Option<Instant>) {
    let (mut launched, mut settled) = (None, None);
    for times in panes {
        if times.settled.is_none() {
            return (None, None);
        }
        launched = launched.max(times.launched);
        settled = settled.max(times.settled);
    }
    (launched, settled)
}

/// Whether anything but blanks is on the screen of a pane.
fn shows_something(frame: &PaneFrame) -> bool {
    (0..frame.rows())
        .filter_map(|row| frame.row(row))
        .any(|row| row.cells().iter().any(|cell| cell.ch != ' '))
}

/// Waits for a text to reach the screen of a pane, for the latency probe.
#[derive(Debug)]
pub struct Watch {
    pub pane: usize,
    /// What the text on the screen has to end with.
    pub text: String,
    /// When the UI thread received the wake that announced it.
    pub received: Option<Instant>,
    /// When the copy that holds it was made, which waits for the frame slot.
    pub copied: Option<Instant>,
    /// When the first frame that shows it had been presented.
    pub presented: Option<Instant>,
}

impl Watch {
    /// The text was found by the copy made at `copied`, of a wake received at
    /// `woken`. A wake from before the key was `written` cannot have announced
    /// its echo, which then arrived while that copy was being made.
    pub(super) fn echoed(
        &mut self,
        woken: Option<Instant>,
        written: Option<Instant>,
        copied: Instant,
    ) {
        self.copied = Some(copied);
        let announced = woken.filter(|&at| written.is_none_or(|written| at >= written));
        self.received = Some(announced.unwrap_or(copied));
    }
}

/// A [`Watch`] with the pane it was set on.
#[derive(Debug)]
pub(super) struct Probe {
    /// `None` if there was no pane at the place the watch named.
    pub(super) pane: Option<PaneId>,
    pub(super) watch: Watch,
}

/// What a developer command reads about one pane.
pub struct PaneInfo<'a> {
    pub state: &'a PaneState,
    pub screen: &'a Screen,
    pub last_output: Option<Instant>,
    /// Copies that changed something on the screen.
    pub changes: u64,
    /// When bytes were last handed to the pane.
    pub written: Option<Instant>,
}

/// What `dev workspace` reads about one pane, shown or not.
pub struct PaneRecord<'a> {
    /// The screen is the last one copied: a hidden pane keeps it.
    pub info: PaneInfo<'a>,
    pub visible: bool,
    /// The size its program was last given.
    pub grid: PaneSize,
    /// It printed while it was not shown and has not been shown since.
    pub unseen: bool,
    /// Where its shell last said it is, as it is shown to the user.
    pub directory: Option<String>,
    /// The remembered shell at the far end of its remote session.
    pub far_end: Option<&'static str>,
    /// Where its header is and what it says, if one is shown.
    pub header: Option<(Rect, String)>,
    pub launch: LaunchFacts,
}

/// What a pane was started with.
pub struct LaunchFacts {
    pub program: String,
    pub args: Vec<String>,
    /// The program was asked for instead of a shell.
    pub instead_of_shell: bool,
    pub profile: Option<String>,
    /// The folder it was told to start in; `None` if it was told none.
    pub cwd: Option<String>,
    /// On whose word: `asked`, `typed` (where a command was typed) or `pane`
    /// (the folder of another pane).
    pub cwd_from: Option<&'static str>,
    pub run: Option<String>,
}

/// What `dev pane` reads about the view and the input.
pub struct ViewState {
    /// Lines the view is scrolled back.
    pub display_offset: usize,
    /// The text a copy would take now.
    pub selection: Option<String>,
    /// What was copied last, if the clipboard is a private one.
    pub copied: Option<String>,
    /// The question about a waiting paste.
    pub prompt: Option<String>,
    /// Whether the timer of a drag outside the pane runs.
    pub scrolling_timer: bool,
    pub mode: TermMode,
    pub history: usize,
}

/// The tab bar as it was drawn last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabBarView {
    pub rect: Rect,
    /// What it says, in words and signs.
    pub text: String,
    /// The tabs in view and where they are, close marks included.
    pub tabs: Vec<(TabId, Rect)>,
    /// What is highlighted under the pointer.
    pub hover: Option<TabHit>,
}

impl App {
    /// The state of the focused pane, as are the other accessors without an
    /// index.
    pub fn state(&self) -> &PaneState {
        self.win
            .focused_slot()
            .map_or(&PaneState::Exited(None), |slot| &slot.state)
    }

    pub fn screen(&self) -> &Screen {
        self.win.focused_screen()
    }

    /// The window all of this is about: the one being served.
    pub fn window(&self) -> Rc<Window> {
        Rc::clone(&self.win.window)
    }

    pub fn title(&self) -> &str {
        &self.win.title
    }

    pub fn child_pid(&self) -> Option<u32> {
        self.win.focused_slot()?.pane.child_pid()
    }

    pub fn trace(&self) -> Option<&InputTrace> {
        self.win.focused_slot()?.trace.as_ref()
    }

    pub fn view_state(&self) -> ViewState {
        let slot = self.win.focused_slot();
        let (display_offset, history, selection) = slot
            .and_then(|slot| {
                slot.pane.read_term(|term| {
                    let grid = term.grid();
                    (grid.display_offset(), grid.history_size(), copy_text(term))
                })
            })
            .unwrap_or_default();
        let copied = match &self.clipboard {
            Clipboard::Private { copied, .. } => copied.clone(),
            Clipboard::System(_) => None,
        };
        ViewState {
            display_offset,
            selection,
            copied,
            prompt: slot
                .and_then(|slot| slot.control.prompt())
                .map(str::to_owned),
            scrolling_timer: slot.is_some_and(|slot| slot.control.deadline().is_some()),
            mode: slot.map_or_else(TermMode::empty, |slot| slot.pane.mode()),
            history,
        }
    }

    pub fn pane_count(&self) -> usize {
        self.win.panes.shown().len()
    }

    /// The place of the focused pane in the reading order.
    pub fn focus(&self) -> usize {
        self.win.panes.position(self.win.focus).unwrap_or(0)
    }

    pub fn pane(&self, position: usize) -> Option<PaneInfo<'_>> {
        self.win.panes.shown().get(position).map(|slot| info(slot))
    }

    /// What tabs and panes there are.
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    /// The pane `id`, in whichever window it is.
    pub(super) fn slot(&self, id: PaneId) -> Option<&Slot> {
        self.win.iter().find_map(|window| window.panes.get(id))
    }

    pub fn record(&self, id: PaneId) -> Option<PaneRecord<'_>> {
        let mut windows = self.win.iter();
        let window = windows.find(|window| window.panes.get(id).is_some())?;
        let slot = window.panes.get(id)?;
        Some(PaneRecord {
            info: info(slot),
            visible: window.panes.position(id).is_some(),
            grid: slot.grid,
            unseen: slot.unseen,
            directory: slot.directory.as_ref().map(Directory::display),
            far_end: slot.far_end.map(|answered| answered.shell.name()),
            header: window
                .solved
                .panes
                .iter()
                .find(|spot| spot.id == id)
                .and_then(|spot| spot.header)
                .zip(window.chrome.header_text(id)),
            launch: launch_facts(&slot.launch),
        })
    }

    /// What the tab bar shows, if there is one.
    pub fn tab_bar(&self) -> Option<TabBarView> {
        let chrome = &self.win.chrome;
        Some(TabBarView {
            rect: chrome.tab_bar()?,
            text: chrome.tab_bar_text()?,
            tabs: self.tab_areas(),
            hover: chrome.hover(),
        })
    }

    /// Where the tabs in view are on the bar, close marks included.
    fn tab_areas(&self) -> Vec<(TabId, Rect)> {
        let Some(window) = self.workspace.window(self.win.id) else {
            return Vec::new();
        };
        let area = |id| {
            let hits = [TabHit::Tab(id), TabHit::Close(id)];
            Some((id, self.win.chrome.bar_area(&hits)?))
        };
        let tabs = window.tabs.iter();
        tabs.filter_map(|tab| area(tab.id)).collect()
    }

    /// The state of a pane as of now, shown or not.
    pub fn state_of(&self, id: PaneId) -> Option<PaneState> {
        self.slot(id).map(|slot| slot.pane.state())
    }

    /// Lines of history a pane holds now; takes its terminal lock.
    pub fn history_of(&self, id: PaneId) -> Option<usize> {
        self.slot(id)?
            .pane
            .read_term(|term| term.grid().history_size())
    }

    /// The identifier of the focused pane, if the window has one.
    pub fn focused_pane(&self) -> Option<PaneId> {
        self.win.panes.get(self.win.focus).map(|_| self.win.focus)
    }

    /// Times the frames of the first window from here on, until they are
    /// filled, see [`StartTimes`]. To be called before the first frame.
    pub fn time_start(&mut self) {
        self.start_times.timing = self.workspace.windows().first().map(|window| window.id);
    }

    pub fn start_times(&self) -> StartTimes {
        let windows = self.win.iter();
        let slots = windows.flat_map(|window| window.panes.all().iter());
        let (last_launch, all_running) = last_of(slots.map(|slot| slot.pane.times()));
        let (ticks, now) = (platform::ticks_now(), Instant::now());
        let ticks_at = |at: Instant| {
            let ago = now.saturating_duration_since(at).as_nanos() / 100;
            ticks.saturating_sub(u64::try_from(ago).unwrap_or(u64::MAX))
        };
        StartTimes {
            last_launch: last_launch.map(ticks_at),
            all_running: all_running.map(ticks_at),
            ..self.start_times
        }
    }

    /// Takes note of the frame that the window being served has just presented,
    /// for [`App::time_start`].
    pub(super) fn time_frame(&mut self) {
        let now = platform::ticks_now();
        if self.start_times.first_frame.is_none() {
            let cpu_ms = process::times().ok().map(|times| times.cpu_ms);
            self.start_times.first_frame_cpu_ms = cpu_ms;
        }
        let shown = self.win.panes.shown();
        let filled = shown
            .iter()
            .all(|slot| shows_something(slot.screen.frame()));
        if self.start_times.presented(now, filled) {
            self.start_times.timing = None;
        }
    }

    /// What the last present of the window being served covered, see
    /// [`Surface::last_present`](crate::render::shared::Surface::last_present).
    pub fn presented_rects(&self) -> Option<Vec<Rect>> {
        Some(self.win.surface.last_present()?.collect())
    }

    /// The dividers of the visible tab, in the order of the layout.
    pub fn dividers(&self) -> &[DividerPlace] {
        &self.win.solved.dividers
    }

    /// Removed panes that have not been seen to have closed.
    pub fn closing(&self) -> usize {
        self.host.closing()
    }

    /// How often the window asked to be brought to the front.
    pub fn activation_requests(&self) -> u32 {
        self.win.window.raise_requests()
    }

    /// The rows the terminal of a pane holds now, shown or not; takes its
    /// lock.
    pub fn terminal_lines(&self, id: PaneId) -> Vec<String> {
        let Some(slot) = self.slot(id) else {
            return Vec::new();
        };
        slot.pane
            .read_term(|term| {
                let grid = term.grid();
                let columns = grid.columns();
                (0..grid.screen_lines())
                    .map(|line| {
                        let row = &grid[Line(i32::try_from(line).unwrap_or(0))];
                        let text: String = (0..columns).map(|at| row[Column(at)].c).collect();
                        text.trim_end().to_owned()
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The state of a pane as of now, which may be newer than what was last
    /// taken over from it.
    pub fn current_state(&self, position: usize) -> Option<PaneState> {
        self.win
            .panes
            .shown()
            .get(position)
            .map(|slot| slot.pane.state())
    }

    /// Whether a window is known to be covered, so that it draws nothing.
    pub fn covered(&self) -> bool {
        self.win.iter().any(|window| window.occlusion.active())
    }

    /// Whether any of the windows is in the foreground.
    pub fn is_foreground(&self) -> bool {
        self.win.iter().any(|window| window.window.is_foreground())
    }

    /// The identifier of the window all of this is about.
    pub fn window_id(&self) -> WindowId {
        self.win.id
    }

    /// Makes everything here be about the window at `number` from now on,
    /// counted from 1 in the order the windows were opened.
    pub fn address(&mut self, number: usize) -> Result<(), String> {
        let window = number
            .checked_sub(1)
            .and_then(|at| self.workspace.windows().get(at));
        window
            .and_then(|window| self.win.serve(window.id))
            .map(drop)
            .ok_or_else(|| format!("there is no window {number}"))
    }

    /// Frames shown by the window and messages taken for it from the queue
    /// since it opened.
    pub fn window_counts(&self) -> (u64, u64) {
        (self.win.frames, self.win.messages)
    }

    /// Whether the window thinks it has the keyboard focus.
    pub fn has_keyboard(&self) -> bool {
        self.win.focused
    }

    /// Lines of history a pane holds now; takes its terminal lock.
    pub fn pane_history(&self, position: usize) -> Option<usize> {
        self.win
            .panes
            .shown()
            .get(position)?
            .pane
            .read_term(|term| term.grid().history_size())
    }

    /// The configured limit of the history of each pane.
    pub fn scrollback_limit(&self) -> usize {
        self.host.scrollback
    }

    /// The device that draws and its adapter.
    pub fn device(&self) -> Option<(DeviceKind, &str)> {
        let (kind, _, _) = self.engine.device()?;
        Some((kind, self.win.surface.adapter()?))
    }

    pub fn set_watch(&mut self, watch: Option<Watch>) {
        let pane = watch
            .as_ref()
            .and_then(|watch| self.win.panes.id_at(watch.pane));
        self.host.wakes.time(pane);
        self.probe = watch.map(|watch| Probe { pane, watch });
    }

    pub fn watch(&self) -> Option<&Watch> {
        self.probe.as_ref().map(|probe| &probe.watch)
    }

    /// Records from now on how long each frame takes, with room for `expected`.
    pub fn record_frame_times(&mut self, expected: usize) {
        self.frame_times = Some(Vec::with_capacity(expected));
    }

    pub fn take_frame_times(&mut self) -> Vec<f64> {
        self.frame_times.take().unwrap_or_default()
    }

    pub fn cell(&self) -> CellMetrics {
        self.win.surface.metrics()
    }

    /// The family of the font the panes of the window are drawn in.
    pub fn font_family(&self) -> &str {
        self.engine.family_of(&self.win.surface)
    }

    /// The colours of the settings the focused pane of the window draws with.
    pub fn palette(&self) -> Palette {
        *self.win.focused_screen().palette()
    }

    /// A complete redraw of what is on screen, read back from the GPU.
    pub fn capture(&mut self) -> Result<Image, RenderError> {
        self.refresh_chrome();
        self.win.render(&mut self.engine, Redraw::All)?;
        self.win.surface.read_back(&self.engine)
    }

    /// What the next frame would leave on screen, read back without presenting
    /// it: only what is known to have changed is drawn. It differs from
    /// [`App::capture`] when a change was not noticed.
    pub fn capture_drawn(&mut self) -> Result<Image, RenderError> {
        self.refresh_chrome();
        self.win.render(&mut self.engine, Redraw::Damaged)?;
        self.win.surface.read_back(&self.engine)
    }
}

fn launch_facts(launch: &PaneLaunch) -> LaunchFacts {
    let cwd = match start_of(launch) {
        StartDirectory::Inherit => None,
        StartDirectory::Preferred(directory) | StartDirectory::Required(directory) => {
            Some(directory.display())
        }
        StartDirectory::Linux(folder) | StartDirectory::PreferredLinux(folder) => Some(folder),
    };
    let cwd_from = cwd.as_ref().and(match launch.folder {
        Folder::Unsaid => None,
        Folder::Asked(_) => Some("asked"),
        Folder::TypedIn(_) => Some("typed"),
        Folder::OfPane(_) | Folder::OfPaneInWsl(_) => Some("pane"),
    });
    LaunchFacts {
        program: launch.shell.program.display().to_string(),
        args: launch.shell.args.clone(),
        instead_of_shell: launch.program,
        profile: launch.profile.clone(),
        cwd,
        cwd_from,
        run: launch.run.clone(),
    }
}

fn info(slot: &Slot) -> PaneInfo<'_> {
    PaneInfo {
        state: &slot.state,
        screen: &slot.screen,
        last_output: slot.last_output,
        changes: slot.changes,
        written: slot.written,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_is_filled_once_and_not_after_the_limit() {
        let mut times = StartTimes::default();
        assert!(!times.presented(100, false));
        assert!(!times.presented(100 + FILL_LIMIT_TICKS - 1, false));
        assert_eq!((times.first_frame, times.filled_frame), (Some(100), None));
        assert!(times.presented(500, true));
        assert_eq!(
            (times.first_frame, times.filled_frame),
            (Some(100), Some(500))
        );

        let mut late = StartTimes::default();
        assert!(!late.presented(100, false));
        // Nothing is left to take, and no frame is called the filled one.
        assert!(late.presented(100 + FILL_LIMIT_TICKS, false));
        assert_eq!(late.filled_frame, None);

        // The first frame can be the filled one.
        let mut at_once = StartTimes::default();
        assert!(at_once.presented(7, true));
        assert_eq!(
            (at_once.first_frame, at_once.filled_frame),
            (Some(7), Some(7))
        );
    }

    #[test]
    fn the_last_pane_counts_and_only_when_all_are_settled() {
        let start = Instant::now();
        let at = |ms| Some(start + Duration::from_millis(ms));
        let pane = |launched, settled| PaneTimes {
            launched,
            settled,
            exited: None,
        };
        let all = [pane(at(5), at(9)), pane(at(7), at(8)), pane(None, at(2))];
        assert_eq!(last_of(all.into_iter()), (at(7), at(9)));
        let starting = [pane(at(5), at(9)), pane(at(7), None)];
        assert_eq!(last_of(starting.into_iter()), (None, None));
    }

    #[test]
    fn blanks_are_not_something_on_the_screen() {
        let colour = crate::frame::Rgb::default();
        let rect = Rect {
            x: 0,
            y: 0,
            width: 36,
            height: 36,
        };
        let mut frame = PaneFrame::new(rect, 4, 2, colour);
        assert!(!shows_something(&frame));
        frame.row_mut(1).expect("a row").cells_mut()[3].ch = '>';
        assert!(shows_something(&frame));
    }

    #[test]
    fn the_echo_is_timed_by_the_wake_that_announced_it() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let received = |woken, written| {
            let mut watch = Watch {
                pane: 0,
                text: String::new(),
                received: None,
                copied: None,
                presented: None,
            };
            watch.echoed(woken, written, at(20));
            assert_eq!(watch.copied, Some(at(20)));
            watch.received
        };
        assert_eq!(received(Some(at(8)), Some(at(5))), Some(at(8)));
        // From before the key, or none: only the copy is known.
        assert_eq!(received(Some(at(3)), Some(at(5))), Some(at(20)));
        assert_eq!(received(None, Some(at(5))), Some(at(20)));
    }

    #[test]
    fn only_the_frames_of_the_last_second_are_counted() {
        let mut counters = Counters::default();
        let start = Instant::now();
        counters.frame(start);
        counters.frame(start + Duration::from_millis(600));
        assert_eq!(
            counters.frames_in_last_second(start + Duration::from_millis(900)),
            2
        );
        assert_eq!(
            counters.frames_in_last_second(start + Duration::from_millis(1100)),
            1
        );
        assert_eq!(
            counters.frames_in_last_second(start + Duration::from_secs(5)),
            0
        );
        assert_eq!(counters.frames, 2);
    }
}
