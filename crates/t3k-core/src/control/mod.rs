//! Driving a running instance: one request as a line of JSON, one reply as a
//! line of JSON. No input or output here; the application carries the lines and
//! carries the requests out.
//!
//! ```text
//! {"v":1,"id":"c1","cmd":"split","args":{"side":"right","size":30,"run":"npm test"}}
//! {"v":1,"id":"c1","ok":true,"window":"w1","tab":"t3","pane":"p13"}
//! {"v":1,"id":"c1","ok":false,"error":{"code":"no_such_pane","message":"there is no pane p99"}}
//! ```
//!
//! Both sides are read strictly: an unknown key, a key written twice or a value
//! of the wrong kind refuses the whole line.

mod read;
#[cfg(test)]
mod tests;
mod write;

use std::fmt;

use crate::layout::{Layout, PaneSpec, Problem};
use crate::model::{ModelError, Opening, PaneId, Side, TabId, Tint, TreeError, WindowId};
use crate::settings::Settings;

/// The `v` of every line.
pub const PROTOCOL: u32 = 1;
/// The longest line in either direction, the line break apart.
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
/// Characters of `id`.
pub const MAX_ID_CHARS: usize = 64;
/// Characters of each member of `from`.
pub const MAX_ORIGIN_CHARS: usize = 128;
/// The share of the new pane of a split that asks for none, in percent.
pub const DEFAULT_SHARE: u8 = 50;

/// The reply to a line longer than [`MAX_LINE_BYTES`].
pub const TOO_LARGE_LINE: &str = r#"{"v":1,"id":"","ok":false,"error":{"code":"too_large","message":"the request is larger than 1 MiB"}}"#;
/// The reply to bytes that are not UTF-8.
pub const NOT_TEXT_LINE: &str = r#"{"v":1,"id":"","ok":false,"error":{"code":"bad_request","message":"the request is not text (UTF-8)"}}"#;
/// The reply when no further request can be taken for now.
pub const BUSY_LINE: &str = r#"{"v":1,"id":"","ok":false,"error":{"code":"busy","message":"the program is busy; try again"}}"#;
/// The reply when the program failed to answer.
pub const INTERNAL_LINE: &str = r#"{"v":1,"id":"","ok":false,"error":{"code":"internal","message":"the program failed to carry the request out"}}"#;

/// The words of `side`.
const SIDES: &[(&str, Side)] = &[
    ("right", Side::Right),
    ("down", Side::Down),
    ("left", Side::Left),
    ("up", Side::Up),
];

/// The pane a request comes from and the stamp of the instance that started it.
/// What they mean is for the application to decide. `Debug` shows neither.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Origin {
    pub pane: String,
    pub instance: String,
}

impl fmt::Debug for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Origin(..)")
    }
}

/// One request.
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    /// Chosen by the caller and given back in the reply.
    pub id: String,
    pub from: Option<Origin>,
    /// The directory the command was typed in: a full Windows path. Not
    /// checked to exist.
    pub cwd: Option<String>,
    pub action: Action,
}

// By hand, so that what identifies the caller never reaches a log.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("id", &self.id)
            .field("from", &self.from)
            .field("cwd", &self.cwd)
            .field("action", &self.action)
            .finish()
    }
}

/// What a request asks for, its `cmd` and `args`.
///
/// In the [`PaneSpec`] of a request, `focus` is true unless the request says
/// otherwise: false means to leave the focus where it is.
///
/// A pane without `shell` may be given any shell, such as that of the pane it
/// comes from, so its `cwd` is taken in every form there is: of Windows, of
/// `\\wsl.localhost` or of a distribution. Once the shell is known, ask
/// [`layout::check_cwd`](crate::layout::check_cwd) before starting it there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Open {
        /// The text of a layout file.
        text: String,
        /// What `text` says. [`Request::parse`] always fills it; a request
        /// made to be sent leaves it `None`, and it is not sent.
        layout: Option<Box<Layout>>,
        /// What to call the layout in messages.
        title: Option<String>,
    },
    NewWindow {
        pane: Box<PaneSpec>,
    },
    NewTab {
        /// `None` leaves the choice to the application.
        window: Option<WindowId>,
        tab_name: Option<String>,
        tab_color: Option<Tint>,
        pane: Box<PaneSpec>,
    },
    Split {
        /// The pane to split; `None` leaves the choice to the application.
        target: Option<PaneId>,
        side: Side,
        /// The share of the new pane in percent, 1 to 99.
        size: u8,
        pane: Box<PaneSpec>,
    },
    Focus(FocusTarget),
    SaveLayout {
        /// `None` is every window.
        window: Option<WindowId>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusTarget {
    Pane(PaneId),
    Tab(TabId),
    Window(WindowId),
    /// The pane that has this quick jump slot, 1 to 9.
    Jump(u8),
}

impl Request {
    /// Reads one line. `settings` decide which shells there are, as for a
    /// layout.
    ///
    /// The error is the reply to send, with the `id` of the request when that
    /// could be read.
    pub fn parse(line: &str, settings: &Settings) -> Result<Request, Reply> {
        read::request(line, settings)
    }

    /// The line of this request, without a line break. One that is longer than
    /// [`MAX_LINE_BYTES`] is not taken by the other side. A `program` that is
    /// not valid Unicode is written as `null`, which the other side refuses.
    pub fn to_line(&self) -> String {
        write::request(self)
    }
}

/// One reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// The `id` of the request; empty if it could not be read.
    pub id: String,
    pub outcome: Result<Answer, Failure>,
}

