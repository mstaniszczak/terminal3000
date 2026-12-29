//! Sending files through the session of a pane: what to type into the far
//! shell, what each reply of the receiver there means, and what to say at the
//! end.
//!
//! The rules:
//!
//! - One receiver serves the whole drop, and one thing at a time is waited
//!   for: a name asked about, a file opened, one chunk of data read.
//! - Every line typed after the start begins with a guard, so that a local
//!   shell does nothing with it.
//! - Ctrl+C is typed only where the receiver is known to run: between `boot`
//!   and `ready`, and inside a file. Before that, and once it may have ended,
//!   it could end a program of the user; between files `x` ends the receiver.
//! - Once the session or the pane is gone, nothing more is typed.
//! - A reply that is not the one waited for is ignored: a console host repaints
//!   rows, and the text of a reply arrives again.
//! - A console host may also paint a row once after two replies were written to
//!   it, so the first of the two may never arrive: the folder before `ready`,
//!   `go` of an empty file or the last `ack` before `ok`.
//! - Whatever was not done is said.
//!
//! [`Sender`] is a state machine: it reads no file, runs no thread and looks at
//! no clock. Its caller gives it replies, the bytes and digests of the files
//! and the time, and carries out its [`Action`]s.

mod format;
pub mod model;
mod names;
mod reply;
mod sha256;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use names::{FarName, NameRefusal, repeated};
pub use reply::{Reply, ReplyScanner, WHYS, Why};
pub use sha256::Sha256;

use super::{Event, Refusal, Report};
use crate::quote::Shown;

/// Bytes of one data line at most: 76 characters of base64.
const LINE_BYTES: usize = 57;
/// Data lines of one chunk, for which the receiver is written.
const CHUNK_LINES: usize = 216;
/// Data lines of one chunk at most, whatever the limits say.
const CHUNK_CAP: usize = 4096;
const MB: u64 = 1024 * 1024;
const NOT_A_FILE: &str = "something that is not a file has this name there";
/// What is said of a file that was typed whole and never confirmed.
const UNSURE: &str = "it may or may not have arrived";
/// What is added where no `bye` came.
const UNCONFIRMED: &str = "no end was confirmed; if typed text does not show, type stty sane and \
                           press Enter";

/// The sizes and the times of a send. The receiver is written for the chunk
/// and the line of the default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Data lines of one chunk; the next is typed when this one was read.
    pub chunk_lines: usize,
    /// Bytes of a file on one line, rounded down to a multiple of 3.
    pub line_bytes: usize,
    pub max_files: usize,
    /// Above this total the user is asked.
    pub warn_bytes: u64,
    /// Above this total nothing is sent.
    pub refuse_bytes: u64,
    /// For `boot` after the start line.
    pub boot_wait: Duration,
    /// For `ready` after the receiver was started.
    pub hello_wait: Duration,
    /// For the reply to a question about a name or to the opening of a file.
    pub reply_wait: Duration,
    /// For the reply to data.
    pub stall: Duration,
    /// For `bye`, and again after Ctrl+C.
    pub close_wait: Duration,
    /// For the user; the receiver waits meanwhile.
    pub answer_wait: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            chunk_lines: CHUNK_LINES,
            line_bytes: LINE_BYTES,
            max_files: 100,
            warn_bytes: 5 * MB,
            refuse_bytes: 100 * MB,
            boot_wait: Duration::from_secs(10),
            hello_wait: Duration::from_secs(10),
            reply_wait: Duration::from_secs(20),
            stall: Duration::from_secs(20),
            close_wait: Duration::from_secs(15),
            answer_wait: Duration::from_secs(120),
        }
    }
}

/// One file to send. The caller makes these, and refuses folders and whatever
/// else is no plain file while it does ([`Fault::Folder`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub source: PathBuf,
    pub name: FarName,
    /// Bytes in the file.
    pub len: u64,
}

/// Tells the replies of one send from all other output. The caller makes it of
/// random bytes, anew for every send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nonce(pub [u8; 6]);

impl fmt::Display for Nonce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

/// An answer to a question of the engine. To cancel instead is
/// [`Input::Cancel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// To [`Action::AskLarge`]: send all the same.
    SendLarge,
    /// To [`Action::AskLarge`]: the caller offers a command to copy instead,
    /// and nothing is sent.
    CopyCommand,
    /// To [`Event::Asked`]: whether to replace the files that are there.
    Overwrite(bool),
}

