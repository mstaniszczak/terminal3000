//! The asking end: one connection, one request line, one reply line, and the
//! lines of the hand-over between them, see [`protocol`](super::protocol). A
//! wait ends when nothing has been heard for a time, so a server that does not
//! answer cannot hold the caller and one that is at work is waited for.
//! An event is handed over in the same way, without a reply.

use std::fmt;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, ERROR_SEM_TIMEOUT, GENERIC_READ, GENERIC_WRITE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT,
};
use windows::Win32::System::Pipes::{GetNamedPipeServerProcessId, WaitNamedPipeW};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
use windows::core::{Error, HSTRING};

use super::io::{PipeIo, event, milliseconds, owned};
use super::protocol::{EVENT, GO, MARK, Next, Sender};
use super::security::{Identity, Refusal, check_server, is_gone};
use super::{MAX_LINE, check_name};

/// How long a sender waits without a sign of progress. A request as a whole has
/// no limit.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// For an instance of the server to become free, while every one is in use.
    /// Counted anew each time one does.
    pub connect: Duration,
    /// For the request to be written, and then for each line of the server.
    pub quiet: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            // A little more than the time after which a server says that it is
            // busy, so that its word comes first.
            quiet: Duration::from_millis(10_500),
        }
    }
}

/// Why there is no reply. What matters to a caller that wants to try again is
/// whether any of the request was written, see
/// [`ClientError::nothing_was_sent`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientError {
    /// Nothing serves under the name.
    NotRunning,
    /// No instance of the server became free in time.
    Busy,
    /// The server is not one to be trusted; nothing was sent to it.
    Untrusted(String),
    /// The connection was lost, or the time ran out, and the server has not
    /// acted on the request and will not: none of it was written, or the server
    /// takes part in the hand-over and was not told to go. It may be made again.
    NotSent,
    /// Something else went wrong, and as with `NotSent` nothing was done.
    Other(String),
    /// The connection was lost after the request, or a part of it, was written
    /// and before the whole reply came, when the server had been told to go or
    /// had not said that it takes part. The request may or may not have been
    /// acted on; never send it again.
    Dropped,
    /// The server said that it has the request and then nothing for too long,
    /// before it was told to go: it has done nothing and will do nothing.
    Silent,
    /// The time ran out as for `Dropped`. The request may or may not have been
    /// acted on, and may still be; never send it again.
    TimedOut,
    /// Something else went wrong after the request, or a part of it, was
    /// written, such as a reply that cannot be read. The request may or may not
    /// have been acted on; never send it again.
    Failed(String),
}

impl ClientError {
    /// Whether the server cannot have acted on the request.
    #[cfg_attr(not(test), expect(dead_code, reason = "only the tests ask"))]
    pub fn nothing_was_sent(&self) -> bool {
        match self {
            Self::NotRunning
            | Self::Busy
            | Self::Untrusted(_)
            | Self::NotSent
            | Self::Silent
            | Self::Other(_) => true,
            Self::Dropped | Self::TimedOut | Self::Failed(_) => false,
        }
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => f.write_str("the program is not running"),
            Self::Busy => f.write_str("the running program is busy"),
            Self::Untrusted(why) => write!(f, "the control pipe is not trusted: {why}"),
            Self::NotSent => f.write_str("the running program closed the connection"),
            Self::Dropped => f.write_str(
                "the running program closed the connection; the command may have been run",
            ),
            Self::Silent => {
                f.write_str("the running program did not answer in time; nothing was done")
            }
            Self::TimedOut => f.write_str(
                "the running program did not answer in time; the command may still be run",
            ),
            Self::Other(error) | Self::Failed(error) => f.write_str(error),
        }
    }
}

/// A failure after some of the request was written.
fn lost(step: &str, error: &Error) -> ClientError {
    if is_gone(error) {
        ClientError::Dropped
    } else {
        ClientError::Failed(format!("{step} failed: {error}"))
    }
}

/// A failure to start writing the request, so that none of it went out.
fn unsent(error: &Error) -> ClientError {
    if is_gone(error) {
        ClientError::NotSent
    } else {
        ClientError::Other(format!("writing the request failed: {error}"))
    }
}

/// Whether something serves `name`, which is a checked one. Nothing is opened
/// and nothing is sent.
pub fn is_served(name: &str) -> bool {
    let wide = HSTRING::from(name);
    // SAFETY: a NUL-terminated name alive for the call.
    let free = unsafe { WaitNamedPipeW(&wide, 1) };
    // A pipe whose instances are all busy is there too.
    free.as_bool() || Error::from_thread().code() != ERROR_FILE_NOT_FOUND.to_hresult()
}

