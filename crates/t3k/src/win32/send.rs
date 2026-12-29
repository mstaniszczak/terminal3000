//! The thread that carries out one send of files through the session of a pane:
//! what [`t3k_core::transfer::far::Sender`] asks for is done here, with the
//! [`Wire`] of the pane, the files and the clock.
//!
//! The thread runs only while its send does, and waits for a reply, for the
//! user or for the deadline of the engine; nothing is polled. It reads one
//! block of one file at a time and has at most one chunk typed and not read.
//! The wire is dropped, which gives the pane back to the keyboard, before the
//! end is told, however the thread ends.
//!
//! A send has two steps. [`plan`] looks at the files, which a share or a drive
//! may take long to answer, so the caller runs it on a thread of its own; it
//! tells what the user may be asked about before [`start`] opens the wire. A
//! cancel waits for a call of the file system that does not return.

#[cfg(test)]
mod tests;

use std::fs::{File, Metadata};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use t3k_core::transfer::far::{
    Action, Answer, FarName, Fault, Input, Item, Limits, Nonce, Reply, ReplyScanner, Sender,
    Sha256, admit,
};
use t3k_core::transfer::{
    DestinationKind, EntryKind, Event, Feed, FileSystem, Refusal, Report, Status,
};
use t3k_core::{Heard, InputError, Pane, Wire, WireError};

use super::copy::{WindowsFiles, verbatim};
use super::random;

/// Messages that may wait for the thread. Far more than a far end that keeps to
/// the protocol can print before they are taken; one that fills it has stopped
/// answering.
const MESSAGES: usize = 2048;
/// The block in which a file is hashed. A cancel is looked for between two.
const HASH_BLOCK: usize = 64 * 1024;
/// How often and after what pause a write is tried again that found the input
/// of the pane full.
const WRITE_TRIES: u32 = 50;
const WRITE_PAUSE: Duration = Duration::from_millis(100);
/// What the engine types to interrupt the receiver.
const CTRL_C: u8 = 0x03;

/// How to send.
pub struct Start {
    pub limits: Limits,
    /// Whether the far program is still the one in the pane; after a no,
    /// nothing more is typed. It runs on the thread of the send, before the
    /// first key, then about once per typed line, once more right before a
    /// Ctrl+C and after each pause for a pane that takes no more input. It must
    /// not block.
    pub still_there: Box<dyn Fn() -> bool + Send>,
    /// Called on the thread of the send when [`Sending::status`] has something
    /// to tell; it must neither block nor panic.
    pub wake: Box<dyn Fn() + Send>,
}

/// Why no send was started. Nothing has been typed then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotStarted {
    /// [`admit`] refuses the items with these limits.
    Refused(Refusal),
    /// The pane cannot be written to by a send now.
    Wire(WireError),
    /// The system gave no random bytes or no thread.
    Failed(String),
}

impl std::fmt::Display for NotStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(refusal) => refusal.fmt(f),
            Self::Wire(error) => error.fmt(f),
            Self::Failed(why) => f.write_str(why),
        }
    }
}

/// What the user is asked while [`Status::phase`] is `Asking`, to be answered
/// with [`Sending::answer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// Whether so much is to be sent. A no sends nothing; the caller may offer
    /// another way.
    Large {
        bytes: u64,
        /// The folder at the far end, if it was told.
        folder: Option<String>,
    },
    /// Whether to replace the files of [`Status::existing`].
    Overwrite,
}

