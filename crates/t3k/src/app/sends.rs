//! The sends of dropped files through the sessions of panes: prepared, asked
//! about, started, shown on their panes, cancelled and waited for. What is said
//! about them is decided in [`super::sending`].
//!
//! Threads: a drop is looked at by a thread of its own, and so is the pane once
//! more after the question; each sends one answer and ends. The send itself has
//! the thread of [`crate::platform::send`], which wakes the UI thread when it has
//! something new and ends after its report.

use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use t3k_core::foreground::command::suggest;
use t3k_core::foreground::{
    Remoteness, Session, ShellKind, far_run, foreground, remote_session, wsl_far_probe, wsl_far_run,
};
use t3k_core::model::PaneId;
use t3k_core::quote::Target;
use t3k_core::transfer::Refusal;
use t3k_core::transfer::far::{Item, Limits};
use t3k_core::{PaneState, WireError};

use super::App;
use super::closing::Question as Closing;
use super::control::{Gate, Host, SendAnswer};
use super::copying::WSL_LIMIT;
use super::drag::distribution;
use super::dropping::in_background;
use super::sending::{self, SecondLook, not_sent};
use super::transfers::Job;
use crate::log;
use crate::platform::send::{self, NotStarted, Question, Sending, Start};
use crate::platform::{process, wsl};

/// Longest the pane of a send that is being closed waits for its thread.
const CLOSE_WAIT: Duration = Duration::from_millis(500);

/// One send, from its drop to its report.
pub(super) struct Far {
    pub(super) pane: PaneId,
    stage: Stage,
}

enum Stage {
    /// The files and the pane are being looked at.
    Preparing {
        answer: Receiver<Prepared>,
        ask: Ask,
        until: Instant,
    },
    /// The user is asked whether to send.
    Asking {
        ready: Ready,
        reply: Receiver<SendAnswer>,
    },
    /// The pane is looked at once more. Anything the user does with it ends
    /// the send, see [`Gate::Looking`].
    Looking {
        ready: Ready,
        answer: Receiver<Result<FarProgram, Unfound>>,
        answered: Instant,
        until: Instant,
    },
    Running(Box<Running>),
    Over,
}

/// What a look at a pane needs.
#[derive(Debug, Clone)]
struct Ask {
    pid: u32,
    /// The distribution of the pane, if it can be told.
    distro: Option<String>,
    /// The `wsl.exe` of Windows.
    wsl: PathBuf,
    pane: String,
    instance: String,
}

/// The program in a pane that leads to another shell.
#[derive(Debug, Clone)]
struct FarProgram {
    program: String,
    run: Session,
    /// It was found inside a WSL distribution, where `run` counts.
    inside_wsl: bool,
    argv: Option<Vec<String>>,
}

struct Prepared {
    items: Result<Vec<Item>, Refusal>,
    far: Result<FarProgram, Unfound>,
}

/// Why a look found no program to send through.
enum Unfound {
    Why(&'static str),
    /// The program is there and Windows does not let it be watched.
    Unwatched(String),
}

impl Unfound {
    fn why(&self) -> String {
        match self {
            Self::Why(why) => (*why).to_owned(),
            Self::Unwatched(program) => sending::unwatched(program),
        }
    }
}

/// What a send that has been found possible consists of.
struct Ready {
    items: Vec<Item>,
    far: FarProgram,
    ask: Ask,
    /// The cursor's row, as [`sending::quoted`] gives it.
    row: String,
}

struct Running {
    sending: Sending,
    program: String,
    argv: Option<Vec<String>>,
    /// The kind of the pane's own shell, for the command that copies instead.
    local: Target,
    files: Vec<PathBuf>,
    /// The answer to the question that is shown.
    reply: Option<Reply>,
    /// The command that was copied in place of sending.
    copied: Option<String>,
    line: Option<String>,
}

enum Reply {
    Large {
        answer: Receiver<SendAnswer>,
        command: Option<String>,
    },
    Overwrite(Receiver<bool>),
}

/// What there is of a send, for the developer commands.
pub struct SendView {
    /// Anything is being typed into the pane.
    pub running: bool,
    pub line: Option<String>,
    pub bytes_done: u64,
    pub files_done: u64,
}

impl Far {
    pub(super) fn deadline(&self) -> Option<Instant> {
        match &self.stage {
            Stage::Preparing { until, .. } | Stage::Looking { until, .. } => Some(*until),
            _ => None,
        }
    }

