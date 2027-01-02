//! Carries out what [`super::drag`] decides: keeps the zones over the pane under
//! a drag, has what runs in a pane looked at and writes the paths of a drop.
//!
//! What a drop does is decided by a look that starts when the files are let
//! go, never by one made before: a session in the pane may have begun or ended
//! while the pointer rested. The pane under a drag is looked at too, to say
//! where the files would be copied. A drop on a zone that named a folder
//! copies only into that folder: one whose own look finds another copies
//! nothing.
//!
//! A drop on the zone that copies before it could say whether it does waits for
//! a look of its own. It copies if that look gives such a zone at the same
//! place, and otherwise does nothing: paths are not typed for someone who let
//! go over a zone that copies. From a drop that may copy until it is known that
//! no question will come, no line end reaches the shell of the pane.
//!
//! Threads: what runs in a pane takes tens of milliseconds to find out, and
//! inside WSL some hundreds, so a thread of its own does it, one for each look.
//! It sends one answer, wakes the UI thread and ends; if nobody waits for the
//! answer any more, sending fails and it ends all the same.

use std::cell::Cell;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use t3k_core::PaneState;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::directory::Directory;
use t3k_core::foreground::{
    Process, Session, ShellKind, at_prompt, far_run, foreground, remote_session, wsl_probe,
};
use t3k_core::model::PaneId;

use super::App;
use super::actions::Executed;
use super::closing::Question;
use super::control::FarDrop;
use super::copying::{
    CHECKING_LINE, COPY_LOOK_WAIT, CopyLook, ENTER_HOLD, Judged, LOOK_FAILED, LOOKED_TOO_LONG,
    UNSEEN, WSL_LIMIT, inside_wsl, judge, no_copy_after_all, not_copied, not_dropped,
};
use super::drag::{
    COPYING, Destination, Drag, DropOn, Facts, Hovered, Looked, NOT_PASTED, Pending, Seen, Step,
    Zoned, content_at, decide, distribution, paste_for, refusal, refused, turned_away, unusable,
};
use super::far_end::{self, Answered, FarShell};
use super::naming::Target;
use super::sending::{self, WERE_ABOUT_TO_SEND, not_sent, wsl_leads};
use crate::frame::PixelRect;
use crate::frame::chrome::{Scale, TOO_SMALL, Zone};
use crate::log;
use crate::platform::hub::HubRequestWaker;
use crate::platform::types::{DragInput, DropAnswer, Point};
use crate::platform::{process, wsl};

/// Reads a path from its input and prints it with every link resolved.
const RESOLVE: &str = r#"IFS= read -r d && cd -P -- "$d" && pwd"#;

/// What the application keeps of drops beside the drags of its windows.
#[derive(Default)]
pub(super) struct Drops {
    /// The look at the pane under a drag, for the offer to copy.
    looking: Option<Looking>,
    /// The drop that waits to learn what runs in its pane.
    pending: Option<Pending>,
    /// The drop on the copy zone that waits for its look.
    copy: Option<PendingCopy>,
    /// The drop that waits to learn whether it copies.
    undecided: Option<Undecided>,
    /// What every look for a copy waits before it looks: nothing, but where the
    /// developer driver wants a late one.
    delay: Duration,
    /// Why a drop wrote nothing, held while a question is shown on its pane, so
    /// that the message is not covered and lost.
    held: Option<(PaneId, String)>,
}

struct Looking {
    pane: PaneId,
    answer: Receiver<Hovered>,
}

struct PendingCopy {
    pane: PaneId,
    paths: Vec<PathBuf>,
    /// The folder the zone named when the files were let go.
    named: Directory,
    answer: Receiver<Hovered>,
    until: Instant,
}

impl PendingCopy {
    /// What was found; `None` while it is still to come and there is time.
    fn answered(&self, now: Instant) -> Option<CopyLook> {
        match self.answer.try_recv() {
            Ok(looked) => Some(looked.copy),
            Err(TryRecvError::Empty) if now < self.until => None,
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => Some(Err(UNSEEN)),
        }
    }
}

/// A drop on the copy half of a pane of which it was not yet known whether
/// files can be copied from it.
struct Undecided {
    pane: PaneId,
    paths: Vec<PathBuf>,
    /// Where the files were let go, and where the pane was then.
    at: (i32, i32),
    area: PixelRect,
    answer: Receiver<Hovered>,
    until: Instant,
}

impl Undecided {
    /// What was found, or why that will not be known; `None` while it is still
    /// to come and there is time.
    fn answered(&self, now: Instant) -> Option<Result<Hovered, &'static str>> {
        match self.answer.try_recv() {
            Ok(looked) => Some(Ok(looked)),
            Err(TryRecvError::Empty) if now < self.until => None,
            Err(TryRecvError::Empty) => Some(Err(LOOKED_TOO_LONG)),
            Err(TryRecvError::Disconnected) => Some(Err(LOOK_FAILED)),
        }
    }
}

impl Drops {
    /// When the loop has to look again without being woken.
    pub(super) fn deadline(&self) -> Option<Instant> {
        let paste = self.pending.as_ref().map(|pending| pending.until);
        let copy = self.copy.as_ref().map(|copy| copy.until);
        let undecided = self.undecided.as_ref().map(|drop| drop.until);
        paste.into_iter().chain(copy).chain(undecided).min()
    }

