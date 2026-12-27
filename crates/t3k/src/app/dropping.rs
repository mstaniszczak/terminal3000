//! Carries out what [`super::drag`] decides: keeps the zones over the pane under
//! a drag, has what runs in a pane looked at and writes the paths of a drop.
//!
//! What a drop does is decided by a look that starts when the files are let
//! go, never by one made before: a session in the pane may have begun or ended
//! while the pointer rested. The pane under a drag is looked at too, to say
//! where the files would be copied. Files are copied only into the folder that
//! the zone named: a drop whose own look finds another one copies nothing.
//!
//! Threads: what runs in a pane takes tens of milliseconds to find out, and
//! inside WSL some hundreds, so a thread of its own does it, one for each look.
//! It sends one answer, wakes the UI thread and ends; if nobody waits for the
//! answer any more, sending fails and it ends all the same.

use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Instant;

use t3k_core::PaneState;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::directory::Directory;
use t3k_core::foreground::{Process, Session, at_prompt, foreground, remote_session, wsl_probe};
use t3k_core::model::PaneId;

use super::App;
use super::actions::Executed;
use super::closing::Question;
use super::control::FarDrop;
use super::copying::{
    COPY_LOOK_WAIT, COPYING_HERE, CopyLook, Judged, UNSEEN, WSL_LIMIT, inside_wsl, judge,
    not_copied,
};
use super::drag::{
    COPYING, Destination, Drag, Facts, Hovered, Looked, NOT_PASTED, Pending, Seen, Step, Zoned,
    content_at, decide, distribution, paste_for, refusal, refused, unusable,
};
use super::far_end::{self, Answered, FarShell};
use super::naming::Target;
use crate::frame::PixelRect;
use crate::frame::chrome::{Scale, Zone};
use crate::log;
use crate::win32::drop::{DragInput, DropAnswer, Point};
use crate::win32::hub::HubRequestWaker;
use crate::win32::{process, wsl};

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

impl Drops {
    /// When the loop has to look again without being woken.
    pub(super) fn deadline(&self) -> Option<Instant> {
        let paste = self.pending.as_ref().map(|pending| pending.until);
        let copy = self.copy.as_ref().map(|copy| copy.until);
        paste.into_iter().chain(copy).min()
    }

    /// Whether a drop has not been written yet.
    pub(super) fn waits(&self) -> bool {
        self.pending.is_some() || self.copy.is_some()
    }
}

/// The zones over a pane, as the developer commands report them.
pub struct DragView {
    pub pane: PaneId,
    /// The highlighted zone.
    pub hot: Option<Zone>,
    pub words: String,
    /// Where the box that says why nothing is copied is, and what it says.
    pub hint: Option<(PixelRect, String)>,
}

/// What a look for a copy needs to ask inside a distribution.
struct Ask {
    /// The `wsl.exe` of Windows.
    wsl: PathBuf,
    pane: String,
    instance: String,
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
        Ok(list) => Hovered {
            session: remote_session(&list, pid),
            copy: find_folder(&list, pid, alternate, folder, distro, ask),
        },
        Err(error) => {
            let pane = &ask.pane;
            log::record(&format!(
                "pane {pane}: what runs in this pane is not known: {error}"
            ));
            unseen()
        }
    }
}

/// What is taken of a pane in which nothing could be looked at.
fn unseen() -> Hovered {
    Hovered {
        copy: Err(UNSEEN),
        session: None,
    }
}

/// Where files could be copied to from the pane whose program is `pid`.
fn find_folder(
    list: &[Process],
    pid: u32,
    alternate: bool,
    folder: Option<&Directory>,
    distro: Option<&str>,
    ask: &Ask,
) -> CopyLook {
    let pane = &ask.pane;
    let failed = |what: &str, error: String| {
        log::record(&format!("pane {pane}: {what}: {error}"));
    };
    let found = foreground(list, pid);
    let idle = at_prompt(list, pid);
    match judge(found, idle, alternate, folder, distro)? {
        Judged::Here(folder) => Ok(folder),
        Judged::InWsl { folder, distro } => {
            let probe = wsl_probe(&distro, pane, &ask.instance).map_err(|error| {
                failed("WSL cannot be asked", error.to_string());
                UNSEEN
            })?;
            let mut command = Command::new(&ask.wsl);
            command.args(&probe.args);
            let probe = wsl::output(command, "", WSL_LIMIT)
                .map_err(|error| failed("what runs inside WSL is not known", error))
                .ok();
            inside_wsl(folder, probe.as_deref(), |path| {
                let mut command = Command::new(&ask.wsl);
                command.args(["-d", &distro, "-e", "/bin/sh", "-c", RESOLVE]);
                let input = format!("{path}\n");
                let printed = wsl::output(command, &input, WSL_LIMIT)
                    .map_err(|error| failed("the folder was not found inside WSL", error))
                    .ok()?;
                printed.strip_suffix('\n').map(str::to_owned)
            })
        }
    }
}

