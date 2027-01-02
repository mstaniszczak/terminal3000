//! The copies of dropped files that run: started, asked about, shown on their
//! panes, cancelled and waited for. What is said about them is decided in
//! [`super::copying`]. The sends through a session are kept here too, so that a
//! pane has one such job and closing ends either kind; [`super::sends`] carries
//! them out.
//!
//! Threads: each copy has its own, see [`crate::transfer::copy`]. It wakes the UI
//! thread when it has something new, at most four times a second while it only
//! gets further, and ends after its report. A copy whose pane is gone is
//! cancelled and kept until that report; at the end of the program all are
//! cancelled and waited for, with one limit.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use t3k_core::directory::Directory;
use t3k_core::model::PaneId;
use t3k_core::transfer::far::Limits;
use t3k_core::transfer::{DestinationKind, Phase, Request, Status};

use super::App;
use super::actions::Executed;
use super::control::Gate;
use super::copying::{
    COPYING_HERE, Clock, ending, folder_name, gives_way_to_progress, left_behind, not_copied,
    overwrite_question, progress,
};
use super::drag::shown;
use super::sending::{ABOUT_TO_SEND, SENDING_HERE, TYPE_AHEAD};
use super::sends::{Far, SendView};
use crate::log;
use crate::transfer::copy::{self, Transfer};

/// Longest the program waits at its end for the copies to stop. A copy that is
/// stuck, as on a share that does not answer, is left: it may then leave the
/// temporary file it was writing, or in WSL an incomplete file.
const STOP_WAIT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct Transfers {
    pub(super) list: Vec<Job>,
    /// The time limits of the sends.
    pub(super) limits: Limits,
}

/// What a pane does with dropped files.
pub(super) enum Job {
    /// A copy into a folder of this machine.
    Local(Box<Copying>),
    /// A send through the session of the pane.
    Far(Box<Far>),
}

impl Job {
    fn pane(&self) -> PaneId {
        match self {
            Self::Local(copying) => copying.pane,
            Self::Far(far) => far.pane,
        }
    }
}

pub(super) struct Copying {
    pane: PaneId,
    /// The destination is in WSL by its path.
    wsl: bool,
    transfer: Transfer,
    /// The destination, by its last name and in full, as it may be shown.
    name: String,
    folder: String,
    clock: Clock,
    /// The answer to the question, while it is shown.
    reply: Option<Receiver<bool>>,
    /// The question has been put on the pane.
    asked: bool,
    /// The pane is gone and the copy has been told to stop.
    orphaned: bool,
}

impl Transfers {
    fn of(&self, pane: PaneId) -> Option<&Job> {
        self.list.iter().find(|job| job.pane() == pane)
    }

    /// Whether files are copied or sent for `pane`.
    pub(super) fn busy(&self, pane: PaneId) -> bool {
        self.of(pane).is_some()
    }

    /// Why no further files are taken for `pane`, if they are not.
    pub(super) fn busy_why(&self, pane: PaneId) -> Option<&'static str> {
        self.of(pane).map(|job| match job {
            Job::Local(_) => COPYING_HERE,
            Job::Far(far) if far.running() => SENDING_HERE,
            Job::Far(_) => ABOUT_TO_SEND,
        })
    }

    /// Whether files are being typed into `pane`.
    pub(super) fn sending(&self, pane: PaneId) -> bool {
        matches!(self.of(pane), Some(Job::Far(far)) if far.running())
    }

    /// What `pane` takes from the user; `agreed` says that the question
    /// whether to send was answered with a yes.
    pub(super) fn gate(&self, pane: PaneId, agreed: bool) -> Gate {
        match self.of(pane) {
            Some(Job::Far(far)) => far.gate(agreed),
            _ => Gate::Open,
        }
    }

    /// Why `pane` takes no drop for now, if a send is at it.
    pub(super) fn send_reason(&self, pane: PaneId) -> Option<&'static str> {
        match self.of(pane)? {
            Job::Far(far) if !far.over() => self.busy_why(pane),
            _ => None,
        }
    }

    /// The name of the folder files are copied into for `pane`.
    pub(super) fn name_of(&self, pane: PaneId) -> Option<String> {
        match self.of(pane)? {
            Job::Local(copying) => Some(copying.name.clone()),
            Job::Far(_) => None,
        }
    }

    /// When the loop has to look again without being woken.
    pub(super) fn deadline(&self) -> Option<Instant> {
        let due = self.list.iter();
        due.filter_map(|job| match job {
            Job::Local(copying) => copying.clock.deadline(),
            Job::Far(far) => far.deadline(),
        })
        .min()
    }
}

/// A copy, as the developer commands report it.
pub struct CopyView {
    pub status: Status,
    pub folder: String,
    pub line: Option<String>,
}