    /// Whether something is being typed into the pane.
    pub(super) fn running(&self) -> bool {
        matches!(self.stage, Stage::Running(_))
    }

    /// Stops the send. One that has not started yet is over at once.
    pub(super) fn cancel(&mut self) {
        match &mut self.stage {
            Stage::Running(running) => {
                running.sending.cancel();
                running.reply = None;
            }
            stage => *stage = Stage::Over,
        }
    }

    /// What the pane takes from the user; `agreed` says that the question
    /// whether to send was answered with a yes.
    pub(super) fn gate(&self, agreed: bool) -> Gate {
        match self.stage {
            Stage::Running(_) => Gate::Sending,
            Stage::Looking { .. } => Gate::Looking,
            // Answered, and the answer not yet taken.
            Stage::Asking { .. } if agreed => Gate::Looking,
            _ => Gate::Open,
        }
    }

    /// Whether this is over and only still listed.
    pub(super) fn over(&self) -> bool {
        matches!(self.stage, Stage::Over)
    }

    /// Tells the send to end at once, for the end of the program.
    pub(super) fn abandon(&mut self) {
        match &mut self.stage {
            Stage::Running(running) => running.sending.abandon(),
            stage => *stage = Stage::Over,
        }
    }

    /// Waits at most `limit` for a send that was abandoned.
    pub(super) fn finish(&mut self, limit: Duration) {
        if let Stage::Running(running) = &mut self.stage {
            let stopped = running.sending.wait(limit);
            let status = running.sending.status();
            match &status.report {
                Some(report) => {
                    let end = sending::ending(report, None, &running.program);
                    log::record(&format!("the program ended during a send: {}", end.line));
                    for fault in &end.faults {
                        log::record(fault);
                    }
                }
                None if !stopped => log::record("a send had not stopped when the program ended"),
                None => {}
            }
        }
        self.stage = Stage::Over;
    }

    /// Cancels and waits briefly, before the pane is shut.
    pub(super) fn close(&mut self) {
        self.cancel();
        if let Stage::Running(running) = &mut self.stage {
            // One that takes longer is followed to its report without a pane.
            running.sending.wait(CLOSE_WAIT);
        }
    }