/// Sends what `find` gives from a thread of its own and wakes the UI thread.
fn in_background<T: Send + 'static>(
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
            far_end: None,
            alternate_screen: mode.contains(TermMode::ALT_SCREEN),
            bracketed_paste: mode.contains(TermMode::BRACKETED_PASTE),
        })
    }

    /// Makes the zones of the window being served what its drag asks for now.
    /// Without a change nothing is made and no frame follows.
    pub(super) fn settle_drag(&mut self) {
        let Some((x, y)) = self.win.drag.as_ref().map(|drag| drag.at) else {
            return;
        };
        let pane = self.drop_pane_at(x, y);
        let copy = pane.and_then(|pane| {
            if self.transfers.busy(pane) {
                return Some(Err(COPYING_HERE));
            }
            let found = self.win.drag.as_ref()?.found(pane)?;
            let copy = found.copy.as_ref().map_err(|&why| why);
            Some(copy.map(Directory::display))
        });
        let copy = copy
            .as_ref()
            .map(|copy| copy.as_deref().map_err(|&why| why));
        let far = pane.and_then(|pane| {
            let session = self.win.drag.as_ref()?.found(pane)?.session;
            far_end::note(self.win.panes.get(pane)?.far_end, session)
        });
        let facts = pane.and_then(|pane| {
            let mut facts = self.facts(pane, copy)?;
            facts.far_end = far;
            Some(facts)
        });
        let win = &mut *self.win;
        let Some(drag) = &mut win.drag else {
            return;
        };
        let found = pane.and_then(|pane| {
            let area = win.panes.get(pane)?.screen.frame().rect;
            let scale = Scale::new(win.surface.dpi());
            let (offer, zones) = decide(COPYING, facts.as_ref()?, area, scale)?;
            Some((pane, area, offer, zones))
        });
        let Some((pane, area, offer, zones)) = found else {
            drag.over = None;
            return;
        };
        if drag.over.as_ref().is_none_or(|over| over.pane != pane) {
            drag.over = Some(Zoned::new(pane, area));
        }
        let client = win.surface.size();
        if let Some(over) = &mut drag.over
            && !over.shows(&zones, client, &offer, Some((x, y)))
        {
            // The surface keeps these fonts, so they are there.
            let dpi = win.surface.dpi();
            match self.engine.interface(dpi) {
                Ok(font) => over.show(area, client, zones, &offer, Some((x, y)), font),
                Err(error) => {
                    log::record(&format!("the drop zones cannot be drawn: {error}"));
                    drag.over = None;
                }
            }
        }
        self.look_further();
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
            drag.found(pane).is_none().then_some(pane)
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
        };
        in_background(self.hub.request_waker(), move || {
            hover(pid, alternate, folder.as_ref(), distro.as_deref(), &ask)
        })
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
        // The folder the user saw on the copy zone, if the files were let go
        // there: taken from the picture as it was.
        let named = self.win.drag.as_ref().and_then(|drag| {
            let over = drag.over.as_ref()?;
            if over.zone_at(at.x, at.y) != Some(Zone::Copy) {
                return None;
            }
            let folder = drag.found(over.pane)?.copy.as_ref().ok()?;
            Some((over.pane, folder.clone()))
        });
        // Decided anew: the pane may have changed under a resting pointer.
        let drag = self.win.drag.get_or_insert_with(|| Drag::new((at.x, at.y)));
        drag.at = (at.x, at.y);
        self.settle_drag();
        let target = self.win.drag.as_ref().and_then(|drag| {
            let over = drag.over.as_ref()?;
            Some((over.pane, over.zone_at(at.x, at.y), over.unsaid.clone()))
        });
        self.end_drag();
        if let Some((pane, folder)) = named {
            return self.copy_dropped(pane, paths, folder);
        }
        let Some((pane, zone, unsaid)) = target else {
            return DropAnswer::None;
        };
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
        self.win.window.raise();
    }

    /// Looks at `pane` anew, to copy the files into the folder that was named
    /// if that is still the one. The source of the drag is told of a copy, never
    /// of a move: it keeps its files.
    fn copy_dropped(&mut self, pane: PaneId, paths: Vec<PathBuf>, named: Directory) -> DropAnswer {
        let refused = unusable(&paths)
            .or_else(|| self.still_waiting())
            .or_else(|| {
                let busy = self.transfers.busy(pane);
                busy.then(|| COPYING_HERE.to_owned())
            });
        if let Some(why) = refused {
            self.show_error(pane, not_copied(&why));
            return DropAnswer::None;
        }
        self.attend(pane);
        match self.look_to_copy(pane) {
            Ok(answer) => {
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
            words: over.words.clone(),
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
