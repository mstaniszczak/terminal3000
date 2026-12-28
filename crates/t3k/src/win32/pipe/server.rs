//! The serving end. One thread runs all instances of the pipe with overlapped
//! input and output; it sleeps until one of them or the UI thread has something,
//! or until the nearest time limit. With nothing pending there is no limit.
//!
//! A connection carries one request and one reply, with the lines of the
//! hand-over between them when the client takes part in it, see
//! [`protocol`](super::protocol). The server then reads until
//! the client has closed: disconnecting at once would throw away a reply that
//! was not read yet.
//!
//! A request goes to the UI thread through a bounded queue. The server can
//! withdraw it, after which it is never acted on, until the UI has accepted it
//! or, with a hand-over, the client has said to go. It does when the UI makes no
//! progress for too long, and when the client leaves meanwhile: that one has
//! given up and may do without what it asked for.
//!
//! With a hand-over, the UI coming for requests asks every client that waits,
//! not only the next: asking one at a time would let a turn of the UI's loop,
//! with all it does there, come between any two requests. The UI gets them in
//! the order they came, each once its client has answered, and is woken for each
//! answer. While clients wait each is sent a line now and then, for as long as
//! the UI makes progress.
//!
//! An event line is not a request. The server thread takes it itself, tells the
//! sender at once and keeps it in a queue of its own, so that the sender never
//! waits for the UI and no event takes the place of a request. The queue is
//! bounded in number and in bytes; what does not fit pushes the oldest out,
//! which a later event of the same pane has most likely overtaken, and is
//! counted. The UI is woken once for all that arrive until it takes them.

use std::collections::VecDeque;
use std::fmt;
use std::os::windows::io::OwnedHandle;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_NO_DATA, ERROR_PIPE_BUSY, HANDLE, WAIT_FAILED,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{INFINITE, WaitForMultipleObjects};
use windows::core::{Error, HSTRING};

use super::io::{Connect, PipeIo, event, milliseconds, owned, raw, signal};
use super::protocol::{EVENT, EVENT_TAKEN, GO, MARK, READY, WAIT};
use super::security::{Descriptor, Identity};
use super::{MAX_EVENT_LINE, MAX_LINE, check_name};

/// Connections served at once. Only a connected client hears of the progress, so
/// this is more than are started together. One wait takes 63 of them at most.
pub const INSTANCES: usize = 32;
/// Size of the system buffers of an instance, in each direction.
const BUFFER: u32 = 64 * 1024;
/// How long an instance that failed to listen rests before the next try.
const RETRY: Duration = Duration::from_secs(1);

/// The reply lines the server sends on its own.
#[derive(Debug, Clone)]
pub struct FixedReplies {
    /// The request is longer than [`MAX_LINE`].
    pub too_large: String,
    /// The request is not UTF-8.
    pub not_text: String,
    /// The UI did not take the request in time, or too many wait for it. The
    /// request is not acted on.
    pub busy: String,
    /// The server stops before the request was acted on. Made of the request
    /// line, which is empty if the server does not have it.
    pub closing: fn(&str) -> String,
    /// The request was let go of without a reply.
    pub internal: String,
}

/// How long the server waits, for each part of a connection.
#[derive(Debug, Clone, Copy)]
pub struct ServerLimits {
    /// From the connection to the end of the request line.
    pub request: Duration,
    /// From the reply to the client closing the connection.
    pub reply: Duration,
    /// For the UI to make progress while a request waits: to take one or to
    /// answer one. A request is withdrawn as busy when this has passed without.
    /// One that the UI has accepted is waited for without a limit. Without a
    /// hand-over it counts from the arrival of the request.
    pub answer: Duration,
    /// Between two lines that tell a waiting client of progress.
    pub progress: Duration,
    /// For the client to say to go when it is asked.
    pub go: Duration,
    /// For replies under way when the server stops.
    pub stop: Duration,
}

