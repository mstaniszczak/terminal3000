//! Carries out what [`super::drag`] decides: keeps the zones over the pane under
//! a drag, has what runs in a pane looked at and writes the paths of a drop.
//!
//! What a drop writes is decided by a look that starts when the files are let
//! go, never by one made before: a session in the pane may have begun or ended
//! while the pointer rested. While copying is offered, the pane under a drag is
//! looked at too, to say where the files would go.
//!
//! Threads: what runs in a pane takes tens of milliseconds to find out, so a
//! thread of its own does it, one for each look. It sends one answer, wakes the
//! UI thread and ends; if nobody waits for the answer any more, sending fails
//! and it ends all the same.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Instant;

use t3k_core::PaneState;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::directory::Directory;
use t3k_core::foreground::foreground;
use t3k_core::model::PaneId;

use super::App;
use super::closing::Question;
use super::drag::{
    COPYING, Destination, Drag, Facts, Looked, NOT_PASTED, Pending, Zoned, content_at, decide,
    paste_for, refusal, unusable,
};
use super::naming::Target;
use crate::frame::chrome::{Scale, Zone};
use crate::log;
use crate::win32::drop::{DragInput, DropAnswer, Point};
use crate::win32::hub::HubRequestWaker;
use crate::win32::process;

/// What the application keeps of drops beside the drags of its windows.
#[derive(Default)]
pub(super) struct Drops {
    /// The look at the pane under a drag, for the offer to copy.
    looking: Option<Looking>,
    /// The drop that waits to learn what runs in its pane.
    pending: Option<Pending>,
    /// Why a drop wrote nothing, held while a question is shown on its pane, so
    /// that the message is not covered and lost.
    held: Option<(PaneId, String)>,
}

struct Looking {
    pane: PaneId,
    answer: Receiver<Looked>,
}

impl Drops {
    /// When the loop has to look again without being woken.
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|pending| pending.until)
    }

    /// Whether a drop has not been written yet.
    pub(super) fn waits(&self) -> bool {
        self.pending.is_some()
    }
}

/// The zones over a pane, as the developer commands report them.
pub struct DragView {
    pub pane: PaneId,
    /// The highlighted zone.
    pub hot: Option<Zone>,
    pub words: String,
}