    /// Whether a drop has not been written yet.
    pub(super) fn waits(&self) -> bool {
        self.pending.is_some() || self.copy.is_some() || self.undecided.is_some()
    }
}

/// The zones over a pane, as the developer commands report them.
pub struct DragView {
    pub pane: PaneId,
    /// The highlighted zone.
    pub hot: Option<Zone>,
    /// Whether it is not yet known whether there is a zone that copies.
    pub checking: bool,
    pub words: String,
    /// Whether the zone that copies sends through the pane instead.
    pub sends: bool,
    /// Where the box that says why nothing is copied is, and what it says.
    pub hint: Option<(PixelRect, String)>,
}

/// What a look for a copy needs to ask inside a distribution.
struct Ask {
    /// The `wsl.exe` of Windows.
    wsl: PathBuf,
    pane: String,
    instance: String,
    /// How many runs of `wsl.exe` brought no answer.
    unanswered: Cell<u32>,
}

impl Ask {
    /// Runs `command` for what it prints. A failure is logged, and a run that
    /// brought no answer at all is counted too.
    fn run(&self, command: Command, input: &str, what: &str) -> Option<String> {
        let ended = wsl::answer(command, input, WSL_LIMIT).unwrap_or_else(|error| {
            self.unanswered.set(self.unanswered.get().saturating_add(1));
            Err(error)
        });
        ended.map_err(|error| self.failed(what, &error)).ok()
    }

    fn failed(&self, what: &str, error: &str) {
        log::record(&format!("pane {}: {what}: {error}", self.pane));
    }
}

/// What a drag finds in the pane whose program is `pid`, which shows the
/// alternate screen if `alternate`. For a thread that may wait. What could not
/// be asked is logged.
fn hover(
    pid: u32,
    alternate: bool,
    folder: Option<&Directory>,
    distro: Option<&str>,
    ask: &Ask,
) -> Hovered {
    match process::snapshot_below(pid) {
        Ok(list) => look_over(&list, pid, alternate, folder, distro, ask),
        Err(error) => {
            let pane = &ask.pane;
            log::record(&format!(
                "pane {pane}: what runs in this pane is not known: {error}"
            ));
            unseen()
        }
    }
}

/// What [`hover`] finds in the processes `list`.
fn look_over(
    list: &[Process],
    pid: u32,
    alternate: bool,
    folder: Option<&Directory>,
    distro: Option<&str>,
    ask: &Ask,
) -> Hovered {
    let (copy, probe) = find_folder(list, pid, alternate, folder, distro, ask);
    let far = find_far(list, pid, alternate, distro, ask, &copy, probe);
    Hovered {
        session: remote_session(list, pid),
        copy,
        // A program that was found is an answer whatever else failed.
        unsure: far.is_none() && ask.unanswered.get() > 0,
        far,
    }
}

/// What is taken of a pane in which nothing could be looked at.
fn unseen() -> Hovered {
    Hovered {
        copy: Err(UNSEEN),
        session: None,
        far: None,
        unsure: true,
    }
}

/// Where files could be copied to from the pane whose program is `pid`, and
/// what a distribution was asked for that.
fn find_folder(
    list: &[Process],
    pid: u32,
    alternate: bool,
    folder: Option<&Directory>,
    distro: Option<&str>,
    ask: &Ask,
) -> (CopyLook, Option<Option<String>>) {
    let found = foreground(list, pid);
    let idle = at_prompt(list, pid);
    let (folder, distro) = match judge(found, idle, alternate, folder, distro) {
        Ok(Judged::Here(folder)) => return (Ok(folder), None),
        Ok(Judged::InWsl { folder, distro }) => (folder, distro),
        Err(why) => return (Err(why), None),
    };
    let probe = probe_wsl(&distro, ask);
    let copy = inside_wsl(folder, probe.as_deref(), |path| {
        let mut command = Command::new(&ask.wsl);
        command.args(["-d", &distro, "-e", "/bin/sh", "-c", RESOLVE]);
        let input = format!("{path}\n");
        let printed = ask.run(command, &input, "the folder was not found inside WSL")?;
        printed.strip_suffix('\n').map(str::to_owned)
    });
    (copy, Some(probe))
}

/// What [`wsl_probe`] prints for the pane in the distribution `distro`.
fn probe_wsl(distro: &str, ask: &Ask) -> Option<String> {
    let probe = wsl_probe(distro, &ask.pane, &ask.instance)
        .map_err(|error| ask.failed("WSL cannot be asked", &error.to_string()))
        .ok()?;
    let mut command = Command::new(&ask.wsl);
    command.args(&probe.args);
    ask.run(command, "", "what runs inside WSL is not known")
}

/// The program through which files could be sent where they cannot be copied.
/// Inside WSL only its name is learnt, from what was asked for the folder.
fn find_far(
    list: &[Process],
    pid: u32,
    alternate: bool,
    distro: Option<&str>,
    ask: &Ask,
    copy: &CopyLook,
    probe: Option<Option<String>>,
) -> Option<String> {
    if alternate || copy.is_ok() {
        return None;
    }
    if let Some(far) = far_run(list, pid, process::command_line_of) {
        return Some(far.program.to_string());
    }
    let distro = distro.filter(|_| foreground(list, pid).shell == ShellKind::Wsl)?;
    // One that did not answer is not asked twice in one look: the look itself
    // is taken again.
    let probe = probe.unwrap_or_else(|| probe_wsl(distro, ask))?;
    wsl_leads(&probe).map(str::to_owned)
}