impl Default for ServerLimits {
    fn default() -> Self {
        Self {
            request: Duration::from_secs(2),
            reply: Duration::from_secs(5),
            answer: Duration::from_secs(10),
            progress: Duration::from_secs(1),
            go: Duration::from_secs(5),
            stop: Duration::from_secs(1),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ServerOptions {
    /// The full name of the pipe, see [`default_name`](super::default_name).
    pub name: String,
    pub replies: FixedReplies,
    pub limits: ServerLimits,
    /// Requests that may wait for the UI thread.
    pub queue: usize,
    /// Events that may wait for the UI thread, and their bytes together.
    pub events: usize,
    pub event_bytes: usize,
}

impl ServerOptions {
    pub fn new(name: String, replies: FixedReplies) -> Self {
        Self {
            name,
            replies,
            limits: ServerLimits::default(),
            queue: 32,
            // Far more than the panes of a terminal report between two turns of
            // the UI, which only a menu or a moved window holds up.
            events: 256,
            event_bytes: 4 << 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerError {
    /// Another process serves under this name.
    NameTaken,
    Other(String),
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NameTaken => f.write_str("the control pipe is served by another process"),
            Self::Other(error) => write!(f, "the control pipe cannot be served: {error}"),
        }
    }
}

/// Why a reply was not sent as given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyError {
    /// The text has a line end in it. The client gets the internal error line.
    NotOneLine,
    /// Longer than [`MAX_LINE`]. The client gets the internal error line.
    TooLong,
}

impl fmt::Display for ReplyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotOneLine => "the reply is more than one line",
            Self::TooLong => "the reply is too long",
        })
    }
}

/// The states of a request. Without a hand-over it goes from `PENDING` to one of
/// `ACCEPTED` and `WITHDRAWN`. With one the UI takes it (`OFFERED`), the client
/// says to go (`GO`) and the UI accepts it.
const PENDING: u8 = 0;
const ACCEPTED: u8 = 1;
const WITHDRAWN: u8 = 2;
const OFFERED: u8 = 3;
const GONE_AHEAD: u8 = 4;

enum Answer {
    Line(String),
    Internal,
}

/// What the server and the [`Responder`] of one request share.
#[derive(Default)]
struct Ticket {
    state: AtomicU8,
    answer: Mutex<Option<Answer>>,
}

impl Ticket {
    fn state(&self) -> u8 {
        self.state.load(Ordering::Acquire)
    }

