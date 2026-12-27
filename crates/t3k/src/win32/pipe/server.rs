//! The serving end. One thread runs all instances of the pipe with overlapped
//! input and output; it sleeps until one of them or the UI thread has something,
//! or until the nearest time limit. With nothing pending there is no limit.
//!
//! A connection carries one request and one reply. The server then reads until
//! the client has closed: disconnecting at once would throw away a reply that
//! was not read yet.
//!
//! A request goes to the UI thread through a bounded queue. Until the UI has
//! accepted it the server can withdraw it, after which it is never acted on. It
//! does when the UI takes too long, and when the client leaves meanwhile: that
//! one has given up and may do without what it asked for.

use std::collections::VecDeque;
use std::fmt;
use std::os::windows::io::OwnedHandle;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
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
use super::security::{Descriptor, Identity};
use super::{MAX_LINE, check_name};

/// Connections served at once.
pub const INSTANCES: usize = 8;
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
    /// For the UI to accept the request. One it has accepted is waited for
    /// without a limit.
    pub answer: Duration,
    /// For replies under way when the server stops.
    pub stop: Duration,
}

impl Default for ServerLimits {
    fn default() -> Self {
        Self {
            request: Duration::from_secs(2),
            reply: Duration::from_secs(5),
            answer: Duration::from_secs(10),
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
}

impl ServerOptions {
    pub fn new(name: String, replies: FixedReplies) -> Self {
        Self {
            name,
            replies,
            limits: ServerLimits::default(),
            queue: 32,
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

/// The states of a request that was handed to the UI. It leaves `PENDING` once,
/// for one of the other two.
const PENDING: u8 = 0;
const ACCEPTED: u8 = 1;
const WITHDRAWN: u8 = 2;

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
    fn leave_pending(&self, to: u8) -> bool {
        match self
            .state
            .compare_exchange(PENDING, to, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => true,
            Err(current) => current == to,
        }
    }
}

struct Queued {
    line: String,
    ticket: Arc<Ticket>,
}

/// What the server thread, the UI thread and the responders share.
struct Shared {
    queue: Mutex<VecDeque<Queued>>,
    /// Ends the wait of the server thread: an answer is there, or it must stop.
    signal: OwnedHandle,
    stopping: AtomicBool,
    /// Set while a wake of the UI thread is on its way.
    woken: AtomicBool,
    /// Why the server thread gave up.
    failure: Mutex<Option<String>>,
    /// Times the server thread has woken up.
    #[cfg(test)]
    turns: std::sync::atomic::AtomicU64,
    /// Connections the server thread has left.
    #[cfg(test)]
    left: std::sync::atomic::AtomicU64,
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
        *lock(&self.ticket.answer) = Some(answer);
        signal(&self.shared.signal);
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if !self.answered && self.ticket.leave_pending(ACCEPTED) {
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
        self.0
            .ticket
            .leave_pending(ACCEPTED)
            .then(|| Accepted(self.0))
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
    /// that thread when requests wait and no earlier call is still unheeded; it
    /// must not block, and returns whether the UI thread will hear of it. It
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
            &replies.internal,
        ];
        if fixed.iter().any(|line| line.contains('\n')) {
            return Err(ServerError::Other(
                "a fixed reply is more than one line".to_owned(),
            ));
        }
        let instances = create_instances(&options.name)?;
        let shared = Arc::new(Shared {
            queue: Mutex::default(),
            signal: event(false).map_err(ServerError::Other)?,
            stopping: AtomicBool::new(false),
            woken: AtomicBool::new(false),
            failure: Mutex::default(),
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

    /// The oldest request that waits, with what accepts it. To be called until
    /// it returns `None` after each wake.
    pub fn take(&self) -> Option<(String, Responder)> {
        // Before the queue is looked at, so that a request queued from here on
        // wakes again.
        self.shared.woken.swap(false, Ordering::AcqRel);
        let mut queue = lock(&self.shared.queue);
        while let Some(Queued { line, ticket }) = queue.pop_front() {
            if ticket.state.load(Ordering::Acquire) != WITHDRAWN {
                let responder = Responder(Claim {
                    ticket,
                    shared: Arc::clone(&self.shared),
                    answered: false,
                });
                return Some((line, responder));
            }
        }
        None
    }

    /// Why the server stopped serving on its own, once. The thread wakes the
    /// UI thread when it does.
    pub fn take_failure(&self) -> Option<String> {
        lock(&self.shared.failure).take()
    }

    /// Gives the name up and ends the thread. Requests not accepted yet are
    /// withdrawn and their clients dropped. Replies under way have the stop
    /// limit to get through; the name is free when this returns.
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
    pub(super) fn queued(&self) -> usize {
        lock(&self.shared.queue).len()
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
    /// The UI has the request; the read that is pending ends when the client
    /// leaves.
    Waiting(Arc<Ticket>),
    /// Writing the reply; so many bytes of it have gone.
    Replying(usize),
    /// Reading, and dropping what comes, until the client closes.
    Draining,
    /// To be disconnected and started again at the time limit.
    Broken,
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
        if let Phase::Waiting(ticket) = &slot.phase {
            let answer = lock(&ticket.answer).take();
            if let Some(answer) = answer {
                let line = match answer {
                    Answer::Line(line) => line,
                    Answer::Internal => self.options.replies.internal.clone(),
                };
                self.reply(index, line);
                return;
            }
            // The client has nothing more to say: what it does send is
            // dropped.
            match slot.io.poll() {
                None => {}
                Some(Ok(_)) => self.watch(index),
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
            Phase::Waiting(ticket) => {
                if ticket.leave_pending(WITHDRAWN) {
                    let busy = self.options.replies.busy.clone();
                    self.reply(index, busy);
                } else {
                    // Accepted: the answer comes when it comes.
                    slot.deadline = None;
                }
            }
            _ => self.recycle(index),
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
        // An unfinished line may still end in a carriage return that does not
        // count.
        let limit = MAX_LINE + usize::from(end.is_none());
        if line.len() > limit {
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

    /// Queues a request for the UI thread and wakes it.
    fn hand_over(&mut self, index: usize, line: String) {
        let ticket = Arc::new(Ticket::default());
        let queued = {
            let mut queue = lock(&self.shared.queue);
            queue.retain(|queued| queued.ticket.state.load(Ordering::Acquire) != WITHDRAWN);
            let room = queue.len() < self.options.queue;
            if room {
                queue.push_back(Queued {
                    line,
                    ticket: Arc::clone(&ticket),
                });
            }
            room
        };
        if !queued {
            let busy = self.options.replies.busy.clone();
            self.reply(index, busy);
            return;
        }
        if let Some(slot) = self.slots.get_mut(index).and_then(Option::as_mut) {
            slot.phase = Phase::Waiting(ticket);
            slot.deadline = Some(Instant::now() + self.options.limits.answer);
        }
        self.watch(index);
        // One wake on its way is enough; one that could not be sent is tried
        // again with the next request.
        if !self.shared.woken.swap(true, Ordering::AcqRel) && !(self.wake)() {
            self.shared.woken.store(false, Ordering::Release);
        }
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
        if let Some(Phase::Waiting(ticket)) = slot.map(|slot| &slot.phase) {
            // It stays accepted if it is: the reply then goes nowhere.
            ticket.leave_pending(WITHDRAWN);
        }
        self.recycle(index);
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

    /// Closes every instance that has no reply under way and withdraws what the
    /// UI has not accepted.
    fn begin_stop(&mut self) {
        self.stop_at = Some(Instant::now() + self.options.limits.stop);
        for entry in &mut self.slots {
            let finish = entry.as_ref().is_some_and(|slot| match &slot.phase {
                Phase::Replying(_) | Phase::Draining => true,
                Phase::Waiting(ticket) => !ticket.leave_pending(WITHDRAWN),
                Phase::Listening | Phase::Reading(_) | Phase::Broken => false,
            });
            if !finish {
                *entry = None;
            }
        }
        lock(&self.shared.queue).clear();
    }
}

impl<W: Fn() -> bool> Drop for Worker<W> {
    fn drop(&mut self) {
        // However the thread ends, nobody would get the reply to a request that
        // was not accepted, so none of those may be acted on.
        for slot in self.slots.iter().flatten() {
            if let Phase::Waiting(ticket) = &slot.phase {
                ticket.leave_pending(WITHDRAWN);
            }
        }
        lock(&self.shared.queue).clear();
        if thread::panicking() {
            *lock(&self.shared.failure) = Some("the thread of the control pipe failed".to_owned());
            (self.wake)();
        }
    }
}