/// Sends what `find` gives from a thread of its own and wakes the UI thread.
pub(super) fn in_background<T: Send + 'static>(
    waker: HubRequestWaker,
    find: impl FnOnce() -> T + Send + 'static,
) -> Result<Receiver<T>, String> {
    let (send, answer) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("foreground".to_owned())
        .spawn(move || {
            // Nobody waits any more if the receiver is gone.
            if send.send(find()).is_ok() {
                // A wake that does not arrive is made up for by the next
                // message or the deadline of a drop.
                let _ = waker.post();
            }
        })
        .map_err(|e| format!("cannot start a thread to look at the pane: {e}"))?;
    Ok(answer)
}

/// Starts to look at what runs below `pid`.
fn look(pid: u32, waker: HubRequestWaker) -> Result<Receiver<Looked>, String> {
    in_background(waker, move || {
        process::snapshot_below(pid)
            .map(|list| Seen::of(&list, pid))
            .map_err(|error| format!("what runs in this pane is not known: {error}"))
    })
}

impl App {
    /// Makes the window being served take files. Only a window that the user
    /// works with does.
    pub(super) fn accept_drops(&mut self) {
        if !self.options.activate {
            return;
        }
        if let Err(error) = self.win.window.register_drop_target() {
            let error = format!("files cannot be dropped on this window: {error}");
            self.show_error(self.win.focus, error);
        }
    }

    /// Takes what happens to a drag over the window being served and says
    /// whether files can be dropped where it is.
    pub fn drag_input(&mut self, input: DragInput) -> DropAnswer {
        match input {
            DragInput::Enter { files, at } => {
                self.end_drag();
                if !files || self.win.closed {
                    return DropAnswer::None;
                }
                self.win.drag = Some(Drag::new((at.x, at.y)));
                self.drag_answer()
            }
            DragInput::Over { at } => {
                let Some(drag) = &mut self.win.drag else {
                    return DropAnswer::None;
                };
                drag.at = (at.x, at.y);
                self.drag_answer()
            }
            DragInput::Leave => {
                self.end_drag();
                DropAnswer::None
            }
            DragInput::Refused(error) => {
                let drag = self.win.drag.as_ref();
                let over = drag.and_then(|drag| Some((drag.at, drag.over.as_ref()?)));
                let pane = over.map_or(self.win.focus, |(_, over)| over.pane);
                let zone = over.and_then(|((x, y), over)| over.zone_at(x, y));
                self.end_drag();
                self.show_error(pane, refused(zone, &error.to_string()));
                DropAnswer::None
            }
            DragInput::Drop { paths, at } => self.dropped(paths, at),
        }
    }

    /// Takes the zones away.
    pub(super) fn end_drag(&mut self) {
        self.win.drag = None;
    }

    fn drag_answer(&mut self) -> DropAnswer {
        self.settle_drag();
        let zone = self.win.drag.as_ref().and_then(|drag| {
            let (x, y) = drag.at;
            drag.over.as_ref()?.zone_at(x, y)
        });
        match zone {
            Some(_) => DropAnswer::Copy,
            None => DropAnswer::None,
        }
    }

    /// The pane whose content is at a point of the window being served.
    fn drop_pane_at(&self, x: i32, y: i32) -> Option<PaneId> {
        let contents = self.win.panes.shown().iter();
        let contents = contents.map(|slot| slot.screen.frame().rect);
        let place = content_at(self.win.hit(x, y), contents, x, y)?;
        self.win.panes.id_at(place)
    }

    /// Whether a question is shown on a pane of the window being served.
    fn asked_on(&self, pane: PaneId) -> bool {
        let prompt = self.win.panes.get(pane).map(|slot| slot.control.prompt());
        prompt.flatten().is_some() || self.win.closing.question().map(Question::on) == Some(pane)
    }

    /// What is known of a pane. `copy` is what is to be said of copying.
    fn facts<'a>(&self, pane: PaneId, copy: Option<Result<&'a str, &'a str>>) -> Option<Facts<'a>> {
        let slot = self.win.panes.get(pane)?;
        let mode = slot.pane.mode();
        let naming = self.win.naming.as_ref().map(|naming| naming.target());
        Some(Facts {
            running: matches!(slot.pane.state(), PaneState::Running),
            asks: self.asked_on(pane),
            renamed: naming == Some(Target::Pane(pane)),
            copy,
            send: None,
            refused: None,
            far_end: None,
            alternate_screen: mode.contains(TermMode::ALT_SCREEN),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        })
    }

    /// Makes the zones of the window being served what its drag asks for now.
    /// Without a change nothing is made and no frame follows.
    pub(super) fn settle_drag(&mut self) {
        let Some(mut drag) = self.win.drag.take() else {
            return;
        };
        let (x, y) = drag.at;
        let under = self.drop_pane_at(x, y).and_then(|pane| {
            let area = self.win.panes.get(pane)?.screen.frame().rect;
            Some((pane, area))
        });
        let mut over = drag.over.take();
        match under {
            Some((pane, area)) => {
                self.zone_over(&mut over, pane, drag.found(pane), area, (x, y));
            }
            None => over = None,
        }
        drag.over = over;
        self.win.drag = Some(drag);
        self.look_further();
    }