/// What happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input<'a> {
    Reply(Reply),
    /// The answer to [`Action::Read`]: the next bytes of the file, at most as
    /// many as were asked for; none at its end. This and the three that follow
    /// are ignored once the item is no longer waited for.
    Block {
        item: usize,
        bytes: &'a [u8],
    },
    /// The answer to [`Action::Digest`]: the SHA-256 of the file and the number
    /// of bytes that were hashed.
    EndOfFile {
        item: usize,
        len: u64,
        digest: [u8; 32],
    },
    /// The file of this item could not be read, and why.
    ReadFailed {
        item: usize,
        why: String,
    },
    /// The file of this item is not the one it was.
    Changed {
        item: usize,
    },
    Answer(Answer),
    Cancel,
    /// The far program is gone: what is typed now reaches the local shell.
    SessionEnded,
    PaneClosed,
    /// No further reply can be heard, or what was to be typed could not be:
    /// ends as a far end that stopped answering does, without the wait for it.
    Deaf,
    /// Nothing more may be typed and no reply is waited for, as when the
    /// program ends: the report says what was confirmed.
    Abandon,
    /// Nothing but the time: [`Sender::deadline`] has come.
    Time,
}

/// What the caller is to do, in this order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Write this to the pane: whole lines, each ending with `\r`, or one
    /// control key.
    Type(Vec<u8>),
    /// Hash the file of this item and answer with [`Input::EndOfFile`].
    Digest { item: usize },
    /// Read the next bytes of the file of this item and answer with
    /// [`Input::Block`]. The first `Read` of an item is at its start.
    Read { item: usize, max: usize },
    /// For the [`Feed`](super::Feed) of the transfer.
    Event(Event),
    /// Show the question whether so much is to be sent.
    AskLarge { bytes: u64, folder: Option<String> },
    /// Look whether the far program is still there, before what follows is
    /// typed, and give [`Input::SessionEnded`] if it is not.
    CheckSession,
    /// The send is over.
    Finish,
}

/// Why a send was refused or cut short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    TooManyFiles(usize),
    /// The most bytes of one send.
    TooLarge(u64),
    /// For the caller: a folder was dropped.
    Folder(PathBuf),
    /// Two names that differ only in the case of letters.
    CaseClash(String, String),
    NoAnswer,
    NoBase64,
    NoSha256,
    NoProgram(&'static str),
    /// With the name of the folder, if it is known.
    NotWritable(Option<String>),
    /// The receiver got a line that it could not read.
    Garbled,
    SessionEnded,
    PaneClosed,
    /// The far end stopped answering.
    Silent,
    /// Not even after Ctrl+C: its terminal may be left without echo.
    Stuck,
    /// The receiver ended without having been told to.
    Interrupted,
    /// A question was open for too long.
    Unanswered,
    /// For the caller: it failed itself and can tell no more of the send.
    Internal,
}

impl Fault {
    /// What is said of each file that did not get there.
    fn brief(&self) -> String {
        match self {
            Self::Stuck => Self::Silent.to_string(),
            fault => fault.to_string(),
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyFiles(most) => write!(f, "there are more than {most} files"),
            Self::TooLarge(most) => {
                write!(f, "the files are larger than {} MB in all", most / MB)
            }
            Self::Folder(path) => {
                write!(f, "{} is a folder, and only files are sent", Shown(path))
            }
            Self::CaseClash(first, second) => write!(
                f,
                "two of the files have the same name apart from the case of letters: {first} \
                 and {second}"
            ),
            Self::NoAnswer => f.write_str(
                "no answer came; the shell there is not of the sh kind, or was not at its \
                 prompt. One line was typed; if it runs later and typed text does not show, \
                 press Enter",
            ),
            Self::NoBase64 => f.write_str("the far shell has no base64 program"),
            Self::NoSha256 => f.write_str(
                "the far shell has no program for SHA-256 (sha256sum, shasum or openssl)",
            ),
            Self::NoProgram(name) => {
                write!(f, "the far shell lacks a program that is needed ({name})")
            }
            Self::NotWritable(Some(folder)) => {
                write!(f, "the folder {folder} cannot be written to")
            }
            Self::NotWritable(None) => f.write_str("the folder there cannot be written to"),
            Self::Garbled => f.write_str("the far end could not read what was typed"),
            Self::SessionEnded => f.write_str("the session ended"),
            Self::PaneClosed => f.write_str("the pane was closed"),
            Self::Silent => f.write_str("the far end stopped answering"),
            Self::Stuck => f.write_str(
                "the far end stopped answering; if typed text does not show, type stty sane \
                 and press Enter",
            ),
            Self::Interrupted => f.write_str("the far end was interrupted"),
            Self::Unanswered => f.write_str("the question was not answered in time"),
            Self::Internal => f.write_str(
                "the send failed inside the terminal; if typed text does not show there, type \
                 stty sane and press Enter",
            ),
        }
    }
}

