//! The copies of dropped files that run: started, asked about, shown on their
//! panes, cancelled and waited for. What is said about them is decided in
//! [`super::copying`].
//!
//! Threads: each copy has its own, see [`crate::win32::copy`]. It wakes the UI
//! thread when it has something new, at most four times a second while it only
//! gets further, and ends after its report. A copy whose pane is gone is
//! cancelled and kept until that report; at the end of the program all are
//! cancelled and waited for, with one limit.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use t3k_core::directory::Directory;
use t3k_core::model::PaneId;
use t3k_core::transfer::{DestinationKind, Phase, Request, Status};

use super::App;
use super::actions::Executed;
use super::copying::{
    Clock, ending, folder_name, gives_way_to_progress, left_behind, not_copied, overwrite_question,
    progress,
};
use super::drag::shown;
use crate::log;
use crate::win32::copy::{self, Transfer};

/// Longest the program waits at its end for the copies to stop. A copy that is
/// stuck, as on a share that does not answer, is left: it may then leave the
/// temporary file it was writing, or in WSL an incomplete file.
const STOP_WAIT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct Transfers {
    list: Vec<Copying>,
}

struct Copying {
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
    /// Whether a copy runs for `pane`.
    pub(super) fn busy(&self, pane: PaneId) -> bool {
        self.list.iter().any(|copying| copying.pane == pane)
    }

    /// The name of the folder files are copied into for `pane`.
    pub(super) fn name_of(&self, pane: PaneId) -> Option<String> {
        let mut list = self.list.iter();
        let copying = list.find(|copying| copying.pane == pane)?;
        Some(copying.name.clone())
    }

    /// When the loop has to look again without being woken.
    pub(super) fn deadline(&self) -> Option<Instant> {
        let due = self.list.iter();
        due.filter_map(|copying| copying.clock.deadline()).min()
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
            Ok(transfer) => self.transfers.list.push(Copying {
                pane,
                wsl: kind == DestinationKind::Wsl,
                transfer,
                name: folder_name(folder),
                folder: shown(&folder.display()),
                clock: Clock::new(Instant::now()),
                reply: None,
                asked: false,
                orphaned: false,
            }),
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
        list.retain_mut(|copying| self.follow(copying, now));
        let ended = list.len() < count;
        self.transfers.list = list;
        // A question about closing may name a copy that is over.
        if ended {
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

    /// Stops the copy of `pane`, if there is one.
    pub(super) fn cancel_copy(&mut self, pane: PaneId) -> Executed {
        let mut list = self.transfers.list.iter_mut();
        let Some(copying) = list.find(|copying| copying.pane == pane) else {
            return Executed::Disabled;
        };
        copying.transfer.cancel();
        copying.reply = None;
        if let Some(slot) = self.win.panes.get_mut(pane) {
            slot.control.cancel_overwrite();
            slot.control.release_enter();
        }
        self.show_overlay(pane);
        Executed::Done
    }

    /// Cancels every copy and waits for them, for a limited time in all.
    pub(super) fn close_transfers(&mut self) {
        let mut list = std::mem::take(&mut self.transfers.list);
        for copying in &mut list {
            copying.transfer.cancel();
        }
        let until = Instant::now() + STOP_WAIT;
        for copying in &mut list {
            let left = until.saturating_duration_since(Instant::now());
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

    /// The copy of a pane, for the developer commands.
    pub fn copy_view(&self, pane: PaneId) -> Option<CopyView> {
        let mut list = self.transfers.list.iter();
        let copying = list.find(|copying| copying.pane == pane)?;
        Some(CopyView {
            status: copying.transfer.status(),
            folder: copying.folder.clone(),
            line: copying.clock.line().map(str::to_owned),
        })
    }
}