/// What a request that was carried out answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// `new-window`, `new-tab`, `split`, `focus`.
    Pane {
        window: WindowId,
        tab: TabId,
        pane: PaneId,
    },
    /// `open`.
    Opened {
        windows: Vec<WindowPanes>,
        /// What was not done as the layout says.
        warnings: Vec<String>,
    },
    /// `save-layout`.
    Saved {
        /// The text of a layout file.
        layout: String,
        windows: usize,
        tabs: usize,
        panes: usize,
        /// What is open and is not in `layout` as it is.
        warnings: Vec<String>,
    },
}

/// A window that was opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowPanes {
    pub window: WindowId,
    pub tabs: Vec<TabPanes>,
}

/// A tab that was opened, its panes in reading order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabPanes {
    pub tab: TabId,
    pub panes: Vec<PaneId>,
}

impl Answer {
    /// The answer to `open`.
    pub fn opened(opening: &Opening<'_>) -> Self {
        Self::Opened {
            windows: opening
                .windows
                .iter()
                .map(|window| WindowPanes {
                    window: window.window,
                    tabs: window
                        .tabs
                        .iter()
                        .map(|tab| TabPanes {
                            tab: tab.tab,
                            panes: tab.panes.iter().map(|&(pane, _)| pane).collect(),
                        })
                        .collect(),
                })
                .collect(),
            warnings: opening.warnings.iter().map(ToString::to_string).collect(),
        }
    }

    /// The answer to `save-layout`: `text` is that of `layout`.
    pub fn saved(layout: &Layout, text: String, warnings: Vec<String>) -> Self {
        let tabs = layout.windows.iter().flat_map(|window| &window.tabs);
        Self::Saved {
            layout: text,
            windows: layout.windows.len(),
            tabs: tabs.clone().count(),
            panes: tabs.map(|tab| tab.root.pane_count()).sum(),
            warnings,
        }
    }
}

/// Why a request was not carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: ErrorCode,
    pub message: String,
    /// What is wrong with a layout, or with the shells it names, each with its
    /// place; empty for what is not about the content of a layout.
    pub problems: Vec<Problem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    BadRequest,
    /// `v` is not [`PROTOCOL`].
    Version,
    TooLarge,
    NoSuchPane,
    NoSuchTab,
    NoSuchWindow,
    /// A pane would be too small.
    NoRoom,
    /// More of something than is allowed.
    Limit,
    BadLayout,
    UnknownShell,
    /// The program or the window is on its way out.
    Closing,
    Busy,
    Internal,
}

/// The text of each code.
const CODES: &[(&str, ErrorCode)] = &[
    ("bad_request", ErrorCode::BadRequest),
    ("version", ErrorCode::Version),
    ("too_large", ErrorCode::TooLarge),
    ("no_such_pane", ErrorCode::NoSuchPane),
    ("no_such_tab", ErrorCode::NoSuchTab),
    ("no_such_window", ErrorCode::NoSuchWindow),
    ("no_room", ErrorCode::NoRoom),
    ("limit", ErrorCode::Limit),
    ("bad_layout", ErrorCode::BadLayout),
    ("unknown_shell", ErrorCode::UnknownShell),
    ("closing", ErrorCode::Closing),
    ("busy", ErrorCode::Busy),
    ("internal", ErrorCode::Internal),
];

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        crate::json::word(CODES, &self)
    }
}

impl From<ModelError> for ErrorCode {
    fn from(error: ModelError) -> Self {
        match error {
            ModelError::NoSuchPane | ModelError::Tree(TreeError::NoSuchPane) => Self::NoSuchPane,
            ModelError::NoSuchTab => Self::NoSuchTab,
            ModelError::NoSuchWindow => Self::NoSuchWindow,
            ModelError::TooManyPanes
            | ModelError::OutOfIds
            | ModelError::TooManyWindowsForLayout { .. }
            | ModelError::TooDeepForLayout { .. }
            | ModelError::Tree(TreeError::TooMany) => Self::Limit,
            ModelError::Tree(TreeError::TooSmall) => Self::NoRoom,
            ModelError::InvalidSlot | ModelError::InvalidShare => Self::BadRequest,
            ModelError::InvalidLayout => Self::BadLayout,
            ModelError::DuplicatePane
            | ModelError::Tree(TreeError::Duplicate | TreeError::NoSuchSplit) => Self::Internal,
        }
    }
}

/// A line that is not a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadReply(pub String);

impl fmt::Display for BadReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not a reply: {}", self.0)
    }
}

impl std::error::Error for BadReply {}

impl Reply {
    pub fn ok(id: impl Into<String>, answer: Answer) -> Self {
        Self {
            id: id.into(),
            outcome: Ok(answer),
        }
    }

    pub fn failure(id: impl Into<String>, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            outcome: Err(Failure {
                code,
                message: message.into(),
                problems: Vec::new(),
            }),
        }
    }

    /// The line of this reply, without a line break, in ASCII only: everything
    /// else is written as `\uXXXX`, so that a console shows it intact with any
    /// code page.
    ///
    /// It is never longer than [`MAX_LINE_BYTES`]: a reply that would be is
    /// replaced by the failure `too_large` with the same `id`. A layout that
    /// [`layout::write`](crate::layout::write) accepts always fits.
    pub fn to_line(&self) -> String {
        write::reply(self)
    }

    /// The line that tells the caller of `save-layout` what became of the
    /// reply once the layout is in `file`: that of [`to_line`](Self::to_line)
    /// with `file` in place of the text of the layout. Any other reply is
    /// written as it is.
    pub fn saved_line(&self, file: &str) -> String {
        write::saved_reply(self, file)
    }

    /// Reads the line of a reply.
    pub fn parse(line: &str) -> Result<Reply, BadReply> {
        read::reply(line)
    }
}