/// Whether `items` can be sent. A send that cannot is refused before anything
/// is typed, and before the user is asked anything.
pub fn admit(items: &[Item], limits: &Limits) -> Result<(), Refusal> {
    if items.is_empty() {
        return Err(Refusal::NothingToCopy);
    }
    if items.len() > limits.max_files {
        return Err(Refusal::Far(Fault::TooManyFiles(limits.max_files)));
    }
    if total(items) > limits.refuse_bytes {
        return Err(Refusal::Far(Fault::TooLarge(limits.refuse_bytes)));
    }
    if let Some((first, second)) = repeated(items.iter().map(|item| &item.name))
        && let (Some(first), Some(second)) = (items.get(first), items.get(second))
    {
        return Err(if first.name == second.name {
            Refusal::SameName(second.source.clone())
        } else {
            Refusal::Far(Fault::CaseClash(
                first.name.as_str().to_owned(),
                second.name.as_str().to_owned(),
            ))
        });
    }
    Ok(())
}

/// The line about what went wrong with a whole send, if something did. Where
/// nothing arrived it says so first. A hint about the far terminal comes last.
pub fn failure_line(report: &Report) -> Option<String> {
    let line = what_failed(report);
    if !report.unconfirmed_end {
        return line;
    }
    Some(match line {
        Some(line) => format!("{line}; {UNCONFIRMED}"),
        None => UNCONFIRMED.to_owned(),
    })
}

/// What became of the files of a send that were neither stored nor skipped.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Undone<'a> {
    /// A file that was typed whole and never confirmed: it may be there.
    pub unsure: Option<&'a Path>,
    /// The files that failed for a reason of their own, with it.
    pub failed: Vec<(&'a Path, &'a str)>,
    /// The files that are not there because the send ended first.
    pub not_sent: u64,
}

/// Sorts the failures of `report` by what is known of each file.
pub fn undone(report: &Report) -> Undone<'_> {
    let broke_off = report.cut_short.as_ref().map(Fault::brief);
    let mut undone = Undone {
        not_sent: report.cancelled_files,
        ..Undone::default()
    };
    for (path, why) in &report.failed {
        if why.ends_with(UNSURE) {
            undone.unsure = Some(path);
        } else if broke_off.as_deref() == Some(why.as_str()) {
            undone.not_sent += 1;
        } else {
            undone.failed.push((path, why));
        }
    }
    undone
}

fn what_failed(report: &Report) -> Option<String> {
    if let Some(refused) = &report.refused {
        return Some(format!("nothing was sent: {refused}"));
    }
    if let Some(fault) = &report.cut_short {
        return Some(fault.to_string());
    }
    if report.copied + report.overwritten > 0 {
        return None;
    }
    let (path, why) = report.failed.first()?;
    let name = path
        .file_name()
        .map_or(path.as_path(), |name| name.as_ref());
    // A file that may be there is not told as nothing.
    let nothing = match undone(report).unsure {
        Some(_) => "",
        None => "nothing was sent: ",
    };
    Some(format!("{nothing}{}: {why}", name.display()))
}

fn total(items: &[Item]) -> u64 {
    items
        .iter()
        .fold(0, |sum, item| sum.saturating_add(item.len))
}

/// What is waited for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Boot,
    /// `ready`.
    Hello,
    /// The answer whether to send so much.
    Large,
    /// What is under the name of the item of this place.
    Probing(usize),
    /// The answer whether to replace files.
    Asking,
    /// The digest of the current file.
    Digesting,
    /// `go`.
    Opening,
    /// Bytes of the current file.
    Reading,
    /// The end of the current file, after its last byte.
    Checking,
    /// `ack` or `ok`.
    Awaiting,
    /// `bye`. `true` once `x` has been typed a second time.
    Closing(bool),
    /// `cancelled`, after Ctrl+C.
    Aborting,
    Done,
}

/// What is under a name at the far end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    Free,
    File,
    Other,
    /// The receiver failed the question itself.
    Refused(Why),
}

/// The file that is being sent.
#[derive(Debug, Default)]
struct Flight {
    lines: u64,
    typed: u64,
    chunks: u64,
    acked: u64,
    /// Bytes not yet typed.
    left: u64,
    /// Bytes of the next chunk.
    block: Vec<u8>,
    /// Why the file cannot be read any more.
    broken: Option<String>,
    /// The frame of the file has been typed.
    open: bool,
    /// All that the far end needs to store the file has been typed.
    complete: bool,
}

/// How one file ended.
enum Outcome {
    Stored,
    Skipped,
    Failed(String),
}