    pub(super) fn view(&self) -> SendView {
        let (mut line, mut bytes_done, mut files_done) = (None, 0, 0);
        if let Stage::Running(running) = &self.stage {
            let status = running.sending.status();
            (bytes_done, files_done) = (status.bytes_done, status.files_done);
            line.clone_from(&running.line);
        }
        SendView {
            running: self.running(),
            line,
            bytes_done,
            files_done,
        }
    }
}

/// Which program of the pane leads to another shell. For a thread that may
/// wait.
fn look(ask: &Ask) -> Result<FarProgram, Unfound> {
    let found = find(ask)?;
    if sending::never_offered(&found.program) {
        return Err(Unfound::Why(sending::NOT_A_SHELL));
    }
    Ok(found)
}

/// [`look`] for any program that leads on.
fn find(ask: &Ask) -> Result<FarProgram, Unfound> {
    let failed = |what: &str, error: String| {
        log::record(&format!("pane {}: {what}: {error}", ask.pane));
    };
    let none = Unfound::Why(sending::NOT_A_SHELL);
    let list = process::snapshot_below(ask.pid).map_err(|error| {
        failed("what runs in this pane is not known", error);
        Unfound::Why(sending::LOOK_FAILED)
    })?;
    if let Some(far) = far_run(&list, ask.pid, process::command_line_of) {
        return Ok(FarProgram {
            program: far.program.to_string(),
            run: far.run,
            inside_wsl: false,
            argv: process::command_line_of(far.run),
        });
    }
    let found = foreground(&list, ask.pid);
    // A command line that cannot be read hides a session that is there.
    if let Remoteness::Remote(program) = found.remote
        && let Some(run) = remote_session(&list, ask.pid)
        && process::command_line_of(run).is_none()
    {
        return Err(Unfound::Unwatched(program.to_string()));
    }
    let Some(distro) = ask
        .distro
        .as_deref()
        .filter(|_| found.shell == ShellKind::Wsl)
    else {
        return Err(none);
    };
    let probe = match wsl_far_probe(distro, &ask.pane, &ask.instance) {
        Ok(probe) => probe,
        Err(error) => {
            failed("WSL cannot be asked", error.to_string());
            return Err(none);
        }
    };
    let mut command = Command::new(&ask.wsl);
    command.args(&probe.args);
    let printed = match wsl::output(command, "", WSL_LIMIT) {
        Ok(printed) => printed,
        Err(error) => {
            failed("what runs inside WSL is not known", error);
            return Err(none);
        }
    };
    let Some(found) = wsl_far_run(&printed) else {
        return Err(none);
    };
    Ok(FarProgram {
        program: found.far.program.to_string(),
        run: found.far.run,
        inside_wsl: true,
        argv: Some(found.argv),
    })
}

/// Tells whether the far program is still the one that was found, about once
/// per typed line: a wait on a handle, no list of processes.
fn still_there(far: &FarProgram) -> Option<Box<dyn Fn() -> bool + Send>> {
    if far.inside_wsl {
        // The process cannot be seen from here. The typed lines are comments to
        // a shell, and the engine ends a send whose far end stops answering.
        return Some(Box::new(|| true));
    }
    let handle = process::open_to_wait(far.run.id)?;
    // With the handle open the id cannot be given to another process, so this
    // tells that it is the one of the run.
    process::command_line_of(far.run)?;
    Some(Box::new(move || !process::has_ended(&handle)))
}

impl App {
    /// Takes files dropped on the zone that sends of `pane`, which is in the
    /// window being served and which the caller has given the focus.
    pub(super) fn send_dropped(&mut self, pane: PaneId, paths: Vec<PathBuf>) {
        let Some(slot) = self.win.panes.get(pane) else {
            return;
        };
        let Some(pid) = slot.pane.child_pid() else {
            self.not_sent(pane, sending::ENDED);
            return;
        };
        let ask = Ask {
            pid,
            distro: distribution(&slot.launch.shell, slot.directory.as_ref()).map(str::to_owned),
            wsl: self.prefs.system_directory().join("wsl.exe"),
            pane: pane.to_string(),
            instance: self.host.instance().to_owned(),
        };
        let limits = self.transfers.limits.clone();
        let thread_ask = ask.clone();
        let answer = in_background(self.hub.request_waker(), move || Prepared {
            items: send::plan(&paths, &limits),
            far: look(&thread_ask),
        });
        match answer {
            Ok(answer) => {
                self.keep_enter(pane);
                self.transfers.list.push(Job::Far(Box::new(Far {
                    pane,
                    stage: Stage::Preparing {
                        answer,
                        ask,
                        until: Instant::now() + sending::PREPARE_WAIT,
                    },
                })));
                if let Some(slot) = self.win.panes.get_mut(pane) {
                    slot.copying = Some(sending::CHECKING_LINE.to_owned());
                }
                // An older message would hide that line.
                self.clear_messages(pane);
                self.review_question();
            }
            Err(error) => self.not_sent(pane, &error),
        }
    }

    /// Says on `pane` why nothing was sent and gives Enter back to it.
    fn not_sent(&mut self, pane: PaneId, why: &str) {
        self.end_send(pane, not_sent(why));
    }

    fn end_send(&mut self, pane: PaneId, message: String) {
        self.release_enter(pane);
        if let Some(slot) = self.win.panes.get_mut(pane) {
            slot.control.cancel_overwrite();
            slot.control.cancel_send_question();
            slot.copying = None;
        }
        self.show_error(pane, message);
    }