/// Starts to look at what runs below `pid`.
fn look(pid: u32, waker: HubRequestWaker) -> Result<Receiver<Looked>, String> {
    let (send, answer) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("foreground".to_owned())
        .spawn(move || {
            let looked = process::snapshot_below(pid)
                .map(|list| foreground(&list, pid))
                .map_err(|error| format!("what runs in this pane is not known: {error}"));
            // Nobody waits any more if the receiver is gone.
            if send.send(looked).is_ok() {
                // A wake that does not arrive is made up for by the next
                // message or the deadline of a drop.
                let _ = waker.post();
            }
        })
        .map_err(|e| format!("cannot start a thread to look at the pane: {e}"))?;
    Ok(answer)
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
                let over = self.win.drag.as_ref().and_then(|drag| drag.over.as_ref());
                let pane = over.map_or(self.win.focus, |over| over.pane);
                self.end_drag();
                self.show_error(pane, refusal(&error.to_string()));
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

    /// What is known of a pane. `folder` is that of its shell, if it is wanted.
    fn facts<'a>(&self, pane: PaneId, folder: Option<&'a str>) -> Option<Facts<'a>> {
        let slot = self.win.panes.get(pane)?;
        let mode = slot.pane.mode();
        let naming = self.win.naming.as_ref().map(|naming| naming.target());
        let looked = self.win.drag.as_ref().and_then(|drag| drag.found(pane));
        Some(Facts {
            running: matches!(slot.pane.state(), PaneState::Running),
            asks: self.asked_on(pane),
            renamed: naming == Some(Target::Pane(pane)),
            folder,
            foreground: looked.and_then(|looked| looked.as_ref().ok().copied()),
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
        let folder = pane.filter(|_| COPYING).and_then(|pane| {
            let slot = self.win.panes.get(pane)?;
            slot.directory.as_ref().map(Directory::display)
        });
        let facts = pane.and_then(|pane| self.facts(pane, folder.as_deref()));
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
        let hot = zones.at(x, y);
        if drag.over.as_ref().is_none_or(|over| over.pane != pane) {
            drag.over = Some(Zoned::new(pane, area));
        }
        if let Some(over) = &mut drag.over
            && !over.shows(&zones, &offer, hot)
        {
            // The surface keeps these fonts, so they are there.
            match self.engine.interface(win.surface.dpi()) {
                Ok(font) => over.show(area, zones, &offer, hot, font),
                Err(error) => {
                    log::record(&format!("the drop zones cannot be drawn: {error}"));
                    drag.over = None;
                }
            }
        }
        self.look_further();
    }

    /// Starts to look at the pane under the drag, unless a thread is at it or it
    /// has been looked at in this drag. Only the offer to copy asks for this.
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
        match self.look_at(pane) {
            Ok(answer) => self.drops.looking = Some(Looking { pane, answer }),
            Err(error) => self.seen(pane, Err(error)),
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
                Err(TryRecvError::Disconnected) => {
                    Some(Err("looking at the pane failed".to_owned()))
                }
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
            self.in_window(window, |app| app.write_dropped(&pending, &looked));
        }
        self.say_held();
    }

    /// What was found in `pane` goes to the drag that is over it.
    fn seen(&mut self, pane: PaneId, looked: Looked) {
        let Some(window) = self.window_of(pane) else {
            return;
        };
        self.in_window(window, |app| {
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
        // Decided anew: the pane may have changed under a resting pointer.
        let drag = self.win.drag.get_or_insert_with(|| Drag::new((at.x, at.y)));
        drag.at = (at.x, at.y);
        self.settle_drag();
        let target = self.win.drag.as_ref().and_then(|drag| {
            let over = drag.over.as_ref()?;
            Some((over.pane, over.zone_at(at.x, at.y)))
        });
        self.end_drag();
        let Some((pane, zone)) = target else {
            return DropAnswer::None;
        };
        match zone {
            Some(Zone::Paste) => self.paste_dropped(pane, paths),
            // Not offered while `COPYING` is off.
            Some(Zone::Copy) => DropAnswer::None,
            // Nothing is offered: the reason is said where the files were let go.
            None => {
                self.show_error(pane, refusal(NOT_PASTED));
                DropAnswer::None
            }
        }
    }

    /// Has what runs in `pane` looked at, to write the paths of a drop into it
    /// when that is known.
    fn paste_dropped(&mut self, pane: PaneId, paths: Vec<PathBuf>) -> DropAnswer {
        let refused = unusable(&paths).or_else(|| {
            self.drops
                .pending
                .is_some()
                .then(|| "the files dropped before are not written yet".to_owned())
        });
        if let Some(why) = refused {
            self.show_error(pane, refusal(&why));
            return DropAnswer::None;
        }
        // A drop is a sign of the user like a click on the pane, so that what is
        // typed next goes to the line the paths are on.
        self.end_naming(true);
        self.drop_question();
        self.front = self.win.id;
        self.focus_id(pane);
        self.win.window.raise();
        match self.look_at(pane) {
            Ok(answer) => {
                let now = Instant::now();
                self.drops.pending = Some(Pending::new(pane, paths, answer, now));
                DropAnswer::Copy
            }
            // The source of the drag is not told of files that were refused.
            Err(error) => {
                self.show_error(pane, refusal(&error));
                DropAnswer::None
            }
        }
    }

    /// Types the paths of a drop at the shell of its pane, which is in the window
    /// being served. Never a line end: nothing is run.
    fn write_dropped(&mut self, pending: &Pending, looked: &Looked) {
        let pane = pending.pane;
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
        };
        match paste_for(&pending.paths, &to, looked) {
            Ok(Some(paste)) => self.paste_into(pane, &paste),
            Ok(None) => {}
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
        })
    }

    /// Whether a drop still waits to be written, for the developer commands.
    pub fn drop_waits(&self) -> bool {
        self.drops.waits()
    }
}