/// One send, from the typing of the start to its report.
#[derive(Debug)]
pub struct Sender {
    items: Vec<Item>,
    nonce: Nonce,
    limits: Limits,
    actions: VecDeque<Action>,
    state: State,
    deadline: Option<Instant>,
    /// The second line of the start, until it is typed.
    receiver: Option<Vec<u8>>,
    folder: Option<String>,
    /// What is under the name of each item, as far as it was asked.
    taken: Vec<Taken>,
    overwrite: bool,
    /// Files dealt with; the current one is at this place.
    done: usize,
    done_bytes: u64,
    flight: Flight,
    report: Report,
    fault: Option<Fault>,
    cancelling: bool,
}

impl Sender {
    /// The first actions type the start. A list that [`admit`] refuses is
    /// finished with that refusal at once.
    pub fn new(items: Vec<Item>, nonce: Nonce, mut limits: Limits, now: Instant) -> Self {
        limits.line_bytes = limits.line_bytes.clamp(3, LINE_BYTES) / 3 * 3;
        limits.chunk_lines = limits.chunk_lines.clamp(1, CHUNK_CAP);
        let refused = admit(&items, &limits).err();
        let mut sender = Self {
            items,
            nonce,
            limits,
            actions: VecDeque::new(),
            state: State::Done,
            deadline: None,
            receiver: None,
            folder: None,
            taken: Vec::new(),
            overwrite: false,
            done: 0,
            done_bytes: 0,
            flight: Flight::default(),
            report: Report::default(),
            fault: None,
            cancelling: false,
        };
        if let Some(refused) = refused {
            sender.report.refused = Some(refused);
            sender.tell();
            return sender;
        }
        let start = format::start(nonce);
        sender.receiver = Some(start.receiver);
        for bytes in [vec![format::CTRL_E], vec![format::CTRL_U], start.line] {
            sender.actions.push_back(Action::Type(bytes));
        }
        sender.wait(State::Boot, now, sender.limits.boot_wait);
        sender
    }

    /// The next thing to do. The caller takes all of them after `new` and after
    /// every [`Sender::take`].
    pub fn next_action(&mut self) -> Option<Action> {
        self.actions.pop_front()
    }

    /// The folder the files go to, once the receiver has told it.
    pub fn folder(&self) -> Option<&str> {
        self.folder.as_deref()
    }

    /// What is confirmed so far; [`Event::Finished`] has the whole report.
    pub fn so_far(&self) -> &Report {
        &self.report
    }