    /// Takes the send of `far` as far as it goes. Returns whether it goes on.
    pub(super) fn follow_send(&mut self, far: &mut Far, now: Instant) -> bool {
        let pane = far.pane;
        let Some(window) = self.window_of(pane) else {
            // There is no pane to say it on.
            far.cancel();
            let Stage::Running(running) = &mut far.stage else {
                return false;
            };
            let status = running.sending.status();
            let Some(report) = &status.report else {
                return true;
            };
            let end = sending::ending(report, None, &running.program);
            log::record(&format!("the pane of a send was closed: {}", end.line));
            for fault in &end.faults {
                log::record(fault);
            }
            return false;
        };
        self.in_window(window, |app| app.step_send(far, now));
        !matches!(far.stage, Stage::Over)
    }

    /// [`App::follow_send`] with the window of the pane being served.
    fn step_send(&mut self, far: &mut Far, now: Instant) {
        let pane = far.pane;
        match std::mem::replace(&mut far.stage, Stage::Over) {
            Stage::Preparing { answer, ask, until } => match answer.try_recv() {
                Ok(prepared) => self.ask_to_send(far, prepared, ask),
                Err(TryRecvError::Empty) if now < until => {
                    far.stage = Stage::Preparing { answer, ask, until };
                }
                Err(_) => self.not_sent(pane, sending::LOOK_FAILED),
            },
            Stage::Asking { ready, reply } => match reply.try_recv() {
                Ok(_) => self.look_again(far, ready),
                Err(TryRecvError::Empty) => far.stage = Stage::Asking { ready, reply },
                // The question was taken away without a yes.
                Err(TryRecvError::Disconnected) => {
                    self.end_send(pane, sending::NOTHING.to_owned());
                }
            },
            Stage::Looking {
                ready,
                answer,
                answered,
                until,
            } => match answer.try_recv() {
                Ok(found) => self.start_send(far, ready, found, answered, now),
                Err(TryRecvError::Empty) if now < until => {
                    far.stage = Stage::Looking {
                        ready,
                        answer,
                        answered,
                        until,
                    };
                }
                Err(_) => self.not_sent(pane, sending::LOOK_FAILED),
            },
            Stage::Running(mut running) => {
                if self.show_send(pane, &mut running) {
                    far.stage = Stage::Running(running);
                }
            }
            Stage::Over => {}
        }
    }

    /// Puts the question on the pane, now that it is known what would be sent
    /// where.
    fn ask_to_send(&mut self, far: &mut Far, prepared: Prepared, ask: Ask) {
        let pane = far.pane;
        let items = match prepared.items {
            Ok(items) => items,
            Err(refused) => return self.not_sent(pane, &sending::refusal(&refused)),
        };
        let target = match prepared.far {
            Ok(target) => target,
            Err(why) => return self.not_sent(pane, &why.why()),
        };
        let focused = self.win.focus == pane;
        let closing = self.win.closing.question().map(Closing::on) == Some(pane);
        let cell = self.win.surface.metrics().width.max(1);
        let Some(slot) = self.win.panes.get_mut(pane) else {
            return;
        };
        // In cells, as far as the pane shows them.
        let width = (slot.screen.frame().rect.width / cell) as usize;
        if !matches!(slot.pane.state(), PaneState::Running) {
            return self.not_sent(pane, sending::ENDED);
        }
        // Whoever has left the pane does not see the question.
        if !focused {
            return self.end_send(pane, sending::NOTHING.to_owned());
        }
        if sending::reads_keys(slot.pane.mode()) {
            return self.not_sent(pane, sending::NOT_A_SHELL);
        }
        let row = slot.pane.read_term(sending::cursor_row);
        let Some(row) = row.as_deref().and_then(sending::quoted) else {
            return self.not_sent(pane, sending::NO_PROMPT);
        };
        let bytes = items.iter().map(|item| item.len).sum();
        let files = items.len() as u64;
        let wordings = sending::question(files, bytes, &target.program, &row, width);
        let Some(wordings) = wordings else {
            return self.not_sent(pane, sending::TOO_NARROW_TO_ASK);
        };
        let (yes, reply) = mpsc::sync_channel(1);
        if closing || !slot.control.ask_send(wordings, yes, true, false) {
            return self.not_sent(pane, sending::ASKED_ELSE);
        }
        slot.copying = None;
        far.stage = Stage::Asking {
            ready: Ready {
                items,
                far: target,
                ask,
                row,
            },
            reply,
        };
        self.show_overlay(pane);
    }