    /// Makes `over` the picture of the zones over `pane`, which is at `area` in
    /// the window being served and of which `found` is known, with the pointer
    /// at `point`; `None` if the pane takes no drop.
    fn zone_over(
        &mut self,
        over: &mut Option<Zoned>,
        pane: PaneId,
        found: Option<&Hovered>,
        area: PixelRect,
        point: (i32, i32),
    ) {
        let copy = if let Some(busy) = self.transfers.busy_why(pane) {
            Some(Err(busy))
        } else {
            found.map(|found| {
                let copy = found.copy.as_ref().map_err(|&why| why);
                copy.map(Directory::display)
            })
        };
        let copy = copy
            .as_ref()
            .map(|copy| copy.as_deref().map_err(|&why| why));
        let far =
            found.and_then(|found| far_end::note(self.win.panes.get(pane)?.far_end, found.session));
        let send = found.and_then(|found| {
            let slot = self.win.panes.get(pane)?;
            let answered = Answered::still(slot.far_end, found.session);
            sending::offer(
                found.far.as_deref(),
                slot.pane.mode(),
                slot.grid.columns.into(),
                answered.map(|answered| answered.shell),
            )
        });
        let send = send.filter(|_| !self.transfers.busy(pane));
        let refused = self.transfers.send_reason(pane);
        let facts = self.facts(pane, copy).map(|mut facts| {
            facts.far_end = far;
            facts.send = send;
            facts.refused = refused;
            facts
        });
        let win = &mut *self.win;
        let scale = Scale::new(win.surface.dpi());
        let decided = facts
            .as_ref()
            .and_then(|facts| decide(COPYING, facts, area, scale));
        let Some((offer, zones)) = decided else {
            *over = None;
            return;
        };
        if over.as_ref().is_none_or(|over| over.pane != pane) {
            *over = Some(Zoned::new(pane, area));
        }
        let client = win.surface.size();
        if let Some(zoned) = over
            && !zoned.shows(&zones, client, &offer, Some(point))
        {
            // The surface keeps these fonts, so they are there.
            let dpi = win.surface.dpi();
            match self.engine.interface(dpi) {
                Ok(font) => zoned.show(area, client, zones, &offer, Some(point), font),
                Err(error) => {
                    log::record(&format!("the drop zones cannot be drawn: {error}"));
                    *over = None;
                }
            }
        }
    }

    /// Starts to look at the pane under the drag, unless a thread is at it or it
    /// has been looked at in this drag. The offer to copy and what is said of
    /// the far end of a session ask for this.
    fn look_further(&mut self) {
        if !COPYING || self.drops.looking.is_some() {
            return;
        }
        let under_drag = self.win.drag.as_ref().and_then(|drag| {
            let pane = drag.over.as_ref()?.pane;
            // Nothing is looked for at a pane that takes no drop.
            let wanted = self.transfers.send_reason(pane).is_none();
            (wanted && drag.found(pane).is_none()).then_some(pane)
        });
        let Some(pane) = under_drag else {
            return;
        };
        match self.look_to_copy(pane) {
            Ok(answer) => self.drops.looking = Some(Looking { pane, answer }),
            Err(error) => {
                log::record(&error);
                self.seen(pane, unseen());
            }
        }
    }

    /// Starts to find the folder files could be copied to from a pane of the
    /// window being served, by what holds of it now.
    fn look_to_copy(&self, pane: PaneId) -> Result<Receiver<Hovered>, String> {
        let slot = self.slot(pane);
        let pid = slot.and_then(|slot| slot.pane.child_pid());
        let (Some(slot), Some(pid)) = (slot, pid) else {
            return Err("the shell of the pane does not run".to_owned());
        };
        let folder = slot.directory.clone();
        let alternate = slot.pane.mode().contains(TermMode::ALT_SCREEN);
        let distro = distribution(&slot.launch.shell, slot.directory.as_ref()).map(str::to_owned);
        let ask = Ask {
            wsl: self.prefs.system_directory().join("wsl.exe"),
            pane: pane.to_string(),
            instance: self.host.instance().to_owned(),
            unanswered: Cell::new(0),
        };
        let delay = self.drops.delay;
        in_background(self.hub.request_waker(), move || {
            if !delay.is_zero() {
                std::thread::sleep(delay);
            }
            hover(pid, alternate, folder.as_ref(), distro.as_deref(), &ask)
        })
    }

    /// Keeps the real pointer out of every window, the ones opened later too,
    /// for the developer driver: see `Window::ignore_pointer`.
    pub fn ignore_pointer(&mut self) {
        self.pointer_ignored = true;
        for window in self.win.iter_mut() {
            window.window.ignore_pointer();
        }
    }

    /// Makes every later look for a copy answer `delay` late, for the developer
    /// driver.
    pub fn delay_looks(&mut self, delay: Duration) {
        self.drops.delay = delay;
    }

    /// How late [`App::delay_looks`] has looks answer.
    pub(super) fn look_delay(&self) -> Duration {
        self.drops.delay
    }

    /// Keeps line ends from the shell of `pane`, which is in the window being
    /// served, see [`Control::hold_enter`](super::control::Control::hold_enter).
    pub(super) fn keep_enter(&mut self, pane: PaneId) {
        if let Some(slot) = self.win.panes.get_mut(pane) {
            slot.control.hold_enter(Instant::now() + ENTER_HOLD);
        }
    }