/// A send running on its own thread. Dropping it cancels the send; the thread
/// then ends by itself and releases the pane, within the times of the
/// [`Limits`].
///
/// Before the process exits, end the send and then [`Sending::wait`], for
/// dropping does not wait. [`Sending::cancel`] lets the far side end properly,
/// which may wait for a reply; [`Sending::abandon`] does not.
pub struct Sending {
    board: Arc<Mutex<Board>>,
    signals: Arc<Signals>,
    to_thread: SyncSender<Message>,
    /// Disconnected when the thread ends.
    ended: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

/// What the thread tells the handle.
#[derive(Default)]
struct Board {
    feed: Feed,
    question: Option<Question>,
    folder: Option<String>,
}

/// What must be seen even while the thread reads a file or the channel is full.
#[derive(Default)]
struct Signals {
    cancel: AtomicBool,
    abandon: AtomicBool,
    /// The pane has ended.
    closed: AtomicBool,
    /// Replies were lost or typing failed: the far end has as good as stopped
    /// answering.
    lost: AtomicBool,
}

enum Message {
    Reply(Reply),
    Answer(Answer),
    /// One of the [`Signals`] was set.
    Nudge,
}

/// Looks at the files and says whether they can be sent with `limits`, before
/// anything is asked or typed. Reads no contents, but may block for as long as
/// a drive or a share does, so it does not belong on the UI thread.
pub fn plan(files: &[PathBuf], limits: &Limits) -> Result<Vec<Item>, Refusal> {
    // What takes no look at the files comes first.
    if files.is_empty() {
        return Err(Refusal::NothingToCopy);
    }
    if files.len() > limits.max_files {
        return Err(Refusal::Far(Fault::TooManyFiles(limits.max_files)));
    }
    if let Some(file) = files.iter().find(|file| !file.is_absolute()) {
        return Err(Refusal::NotFullPath(file.clone()));
    }
    let items = files
        .iter()
        .map(|file| item(file))
        .collect::<Result<Vec<_>, _>>()?;
    admit(&items, limits)?;
    Ok(items)
}

/// Starts to send what [`plan`] gave through `pane`. Does not look at the files
/// and does not block.
pub fn start(pane: &Pane, items: Vec<Item>, start: Start) -> Result<Sending, NotStarted> {
    let Start {
        limits,
        still_there,
        wake,
    } = start;
    admit(&items, &limits).map_err(NotStarted::Refused)?;
    let nonce = random::nonce()
        .ok_or_else(|| NotStarted::Failed("the system gave no random bytes".to_owned()))?;
    let signals = Arc::new(Signals::default());
    let board = Arc::new(Mutex::new(Board::default()));
    let (to_thread, inbox) = mpsc::sync_channel(MESSAGES);
    let (end, ended) = mpsc::channel::<()>();
    let heard = hearing(to_thread.clone(), Arc::clone(&signals));
    // The last step before the thread: from here on the keyboard does not reach
    // the pane.
    let wire = pane
        .open_wire(ReplyScanner::new(nonce), heard)
        .map_err(NotStarted::Wire)?;
    let driver = Driver {
        wire,
        files: items.iter().map(|item| item.source.clone()).collect(),
        still_there,
        inbox,
        signals: Arc::clone(&signals),
        source: None,
        buffer: Vec::new(),
        told: Told::default(),
    };
    let told_board = Arc::clone(&board);
    let thread = thread::Builder::new()
        .name("send".to_owned())
        .spawn(move || {
            // Dropped after the report, however the thread ends.
            let _end = end;
            let mut teller = Teller {
                board: told_board,
                wake,
                confirmed: Report::default(),
                typed: false,
                told: false,
            };
            // The driver, and with it the wire, is gone when this returns.
            let report = driver.carry_out(items, limits, nonce, &mut teller);
            teller.finish(report);
        })
        .map_err(|e| {
            NotStarted::Failed(format!("starting the thread that sends files failed: {e}"))
        })?;
    Ok(Sending {
        board,
        signals,
        to_thread,
        ended,
        thread: Some(thread),
    })
}

/// What the wire calls, on the thread of the pane: it only hands on.
fn hearing(to_thread: SyncSender<Message>, signals: Arc<Signals>) -> Box<dyn FnMut(Heard) + Send> {
    Box::new(move |heard| {
        let message = match heard {
            Heard::Reply(reply) => Message::Reply(reply),
            Heard::Overrun => {
                signals.lost.store(true, Ordering::SeqCst);
                Message::Nudge
            }
            Heard::Closed => {
                signals.closed.store(true, Ordering::SeqCst);
                Message::Nudge
            }
        };
        // A thread that has ended needs nothing.
        if let Err(TrySendError::Full(Message::Reply(_))) = to_thread.try_send(message) {
            signals.lost.store(true, Ordering::SeqCst);
        }
    })
}

/// The length of the plain file at `path`, a link not followed and a pipe of
/// WSL told from a file; `None` if something else is there.
fn plain(path: &Path) -> io::Result<Result<u64, EntryKind>> {
    let entry = WindowsFiles::new(DestinationKind::Windows).entry(path)?;
    Ok(match entry.kind {
        EntryKind::File => Ok(entry.len),
        other => Err(other),
    })
}

/// One file as the engine takes it.
fn item(source: &Path) -> Result<Item, Refusal> {
    let len = match plain(source) {
        Ok(Ok(len)) => len,
        Ok(Err(EntryKind::Directory)) => {
            return Err(Refusal::Far(Fault::Folder(source.to_owned())));
        }
        Ok(Err(_)) => return Err(Refusal::LinkAsSource(source.to_owned())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(Refusal::SourceGone(source.to_owned()));
        }
        Err(error) => return Err(Refusal::Unreadable(source.to_owned(), error.to_string())),
    };
    Ok(Item {
        source: source.to_owned(),
        name: FarName::of(source).map_err(Refusal::Name)?,
        len,
    })
}

/// What of a file is compared to tell that it changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

impl Stamp {
    fn of(metadata: &Metadata) -> Self {
        Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
        }
    }
}