/// An open client end.
pub(super) struct Connection {
    io: PipeIo,
    /// What has been read and not yet given out as a line.
    unread: Vec<u8>,
}

impl Connection {
    /// Opens the pipe `name`, waiting for a free instance until `deadline`. The
    /// server may learn who the caller is, but cannot act as it.
    #[cfg(test)]
    pub fn open(name: &str, deadline: Instant) -> Result<Self, ClientError> {
        Self::open_patiently(name, deadline, Duration::ZERO)
    }

    /// [`Connection::open`] that waits for `patience` more each time an
    /// instance became free and another caller got it.
    fn open_patiently(
        name: &str,
        mut deadline: Instant,
        patience: Duration,
    ) -> Result<Self, ClientError> {
        check_name(name).map_err(ClientError::Other)?;
        let wide = HSTRING::from(name);
        let done = event(true).map_err(ClientError::Other)?;
        loop {
            // SAFETY: a NUL-terminated name alive for the call.
            let opened = unsafe {
                CreateFileW(
                    &wide,
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    None,
                )
            };
            let error = match opened {
                Ok(handle) => {
                    // SAFETY: the new handle has no other owner.
                    let pipe = unsafe { owned(handle) };
                    return Ok(Self {
                        io: PipeIo::new(pipe, done),
                        unread: Vec::new(),
                    });
                }
                Err(error) => error,
            };
            if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() {
                return Err(ClientError::NotRunning);
            }
            if error.code() != ERROR_PIPE_BUSY.to_hresult() {
                return Err(ClientError::Other(format!(
                    "opening the control pipe failed: {error}"
                )));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ClientError::Busy);
            }
            // SAFETY: a NUL-terminated name alive for the call. The time is not
            // zero, which would mean the default of the server.
            let free = unsafe { WaitNamedPipeW(&wide, milliseconds(left).max(1)) };
            if !free.as_bool() {
                let error = Error::from_thread();
                if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() {
                    return Err(ClientError::NotRunning);
                }
                if error.code() == ERROR_SEM_TIMEOUT.to_hresult() {
                    return Err(ClientError::Busy);
                }
                return Err(ClientError::Other(format!(
                    "WaitNamedPipeW failed: {error}"
                )));
            }
            // One became free, so the server is at work.
            deadline = deadline.max(Instant::now() + patience);
        }
    }

    #[cfg(test)]
    pub fn handle(&self) -> windows::Win32::Foundation::HANDLE {
        self.io.pipe()
    }

    /// Refuses a server that is not one of `expected`.
    pub fn check(&self, expected: &Identity) -> Result<(), ClientError> {
        check_server(self.io.pipe(), expected).map_err(|refusal| match refusal {
            Refusal::Gone => ClientError::NotSent,
            Refusal::Untrusted(why) => ClientError::Untrusted(why),
        })
    }

    /// Lets the process of the server bring a window to the front, which only
    /// the process the user is at may allow.
    fn allow_foreground(&self) {
        let mut process = 0;
        // SAFETY: our open client end and a live out pointer; then a plain
        // process id.
        unsafe {
            if GetNamedPipeServerProcessId(self.io.pipe(), &mut process).is_ok() {
                // Refused if this process may not either; the window then only
                // flashes.
                let _ = AllowSetForegroundWindow(process);
            }
        }
    }

    /// The end of the operation just started, at most at `deadline`.
    fn finish(&mut self, step: &str, deadline: Instant) -> Result<usize, ClientError> {
        let left = deadline.saturating_duration_since(Instant::now());
        match self.io.wait(left) {
            Some(Ok(moved)) => Ok(moved),
            Some(Err(error)) => Err(lost(step, &error)),
            None => {
                self.io.cancel();
                Err(ClientError::TimedOut)
            }
        }
    }

    /// Writes the request. Once a write is under way the server may have some
    /// of it, whatever the write reports later.
    pub fn send(&mut self, bytes: Vec<u8>, deadline: Instant) -> Result<(), ClientError> {
        let length = bytes.len();
        self.io.set_output(bytes);
        if Instant::now() >= deadline {
            return Err(ClientError::NotSent);
        }
        let mut sent = 0;
        while sent < length {
            self.io.write(sent).map_err(|e| {
                if sent == 0 {
                    unsent(&e)
                } else {
                    lost("writing the request", &e)
                }
            })?;
            sent += self.finish("writing the request", deadline)?;
        }
        Ok(())
    }

    /// The next line, without its end. Only for a connection whose request has
    /// been sent: its errors say so.
    pub fn receive(&mut self, deadline: Instant) -> Result<String, ClientError> {
        loop {
            if let Some(end) = self.unread.iter().position(|&byte| byte == b'\n') {
                let mut line: Vec<u8> = self.unread.drain(..=end).collect();
                line.pop();
                return if line.len() > MAX_LINE {
                    Err(ClientError::Failed("the reply is too long".to_owned()))
                } else {
                    String::from_utf8(line)
                        .map_err(|_| ClientError::Failed("the reply is not UTF-8".to_owned()))
                };
            }
            if self.unread.len() > MAX_LINE {
                return Err(ClientError::Failed("the reply is too long".to_owned()));
            }
            // A server that trickles bytes does not get more time for it.
            if Instant::now() >= deadline {
                return Err(ClientError::TimedOut);
            }
            let read = self
                .io
                .read()
                .map_err(|e| lost("reading the reply", &e))
                .and_then(|()| self.finish("reading the reply", deadline));
            let length = read?;
            self.unread.extend_from_slice(self.io.received(length));
        }
    }

    /// Takes part in the hand-over until the reply comes.
    fn reply(&mut self, quiet: Duration) -> Result<String, ClientError> {
        let mut sender = Sender::default();
        loop {
            let line = self
                .receive(Instant::now() + quiet)
                .map_err(|error| sender.lost(error))?;
            match sender.hear(&line) {
                Next::Wait => {}
                Next::Go => {
                    let go = format!("{GO}\n").into_bytes();
                    // Once this write is under way the server may read it.
                    self.send(go, Instant::now() + quiet)?;
                    sender.went();
                }
                Next::Reply => return Ok(line),
            }
        }
    }
}