    /// The answer was yes: looks at the pane anew before anything is typed.
    fn look_again(&mut self, far: &mut Far, ready: Ready) {
        let pane = far.pane;
        let ask = ready.ask.clone();
        // Longer where a developer command asks for slow looks.
        let wait = sending::QUIET + self.look_delay();
        let answer = in_background(self.hub.request_waker(), move || {
            std::thread::sleep(wait);
            look(&ask)
        });
        match answer {
            Ok(answer) => {
                self.keep_enter(pane);
                if let Some(slot) = self.win.panes.get_mut(pane) {
                    slot.copying = Some(sending::CHECKING_LINE.to_owned());
                }
                // An older message would hide that line.
                self.clear_messages(pane);
                far.stage = Stage::Looking {
                    ready,
                    answer,
                    answered: Instant::now(),
                    until: Instant::now() + sending::PREPARE_WAIT,
                };
            }
            Err(error) => self.not_sent(pane, &error),
        }
    }

    fn start_send(
        &mut self,
        far: &mut Far,
        ready: Ready,
        found: Result<FarProgram, Unfound>,
        answered: Instant,
        now: Instant,
    ) {
        let pane = far.pane;
        let Ready {
            items,
            far: target,
            row,
            ..
        } = ready;
        let limits: Limits = self.transfers.limits.clone();
        let waker = self.hub.request_waker();
        let closing = self.win.closing.question().map(Closing::on) == Some(pane);
        let Some(slot) = self.win.panes.get_mut(pane) else {
            return;
        };
        if !matches!(slot.pane.state(), PaneState::Running) {
            return self.not_sent(pane, sending::ENDED);
        }
        // Its answer would be typed among the lines of the send.
        if closing || slot.control.prompt().is_some() {
            return self.not_sent(pane, sending::ASKED_ELSE);
        }
        if let Err(unwatched @ Unfound::Unwatched(_)) = &found {
            return self.not_sent(pane, &unwatched.why());
        }
        let current = slot.pane.read_term(sending::cursor_row);
        let current = current.as_deref().and_then(sending::quoted);
        let second = SecondLook {
            same_run: found
                .is_ok_and(|found| found.run == target.run && found.program == target.program),
            asked_row: &row,
            row: current.as_deref(),
            mode: slot.pane.mode(),
            answered,
            now,
            printed: slot.last_output,
            written: slot.written,
        };
        if !second.unchanged() {
            return self.not_sent(pane, sending::CHANGED);
        }
        let Some(still_there) = still_there(&target) else {
            return self.not_sent(pane, &sending::unwatched(&target.program));
        };
        let local = super::drag::local_target(&slot.launch.shell, slot.directory.as_ref());
        let files = items.iter().map(|item| item.source.clone()).collect();
        let start = Start {
            limits,
            still_there,
            wake: Box::new(move || {
                // A wake that does not arrive is made up for by the next
                // message.
                let _ = waker.post();
            }),
        };
        match send::start(&slot.pane, items, start) {
            Ok(sending) => {
                slot.control.release_enter();
                let line = sending::ASKING_LINE.to_owned();
                slot.copying = Some(line.clone());
                far.stage = Stage::Running(Box::new(Running {
                    sending,
                    program: target.program,
                    argv: target.argv,
                    local,
                    files,
                    reply: None,
                    copied: None,
                    line: Some(line),
                }));
                self.clear_messages(pane);
            }
            Err(NotStarted::Wire(WireError::NotRunning)) => self.not_sent(pane, sending::ENDED),
            Err(error) => self.not_sent(pane, &error.to_string()),
        }
    }

