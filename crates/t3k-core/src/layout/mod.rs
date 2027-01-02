//! A layout file: windows, their tabs and the split tree of panes of each tab.
//! No input or output here; the application reads and writes the file.
//!
//! A layout says what runs where, so it is read strictly: anything wrong in it
//! refuses the whole of it, and a misspelt key never leads to a command running
//! somewhere else.
//!
//! ```json
//! {
//!   "version": 1,
//!   "windows": [{
//!     "tabs": [{
//!       "name": "project-a",
//!       "root": { "split": "row", "children": [
//!         { "size": 2, "shell": "wsl", "cwd": "/home/user/project-a" },
//!         { "cwd": "D:\\work\\project-a", "run": "npm run dev" }
//!       ]}
//!     }]
//!   }]
//! }
//! ```

mod name;
mod read;
#[cfg(test)]
mod tests;
mod write;

use std::fmt;

pub use name::check_name;
pub(crate) use read::{PANE_KEYS, Reader, starts_like_a_share};
pub use read::{check_cwd, check_written_cwd, is_request_cwd};

use crate::model::{Axis, Tint};
use crate::settings::Settings;

pub use crate::settings::ShellRef;

/// The newest `version` this program understands.
pub const VERSION: u32 = 1;

/// The largest layout file, byte order mark included. A reader needs no more
/// than one byte beyond it.
pub const MAX_FILE_BYTES: usize = 256 * 1024;

pub const MAX_WINDOWS: usize = 64;
/// Of all windows together.
pub const MAX_TABS: usize = 256;
/// Of all windows together.
pub const MAX_PANES: usize = crate::model::MAX_PANES;
pub const MAX_PANES_PER_TAB: usize = crate::model::MAX_PANES_PER_TAB;
/// Splits inside one another.
pub const MAX_DEPTH: usize = 48;
/// The largest share of a child in its split; the smallest is 1.
pub const MAX_WEIGHT: u32 = 10_000;
/// Characters of the name of a tab or a pane; see [`check_name`].
pub const MAX_NAME_CHARS: usize = 60;
/// Characters of `cwd` and of the program of a shell.
pub const MAX_PATH_CHARS: usize = 1024;
/// Characters of `run`.
pub const MAX_RUN_CHARS: usize = 4096;
/// Arguments of a shell.
pub const MAX_ARGS: usize = 64;
/// Characters of one argument of a shell.
pub const MAX_ARG_CHARS: usize = 4096;
/// The sizes a window can be given, in character cells.
pub const COLUMNS: std::ops::RangeInclusive<u16> = 20..=1000;
pub const ROWS: std::ops::RangeInclusive<u16> = 5..=500;

/// The words of `split`.
const AXES: &[(&str, Axis)] = &[("row", Axis::Row), ("column", Axis::Column)];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub windows: Vec<WindowSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowSpec {
    pub size: Option<CellSize>,
    pub maximized: bool,
    /// Index into `tabs`, counted from 0; the file counts from 1.
    pub active_tab: usize,
    pub tabs: Vec<TabSpec>,
}

/// The size of a window in character cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellSize {
    pub columns: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabSpec {
    pub name: Option<String>,
    pub color: Option<Tint>,
    pub root: Node,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Pane(Box<PaneSpec>),
    /// Two or more children, side by side in a [`Axis::Row`], one above
    /// another in a [`Axis::Column`].
    Split {
        axis: Axis,
        children: Vec<Child>,
    },
}

impl Node {
    /// The panes of this node and below.
    pub fn pane_count(&self) -> usize {
        match self {
            Self::Pane(_) => 1,
            Self::Split { children, .. } => {
                children.iter().map(|child| child.node.pane_count()).sum()
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Child {
    /// The share of the child in its split, 1 to [`MAX_WEIGHT`].
    pub size: u32,
    pub node: Node,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneSpec {
    pub name: Option<String>,
    pub color: Option<Tint>,
    /// The quick jump slot, 1 to 9; no two panes of a layout have the same.
    pub jump: Option<u8>,
    /// This pane has the focus of its tab. At most one of a tab; if none says
    /// so, it is the first in reading order.
    pub focus: bool,
    /// `None` is the shell of the settings.
    pub shell: Option<ShellRef>,
    /// The directory to start in, a Windows path or, for a WSL shell, one of
    /// the distribution. Not checked to exist.
    pub cwd: Option<String>,
    /// One line typed into the shell after it has started.
    pub run: Option<String>,
}

/// Why a layout is not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Where: `windows[0].tabs[1].root.cwd` (counted from 0),
    /// `line 12, column 3`, or `file` when there is no place to name.
    pub at: String,
    pub text: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.at, self.text)
    }
}

/// Why a layout cannot be written: what reading it back would say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteError {
    /// Never empty.
    pub problems: Vec<Problem>,
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the layout cannot be written")?;
        if let Some(first) = self.problems.first() {
            write!(f, ": {first}")?;
        }
        match self.problems.len().saturating_sub(1) {
            0 => Ok(()),
            more => write!(f, " (and {more} more)"),
        }
    }
}

impl std::error::Error for WriteError {}

/// Reads the content of a layout file: UTF-8, with or without a byte order
/// mark, of at most [`MAX_FILE_BYTES`].
///
/// `settings` say which shell profiles there are and which of them are WSL,
/// which decides what a `cwd` may be. Whether the programs and directories are
/// there is not looked at.
///
/// Either the whole layout is returned or nothing of it, with at most 100
/// problems and then their number. A syntax error, a file that is too large and
/// a newer `version` are reported alone.
pub fn parse(bytes: &[u8], settings: &Settings) -> Result<Layout, Vec<Problem>> {
    read::parse(bytes, settings, false)
}

/// [`parse`] for a session: a profile that `settings` no longer have is left as
/// named, for whoever opens the panes to replace.
pub(crate) fn parse_keeping_profiles(
    bytes: &[u8],
    settings: &Settings,
) -> Result<Layout, Vec<Problem>> {
    read::parse(bytes, settings, true)
}

/// The text of a layout file that [`parse`] reads back, with the same
/// `settings`, as an equal layout. Keys with their default value are left out.
/// A layout that [`parse`] would refuse is not written.
pub fn write(layout: &Layout, settings: &Settings) -> Result<String, WriteError> {
    let text = write::render(layout).map_err(|problem| WriteError {
        problems: vec![problem],
    })?;
    match parse(text.as_bytes(), settings) {
        Ok(read) if read == *layout => Ok(text),
        Ok(_) => Err(WriteError {
            problems: vec![Problem {
                at: "file".to_owned(),
                text: "would not be read back as it is".to_owned(),
            }],
        }),
        Err(problems) => Err(WriteError { problems }),
    }
}