impl App {
    /// Starts to copy `paths` into `folder` for a pane of the window being
    /// served.
    pub(super) fn start_copy(&mut self, pane: PaneId, paths: Vec<PathBuf>, folder: &Directory) {
        let Some(destination) = folder.to_windows() else {
            self.release_enter(pane);
            self.show_error(pane, not_copied(super::copying::UNWRITABLE));
            return;
        };
        let kind = DestinationKind::of(&destination);
        let request = Request {
            sources: paths,
            kind,
            destination,
        };
        let waker = self.hub.request_waker();
        let started = copy::start(request, move || {
            // A wake that does not arrive is made up for by the next message.
            let _ = waker.post();
        });
        if started.is_ok() {
            self.clear_messages(pane);
        }
        match started {
            Ok(transfer) => self.transfers.list.push(Job::Local(Box::new(Copying {
                pane,
                wsl: kind == DestinationKind::Wsl,
                transfer,
                name: folder_name(folder),
                folder: shown(&folder.display()),
                clock: Clock::new(Instant::now()),
                reply: None,
                asked: false,
                orphaned: false,
            }))),
            Err(error) => {
                self.release_enter(pane);
                self.show_error(pane, not_copied(&error));
            }
        }
        // A question about closing this pane does not name the copy yet.
        self.review_question();
    }

    /// Takes an older message off a pane, which would hide how far a copy is.
    pub(super) fn clear_messages(&mut self, pane: PaneId) {
        if let Some(slot) = self.win.panes.get_mut(pane) {
            slot.error = None;
            slot.refusal = None;
        }
        self.show_overlay(pane);
    }

    /// Takes over how far the copies are.
    pub(super) fn take_transfers(&mut self, now: Instant) {
        // Taken out, so that the rest of the application can be used.
        if self.transfers.list.is_empty() {
            return;
        }
        let mut list = std::mem::take(&mut self.transfers.list);
        let count = list.len();
        let sends = |list: &[Job]| {
            let running = |job: &&Job| matches!(job, Job::Far(far) if far.running());
            list.iter().filter(running).count()
        };
        let sending = sends(&list);
        list.retain_mut(|job| match job {
            Job::Local(copying) => self.follow(copying, now),
            Job::Far(far) => self.follow_send(far, now),
        });
        let ended = list.len() < count;
        let started = sends(&list) > sending;
        // What was started meanwhile goes on too.
        list.append(&mut self.transfers.list);
        self.transfers.list = list;
        // A question about closing may name a copy that is over, or not yet a
        // send that has begun.
        if ended || started {
            self.in_each_window(Self::review_question);
        }
    }

    /// Whether `copying` goes on.
    fn follow(&mut self, copying: &mut Copying, now: Instant) -> bool {
        let pane = copying.pane;
        let window = self.window_of(pane);
        if window.is_none() && !copying.orphaned {
            copying.orphaned = true;
            copying.transfer.cancel();
        }
        match copying.reply.as_ref().map(Receiver::try_recv) {
            None | Some(Err(TryRecvError::Empty)) => {}
            Some(Ok(overwrite)) => {
                copying.reply = None;
                copying.transfer.answer(overwrite);
            }
            // The question was taken away without a yes.
            Some(Err(TryRecvError::Disconnected)) => {
                copying.reply = None;
                copying.transfer.cancel();
            }
        }
        let status = copying.transfer.status();
        let Some(window) = window else {
            let Some(report) = &status.report else {
                copying.clock.update(now, None);
                return true;
            };
            let end = ending(report, &copying.name, &copying.folder);
            // There is no pane to say it on.
            log::record(&format!("the pane of a copy was closed: {}", end.line));
            for fault in &end.faults {
                log::record(fault);
            }
            return false;
        };
        self.in_window(window, |app| app.show_copy(copying, &status, now));
        status.report.is_none()
    }

    /// Puts what there is to say about a copy on its pane, which is in the
    /// window being served.
    fn show_copy(&mut self, copying: &mut Copying, status: &Status, now: Instant) {
        let pane = copying.pane;
        // Once planning is over without a question, Enter is the shell's again.
        // A question takes the keys over by itself.
        let planning = matches!(status.phase, Phase::Planning | Phase::Asking);
        if status.report.is_some() || !planning {
            self.release_enter(pane);
        }
        if let Some(report) = &status.report {
            let end = ending(report, &copying.name, &copying.folder);
            for fault in &end.faults {
                log::record(&self.of_pane(pane, fault));
            }
            if let Some(slot) = self.win.panes.get_mut(pane) {
                slot.control.cancel_overwrite();
                slot.copying = None;
                slot.error = Some(end.line);
                slot.refusal = None;
            }
            self.show_overlay(pane);
            return;
        }
        let closing = self.win.closing.question();
        let covered = closing.is_some_and(|question| question.on() == pane);
        let Some(slot) = self.win.panes.get_mut(pane) else {
            return;
        };
        // Not under another question, which would be answered in its place.
        if status.phase == Phase::Asking && !copying.asked && !covered {
            let (yes, reply) = mpsc::sync_channel(1);
            let question = overwrite_question(status.existing.len(), status.files, &copying.name);
            if slot.control.ask_overwrite(question, yes) {
                copying.asked = true;
                copying.reply = Some(reply);
            }
        }
        if copying.clock.update(now, progress(status, &copying.name)) {
            slot.copying = copying.clock.line().map(str::to_owned);
            // News of the copy takes the place of a further drop refused
            // because of it, and of nothing else.
            let error = slot.error.as_deref();
            if slot.copying.is_some() && error.is_some_and(gives_way_to_progress) {
                slot.error = None;
            }
        }
        // Also for another width of the pane, which may want other words.
        self.show_overlay(pane);
    }