    /// Puts what there is to say about a running send on its pane. Returns
    /// whether it goes on.
    fn show_send(&mut self, pane: PaneId, running: &mut Running) -> bool {
        self.take_reply(pane, running);
        let status = running.sending.status();
        let folder = running.sending.folder();
        let name = folder.as_deref().map(sending::folder_name);
        if let Some(report) = &status.report {
            let end = sending::ending(report, name.as_deref(), &running.program);
            for fault in &end.faults {
                log::record(&self.of_pane(pane, fault));
            }
            let line = match running.copied.take() {
                Some(command) if report.copied + report.overwritten == 0 => {
                    sending::copied_instead(&command, report)
                }
                _ => end.line,
            };
            self.end_send(pane, line);
            return false;
        }
        let question = running.sending.question();
        // A question that went away by itself is taken off the pane.
        if question.is_none()
            && running.reply.take().is_some()
            && let Some(slot) = self.win.panes.get_mut(pane)
        {
            slot.control.cancel_overwrite();
            slot.control.cancel_send_question();
        }
        let closing = self.win.closing.question().map(Closing::on) == Some(pane);
        let line = sending::progress(&status, name.as_deref(), running.files.len() as u64);
        let Some(slot) = self.win.panes.get_mut(pane) else {
            return true;
        };
        // Not under another question, which would be answered in its place.
        if let Some(question) = question
            && running.reply.is_none()
            && !closing
        {
            match question {
                Question::Large { bytes, folder } => {
                    let command = running.argv.as_deref().zip(folder.as_deref()).and_then(
                        |(argv, folder)| suggest(argv, &running.files, folder, &running.local),
                    );
                    let link = sending::link(&running.program, running.argv.as_deref());
                    let open = crate::platform::open_console_in_use();
                    let wordings = sending::large_question(bytes, link, open, command.as_deref());
                    let (yes, answer) = mpsc::sync_channel(1);
                    if slot
                        .control
                        .ask_send(wordings, yes, false, command.is_some())
                    {
                        running.reply = Some(Reply::Large { answer, command });
                    }
                }
                Question::Overwrite => {
                    let name = name.as_deref().unwrap_or("there");
                    let wordings = super::copying::overwrite_question(
                        status.existing.len(),
                        status.files,
                        name,
                    );
                    let (yes, answer) = mpsc::sync_channel(1);
                    if slot.control.ask_overwrite(wordings, yes) {
                        running.reply = Some(Reply::Overwrite(answer));
                    }
                }
            }
        }
        if running.line != line {
            running.line.clone_from(&line);
            slot.copying = line;
        }
        // Also for another width of the pane, which may want other words.
        self.show_overlay(pane);
        true
    }

    /// Hands the answer to the question of a send on, if one was given.
    fn take_reply(&mut self, pane: PaneId, running: &mut Running) {
        match &running.reply {
            None => {}
            Some(Reply::Overwrite(answer)) => match answer.try_recv() {
                Err(TryRecvError::Empty) => {}
                Ok(yes) => {
                    running.reply = None;
                    running.sending.answer(yes);
                }
                Err(TryRecvError::Disconnected) => {
                    running.reply = None;
                    running.sending.cancel();
                }
            },
            Some(Reply::Large { answer, command }) => match answer.try_recv() {
                Err(TryRecvError::Empty) => {}
                Ok(SendAnswer::Send) => {
                    running.reply = None;
                    running.sending.answer(true);
                }
                Ok(SendAnswer::CopyCommand) => {
                    let command = command.clone();
                    running.reply = None;
                    if let Some(command) = command {
                        match self.with_control(pane, |_, link| link.set_clipboard_text(&command)) {
                            None => {}
                            Some(Ok(())) => running.copied = Some(command),
                            Some(Err(error)) => {
                                self.show_error(pane, format!("copy failed: {error}"));
                            }
                        }
                    }
                    running.sending.answer(false);
                }
                Err(TryRecvError::Disconnected) => {
                    running.reply = None;
                    running.sending.cancel();
                }
            },
        }
    }
}