/// A file that is being sent, kept open from its digest to its last byte.
struct Source {
    file: File,
    /// As it was before the digest was made.
    stamp: Stamp,
}

enum Hashed {
    Whole { len: u64, digest: [u8; 32] },
    Changed,
    Stopped,
}

impl Source {
    fn open(path: &Path) -> io::Result<Self> {
        // Looked at again: a question may have been open since the plan.
        if plain(path)?.is_err() {
            return Err(io::Error::other("it is no longer a plain file"));
        }
        let file = File::open(verbatim(path))?;
        let stamp = Stamp::of(&file.metadata()?);
        Ok(Self { file, stamp })
    }

    fn changed(&self) -> io::Result<bool> {
        Ok(Stamp::of(&self.file.metadata()?) != self.stamp)
    }

    /// Reads the file once and goes back to its start.
    fn hash(&mut self, buffer: &mut Vec<u8>, stop: impl Fn() -> bool) -> io::Result<Hashed> {
        buffer.resize(HASH_BLOCK, 0);
        let mut sha = Sha256::new();
        let mut len = 0;
        loop {
            if stop() {
                return Ok(Hashed::Stopped);
            }
            match self.file.read(buffer) {
                Ok(0) => break,
                Ok(read) => {
                    sha.update(&buffer[..read]);
                    len += read as u64;
                    // One that is written to all the time would never end.
                    if len > self.stamp.len {
                        return Ok(Hashed::Changed);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        if self.changed()? {
            return Ok(Hashed::Changed);
        }
        self.file.rewind()?;
        Ok(Hashed::Whole {
            len,
            digest: sha.finish(),
        })
    }

    /// Puts the next bytes, at most `max`, into `buffer` and returns how many
    /// they are; `None` if the file is no longer the one that was hashed.
    fn read(&mut self, max: usize, buffer: &mut Vec<u8>) -> io::Result<Option<usize>> {
        buffer.resize(max, 0);
        let read = loop {
            match self.file.read(buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                read => break read?,
            }
        };
        // After the read, so that the bytes are from before any change.
        Ok((!self.changed()?).then_some(read))
    }
}

/// What a look into a file gave, to be told to the engine.
enum Looked {
    Block {
        item: usize,
        len: usize,
    },
    End {
        item: usize,
        len: u64,
        digest: [u8; 32],
    },
    Failed {
        item: usize,
        why: String,
    },
    Changed {
        item: usize,
    },
}

/// What becomes of a write that the pane refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unwritten {
    PaneClosed,
    TryAgain,
    /// Nothing more can be said to the far end.
    GiveUp,
}

fn unwritten(error: &InputError) -> Unwritten {
    match error {
        InputError::Closed => Unwritten::PaneClosed,
        InputError::QueueFull { .. } => Unwritten::TryAgain,
        // `Wake` has taken the bytes, so they must not be written again. The
        // others are not errors of a wire.
        InputError::Wake(_)
        | InputError::Wired
        | InputError::PasteTooLarge { .. }
        | InputError::PasteBusy { .. } => Unwritten::GiveUp,
    }
}

/// The side of the thread that tells what happens. It tells the end even if the
/// thread panics.
struct Teller {
    board: Arc<Mutex<Board>>,
    wake: Box<dyn Fn() + Send>,
    /// What the engine had confirmed when it was last looked at.
    confirmed: Report,
    /// Something has been typed.
    typed: bool,
    /// The end has been told.
    told: bool,
}

impl Teller {
    fn emit(&self, event: Event) {
        let wake = lock(&self.board).feed.apply(event, Instant::now());
        if wake {
            (self.wake)();
        }
    }

    fn ask(&self, question: Question) {
        let wake = {
            let mut board = lock(&self.board);
            board.question = Some(question);
            board.feed.apply(Event::Asked, Instant::now())
        };
        if wake {
            (self.wake)();
        }
    }

    /// Takes a question back that was not answered and no longer can be.
    fn withdraw(&self) {
        let open = {
            let mut board = lock(&self.board);
            board.question.take().is_some() && board.feed.answered()
        };
        if open {
            (self.wake)();
        }
    }

    fn folder(&self, folder: Option<&str>) {
        let mut board = lock(&self.board);
        if board.folder.is_none() {
            board.folder = folder.map(str::to_owned);
        }
    }

    /// The report of a send that broke off without the engine's: what was not
    /// confirmed counts as not sent.
    fn broken(&self) -> Report {
        let mut report = self.confirmed.clone();
        if self.typed {
            report.cut_short = Some(Fault::Internal);
        } else {
            report.refused = Some(Refusal::Far(Fault::Internal));
        }
        report
    }

    fn finish(&mut self, report: Report) {
        self.told = true;
        lock(&self.board).question = None;
        self.emit(Event::Finished(report));
    }
}

impl Drop for Teller {
    fn drop(&mut self) {
        if !self.told {
            let report = self.broken();
            self.finish(report);
        }
    }
}

/// Which of the [`Signals`] the engine has been told of.
#[derive(Default)]
struct Told {
    closed: bool,
    abandon: bool,
    cancel: bool,
    lost: bool,
}

/// All that the thread works with. Dropping it releases the pane.
struct Driver {
    wire: Wire,
    /// The files of the items, by their places.
    files: Vec<PathBuf>,
    still_there: Box<dyn Fn() -> bool + Send>,
    inbox: Receiver<Message>,
    signals: Arc<Signals>,
    /// The file of the item of this place.
    source: Option<(usize, Source)>,
    /// One block of one file.
    buffer: Vec<u8>,
    told: Told,
}

impl Driver {
    fn carry_out(
        mut self,
        items: Vec<Item>,
        limits: Limits,
        nonce: Nonce,
        teller: &mut Teller,
    ) -> Report {
        // Nothing is typed for a send that is over before it began.
        if self.signals.closed.load(Ordering::SeqCst) {
            Report {
                refused: Some(Refusal::Far(Fault::PaneClosed)),
                ..Report::default()
            }
        } else if self.signals.stop() {
            Report {
                cancelled: true,
                cancelled_files: self.files.len() as u64,
                ..Report::default()
            }
        } else if !(self.still_there)() {
            // The engine asks only from the second line on, and the first one
            // would be run by the local shell.
            Report {
                refused: Some(Refusal::Far(Fault::SessionEnded)),
                ..Report::default()
            }
        } else {
            let sender = Sender::new(items, nonce, limits, Instant::now());
            self.converse(sender, teller)
        }
    }

    /// Whether a signal is set that the engine has not been told of.
    fn unheard(&self) -> bool {
        let unheard = |signal: &AtomicBool, told: bool| !told && signal.load(Ordering::SeqCst);
        unheard(&self.signals.closed, self.told.closed)
            || unheard(&self.signals.abandon, self.told.abandon)
            || unheard(&self.signals.cancel, self.told.cancel)
            || unheard(&self.signals.lost, self.told.lost)
    }

    fn pass_on_signals(&mut self, sender: &mut Sender) {
        let mut pass = |signal: &AtomicBool, told: &mut bool, input: Input<'_>| {
            if !*told && signal.load(Ordering::SeqCst) {
                *told = true;
                sender.take(input, Instant::now());
            }
        };
        // What takes back the lines that are not typed yet comes first.
        let (signals, told) = (&self.signals, &mut self.told);
        pass(&signals.closed, &mut told.closed, Input::PaneClosed);
        pass(&signals.abandon, &mut told.abandon, Input::Abandon);
        pass(&signals.cancel, &mut told.cancel, Input::Cancel);
        pass(&signals.lost, &mut told.lost, Input::Deaf);
    }

    /// The next action, once the engine has heard of all that happened.
    fn next_action(&mut self, sender: &mut Sender, teller: &mut Teller) -> Option<Action> {
        self.pass_on_signals(sender);
        if *sender.so_far() != teller.confirmed {
            teller.confirmed.clone_from(sender.so_far());
        }
        sender.next_action()
    }

    fn converse(&mut self, mut sender: Sender, teller: &mut Teller) -> Report {
        let mut report = None;
        let mut looked = None;
        loop {
            while let Some(action) = self.next_action(&mut sender, teller) {
                match action {
                    Action::Type(bytes) => {
                        // Nothing is typed while an answer is waited for.
                        teller.withdraw();
                        // Asked once more: a Ctrl+C that reaches the local
                        // shell ends what runs there.
                        if bytes == [CTRL_C] && !(self.still_there)() {
                            sender.take(Input::SessionEnded, Instant::now());
                        } else {
                            teller.typed = true;
                            self.type_bytes(&bytes, &mut sender);
                        }
                    }
                    Action::Digest { item } => looked = self.digest(item),
                    Action::Read { item, max } => looked = Some(self.read(item, max)),
                    Action::Event(Event::Finished(done)) => report = Some(done),
                    // A send that is to stop asks nothing.
                    Action::Event(Event::Asked) => {
                        if !self.signals.stop() {
                            teller.ask(Question::Overwrite);
                        }
                    }
                    Action::AskLarge { bytes, folder } => {
                        if !self.signals.stop() {
                            teller.ask(Question::Large { bytes, folder });
                        }
                    }
                    Action::Event(event) => teller.emit(event),
                    Action::CheckSession => {
                        if !(self.still_there)() {
                            sender.take(Input::SessionEnded, Instant::now());
                        }
                    }
                    Action::Finish => return report.unwrap_or_else(|| teller.broken()),
                }
            }
            teller.folder(sender.folder());
            if let Some(looked) = looked.take() {
                self.tell(looked, &mut sender);
                continue;
            }
            if self.unheard() {
                continue;
            }
            let now = Instant::now();
            let message = match sender.deadline() {
                Some(deadline) if deadline <= now => {
                    sender.take(Input::Time, now);
                    continue;
                }
                Some(deadline) => self.inbox.recv_timeout(deadline - now),
                None => self
                    .inbox
                    .recv()
                    .map_err(|_| RecvTimeoutError::Disconnected),
            };
            match message {
                Ok(Message::Reply(reply)) => sender.take(Input::Reply(reply), Instant::now()),
                Ok(Message::Answer(answer)) => sender.take(Input::Answer(answer), Instant::now()),
                Ok(Message::Nudge) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    sender.take(Input::PaneClosed, Instant::now());
                }
            }
        }
    }

    fn type_bytes(&mut self, bytes: &[u8], sender: &mut Sender) {
        for attempt in 1..=WRITE_TRIES {
            let Err(error) = self.wire.write(bytes) else {
                return;
            };
            match unwritten(&error) {
                Unwritten::PaneClosed => {
                    sender.take(Input::PaneClosed, Instant::now());
                    return;
                }
                // Not given up for a cancel: the line that ends a cancelled
                // send has to get through too.
                Unwritten::TryAgain if attempt < WRITE_TRIES && !self.signals.gone() => {
                    thread::sleep(WRITE_PAUSE);
                    if self.signals.gone() {
                        break;
                    }
                    if !(self.still_there)() {
                        sender.take(Input::SessionEnded, Instant::now());
                        return;
                    }
                }
                Unwritten::TryAgain | Unwritten::GiveUp => break,
            }
        }
        self.signals.lost.store(true, Ordering::SeqCst);
    }

    /// `None` if a signal came that ends the reading; the engine hears of it
    /// next, or has already.
    fn digest(&mut self, item: usize) -> Option<Looked> {
        // The one before is done with.
        self.source = None;
        let Some(path) = self.files.get(item) else {
            let why = "there is no such file".to_owned();
            return Some(Looked::Failed { item, why });
        };
        let signals = &self.signals;
        let stop = || signals.stop() || signals.lost.load(Ordering::SeqCst);
        let hashed = Source::open(path).and_then(|mut source| {
            let hashed = source.hash(&mut self.buffer, stop)?;
            Ok((source, hashed))
        });
        match hashed {
            Ok((source, Hashed::Whole { len, digest })) => {
                self.source = Some((item, source));
                Some(Looked::End { item, len, digest })
            }
            Ok((_, Hashed::Changed)) => Some(Looked::Changed { item }),
            Ok((_, Hashed::Stopped)) => None,
            Err(error) => Some(Looked::Failed {
                item,
                why: error.to_string(),
            }),
        }
    }

    fn read(&mut self, item: usize, max: usize) -> Looked {
        let Some((_, source)) = self.source.as_mut().filter(|(of, _)| *of == item) else {
            let why = "the file is not open".to_owned();
            return Looked::Failed { item, why };
        };
        match source.read(max, &mut self.buffer) {
            Ok(Some(len)) => Looked::Block { item, len },
            Ok(None) => Looked::Changed { item },
            Err(error) => Looked::Failed {
                item,
                why: error.to_string(),
            },
        }
    }

    fn tell(&self, looked: Looked, sender: &mut Sender) {
        let input = match looked {
            Looked::Block { item, len } => Input::Block {
                item,
                bytes: self.buffer.get(..len).unwrap_or_default(),
            },
            Looked::End { item, len, digest } => Input::EndOfFile { item, len, digest },
            Looked::Failed { item, why } => Input::ReadFailed { item, why },
            Looked::Changed { item } => Input::Changed { item },
        };
        sender.take(input, Instant::now());
    }
}

impl Signals {
    /// Whether nothing more is to be typed whatever the engine says.
    fn gone(&self) -> bool {
        self.abandon.load(Ordering::SeqCst) || self.closed.load(Ordering::SeqCst)
    }