    /// Stops the copy or the send of `pane`, if there is one.
    pub(super) fn cancel_copy(&mut self, pane: PaneId) -> Executed {
        let mut list = self.transfers.list.iter_mut();
        match list.find(|job| job.pane() == pane) {
            None => return Executed::Disabled,
            Some(Job::Local(copying)) => {
                copying.transfer.cancel();
                copying.reply = None;
            }
            Some(Job::Far(far)) => {
                let running = far.running();
                let agreed = self.win.panes.get(pane);
                let agreed = agreed.is_some_and(|slot| slot.control.agreed_send());
                let looked = far.gate(agreed) == Gate::Looking;
                far.cancel();
                if !running && let Some(slot) = self.win.panes.get_mut(pane) {
                    slot.copying = None;
                    slot.control.release_enter();
                    slot.control.cancel_send_question();
                    if looked {
                        slot.control.hold_input(Instant::now() + TYPE_AHEAD);
                    }
                    self.show_error(pane, super::sending::NOTHING.to_owned());
                }
            }
        }
        if let Some(slot) = self.win.panes.get_mut(pane) {
            slot.control.cancel_overwrite();
            slot.control.cancel_send_question();
            slot.control.release_enter();
        }
        self.show_overlay(pane);
        Executed::Done
    }

    /// Ends the send of `pane`, of the window being served, if it stands
    /// between its yes and its start. Returns whether it did.
    pub(super) fn cancel_look(&mut self, pane: PaneId) -> bool {
        let agreed = self.win.panes.get(pane);
        let agreed = agreed.is_some_and(|slot| slot.control.agreed_send());
        let looks = self.transfers.gate(pane, agreed) == Gate::Looking;
        if looks {
            self.cancel_copy(pane);
        }
        looks
    }

    /// Ends the send of `pane` before the pane is shut.
    pub(super) fn close_send(&mut self, pane: PaneId) {
        let mut list = self.transfers.list.iter_mut();
        if let Some(Job::Far(far)) = list.find(|job| job.pane() == pane) {
            far.close();
        }
    }

    /// Cancels every copy and waits for them, for a limited time in all.
    pub(super) fn close_transfers(&mut self) {
        let mut list = std::mem::take(&mut self.transfers.list);
        // All are told to end before any is waited for.
        for job in &mut list {
            match job {
                Job::Local(copying) => copying.transfer.cancel(),
                Job::Far(far) => far.abandon(),
            }
        }
        let until = Instant::now() + STOP_WAIT;
        for job in &mut list {
            let left = until.saturating_duration_since(Instant::now());
            let copying = match job {
                Job::Local(copying) => copying,
                Job::Far(far) => {
                    far.finish(left);
                    continue;
                }
            };
            let stopped = copying.transfer.wait(left);
            let status = copying.transfer.status();
            match &status.report {
                Some(report) => {
                    let end = ending(report, &copying.name, &copying.folder);
                    log::record(&format!("the program ended during a copy: {}", end.line));
                    for fault in &end.faults {
                        log::record(fault);
                    }
                }
                None if !stopped => {
                    let finishing = status.finishing.as_deref();
                    log::record(&left_behind(&copying.folder, copying.wsl, finishing));
                }
                None => {}
            }
        }
    }

    /// Gives the sends the time limits `wait` in place of their own, but for
    /// that of a question, for the developer driver.
    pub fn shorten_sends(&mut self, wait: Duration) {
        let limits = &mut self.transfers.limits;
        limits.boot_wait = wait;
        limits.hello_wait = wait;
        limits.reply_wait = wait;
        limits.stall = wait;
        limits.close_wait = wait;
    }

    /// The send of a pane, for the developer commands.
    pub fn send_view(&self, pane: PaneId) -> Option<SendView> {
        match self.transfers.of(pane)? {
            Job::Far(far) => Some(far.view()),
            Job::Local(_) => None,
        }
    }

    /// The copy of a pane, for the developer commands.
    pub fn copy_view(&self, pane: PaneId) -> Option<CopyView> {
        let Job::Local(copying) = self.transfers.of(pane)? else {
            return None;
        };
        Some(CopyView {
            status: copying.transfer.status(),
            folder: copying.folder.clone(),
            line: copying.clock.line().map(str::to_owned),
        })
    }
}