/// Sends `line`, which has no line end, to the server of `name` and returns its
/// reply.
#[cfg(test)]
pub fn request(name: &str, line: &str, limits: Limits) -> Result<String, ClientError> {
    let identity = Identity::current().map_err(ClientError::Other)?;
    request_to(name, line, limits, &identity)
}

/// [`request`] with the server required to be one of `expected`.
#[cfg(test)]
pub(super) fn request_to(
    name: &str,
    line: &str,
    limits: Limits,
    expected: &Identity,
) -> Result<String, ClientError> {
    exchange(name, line, limits, expected, false)
}

/// Attempts to hand over an event of which nothing was written.
const EVENT_ATTEMPTS: u32 = 3;

/// Runs `attempt` again, `times` in all at most, while it says that none of its
/// line was written. The server gives up a connection that stays silent, and a
/// sender on a busy machine can be that late.
pub(super) fn while_unsent(
    times: u32,
    mut attempt: impl FnMut() -> Result<(), ClientError>,
) -> Result<(), ClientError> {
    for _ in 1..times {
        match attempt() {
            Err(ClientError::NotSent) => {}
            other => return other,
        }
    }
    attempt()
}

/// Hands `event`, which has no line end, to the server of `name` and waits for
/// its receipt. It is sent again only while none of it was written; a busy or
/// absent server ends the attempt.
pub fn send_event(name: &str, event: &str, limits: Limits) -> Result<(), ClientError> {
    let identity = Identity::current().map_err(ClientError::Other)?;
    let line = [EVENT, event, "\n"].concat().into_bytes();
    while_unsent(EVENT_ATTEMPTS, || {
        let deadline = Instant::now() + limits.connect;
        let mut connection = Connection::open_patiently(name, deadline, limits.connect)?;
        connection.check(&identity)?;
        connection.send(line.clone(), Instant::now() + limits.quiet)?;
        // Whatever it says: a program that knows nothing of events answers too.
        connection.receive(Instant::now() + limits.quiet).map(drop)
    })
}

/// Sends `line`, which has no line end, to the server of `name` and returns its
/// reply. With `raises`, for a command that brings a window to the front, the
/// server is first allowed to take the foreground.
pub fn request_raising(
    name: &str,
    line: &str,
    limits: Limits,
    raises: bool,
) -> Result<String, ClientError> {
    let identity = Identity::current().map_err(ClientError::Other)?;
    exchange(name, line, limits, &identity, raises)
}

fn exchange(
    name: &str,
    line: &str,
    limits: Limits,
    expected: &Identity,
    raises: bool,
) -> Result<String, ClientError> {
    if line.contains('\n') {
        return Err(ClientError::Other(
            "the request is more than one line".to_owned(),
        ));
    }
    let deadline = Instant::now() + limits.connect;
    let mut connection = Connection::open_patiently(name, deadline, limits.connect)?;
    connection.check(expected)?;
    if raises {
        connection.allow_foreground();
    }
    let mut bytes = Vec::with_capacity(line.len() + 2);
    bytes.extend_from_slice(line.as_bytes());
    bytes.push(MARK as u8);
    bytes.push(b'\n');
    connection.send(bytes, Instant::now() + limits.quiet)?;
    connection.reply(limits.quiet)
}
