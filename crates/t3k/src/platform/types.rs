//! Plain values that shared code and a platform layer hand to each other.
//!
//! A drop only ever copies: after a move the source would delete the files.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

/// The mouse pointer over the client area.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PointerShape {
    #[default]
    Arrow,
    /// Over a field a text is typed into.
    Text,
    /// Over a divider that moves left and right.
    SizeWE,
    /// Over a divider that moves up and down.
    SizeNS,
    /// A pane header is dragged to where it can be dropped.
    Move,
    /// A pane header is dragged to where it cannot.
    No,
    /// Over a link that a click would open.
    Hand,
}

#[derive(Debug, Clone, Copy)]
pub struct WindowOptions {
    /// Whether the window takes the keyboard focus when shown or clicked.
    pub activate: bool,
    /// Allows a window larger than the screen, for load tests.
    pub oversize: bool,
}

/// The most paths one drop may carry.
pub(crate) const MAX_PATHS: usize = 10_000;
/// The longest a dropped path may be, in UTF-16 units: what Windows allows.
pub(crate) const MAX_PATH_UNITS: usize = 32_767;
/// The most UTF-16 units all paths of a drop may have together: [`MAX_PATHS`]
/// paths of 400 each.
pub(crate) const MAX_TOTAL_UNITS: usize = 4 * 1024 * 1024;

/// A point of the client area of a window, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// What happens to a drag over a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DragInput {
    /// A drag came over the window. `files` says whether it offers files; if it
    /// does not, it is refused whatever the answer.
    Enter { files: bool, at: Point },
    /// The pointer is somewhere else over the window.
    Over { at: Point },
    /// The drag is gone without anything dropped.
    Leave,
    /// Files were dropped. The answer goes back to the source.
    Drop { paths: Vec<PathBuf>, at: Point },
    /// Something was dropped that cannot be taken. The drag is over and the
    /// source is told that nothing was done; the answer is not used.
    Refused(DropError),
}

/// What the source of a drag is told. There is no move, see the module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropAnswer {
    /// Nothing can be dropped here.
    None,
    /// The files are copied, or only their names are used.
    Copy,
}

/// Why dropped files cannot be taken. The text is for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropError {
    /// The source did not hand over a list of files that can be read.
    Unreadable(String),
    /// The list holds no file.
    Empty,
    /// More files than one drop may carry.
    TooManyPaths,
    /// One of the paths is too long.
    PathTooLong,
    /// The paths are too long together.
    ListTooLong,
}

impl fmt::Display for DropError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(reason) => write!(out, "the dropped files cannot be read: {reason}"),
            Self::Empty => write!(out, "the drop holds no file"),
            Self::TooManyPaths => {
                write!(out, "too many files dropped at once, at most {MAX_PATHS}")
            }
            Self::PathTooLong => write!(
                out,
                "a dropped path is too long, at most {MAX_PATH_UNITS} characters"
            ),
            Self::ListTooLong => write!(
                out,
                "the dropped paths are too long together, at most {MAX_TOTAL_UNITS} characters"
            ),
        }
    }
}

/// What the application says after it was called from inside a modal loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalDraw {
    /// Something still waits to be drawn: call again.
    Again,
    /// Nothing waits until this long from now: call again then, or sooner if a
    /// wake or paint request comes.
    Later(Duration),
    /// The application could not look, for it is in use: call again.
    Busy,
    /// Nothing waits. The next wake or paint request starts the calls again.
    Idle,
}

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

/// The reply lines the server sends on its own.
#[derive(Debug, Clone)]
pub struct FixedReplies {
    /// The request is longer than `MAX_LINE`.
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
    /// The full name of the pipe, see `default_name`.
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