    pub(super) fn release_enter(&mut self, pane: PaneId) {
        if let Some(slot) = self.win.panes.get_mut(pane) {
            slot.control.release_enter();
        }
    }

    /// Starts a look at a pane of the window being served.
    fn look_at(&self, pane: PaneId) -> Result<Receiver<Looked>, String> {
        let pid = self.slot(pane).and_then(|slot| slot.pane.child_pid());
        match pid {
            Some(pid) => look(pid, self.hub.request_waker()),
            None => Err("the shell of the pane does not run".to_owned()),
        }
    }

    /// Takes over what the looking threads found, writes the drop that waited
    /// for it and gives up on one that has waited too long.
    pub(super) fn take_foreground(&mut self, now: Instant) {
        if let Some(looking) = &self.drops.looking {
            let answer = match looking.answer.try_recv() {
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(unseen()),
                Ok(looked) => Some(looked),
            };
            if let Some(looked) = answer {
                let pane = looking.pane;
                self.drops.looking = None;
                self.seen(pane, looked);
            }
        }
        let pending = self.drops.pending.as_ref();
        if let Some(looked) = pending.and_then(|pending| pending.answered(now))
            && let Some(pending) = self.drops.pending.take()
            // A pane that is gone has nothing to be told.
            && let Some(window) = self.window_of(pending.pane)
        {
            self.in_window(window, |app| app.write_dropped(pending, &looked));
        }
        let copy = self.drops.copy.as_ref();
        if let Some(looked) = copy.and_then(|copy| copy.answered(now))
            && let Some(copy) = self.drops.copy.take()
            && let Some(window) = self.window_of(copy.pane)
        {
            self.in_window(window, |app| app.copy_as_named(copy, looked));
        }
        let undecided = self.drops.undecided.as_ref();
        if let Some(looked) = undecided.and_then(|drop| drop.answered(now))
            && let Some(drop) = self.drops.undecided.take()
            && let Some(window) = self.window_of(drop.pane)
        {
            self.in_window(window, |app| app.decide_dropped(drop, looked));
        }
        self.say_held();
    }

    /// What was found in `pane` goes to the drag that is over it.
    fn seen(&mut self, pane: PaneId, looked: Hovered) {
        let Some(window) = self.window_of(pane) else {
            return;
        };
        self.in_window(window, |app| {
            app.keep_far_end(pane, looked.session);
            if let Some(drag) = &mut app.win.drag {
                drag.see(pane, looked);
            }
        });
    }

    /// Shows a held message, once the question that was in its place is gone.
    fn say_held(&mut self) {
        let Some(&(pane, _)) = self.drops.held.as_ref() else {
            return;
        };
        let Some(window) = self.window_of(pane) else {
            self.drops.held = None;
            return;
        };
        self.in_window(window, |app| {
            if !app.asked_on(pane)
                && let Some((pane, message)) = app.drops.held.take()
            {
                app.show_error(pane, message);
            }
        });
    }

    /// Files were dropped at a point of the window being served.
    fn dropped(&mut self, paths: Vec<PathBuf>, at: Point) -> DropAnswer {
        // A pane with a send takes no drop on any part of it, and neither does
        // one whose zones said so when the files were let go.
        if let Some(pane) = self.drop_pane_at(at.x, at.y) {
            let over = self.win.drag.as_ref().and_then(|drag| drag.over.as_ref());
            let now = self.transfers.send_reason(pane);
            let turned = turned_away(over, pane, (at.x, at.y), now);
            if let Some((on, why)) = turned.map(|(on, why)| (on, why.to_owned())) {
                self.end_drag();
                self.refuse_drop_on_send(pane, on, &why);
                return DropAnswer::None;
            }
        }
        // What the user saw where the files were let go: taken from the
        // picture as it was.
        let saw = self.win.drag.as_ref().and_then(|drag| {
            let over = drag.over.as_ref()?;
            let zone = over.zone_at(at.x, at.y)?;
            let sends = zone == Zone::Copy && over.sends();
            Some((over.pane, zone, over.checking(), over.frame.rect, sends))
        });
        // The folder that was named on the copy zone.
        let named = match saw {
            Some((pane, Zone::Copy, false, _, false)) => {
                let found = self.win.drag.as_ref().and_then(|drag| drag.found(pane));
                let folder = found.and_then(|found| found.copy.as_ref().ok());
                folder.map(|folder| (pane, folder.clone()))
            }
            _ => None,
        };
        // Decided anew: the pane may have changed under a resting pointer.
        let drag = self.win.drag.get_or_insert_with(|| Drag::new((at.x, at.y)));
        drag.at = (at.x, at.y);
        self.settle_drag();
        let target = self.win.drag.as_ref().and_then(|drag| {
            let over = drag.over.as_ref()?;
            let zone = over.zone_at(at.x, at.y);
            let unknown = (over.checking() && zone == Some(Zone::Copy)).then_some(over.frame.rect);
            Some((over.pane, zone, over.unsaid.clone(), unknown))
        });
        self.end_drag();
        if let Some((pane, _, false, _, true)) = saw {
            return self.send_to(pane, paths);
        }
        if let Some((pane, Zone::Copy, true, area, _)) = saw {
            return self.drop_undecided(pane, paths, (at.x, at.y), area);
        }
        if let Some((pane, folder)) = named {
            return self.copy_dropped(pane, paths, folder);
        }
        let Some((pane, zone, unsaid, unknown)) = target else {
            return DropAnswer::None;
        };
        // With no picture before this one, the drop is on what this one has.
        if saw.is_none()
            && let Some(area) = unknown
        {
            return self.drop_undecided(pane, paths, (at.x, at.y), area);
        }
        match zone {
            // A copy zone that was not there when the files were let go: what
            // the user saw was the pane that pastes.
            Some(Zone::Paste | Zone::Copy) => self.paste_dropped(pane, paths, unsaid),
            // Nothing is offered: the reason is said where the files were let go.
            None => {
                let refused = refusal(NOT_PASTED);
                let message = match unsaid {
                    Some(unsaid) => format!("{refused}. {unsaid}"),
                    None => refused,
                };
                self.show_error(pane, message);
                DropAnswer::None
            }
        }
    }