    /// Whether the send is to end before it is done.
    fn stop(&self) -> bool {
        [&self.cancel, &self.abandon, &self.closed]
            .iter()
            .any(|signal| signal.load(Ordering::SeqCst))
    }
}

fn lock(board: &Mutex<Board>) -> MutexGuard<'_, Board> {
    board.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Sending {
    pub fn status(&self) -> Status {
        lock(&self.board).feed.status().clone()
    }

    /// The question that is open.
    pub fn question(&self) -> Option<Question> {
        lock(&self.board).question.clone()
    }

    /// The folder at the far end, once it was told.
    pub fn folder(&self) -> Option<String> {
        lock(&self.board).folder.clone()
    }

    /// Answers the open [`Question`]. Ignored unless one is open, so no answer
    /// can come before it.
    pub fn answer(&mut self, yes: bool) {
        let answer = {
            let mut board = lock(&self.board);
            if !board.feed.answered() {
                return;
            }
            match board.question.take() {
                Some(Question::Large { .. }) if yes => Answer::SendLarge,
                Some(Question::Large { .. }) => Answer::CopyCommand,
                Some(Question::Overwrite) => Answer::Overwrite(yes),
                None => return,
            }
        };
        // The thread is waiting for it, and one that has ended needs none.
        let _ = self.to_thread.try_send(Message::Answer(answer));
    }

    /// Asks the thread to stop. What it then types to end the far side is for
    /// the engine to decide, which may first wait for a reply.
    pub fn cancel(&mut self) {
        self.signals.cancel.store(true, Ordering::SeqCst);
        self.stopping();
    }

    /// Ends the send at once, for when the program ends: nothing more is typed,
    /// no reply is waited for and the pane is given back. The report says what
    /// was confirmed. The far terminal may be left waiting, without echo.
    ///
    /// It cannot interrupt a read or an open of a file that hangs, as on a
    /// share that no longer answers: [`Sending::wait`] then returns `false`.
    pub fn abandon(&mut self) {
        self.signals.abandon.store(true, Ordering::SeqCst);
        self.stopping();
    }

    /// Ends the question and wakes the thread after a signal to stop.
    fn stopping(&self) {
        {
            let mut board = lock(&self.board);
            board.feed.cancel_requested();
            board.feed.answered();
            board.question = None;
        }
        // A thread with a full channel looks at the signals anyway.
        let _ = self.to_thread.try_send(Message::Nudge);
    }

    /// Waits at most `limit` for the thread to end. `false` if it has not.
    pub fn wait(&mut self, limit: Duration) -> bool {
        if matches!(
            self.ended.recv_timeout(limit),
            Err(RecvTimeoutError::Timeout)
        ) {
            return false;
        }
        if let Some(thread) = self.thread.take() {
            // A panic has been reported.
            let _ = thread.join();
        }
        true
    }
}

impl Drop for Sending {
    fn drop(&mut self) {
        self.cancel();
    }
}