    /// When to give [`Input::Time`] if nothing else happens before.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub fn take(&mut self, input: Input<'_>, now: Instant) {
        if self.state == State::Done {
            return;
        }
        match input {
            Input::Reply(reply) => self.reply(reply, now),
            Input::Block { item, bytes } if item == self.done => self.block(bytes, now),
            Input::EndOfFile { item, len, digest } if item == self.done => {
                self.digest(len, &digest, now);
            }
            Input::ReadFailed { item, why } if item == self.done => {
                self.unreadable(format!("it could not be read: {why}"), now);
            }
            Input::Changed { item } if item == self.done => self.unreadable(changed(), now),
            // For a file that the far end has failed meanwhile.
            Input::Block { .. }
            | Input::EndOfFile { .. }
            | Input::ReadFailed { .. }
            | Input::Changed { .. } => {}
            Input::Answer(answer) => self.answer(answer, now),
            Input::Cancel => self.cancel(now),
            Input::SessionEnded => self.gone(Fault::SessionEnded),
            Input::PaneClosed => self.gone(Fault::PaneClosed),
            Input::Deaf => self.deafened(now),
            Input::Abandon => self.abandon(),
            Input::Time => {
                if self.deadline.is_some_and(|deadline| now >= deadline) {
                    self.expire(now);
                }
            }
        }
    }

    fn reply(&mut self, reply: Reply, now: Instant) {
        use State::{Aborting, Awaiting, Boot, Checking, Closing, Hello, Opening, Reading};

        let ending = matches!(self.state, Closing(_) | Aborting);
        match (self.state, reply) {
            // The receiver has ended.
            (_, Reply::Fail(0, why)) => {
                if !ending {
                    self.fault = Some(self.fault_of(why));
                }
                self.finish();
            }
            (_, Reply::Cancelled | Reply::Bye) if ending => self.finish(),
            (_, Reply::Cancelled | Reply::Bye) => {
                self.fault = Some(Fault::Interrupted);
                self.finish();
            }
            (Boot, Reply::Boot) => {
                if self.cancelling {
                    self.abort(now);
                } else if let Some(line) = self.receiver.take() {
                    self.type_line(line);
                    self.wait(Hello, now, self.limits.hello_wait);
                }
            }
            (Hello, Reply::Dir(folder)) => {
                self.folder = Some(folder).filter(|folder| !folder.is_empty());
            }
            (Hello, Reply::Ready) => self.ready(now),
            (State::Probing(at), Reply::New(index)) if is(index, at) => {
                self.probed(Taken::Free, now);
            }
            (State::Probing(at), Reply::Exists(index)) if is(index, at) => {
                self.probed(Taken::File, now);
            }
            (State::Probing(at), Reply::Other(index)) if is(index, at) => {
                self.probed(Taken::Other, now);
            }
            (State::Probing(at), Reply::Fail(index, why)) if is(index, at) => {
                self.probed(Taken::Refused(why), now);
            }
            (Opening, Reply::Go(index)) if is(index, self.done) => {
                if self.flight.lines == 0 {
                    self.wait(Awaiting, now, self.limits.stall);
                } else if self.cancelling {
                    self.abort(now);
                } else {
                    self.next_chunk(now);
                }
            }
            // `go` of an empty file may never arrive.
            (Opening | Awaiting, Reply::Ok(index))
                if is(index, self.done) && self.flight.complete =>
            {
                self.resolve(Outcome::Stored);
                self.go_on(now);
            }
            // Late, after Ctrl+C: the file is there all the same.
            (Aborting, Reply::Ok(index)) if is(index, self.done) && self.flight.complete => {
                self.resolve(Outcome::Stored);
            }
            (Awaiting, Reply::Ack(index, chunks)) if is(index, self.done) => {
                self.acknowledged(u64::from(chunks), now);
            }
            (Opening | Reading | Checking | Awaiting, Reply::Fail(index, why))
                if is(index, self.done) =>
            {
                self.failed(why);
                self.go_on(now);
            }
            (Aborting, Reply::Fail(index, why)) if is(index, self.done) && self.flight.open => {
                self.failed(why);
            }
            _ => {}
        }
    }

    /// The far end has failed the current file.
    fn failed(&mut self, why: Why) {
        let why = match self.flight.broken.take() {
            Some(broken) => broken,
            None => self.file_text(why),
        };
        self.resolve(Outcome::Failed(why));
    }

    fn ready(&mut self, now: Instant) {
        if self.cancelling {
            self.close(now);
        } else if total(&self.items) > self.limits.warn_bytes {
            self.actions.push_back(Action::AskLarge {
                bytes: total(&self.items),
                folder: self.folder.clone(),
            });
            self.wait(State::Large, now, self.limits.answer_wait);
        } else {
            self.probe(0, now);
        }
    }

    fn probe(&mut self, at: usize, now: Instant) {
        let Some(item) = self.items.get(at) else {
            return;
        };
        let line = format::ask(self.nonce, at + 1, &item.name);
        self.type_line(line);
        self.wait(State::Probing(at), now, self.limits.reply_wait);
    }

    fn probed(&mut self, taken: Taken, now: Instant) {
        self.taken.push(taken);
        if self.taken.len() < self.items.len() {
            self.probe(self.taken.len(), now);
            return;
        }
        let existing: Vec<PathBuf> = self
            .items
            .iter()
            .zip(&self.taken)
            .filter(|(_, taken)| **taken == Taken::File)
            .map(|(item, _)| PathBuf::from(item.name.as_str()))
            .collect();
        let asks = !existing.is_empty();
        self.actions.push_back(Action::Event(Event::Planned {
            files: self.items.len() as u64,
            bytes: total(&self.items),
            existing,
        }));
        if asks {
            self.actions.push_back(Action::Event(Event::Asked));
            self.wait(State::Asking, now, self.limits.answer_wait);
        } else {
            self.go_on(now);
        }
    }

    fn answer(&mut self, answer: Answer, now: Instant) {
        match (self.state, answer) {
            (State::Large, Answer::SendLarge) => self.probe(0, now),
            (State::Large, Answer::CopyCommand) => {
                self.cancelling = true;
                self.close(now);
            }
            (State::Asking, Answer::Overwrite(overwrite)) => {
                self.overwrite = overwrite;
                self.go_on(now);
            }
            _ => {}
        }
    }

    /// Starts the next file that is to be sent, or ends the receiver.
    fn go_on(&mut self, now: Instant) {
        if self.cancelling {
            self.close(now);
            return;
        }
        while let Some(&taken) = self.taken.get(self.done) {
            match taken {
                Taken::Refused(why) => {
                    let why = self.file_text(why);
                    self.resolve(Outcome::Failed(why));
                }
                Taken::Other => {
                    self.resolve(Outcome::Failed(NOT_A_FILE.to_owned()));
                }
                Taken::File if !self.overwrite => self.resolve(Outcome::Skipped),
                Taken::File | Taken::Free => {
                    self.actions.push_back(Action::Digest { item: self.done });
                    self.state = State::Digesting;
                    self.deadline = None;
                    return;
                }
            }
        }
        self.close(now);
    }

    fn digest(&mut self, len: u64, digest: &[u8; 32], now: Instant) {
        if self.state != State::Digesting {
            return;
        }
        let Some(item) = self.items.get(self.done) else {
            return;
        };
        if len != item.len {
            self.resolve(Outcome::Failed(changed()));
            self.go_on(now);
            return;
        }
        let lines = len.div_ceil(self.limits.line_bytes as u64);
        let replace = self.taken.get(self.done) == Some(&Taken::File);
        let line = format::store(
            self.nonce,
            replace,
            self.done + 1,
            lines,
            digest,
            &item.name,
        );
        self.flight.open = true;
        self.flight.lines = lines;
        self.flight.left = len;
        self.flight.complete = lines == 0;
        self.type_line(line);
        self.wait(State::Opening, now, self.limits.reply_wait);
    }

    fn chunk_bytes(&self) -> u64 {
        (self.limits.chunk_lines * self.limits.line_bytes) as u64
    }

    /// Asks for the bytes of the next chunk, or types filler for a file that
    /// cannot be read.
    fn next_chunk(&mut self, now: Instant) {
        if self.flight.broken.is_some() {
            let lines = (self.flight.lines - self.flight.typed).min(self.limits.chunk_lines as u64);
            self.type_chunk(format::filler(lines), lines, now);
        } else {
            self.read();
        }
    }

    fn read(&mut self) {
        let wanted = self.chunk_bytes().min(self.flight.left);
        let max = wanted.saturating_sub(self.flight.block.len() as u64);
        self.actions.push_back(Action::Read {
            item: self.done,
            // At most a chunk, so it fits.
            max: usize::try_from(max).unwrap_or(usize::MAX),
        });
        self.state = State::Reading;
        self.deadline = None;
    }

    fn block(&mut self, bytes: &[u8], now: Instant) {
        match self.state {
            State::Reading => {
                let wanted = self.chunk_bytes().min(self.flight.left);
                let have = self.flight.block.len() as u64 + bytes.len() as u64;
                if bytes.is_empty() || have > wanted {
                    self.unreadable(changed(), now);
                    return;
                }
                self.flight.block.extend_from_slice(bytes);
                if have < wanted {
                    self.read();
                } else if wanted == self.flight.left {
                    // Whether the file has grown.
                    self.actions.push_back(Action::Read {
                        item: self.done,
                        max: 1,
                    });
                    self.state = State::Checking;
                } else {
                    self.type_data(now);
                }
            }
            State::Checking if bytes.is_empty() => self.type_data(now),
            State::Checking => self.unreadable(changed(), now),
            _ => {}
        }
    }

    fn type_data(&mut self, now: Instant) {
        let data = format::data(&self.flight.block, self.limits.line_bytes);
        let lines = (self.flight.block.len() as u64).div_ceil(self.limits.line_bytes as u64);
        self.flight.left -= self.flight.block.len() as u64;
        self.flight.block.clear();
        self.flight.complete = self.flight.left == 0;
        self.type_chunk(data, lines, now);
    }

    fn type_chunk(&mut self, data: Vec<u8>, lines: u64, now: Instant) {
        self.flight.typed += lines;
        self.flight.chunks += 1;
        self.type_line(data);
        self.wait(State::Awaiting, now, self.limits.stall);
    }

    fn acknowledged(&mut self, chunks: u64, now: Instant) {
        // Only the one for the chunk that was typed last, and only once.
        if chunks != self.flight.chunks || chunks != self.flight.acked + 1 {
            return;
        }
        self.flight.acked = chunks;
        let len = self.items.get(self.done).map_or(0, |item| item.len);
        let read = chunks.saturating_mul(self.chunk_bytes()).min(len);
        self.progress(self.done_bytes + read);
        if self.flight.typed >= self.flight.lines {
            self.wait(State::Awaiting, now, self.limits.stall);
        } else if self.cancelling {
            self.abort(now);
        } else {
            self.next_chunk(now);
        }
    }

    /// The current file cannot be read, or is not what its digest was made of.
    fn unreadable(&mut self, why: String, now: Instant) {
        match self.state {
            State::Digesting => {
                self.resolve(Outcome::Failed(why));
                self.go_on(now);
            }
            // The receiver takes the lines it was told of before anything else.
            State::Reading | State::Checking => {
                self.flight.broken = Some(why);
                self.flight.block.clear();
                self.next_chunk(now);
            }
            _ => {}
        }
    }

    fn progress(&mut self, bytes_done: u64) {
        self.actions.push_back(Action::Event(Event::Progress {
            files_done: self.done as u64,
            bytes_done,
        }));
    }

    fn resolve(&mut self, outcome: Outcome) {
        let Some(item) = self.items.get(self.done) else {
            return;
        };
        match outcome {
            Outcome::Stored if self.taken.get(self.done) == Some(&Taken::File) => {
                self.report.overwritten += 1;
            }
            Outcome::Stored => self.report.copied += 1,
            Outcome::Skipped => self.report.skipped += 1,
            Outcome::Failed(why) => self.report.failed.push((item.source.clone(), why)),
        }
        self.done_bytes = self.done_bytes.saturating_add(item.len);
        self.done += 1;
        // The block is kept for the next file.
        let mut block = std::mem::take(&mut self.flight.block);
        block.clear();
        self.flight = Flight {
            block,
            ..Flight::default()
        };
        self.progress(self.done_bytes);
    }

    fn cancel(&mut self, now: Instant) {
        if self.cancelling || matches!(self.state, State::Closing(_) | State::Aborting) {
            return;
        }
        self.cancelling = true;
        match self.state {
            // Between files.
            State::Large | State::Probing(_) | State::Asking | State::Digesting => self.close(now),
            // No reply is outstanding.
            State::Reading | State::Checking => self.abort(now),
            // Once the reply that is waited for has come.
            State::Boot | State::Hello | State::Opening | State::Awaiting => {}
            State::Closing(_) | State::Aborting | State::Done => {}
        }
    }

    fn expire(&mut self, now: Instant) {
        match self.state {
            // Nothing is known to read the keyboard: type nothing more.
            State::Boot => self.no_answer(),
            State::Large | State::Asking => {
                self.fault = Some(Fault::Unanswered);
                self.cancelling = true;
                self.close(now);
            }
            // Between `boot` and `ready`, or inside a file.
            State::Hello | State::Opening | State::Awaiting => {
                self.fault = Some(Fault::Silent);
                self.abort(now);
            }
            // Between files.
            State::Probing(_) => {
                self.fault = Some(Fault::Silent);
                self.close(now);
            }
            // The receiver may have ended and its `bye` been painted over, so
            // only a line that does nothing in a shell is typed.
            State::Closing(false) => {
                self.close(now);
                self.state = State::Closing(true);
            }
            State::Closing(true) => {
                self.report.unconfirmed_end = true;
                self.finish();
            }
            State::Aborting => {
                self.fault = Some(Fault::Stuck);
                self.finish();
            }
            State::Digesting | State::Reading | State::Checking | State::Done => {}
        }
    }

    /// Also after a cancel: the typed line may still run, and the user has to
    /// know what then happens.
    fn no_answer(&mut self) {
        self.fault = Some(Fault::NoAnswer);
        self.finish();
    }

    fn close(&mut self, now: Instant) {
        self.type_line(format::end(self.nonce));
        self.wait(State::Closing(false), now, self.limits.close_wait);
    }

    fn abort(&mut self, now: Instant) {
        self.type_line(vec![format::CTRL_C]);
        self.wait(State::Aborting, now, self.limits.close_wait);
    }

    /// What [`Sender::expire`] does where a reply is waited for, and the same
    /// where bytes of a file are. `bye` and `cancelled` keep their deadline.
    fn deafened(&mut self, now: Instant) {
        // What was to be typed and is not yet must not follow the giving up.
        if !matches!(
            self.state,
            State::Closing(_) | State::Aborting | State::Done
        ) {
            self.drop_unsent();
        }
        match self.state {
            State::Boot => {
                self.fault = Some(Fault::Silent);
                self.finish();
            }
            State::Large | State::Asking | State::Probing(_) | State::Digesting => {
                self.fault = Some(Fault::Silent);
                self.close(now);
            }
            // In `Opening` the line that opens the file may be among what was
            // dropped, so the receiver may still be between files: it answers
            // Ctrl+C there as well, and ends.
            State::Hello | State::Opening | State::Reading | State::Checking | State::Awaiting => {
                self.fault = Some(Fault::Silent);
                self.abort(now);
            }
            State::Closing(_) | State::Aborting | State::Done => {}
        }
    }

    /// The caller ends now.
    fn abandon(&mut self) {
        self.drop_unsent();
        self.cancelling |= self.fault.is_none() && self.done < self.items.len();
        self.report.unconfirmed_end = true;
        self.finish();
    }

    /// The session or the pane is gone.
    fn gone(&mut self, fault: Fault) {
        self.drop_unsent();
        // With every file dealt with, only the goodbye is missing.
        if self.done < self.items.len() {
            self.fault = Some(fault);
        }
        self.finish();
    }

    /// Takes back what was to be typed and done, but has not been yet.
    fn drop_unsent(&mut self) {
        // A line that was not handed out yet is never typed, so the far end
        // cannot have stored the file that it would have completed.
        let unsent = self.actions.iter().any(
            |action| matches!(action, Action::Type(bytes) if bytes.as_slice() != [format::CTRL_C]),
        );
        if unsent {
            self.flight.complete = false;
        }
        // Whatever was to be done and is not yet: none of it may happen now.
        self.actions
            .retain(|action| matches!(action, Action::Event(_)));
    }

    fn type_line(&mut self, bytes: Vec<u8>) {
        self.actions.push_back(Action::CheckSession);
        self.actions.push_back(Action::Type(bytes));
    }

    fn wait(&mut self, state: State, now: Instant, limit: Duration) {
        self.state = state;
        self.deadline = now.checked_add(limit);
    }

    /// Completes the report and ends.
    fn finish(&mut self) {
        let mut left = self.items.get(self.done..).unwrap_or_default();
        let unsure = self.flight.complete && !left.is_empty();
        // A file that could not be read keeps that reason, however it ends.
        if let Some(why) = self.flight.broken.take()
            && let Some((item, rest)) = left.split_first()
        {
            self.report.failed.push((item.source.clone(), why));
            left = rest;
        }
        let arrived = self.report.copied + self.report.overwritten;
        let nothing = arrived == 0 && !unsure && self.report.failed.is_empty();
        let refused = nothing && !left.is_empty();
        if self.cancelling {
            self.report.cancelled = true;
            if unsure && let Some((item, rest)) = left.split_first() {
                let why = UNSURE.to_owned();
                self.report.failed.push((item.source.clone(), why));
                left = rest;
            }
            self.report.cancelled_files = left.len() as u64;
        } else if let Some(fault) = &self.fault
            && !refused
        {
            for (place, item) in left.iter().enumerate() {
                let mut why = fault.brief();
                if unsure && place == 0 {
                    why.push_str("; ");
                    why.push_str(UNSURE);
                }
                self.report.failed.push((item.source.clone(), why));
            }
        }
        if let Some(fault) = self.fault.take() {
            if refused {
                self.report.refused = Some(Refusal::Far(fault));
            } else {
                self.report.cut_short = Some(fault);
            }
        }
        self.tell();
    }

    fn tell(&mut self) {
        self.state = State::Done;
        self.deadline = None;
        let report = std::mem::take(&mut self.report);
        self.actions
            .push_back(Action::Event(Event::Finished(report)));
        self.actions.push_back(Action::Finish);
    }

    /// The name of the folder the receiver runs in.
    fn folder_name(&self) -> Option<String> {
        let folder = self.folder.as_deref()?;
        let name = folder.trim_end_matches('/').rsplit('/').next();
        let name = name.filter(|name| !name.is_empty()).unwrap_or(folder);
        Some(name.to_owned())
    }

    fn fault_of(&self, why: Why) -> Fault {
        match why {
            Why::NoStty => Fault::NoProgram("stty"),
            Why::NoMktemp => Fault::NoProgram("mktemp"),
            Why::NoHead => Fault::NoProgram("head"),
            Why::NoTr => Fault::NoProgram("tr"),
            Why::NoBase64 => Fault::NoBase64,
            Why::NoSha256 => Fault::NoSha256,
            Why::NotWritable => Fault::NotWritable(self.folder_name()),
            Why::Frame
            | Why::Name
            | Why::Exists
            | Why::Decode
            | Why::Mismatch
            | Why::Write
            | Why::Rename => Fault::Garbled,
        }
    }

    /// What is said of a file that the receiver failed.
    fn file_text(&self, why: Why) -> String {
        match why {
            Why::Mismatch => "it arrived damaged and was removed".to_owned(),
            // `decode` is also what a full disk gives.
            Why::Decode | Why::Name | Why::Frame | Why::Write | Why::Rename => {
                "it could not be written there".to_owned()
            }
            // To replace fails only where no regular file is in the way.
            Why::Exists if self.taken.get(self.done) == Some(&Taken::File) => NOT_A_FILE.to_owned(),
            Why::Exists => {
                "a file of this name appeared meanwhile and was left as it is".to_owned()
            }
            Why::NoStty
            | Why::NoMktemp
            | Why::NoSha256
            | Why::NoHead
            | Why::NoTr
            | Why::NoBase64
            | Why::NotWritable => self.fault_of(why).to_string(),
        }
    }
}

/// Whether a reply is about the file at this place.
fn is(index: u32, place: usize) -> bool {
    usize::try_from(index).ok() == place.checked_add(1)
}

fn changed() -> String {
    "it changed while it was being sent".to_owned()
}