    /// Answers a drop on `pane`, in the window being served, which has a send:
    /// it is told what did not happen to the files, by what they were let go
    /// on. One that comes between the yes and the start ends the send too.
    fn refuse_drop_on_send(&mut self, pane: PaneId, on: DropOn, why: &str) {
        let said = match on {
            DropOn::Paste => refusal,
            DropOn::Copy => not_copied,
            DropOn::Send => not_sent,
        };
        if self.cancel_look(pane) {
            // The cancel says that nothing was sent; a drop that was not to
            // send says what became of the files as well.
            if on != DropOn::Send {
                self.show_error(pane, said(WERE_ABOUT_TO_SEND));
            }
            return;
        }
        let message = said(why);
        if self.asked_on(pane) {
            self.drops.held = Some((pane, message));
        } else {
            self.show_error(pane, message);
        }
    }

    /// Takes a drop on the zone that sends files through `pane`.
    fn send_to(&mut self, pane: PaneId, paths: Vec<PathBuf>) -> DropAnswer {
        let refused = unusable(&paths)
            .or_else(|| self.still_waiting())
            .or_else(|| self.transfers.busy_why(pane).map(str::to_owned));
        if let Some(why) = refused {
            self.show_error(pane, not_sent(&why));
            return DropAnswer::None;
        }
        self.attend(pane);
        self.send_dropped(pane, paths);
        DropAnswer::Copy
    }

    /// Why no further drop can be taken now.
    fn still_waiting(&self) -> Option<String> {
        self.drops
            .waits()
            .then(|| "the files dropped before are still waiting".to_owned())
    }

    /// A drop is a sign of the user like a click on the pane, so that what is
    /// typed next goes there, an answer to a question too.
    fn attend(&mut self, pane: PaneId) {
        self.end_naming(true);
        self.drop_question();
        self.front = self.win.id;
        self.focus_id(pane);
        // Where the paths go, what is typed after them goes too.
        self.leave_search(pane);
        self.win.window.raise();
    }

    /// Takes a drop on what may become the zone that copies of `pane`, whose
    /// content is at `area`: it is decided by a look that starts now.
    fn drop_undecided(
        &mut self,
        pane: PaneId,
        paths: Vec<PathBuf>,
        at: (i32, i32),
        area: PixelRect,
    ) -> DropAnswer {
        let refused = unusable(&paths).or_else(|| self.still_waiting());
        if let Some(why) = refused {
            self.show_error(pane, not_dropped(&why));
            return DropAnswer::None;
        }
        self.attend(pane);
        match self.look_to_copy(pane) {
            Ok(answer) => {
                self.drops.undecided = Some(Undecided {
                    pane,
                    paths,
                    at,
                    area,
                    answer,
                    until: Instant::now() + COPY_LOOK_WAIT,
                });
                self.keep_enter(pane);
                if let Some(slot) = self.win.panes.get_mut(pane) {
                    slot.copying = Some(CHECKING_LINE.to_owned());
                }
                // An older message would hide that line.
                self.clear_messages(pane);
                DropAnswer::Copy
            }
            Err(error) => {
                self.show_error(pane, not_dropped(&error));
                DropAnswer::None
            }
        }
    }

    /// Copies the files of a drop that waited, whose pane is in the window being
    /// served, if the zones made of what was `looked` up have the one that
    /// copies where they were let go. Else nothing is done with them.
    fn decide_dropped(&mut self, drop: Undecided, looked: Result<Hovered, &'static str>) {
        let Undecided {
            pane,
            paths,
            at,
            area,
            ..
        } = drop;
        if let Some(slot) = self.win.panes.get_mut(pane) {
            slot.copying = None;
        }
        self.show_overlay(pane);
        let message = match looked {
            Err(why) => not_dropped(why),
            Ok(looked) => {
                self.keep_far_end(pane, looked.session);
                let mut over = None;
                self.zone_over(&mut over, pane, Some(&looked), area, at);
                let zone = over.as_ref().and_then(|over| over.zone_at(at.0, at.1));
                if zone == Some(Zone::Copy) && over.as_ref().is_some_and(Zoned::sends) {
                    self.send_dropped(pane, paths);
                    return;
                }
                if zone == Some(Zone::Copy)
                    && let Ok(folder) = &looked.copy
                {
                    // Enter stays kept until it is known whether this asks.
                    self.start_copy(pane, paths, folder);
                    return;
                }
                match &over {
                    // Without a reason the folder was found and cannot be named.
                    Some(over) => no_copy_after_all(
                        over.no_copy().unwrap_or(TOO_SMALL),
                        zone == Some(Zone::Paste),
                    ),
                    None => not_dropped(self.takes_no_drop(pane)),
                }
            }
        };
        self.release_enter(pane);
        self.show_error(pane, message);
    }