    /// Moves the request from `from` to `to`, if that is where it is.
    fn step(&self, from: u8, to: u8) -> bool {
        self.state
            .compare_exchange(from, to, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// The UI is about to act on it.
    fn accept(&self) -> bool {
        self.step(PENDING, ACCEPTED) || self.step(GONE_AHEAD, ACCEPTED) || self.state() == ACCEPTED
    }

    /// Takes it back for a client that left or is too slow. Not after it said to
    /// go: it then leaves the work to the program.
    fn withdraw(&self) -> bool {
        self.step(PENDING, WITHDRAWN) || self.step(OFFERED, WITHDRAWN) || self.state() == WITHDRAWN
    }

    /// Takes it back when the server stops and will tell the client that nothing
    /// was done, which holds as long as the UI has not accepted it.
    fn close(&self) -> bool {
        self.withdraw() || self.step(GONE_AHEAD, WITHDRAWN)
    }
}

struct Queued {
    line: String,
    ticket: Arc<Ticket>,
    /// The client takes part in the hand-over.
    hand_over: bool,
}

#[derive(Default)]
struct Waiting {
    queue: VecDeque<Queued>,
}

impl Waiting {
    /// The request line of `ticket`, empty once the UI has it.
    fn line_of(&self, ticket: &Arc<Ticket>) -> &str {
        self.queue
            .iter()
            .find(|queued| Arc::ptr_eq(&queued.ticket, ticket))
            .map_or("", |queued| &queued.line)
    }
}

/// The events that wait for the UI thread.
#[derive(Default)]
struct Events {
    queue: VecDeque<String>,
    /// Of all in the queue.
    bytes: usize,
    /// Pushed out since the UI last took them.
    dropped: u64,
}

impl Events {
    /// Keeps `event`, pushing out the oldest that leave it no room among
    /// `count` events of `bytes` bytes.
    fn keep(&mut self, event: String, count: usize, bytes: usize) {
        if count == 0 || event.len() > bytes {
            self.dropped += 1;
            return;
        }
        while self.queue.len() >= count || self.bytes + event.len() > bytes {
            let Some(oldest) = self.queue.pop_front() else {
                break;
            };
            self.bytes -= oldest.len();
            self.dropped += 1;
        }
        self.bytes += event.len();
        self.queue.push_back(event);
    }
}

/// What the server thread, the UI thread and the responders share.
struct Shared {
    waiting: Mutex<Waiting>,
    events: Mutex<Events>,
    /// Set while a wake for events is on its way.
    events_woken: AtomicBool,
    /// When the server started, and the milliseconds from then to the last
    /// progress of the UI.
    started: Instant,
    progress: AtomicU64,
    /// Ends the wait of the server thread: an answer is there, or it must stop.
    signal: OwnedHandle,
    stopping: AtomicBool,
    /// Set while a wake of the UI thread is on its way.
    woken: AtomicBool,
    /// Why the server thread gave up.
    failure: Mutex<Option<String>>,
    /// Keeps the server from asking the client of a request that was taken, so
    /// that a test can let the client leave in between.
    #[cfg(test)]
    hold_asking: AtomicBool,
    /// Times the server thread has woken up.
    #[cfg(test)]
    turns: std::sync::atomic::AtomicU64,
    /// Connections the server thread has left.
    #[cfg(test)]
    left: std::sync::atomic::AtomicU64,
}

impl Shared {
    fn made_progress(&self) {
        let at = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.progress.store(at, Ordering::Release);
    }

    /// Always, unless a test holds the asking back.
    fn may_ask(&self) -> bool {
        #[cfg(test)]
        if self.hold_asking.load(Ordering::Acquire) {
            return false;
        }
        true
    }

    /// Whether the UI has made progress less than `limit` ago.
    fn progressing(&self, limit: Duration) -> bool {
        let at = Duration::from_millis(self.progress.load(Ordering::Acquire));
        self.started.elapsed().saturating_sub(at) < limit
    }
}

/// Nothing panics while one of these locks is held, so a poisoned one guards no
/// broken state.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The server's side of one request, held by the UI. Dropped without a reply,
/// it sends the internal error line unless the request was withdrawn.
struct Claim {
    ticket: Arc<Ticket>,
    shared: Arc<Shared>,
    answered: bool,
}

impl Claim {
    fn answer(&mut self, answer: Answer) {
        self.answered = true;
        self.shared.made_progress();
        *lock(&self.ticket.answer) = Some(answer);
        signal(&self.shared.signal);
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if !self.answered && self.ticket.accept() {
            self.answer(Answer::Internal);
        }
    }
}

/// A request that has not been accepted: it must not be acted on yet, and it
/// cannot be replied to.
pub struct Responder(Claim);

impl Responder {
    /// Says that the request is about to be acted on. `None` means that the
    /// server has withdrawn it and told the client so: it must not be acted on.
    #[must_use]
    pub fn accept(self) -> Option<Accepted> {
        self.0.ticket.accept().then(|| Accepted(self.0))
    }
}

/// An accepted request: the server waits for its reply.
pub struct Accepted(Claim);

impl Accepted {
    /// Sends `line`, which has no line end, as the reply.
    pub fn reply(mut self, line: String) -> Result<(), ReplyError> {
        if line.contains('\n') {
            // Dropping sends the internal error line.
            Err(ReplyError::NotOneLine)
        } else if line.len() > MAX_LINE {
            Err(ReplyError::TooLong)
        } else {
            self.0.answer(Answer::Line(line));
            Ok(())
        }
    }
}

/// A served pipe. Dropping it stops the server.
pub struct Server {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Takes the name and serves it on a thread of its own. `wake` is called on
    /// that thread when requests or events wait and no earlier call is still
    /// unheeded; it must not block, and returns whether the UI thread will hear
    /// of it. It
    /// must not panic either: it is also called while the thread unwinds, to
    /// say that the server failed.
    pub fn start(
        options: ServerOptions,
        wake: impl Fn() -> bool + Send + 'static,
    ) -> Result<Self, ServerError> {
        let replies = &options.replies;
        let fixed = [
            &replies.too_large,
            &replies.not_text,
            &replies.busy,
            &(replies.closing)(""),
            &replies.internal,
        ];
        if fixed.iter().any(|line| line.contains('\n')) {
            return Err(ServerError::Other(
                "a fixed reply is more than one line".to_owned(),
            ));
        }
        let instances = create_instances(&options.name)?;
        let shared = Arc::new(Shared {
            waiting: Mutex::default(),
            events: Mutex::default(),
            events_woken: AtomicBool::new(false),
            started: Instant::now(),
            progress: AtomicU64::new(0),
            signal: event(false).map_err(ServerError::Other)?,
            stopping: AtomicBool::new(false),
            woken: AtomicBool::new(false),
            failure: Mutex::default(),
            #[cfg(test)]
            hold_asking: Default::default(),
            #[cfg(test)]
            turns: Default::default(),
            #[cfg(test)]
            left: Default::default(),
        });
        let for_thread = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("t3k-pipe".to_owned())
            .spawn(move || Worker::new(for_thread, options, wake, instances).run())
            .map_err(|e| ServerError::Other(format!("starting its thread failed: {e}")))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Puts into `into`, in place of what it held, all events that wait, in the
    /// order they came, and returns how many were pushed out since the last
    /// call. To be called once after each wake. An event is the line without
    /// its [`EVENT`] start.
    pub fn take_events(&self, into: &mut VecDeque<String>) -> u64 {
        into.clear();
        // Before the queue is looked at, so that an event kept from here on
        // wakes again.
        self.shared.events_woken.swap(false, Ordering::AcqRel);
        let mut events = lock(&self.shared.events);
        std::mem::swap(&mut events.queue, into);
        events.bytes = 0;
        std::mem::take(&mut events.dropped)
    }

    /// The oldest request that can be acted on, with what accepts it. To be
    /// called until it returns `None` after each wake. A `None` may also mean
    /// that the client of the oldest one has not answered yet: another wake
    /// follows.
    pub fn take(&self) -> Option<(String, Responder)> {
        // Before the queue is looked at, so that a request queued from here on
        // wakes again.
        self.shared.woken.swap(false, Ordering::AcqRel);
        let mut waiting = lock(&self.shared.waiting);
        // Every client that takes part and was not asked yet is asked now, so
        // that its answer is there when the UI comes to its request.
        let mut asking = false;
        for queued in waiting.queue.iter().filter(|queued| queued.hand_over) {
            asking |= queued.ticket.step(PENDING, OFFERED);
        }
        if asking {
            self.shared.made_progress();
            signal(&self.shared.signal);
        }
        loop {
            match waiting.queue.front()?.ticket.state() {
                // Without a hand-over, or with its client's word to go.
                PENDING | GONE_AHEAD => break,
                OFFERED => return None,
                _ => {
                    waiting.queue.pop_front();
                }
            }
        }
        let next = waiting.queue.pop_front()?;
        self.shared.made_progress();
        let responder = Responder(Claim {
            ticket: next.ticket,
            shared: Arc::clone(&self.shared),
            answered: false,
        });
        Some((next.line, responder))
    }

    /// Why the server stopped serving on its own, once. The thread wakes the
    /// UI thread when it does.
    pub fn take_failure(&self) -> Option<String> {
        lock(&self.shared.failure).take()
    }

    /// Gives the name up and ends the thread. Requests not accepted yet are
    /// withdrawn and their clients told that the server is closing. Replies
    /// under way have the stop limit to get through; the name is free when this
    /// returns.
    pub fn stop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        self.shared.stopping.store(true, Ordering::Release);
        signal(&self.shared.signal);
        // A panic of the thread has been recorded by the thread itself.
        let _ = thread.join();
    }

    #[cfg(test)]
    pub(super) fn hold_asking(&self, hold: bool) {
        self.shared.hold_asking.store(hold, Ordering::Release);
        signal(&self.shared.signal);
    }

    #[cfg(test)]
    pub(super) fn queued(&self) -> usize {
        lock(&self.shared.waiting).queue.len()
    }

    #[cfg(test)]
    pub(super) fn left(&self) -> u64 {
        self.shared.left.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(super) fn turns(&self) -> u64 {
        self.shared.turns.load(Ordering::SeqCst)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An instance of the pipe and the event of its operations.
type Instance = (OwnedHandle, OwnedHandle);

/// Makes all instances of the pipe `name`; the first one fails if the name
/// exists.
fn create_instances(name: &str) -> Result<Vec<Instance>, ServerError> {
    check_name(name).map_err(ServerError::Other)?;
    let identity = Identity::current().map_err(ServerError::Other)?;
    let descriptor = Descriptor::for_pipe(&identity).map_err(ServerError::Other)?;
    let attributes = descriptor.attributes();
    let wide = HSTRING::from(name);
    (0..INSTANCES)
        .map(|number| {
            let mut mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
            if number == 0 {
                mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
            }
            // SAFETY: a NUL-terminated name, and attributes that point into
            // `descriptor`, both alive for the call.
            let handle = unsafe {
                CreateNamedPipeW(
                    &wide,
                    mode,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    INSTANCES as u32,
                    BUFFER,
                    BUFFER,
                    0,
                    Some(&attributes),
                )
            };
            if handle.is_invalid() {
                let error = Error::from_thread();
                // An existing name refuses a first instance; when it has all
                // its instances, that limit is what gets reported.
                let taken = number == 0
                    && [ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY]
                        .iter()
                        .any(|code| error.code() == code.to_hresult());
                return Err(if taken {
                    ServerError::NameTaken
                } else {
                    ServerError::Other(format!("CreateNamedPipeW failed: {error}"))
                });
            }
            // SAFETY: the new handle has no other owner.
            let pipe = unsafe { owned(handle) };
            Ok((pipe, event(true).map_err(ServerError::Other)?))
        })
        .collect()
}

/// What an instance is doing.
enum Phase {
    /// Waiting for a client.
    Listening,
    /// The request line so far.
    Reading(Vec<u8>),
    /// The request is with the UI; the read that is pending ends when the
    /// client leaves or says to go.
    Waiting(Pending),
    /// Writing the reply; so many bytes of it have gone.
    Replying(usize),
    /// Reading, and dropping what comes, until the client closes.
    Draining,
    /// To be disconnected and started again at the time limit.
    Broken,
}

/// A request that waits for its reply.
struct Pending {
    ticket: Arc<Ticket>,
    hand_over: bool,
    /// The client has been asked to say to go.
    asked: bool,
    /// What it has said of that so far.
    heard: Vec<u8>,
}

struct Slot {
    io: PipeIo,
    phase: Phase,
    /// When the phase has lasted too long.
    deadline: Option<Instant>,
}

impl Slot {
    /// Leaves the current client, if any.
    fn disconnect(&mut self) {
        self.io.cancel();
        // SAFETY: our own instance. It fails when no client was connected,
        // which changes nothing.
        let _ = unsafe { DisconnectNamedPipe(self.io.pipe()) };
    }

    fn broken(&mut self, rest: Duration) {
        self.phase = Phase::Broken;
        self.deadline = Some(Instant::now() + rest);
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        // Closing alone would keep the name for as long as a client keeps its
        // end open.
        self.disconnect();
    }
}

struct Worker<W: Fn() -> bool> {
    shared: Arc<Shared>,
    options: ServerOptions,
    wake: W,
    /// `None` once the instance is closed, which only happens when stopping.
    slots: [Option<Slot>; INSTANCES],
    /// Set when stopping: when replies under way are given up.
    stop_at: Option<Instant>,
}

impl<W: Fn() -> bool> Worker<W> {
    fn new(shared: Arc<Shared>, options: ServerOptions, wake: W, instances: Vec<Instance>) -> Self {
        let mut slots = [const { None }; INSTANCES];
        for (slot, (pipe, event)) in slots.iter_mut().zip(instances) {
            *slot = Some(Slot {
                io: PipeIo::new(pipe, event),
                phase: Phase::Listening,
                deadline: None,
            });
        }
        Self {
            shared,
            options,
            wake,
            slots,
            stop_at: None,
        }
    }

    fn run(mut self) {
        for index in 0..INSTANCES {
            self.listen(index);
        }
        loop {
            // First, so that nothing new is served once the server is to stop.
            if self.stop_at.is_none() && self.shared.stopping.load(Ordering::Acquire) {
                self.begin_stop();
            }
            // Every turn looks at everything before it sleeps: several signals
            // that arrive together end only one wait.
            for index in 0..INSTANCES {
                self.advance(index);
            }
            let now = Instant::now();
            for index in 0..INSTANCES {
                self.expire(index, now);
            }
            if let Some(stop_at) = self.stop_at
                && (self.slots.iter().all(Option::is_none) || now >= stop_at)
            {
                break;
            }
            if let Err(error) = self.sleep() {
                *lock(&self.shared.failure) = Some(error);
                (self.wake)();
                break;
            }
        }
    }

    /// Waits for an operation to end, for the signal or for the nearest limit.
    fn sleep(&self) -> Result<(), String> {
        let mut handles = [HANDLE::default(); INSTANCES + 1];
        let mut count = 0;
        let pending = self
            .slots
            .iter()
            .flatten()
            .filter(|slot| slot.io.is_pending())
            .map(|slot| slot.io.event());
        for (place, handle) in handles
            .iter_mut()
            .zip(std::iter::once(raw(&self.shared.signal)).chain(pending))
        {
            *place = handle;
            count += 1;
        }
        let limit = self
            .slots
            .iter()
            .flatten()
            .filter_map(|slot| slot.deadline)
            .chain(self.stop_at)
            .min()
            .map_or(INFINITE, |at| {
                milliseconds(at.saturating_duration_since(Instant::now()))
            });
        let waited = handles.get(..count).unwrap_or(&handles);
        // SAFETY: the events are owned by `self`, which the call borrows.
        let result = unsafe { WaitForMultipleObjects(waited, false, limit) };
        #[cfg(test)]
        self.shared.turns.fetch_add(1, Ordering::SeqCst);
        if result == WAIT_FAILED {
            return Err(format!(
                "WaitForMultipleObjects failed: {}",
                Error::from_thread()
            ));
        }
        Ok(())
    }

    /// Takes what has ended or arrived for one instance a step further. Every
    /// instance is looked at in turn, so that a busy one cannot starve others.
    fn advance(&mut self, index: usize) {
        let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        if let Phase::Waiting(pending) = &mut slot.phase {
            let answer = lock(&pending.ticket.answer).take();
            if let Some(answer) = answer {
                let line = match answer {
                    Answer::Line(line) => line,
                    Answer::Internal => self.options.replies.internal.clone(),
                };
                self.reply(index, line);
                return;
            }
            if !pending.asked && pending.ticket.state() == OFFERED && self.shared.may_ask() {
                pending.asked = true;
                slot.deadline = Some(Instant::now() + self.options.limits.go);
                self.say(index, READY);
                return;
            }
            // The client has nothing else to say: the rest is dropped.
            match slot.io.poll() {
                None => {}
                Some(Ok(length)) => self.heard(index, length),
                Some(Err(_)) => self.abandon(index),
            }
            return;
        }
        let Some(done) = slot.io.poll() else {
            return;
        };
        match (&mut slot.phase, done) {
            (Phase::Listening, Ok(_)) => self.start_reading(index),
            (Phase::Listening, Err(_)) => slot.broken(Duration::ZERO),
            (Phase::Reading(_), Ok(length)) => self.received(index, length),
            (Phase::Replying(sent), Ok(length)) => {
                *sent += length;
                let sent = *sent;
                let started = if sent < slot.io.output_len() {
                    slot.io.write(sent)
                } else {
                    slot.io.set_output(Vec::new());
                    slot.phase = Phase::Draining;
                    slot.io.read()
                };
                if started.is_err() {
                    self.recycle(index);
                }
            }
            (Phase::Draining, Ok(_)) => {
                if slot.io.read().is_err() {
                    self.recycle(index);
                }
            }
            // The client has gone.
            (_, Err(_)) => self.recycle(index),
            (Phase::Waiting(_) | Phase::Broken, Ok(_)) => {}
        }
    }

    fn expire(&mut self, index: usize, now: Instant) {
        let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        if slot.deadline.is_none_or(|deadline| deadline > now) {
            return;
        }
        match &slot.phase {
            Phase::Waiting(_) => self.waited(index, now),
            _ => self.recycle(index),
        }
    }

    /// The time limit of a request that waits.
    fn waited(&mut self, index: usize, now: Instant) {
        let limits = self.options.limits;
        let progressing = self.shared.progressing(limits.answer);
        let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        let Phase::Waiting(pending) = &slot.phase else {
            return;
        };
        let state = pending.ticket.state();
        // Without a hand-over the limit is the whole wait. With one, the client
        // that was asked has its own limit, and the others wait for as long as
        // the UI makes progress.
        let asked = state == OFFERED && pending.asked;
        let overdue = !pending.hand_over || asked || (state == PENDING && !progressing);
        let hand_over = pending.hand_over;
        if overdue && pending.ticket.withdraw() {
            let busy = self.options.replies.busy.clone();
            self.reply(index, busy);
            if hand_over {
                self.wake_ui();
            }
        } else if !pending.hand_over {
            // Accepted: the answer comes when it comes.
            slot.deadline = None;
        } else {
            slot.deadline = Some(now + limits.progress);
            if progressing {
                self.say(index, WAIT);
            }
        }
    }

    /// Sends a line of the hand-over to the client that waits.
    fn say(&mut self, index: usize, line: &str) {
        let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        if slot.io.write_now(format!("{line}\n").into_bytes()) {
            self.watch(index);
        } else {
            self.abandon(index);
        }
    }

    /// Takes in what a waiting client sent.
    fn heard(&mut self, index: usize, length: usize) {
        let progress = self.options.limits.progress;
        let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        if let Phase::Waiting(pending) = &mut slot.phase
            && pending.asked
            && pending.ticket.state() == OFFERED
        {
            pending.heard.extend_from_slice(slot.io.received(length));
            // Nothing longer than the line it is asked for is kept.
            pending.heard.truncate(GO.len() + 1);
            if pending.heard.strip_suffix(b"\n") == Some(GO.as_bytes())
                && pending.ticket.step(OFFERED, GONE_AHEAD)
            {
                slot.deadline = Some(Instant::now() + progress);
                self.wake_ui();
            }
        }
        self.watch(index);
    }

    /// Wakes the UI thread, unless a wake is on its way. One that could not be
    /// sent is tried again with the next.
    fn wake_ui(&mut self) {
        if !self.shared.woken.swap(true, Ordering::AcqRel) && !(self.wake)() {
            self.shared.woken.store(false, Ordering::Release);
        }
    }

    /// Drops the client of an instance and waits for the next one, or closes
    /// the instance when stopping.
    fn recycle(&mut self, index: usize) {
        let stopping = self.stop_at.is_some();
        let Some(entry) = self.slots.get_mut(index) else {
            return;
        };
        if stopping {
            *entry = None;
            return;
        }
        if let Some(slot) = entry {
            slot.disconnect();
        }
        self.listen(index);
        #[cfg(test)]
        self.shared.left.fetch_add(1, Ordering::SeqCst);
    }

    fn listen(&mut self, index: usize) {
        let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        slot.phase = Phase::Listening;
        slot.deadline = None;
        match slot.io.connect() {
            Ok(Connect::Pending) => {}
            Ok(Connect::Connected) => self.start_reading(index),
            // A client came and went before it was waited for.
            Err(error) if error.code() == ERROR_NO_DATA.to_hresult() => {
                slot.broken(Duration::ZERO);
            }
            Err(_) => slot.broken(RETRY),
        }
    }

    fn start_reading(&mut self, index: usize) {
        let limit = self.options.limits.request;
        let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        slot.phase = Phase::Reading(Vec::new());
        slot.deadline = Some(Instant::now() + limit);
        if slot.io.read().is_err() {
            // Left to `expire`, so that this never leads back to itself.
            slot.broken(Duration::ZERO);
        }
    }

    /// Adds the bytes of a read to the request line.
    fn received(&mut self, index: usize, length: usize) {
        let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        let Phase::Reading(line) = &mut slot.phase else {
            return;
        };
        let chunk = slot.io.received(length);
        let end = chunk.iter().position(|&byte| byte == b'\n');
        line.extend_from_slice(end.and_then(|end| chunk.get(..end)).unwrap_or(chunk));
        if end.is_some() && line.last() == Some(&b'\r') {
            line.pop();
        }
        // The mark of a hand-over does not count, and an unfinished line may
        // still end in it and in a carriage return that does not either.
        let spare = match end {
            Some(_) => usize::from(line.last() == Some(&(MARK as u8))),
            None => 2,
        };
        let event = line.starts_with(EVENT.as_bytes());
        if event && line.len() > MAX_EVENT_LINE + spare {
            // Nobody reads why.
            self.recycle(index);
        } else if event && end.is_some() {
            let line = std::mem::take(line);
            self.event(index, line);
        } else if line.len() > MAX_LINE + spare {
            let reply = self.options.replies.too_large.clone();
            self.reply(index, reply);
        } else if end.is_some() {
            match String::from_utf8(std::mem::take(line)) {
                Ok(line) => self.hand_over(index, line),
                Err(_) => {
                    let reply = self.options.replies.not_text.clone();
                    self.reply(index, reply);
                }
            }
        } else if slot.io.read().is_err() {
            self.recycle(index);
        }
    }

    /// Keeps an event for the UI thread, tells its sender and wakes the UI.
    fn event(&mut self, index: usize, mut line: Vec<u8>) {
        line.drain(..EVENT.len());
        let Ok(event) = String::from_utf8(line) else {
            self.recycle(index);
            return;
        };
        lock(&self.shared.events).keep(event, self.options.events, self.options.event_bytes);
        self.reply(index, EVENT_TAKEN.to_owned());
        if !self.shared.events_woken.swap(true, Ordering::AcqRel) && !(self.wake)() {
            self.shared.events_woken.store(false, Ordering::Release);
        }
    }

    /// Queues a request for the UI thread and wakes it.
    fn hand_over(&mut self, index: usize, mut line: String) {
        let hand_over = line.ends_with(MARK);
        if hand_over {
            line.pop();
        }
        let ticket = Arc::new(Ticket::default());
        // The time without progress starts with the first that waits.
        let first = !self
            .slots
            .iter()
            .flatten()
            .any(|slot| matches!(slot.phase, Phase::Waiting(_)));
        if first {
            self.shared.made_progress();
        }
        let queued = {
            let mut waiting = lock(&self.shared.waiting);
            waiting
                .queue
                .retain(|queued| queued.ticket.state() != WITHDRAWN);
            let room = waiting.queue.len() < self.options.queue;
            if room {
                waiting.queue.push_back(Queued {
                    line,
                    ticket: Arc::clone(&ticket),
                    hand_over,
                });
            }
            room
        };
        if !queued {
            let busy = self.options.replies.busy.clone();
            self.reply(index, busy);
            return;
        }
        let limits = self.options.limits;
        if let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) {
            slot.phase = Phase::Waiting(Pending {
                ticket,
                hand_over,
                asked: false,
                heard: Vec::new(),
            });
            let first_limit = if hand_over {
                limits.progress
            } else {
                limits.answer
            };
            slot.deadline = Some(Instant::now() + first_limit);
        }
        if hand_over {
            // At once: a client that has heard this knows that nothing is done
            // before it says to go.
            self.say(index, WAIT);
        } else {
            self.watch(index);
        }
        self.wake_ui();
    }

    /// Reads from the client of a request that waits, to learn when it leaves.
    fn watch(&mut self, index: usize) {
        let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        if slot.io.read().is_err() {
            self.abandon(index);
        }
    }

    /// Lets go of a client that left before its reply. A request that the UI has
    /// not accepted by now is not to be acted on.
    fn abandon(&mut self, index: usize) {
        let slot = self.slots.get(index).and_then(Option::as_ref);
        let mut hand_over = false;
        if let Some(Phase::Waiting(pending)) = slot.map(|slot| &slot.phase) {
            hand_over = pending.hand_over;
            // It stays with the UI if the client said to go or the UI has it:
            // the reply then goes nowhere.
            pending.ticket.withdraw();
        }
        self.recycle(index);
        // The UI may have taken it, for its client to be asked, and then waits
        // to hear of it, whether the asking happened or not. A wake too many
        // does no harm.
        if hand_over {
            self.wake_ui();
        }
    }

    fn reply(&mut self, index: usize, line: String) {
        let limit = self.options.limits.reply;
        let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
            return;
        };
        let mut bytes = line.into_bytes();
        bytes.push(b'\n');
        slot.io.set_output(bytes);
        slot.phase = Phase::Replying(0);
        slot.deadline = Some(Instant::now() + limit);
        if slot.io.write(0).is_err() {
            slot.broken(Duration::ZERO);
        }
    }

    /// Closes every instance that has no reply under way or to come, after
    /// telling those whose request, or a part of it, has arrived and was not
    /// accepted that nothing was done.
    fn begin_stop(&mut self) {
        self.stop_at = Some(Instant::now() + self.options.limits.stop);
        for index in 0..INSTANCES {
            let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
                continue;
            };
            match &slot.phase {
                Phase::Replying(_) | Phase::Draining => {}
                Phase::Waiting(pending) => {
                    if pending.ticket.close() {
                        let closing = (self.options.replies.closing)(
                            lock(&self.shared.waiting).line_of(&pending.ticket),
                        );
                        self.reply(index, closing);
                    }
                }
                Phase::Listening | Phase::Reading(_) => {
                    if self.has_sent(index) {
                        let closing = (self.options.replies.closing)("");
                        self.reply(index, closing);
                    } else {
                        self.close_instance(index);
                    }
                }
                Phase::Broken => self.close_instance(index),
            }
        }
        *lock(&self.shared.waiting) = Waiting::default();
    }

    fn close_instance(&mut self, index: usize) {
        if let Some(entry) = self.slots.get_mut(index) {
            *entry = None;
        }
    }

    /// Whether a client whose request is not queued has sent any of it. One that
    /// has not learns from its failing write that nothing was done.
    fn has_sent(&mut self, index: usize) -> bool {
        let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) else {
            return false;
        };
        // A client that has just come is read from, to see what it has sent.
        if matches!(slot.phase, Phase::Listening)
            && !(matches!(slot.io.poll(), Some(Ok(_))) && slot.io.read().is_ok())
        {
            return false;
        }
        matches!(&slot.phase, Phase::Reading(line) if !line.is_empty())
            || matches!(slot.io.poll(), Some(Ok(length)) if length > 0)
    }
}

impl<W: Fn() -> bool> Drop for Worker<W> {
    fn drop(&mut self) {
        // However the thread ends, nobody would get the reply to a request that
        // was not accepted, so none of those may be acted on.
        for slot in self.slots.iter().flatten() {
            if let Phase::Waiting(pending) = &slot.phase {
                pending.ticket.close();
            }
        }
        *lock(&self.shared.waiting) = Waiting::default();
        if thread::panicking() {
            *lock(&self.shared.failure) = Some("the thread of the control pipe failed".to_owned());
            (self.wake)();
        }
    }
}