    /// Why no zones are shown over `pane`, which is in the window being served.
    fn takes_no_drop(&self, pane: PaneId) -> &'static str {
        let slot = self.win.panes.get(pane);
        if !slot.is_some_and(|slot| matches!(slot.pane.state(), PaneState::Running)) {
            "the shell of the pane has ended"
        } else if self.asked_on(pane) {
            "a question was waiting for an answer"
        } else {
            "the name of the pane is being typed"
        }
    }

    /// Looks at `pane` anew, to copy the files into the folder that was named
    /// if that is still the one. The source of the drag is told of a copy, never
    /// of a move: it keeps its files.
    fn copy_dropped(&mut self, pane: PaneId, paths: Vec<PathBuf>, named: Directory) -> DropAnswer {
        let refused = unusable(&paths)
            .or_else(|| self.still_waiting())
            .or_else(|| self.transfers.busy_why(pane).map(str::to_owned));
        if let Some(why) = refused {
            self.show_error(pane, not_copied(&why));
            return DropAnswer::None;
        }
        self.attend(pane);
        match self.look_to_copy(pane) {
            Ok(answer) => {
                self.keep_enter(pane);
                self.drops.copy = Some(PendingCopy {
                    pane,
                    paths,
                    named,
                    answer,
                    until: Instant::now() + COPY_LOOK_WAIT,
                });
                DropAnswer::Copy
            }
            Err(error) => {
                self.show_error(pane, not_copied(&error));
                DropAnswer::None
            }
        }
    }

    /// Starts the copy of a drop, whose pane is in the window being served,
    /// unless the look at it speaks against that.
    fn copy_as_named(&mut self, copy: PendingCopy, looked: CopyLook) {
        let PendingCopy {
            pane, paths, named, ..
        } = copy;
        let running = self
            .win
            .panes
            .get(pane)
            .is_some_and(|slot| matches!(slot.pane.state(), PaneState::Running));
        let why = match looked {
            _ if !running => "the shell of the pane has ended",
            Err(why) => why,
            Ok(folder) if folder != named => {
                "the folder of this shell is no longer the one that was shown; \
                 drop the files again"
            }
            Ok(folder) => {
                self.start_copy(pane, paths, &folder);
                return;
            }
        };
        self.release_enter(pane);
        self.show_error(pane, not_copied(why));
    }

    /// Has what runs in `pane` looked at, to write the paths of a drop into it
    /// when that is known. `note` is to be said on the pane after that.
    fn paste_dropped(
        &mut self,
        pane: PaneId,
        paths: Vec<PathBuf>,
        note: Option<String>,
    ) -> DropAnswer {
        let refused = unusable(&paths).or_else(|| self.still_waiting());
        if let Some(why) = refused {
            self.show_error(pane, refusal(&why));
            return DropAnswer::None;
        }
        self.attend(pane);
        match self.look_at(pane) {
            Ok(answer) => {
                let mut pending = Pending::new(pane, paths, answer, Instant::now());
                pending.note = note;
                self.drops.pending = Some(pending);
                DropAnswer::Copy
            }
            // The source of the drag is not told of files that were refused.
            Err(error) => {
                self.show_error(pane, refusal(&error));
                DropAnswer::None
            }
        }
    }

    /// An answer about the far end holds for the session it was given for:
    /// with another program or the shell found in front of `pane`, which is in
    /// the window being served, it is forgotten.
    fn keep_far_end(&mut self, pane: PaneId, session: Option<Session>) {
        if let Some(slot) = self.win.panes.get_mut(pane) {
            slot.far_end = Answered::still(slot.far_end, session);
        }
    }

    /// Forgets the answer about the far end of `pane`, to ask again.
    pub(super) fn forget_far_end(&mut self, pane: PaneId) -> Executed {
        let slot = self.win.panes.get_mut(pane);
        match slot.and_then(|slot| slot.far_end.take()) {
            Some(_) => Executed::Done,
            None => Executed::Disabled,
        }
    }

    /// The user has named the shell at the far end of `pane`, which is in the
    /// window being served. The pane is looked at anew before anything is
    /// typed: the session may have ended while the question stood.
    pub(super) fn far_end_answered(&mut self, pane: PaneId, shell: FarShell, drop: FarDrop) {
        if let Some(why) = self.still_waiting() {
            self.show_error(pane, refusal(&why));
            return;
        }
        let FarDrop {
            paths,
            session,
            note,
        } = drop;
        if let Some(slot) = self.win.panes.get_mut(pane) {
            slot.far_end = Some(Answered { session, shell });
        }
        match self.look_at(pane) {
            Ok(answer) => {
                let mut pending = Pending::new(pane, paths, answer, Instant::now());
                pending.asked = Some(session);
                pending.note = note;
                self.drops.pending = Some(pending);
            }
            Err(error) => self.show_error(pane, refusal(&error)),
        }
    }

    /// Types the paths of a drop at the shell of its pane, which is in the window
    /// being served, or asks what has to be known first. Never a line end:
    /// nothing is run.
    fn write_dropped(&mut self, pending: Pending, looked: &Looked) {
        let pane = pending.pane;
        if let Ok(seen) = looked {
            self.keep_far_end(pane, seen.session);
        }
        let Some(slot) = self.win.panes.get(pane) else {
            return;
        };
        let naming = self.win.naming.as_ref().map(|naming| naming.target());
        let to = Destination {
            running: matches!(slot.pane.state(), PaneState::Running),
            // Any question of the window: the answer may be on its way.
            asks: slot.control.prompt().is_some() || self.win.closing.question().is_some(),
            renamed: naming == Some(Target::Pane(pane)),
            mode: slot.pane.mode(),
            program: &slot.launch.shell,
            directory: slot.directory.as_ref(),
            answered: slot.far_end,
            asked: pending.asked,
        };
        match paste_for(&pending.paths, &to, looked) {
            Ok(Step::Write(paste)) => {
                self.paste_into(pane, &paste);
                // Not over what went wrong with the paste itself.
                let slot = self.win.panes.get(pane);
                if let Some(note) = pending.note
                    && slot.is_some_and(|slot| slot.error.is_none())
                {
                    self.show_error(pane, note);
                }
            }
            Ok(Step::Ask(session)) => {
                let drop = FarDrop {
                    paths: pending.paths,
                    session,
                    note: pending.note,
                };
                if let Some(slot) = self.win.panes.get_mut(pane) {
                    // Refused only beside another question, which `paste_for`
                    // has ruled out.
                    slot.control.ask_far_end(drop);
                }
                self.show_overlay(pane);
            }
            Ok(Step::Nothing) => {}
            Err(why) if self.asked_on(pane) => self.drops.held = Some((pane, refusal(&why))),
            Err(why) => self.show_error(pane, refusal(&why)),
        }
    }

    /// The zones over a pane of the window being served.
    pub fn drag_view(&self) -> Option<DragView> {
        let over = self.win.drag.as_ref()?.over.as_ref()?;
        Some(DragView {
            pane: over.pane,
            hot: over.hot(),
            checking: over.checking(),
            words: over.words.clone(),
            sends: over.sends(),
            hint: over
                .hint
                .as_ref()
                .map(|frame| (frame.rect, over.hint_words.clone())),
        })
    }

    /// Whether a drop still waits to be written, for the developer commands.
    pub fn drop_waits(&self) -> bool {
        self.drops.waits()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drop_that_waits_to_be_decided_waits_only_so_long() {
        let now = Instant::now();
        let until = now + COPY_LOOK_WAIT;
        let (send, answer) = mpsc::sync_channel(1);
        let drop = Undecided {
            pane: PaneId::new(1).expect("an id"),
            paths: Vec::new(),
            at: (0, 0),
            area: PixelRect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            },
            answer,
            until,
        };
        assert_eq!(drop.answered(now), None);
        assert_eq!(drop.answered(until), Some(Err(LOOKED_TOO_LONG)));
        send.send(unseen()).expect("room");
        assert_eq!(drop.answered(until), Some(Ok(unseen())));
        std::mem::drop(send);
        assert_eq!(drop.answered(now), Some(Err(LOOK_FAILED)));
        let drops = Drops {
            undecided: Some(drop),
            ..Drops::default()
        };
        assert!(drops.waits());
        assert_eq!(drops.deadline(), Some(until));
    }

    /// What a look finds in a pane whose program is `wsl.exe` and whose folder
    /// is inside the distribution, asking through `wsl`, and how often that
    /// brought no answer.
    fn looked(wsl: PathBuf, distro: Option<&str>) -> (Hovered, u32) {
        let shell = Process {
            id: 7,
            parent: 1,
            name: "wsl.exe".to_owned(),
            created: 1,
        };
        let ask = Ask {
            wsl,
            pane: "p1".to_owned(),
            instance: "0-0".to_owned(),
            unanswered: Cell::new(0),
        };
        // With a folder there the look asks for the folder as well as for what
        // runs.
        let folder = distro.map(|distro| Directory::Wsl {
            distro: distro.to_owned(),
            path: "/home".to_owned(),
        });
        let found = look_over(&[shell], 7, false, folder.as_ref(), distro, &ask);
        (found, ask.unanswered.get())
    }

    /// Regression: the probe that did not answer was run again in the same
    /// look.
    #[test]
    fn a_distribution_that_does_not_answer_is_asked_once_in_a_look() {
        // A `wsl.exe` that cannot be run stands for one that does not answer.
        let missing = std::env::temp_dir().join("no-such-folder").join("wsl.exe");
        let (found, unanswered) = looked(missing.clone(), Some("Debian"));
        assert_eq!(found.far, None);
        assert!(found.unsure);
        assert_eq!(unanswered, 1);
        // Nothing was asked, so nothing failed.
        assert!(!looked(missing, None).0.unsure);
    }

    /// Regression: a run that ended with a failure counted as no answer.
    #[test]
    fn a_run_that_ends_with_a_failure_is_an_answer() {
        // It ends at once with a failure, whatever it is asked.
        let system = crate::platform::system_directory().expect("the system");
        let (found, unanswered) = looked(system.join("where.exe"), Some("Debian"));
        assert!(!found.unsure);
        assert_eq!(unanswered, 0);
    }
}
