//! The file of saved sessions: local shells and `ssh` hosts that the user wrote
//! down once, in folders. What it says becomes plain data here; no command line
//! is built and nothing is started. The one function that touches the disk is
//! [`read`].
//!
//! A bad entry costs itself: it stays in the tree, cannot be opened and says
//! why, while the others work. An unknown key makes its entry bad, so that a
//! misspelt `cwd` never runs something elsewhere. A folder runs nothing, so one
//! is lost, with all that is in it, only when it has no name of its own or is
//! nested too deep. Passwords are never stored.
//!
//! ```json
//! {
//!   "version": 1,
//!   "sessions": [
//!     { "folder": "Work", "color": "blue", "items": [
//!       { "name": "project-a", "shell": "wsl:Ubuntu", "cwd": "/home/user/project-a" },
//!       { "name": "web1", "ssh": { "host": "web1.example.com", "user": "deploy" } }
//!     ]}
//!   ]
//! }
//! ```

mod read;
#[cfg(test)]
mod tests;

use std::fmt;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::Path;

use crate::json::clean;
pub use crate::layout::{PaneSpec, Problem};
use crate::model::Tint;
use crate::settings::{self, Settings};

/// The newest `version` this program understands.
pub const VERSION: u32 = 1;

/// The name of the file; it lies beside the settings.
pub const FILE_NAME: &str = "saved-sessions.json";

/// The largest file that is taken, byte order mark included.
pub const MAX_FILE_BYTES: usize = 1 << 20;

/// Folders and sessions of the whole file together.
pub const MAX_ENTRIES: usize = 2000;

/// Folders inside one another.
pub const MAX_DEPTH: usize = 16;

/// Characters of the name of a host.
pub const MAX_HOST_CHARS: usize = 255;

/// Characters of the name of a user.
pub const MAX_USER_CHARS: usize = 64;

/// Hosts of `jump`.
pub const MAX_JUMPS: usize = 8;

/// Characters of the `command` of an ssh session.
pub const MAX_COMMAND_CHARS: usize = 4096;

/// Sessions named by an [`AddressError::Ambiguous`] before the rest is counted.
const MAX_NAMED: usize = 8;

/// What the file holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    pub version: u32,
    /// In the order of the file: the entry at index `n` is the `n`th of its
    /// list there, the bad ones included. Only those past [`MAX_ENTRIES`] and
    /// what a bad folder holds are missing.
    pub entries: Vec<Entry>,
}

impl Default for Tree {
    fn default() -> Self {
        Self {
            version: VERSION,
            entries: Vec::new(),
        }
    }
}

/// A folder or a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// As written. A name that cannot be used is cut short and freed of what
    /// would disturb the line it is shown in; it is empty if there is none.
    pub name: String,
    pub color: Option<Tint>,
    pub kind: Kind,
}

impl Entry {
    /// Whether the name stands for this entry among those of its folder.
    fn holds_name(&self) -> bool {
        !matches!(&self.kind, Kind::Unusable(unusable) if !unusable.addressable)
    }
}

/// What an entry is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Folder(Vec<Entry>),
    Session(Session),
    /// Shown, but cannot be opened; nothing of what it says to run is kept.
    Unusable(Unusable),
}

/// Why an entry cannot be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unusable {
    /// The first thing wrong with it. All of them are in
    /// [`Loaded::problems`], as far as they are listed.
    pub problem: Problem,
    /// Whether its name is one it can be asked for by: a proper name that no
    /// entry before it in the folder has.
    pub addressable: bool,
}

/// A session that can be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Session {
    /// A local shell, as a pane of a layout: `name` and `color` are those of the
    /// entry, `jump` and `focus` are never set.
    Local(Box<PaneSpec>),
    Ssh(Box<Ssh>),
}

/// A host to connect to. Every value was checked when it was read: none of them
/// can be taken for an option of `ssh`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ssh {
    /// A name or an address, IPv6 without brackets.
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    /// A full path on this machine, or one that starts with `~/`, which is not
    /// expanded here.
    pub identity: Option<String>,
    /// The hosts to go through, the first one first.
    pub jump: Vec<Jump>,
    pub x11: X11,
    /// One line for the shell of the host to run.
    pub command: Option<String>,
}

/// One host of `jump`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Jump {
    pub user: Option<String>,
    /// A name or an address, IPv6 without brackets.
    pub host: String,
    pub port: Option<u16>,
}

/// The `x11` of an ssh session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum X11 {
    /// `false`.
    #[default]
    Off,
    /// `true`: forwarded, as by `ssh -X`.
    Untrusted,
    /// `"trusted"`: as by `ssh -Y`.
    Trusted,
}

/// What reading a file gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub tree: Tree,
    /// What was not taken, in the order of the entries; at most 100 and then
    /// their number.
    pub problems: Vec<Problem>,
}

/// What [`read`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Contents {
    /// There is no file: no session is saved.
    Missing,
    /// The file is empty or holds only comments. At the start that is nothing to
    /// report; when the file is read again it may be one that is being saved,
    /// and the problem says what [`parse`] makes of it.
    Blank(Problem),
    Loaded(Loaded),
}

/// A session with its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed<'a> {
    /// The names of its folders and its own, with `/` between them.
    pub path: String,
    /// A [`Kind::Session`] or a [`Kind::Unusable`].
    pub entry: &'a Entry,
}

/// A session that was asked for by its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found<'a> {
    /// As the file writes the names, whatever case was asked for.
    pub path: String,
    pub color: Option<Tint>,
    pub session: &'a Session,
}

/// Why an address gives no session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddressError {
    /// No session has it; holds what was asked for.
    NoSuchSession(String),
    /// A bare name that more than one session has.
    Ambiguous { name: String, paths: Vec<String> },
    /// The entry is there and cannot be opened.
    Unusable { path: String, problem: Problem },
}

impl fmt::Display for AddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchSession(address) => {
                write!(f, "there is no saved session '{}'", clean(address, 200))
            }
            Self::Ambiguous { name, paths } => {
                let named: Vec<&str> = paths.iter().take(MAX_NAMED).map(String::as_str).collect();
                write!(
                    f,
                    "'{}' is the name of {} sessions: {}",
                    clean(name, 200),
                    paths.len(),
                    named.join(", ")
                )?;
                match paths.len().saturating_sub(MAX_NAMED) {
                    0 => Ok(()),
                    more => write!(f, " and {more} more"),
                }
            }
            Self::Unusable { path, problem } => {
                write!(f, "'{path}' cannot be opened: {problem}")
            }
        }
    }
}

impl std::error::Error for AddressError {}

impl Tree {
    /// Every session that has an address, in the order of the file, those that
    /// cannot be opened among them.
    pub fn sessions(&self) -> Vec<Listed<'_>> {
        fn walk<'a>(entries: &'a [Entry], folder: &str, found: &mut Vec<Listed<'a>>) {
            for entry in entries.iter().filter(|entry| entry.holds_name()) {
                let path = join(folder, &entry.name);
                match &entry.kind {
                    // Not deeper than MAX_DEPTH: the reader sees to that.
                    Kind::Folder(items) => walk(items, &path, found),
                    Kind::Session(_) | Kind::Unusable(_) => found.push(Listed { path, entry }),
                }
            }
        }
        let mut found = Vec::new();
        walk(&self.entries, "", &mut found);
        found
    }

    /// The session of `address`: its path, such as `Work/Servers/web1`, or its
    /// name alone if only one session has it. A path goes before a name, and
    /// case does not matter.
    pub fn find(&self, address: &str) -> Result<Found<'_>, AddressError> {
        let missing = || AddressError::NoSuchSession(address.to_owned());
        let listed = match self.at_path(address) {
            Some(listed) => listed,
            None if address.contains('/') => return Err(missing()),
            None => {
                let mut named = self.sessions();
                named.retain(|listed| same_name(&listed.entry.name, address));
                if named.len() > 1 {
                    return Err(AddressError::Ambiguous {
                        name: address.to_owned(),
                        paths: named.into_iter().map(|listed| listed.path).collect(),
                    });
                }
                named.pop().ok_or_else(missing)?
            }
        };
        let Listed { path, entry } = listed;
        match &entry.kind {
            Kind::Session(session) => Ok(Found {
                path,
                color: entry.color,
                session,
            }),
            Kind::Unusable(unusable) => Err(AddressError::Unusable {
                path,
                problem: unusable.problem.clone(),
            }),
            Kind::Folder(_) => Err(missing()),
        }
    }

    /// The entry that is no folder at the path `address`, or the unusable one
    /// that the path runs into.
    fn at_path(&self, address: &str) -> Option<Listed<'_>> {
        let mut entries = self.entries.as_slice();
        let mut path = String::new();
        let mut names = address.split('/').peekable();
        while let Some(name) = names.next() {
            let entry = entries
                .iter()
                .find(|entry| entry.holds_name() && same_name(&entry.name, name))?;
            path = join(&path, &entry.name);
            let last = names.peek().is_none();
            match &entry.kind {
                Kind::Folder(items) if !last => entries = items,
                Kind::Unusable(_) => return Some(Listed { path, entry }),
                Kind::Session(_) if last => return Some(Listed { path, entry }),
                Kind::Folder(_) | Kind::Session(_) => return None,
            }
        }
        None
    }
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.to_owned()
    } else {
        format!("{folder}/{name}")
    }
}

/// Names are one name whatever their case is.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Reads the content of a file of saved sessions: at most [`MAX_FILE_BYTES`],
/// with or without a byte order mark, with `//` and `/* */` comments and a comma
/// after the last member, as [`jsonc::strip`](crate::jsonc::strip) says.
///
/// `settings` say which shell profiles there are and which shells are WSL, which
/// decides what a `cwd` may be; read the file again when they change. A profile
/// that they lack is not a mistake of this file: the session keeps the name, and
/// whoever opens it says that there is no such profile.
///
/// An error is what costs the whole file: its size, its syntax, a newer
/// `version`, `sessions` that is no list, or more than 100 keys written twice.
/// Whatever else is wrong costs one entry or one value, and is in
/// [`Loaded::problems`].
///
/// - `version` and `sessions` may be left out; the version is then 1.
/// - A folder has `folder` (its name) and `items`, and may have `color`.
/// - A local session has `name`, and may have `color`, `shell`, `cwd` and `run`,
///   which mean what they mean in a pane of a layout.
/// - An ssh session has `name` and `ssh`, and may have `color`. In `ssh` only
///   `host` is required; `user`, `port`, `identity`, `jump`, `x11` and
///   `command` may be left out.
/// - A name is that of a pane of a layout ([`check_name`](crate::layout::check_name)),
///   without `/`, not starting with `ssh:` and with no space at either end. No
///   two entries of a folder have the same, whatever the case.
pub fn parse(text: &str, settings: &Settings) -> Result<Loaded, Problem> {
    read::load(text.as_bytes(), settings)
}

/// Reads the file at `path` as [`parse`] reads its content. An error also for
/// what is there and cannot be read. It blocks for as long as the disk does.
pub fn read(path: &Path, settings: &Settings) -> Result<Contents, Problem> {
    let unreadable = |text: String| Problem {
        at: "file".to_owned(),
        text,
    };
    let Some(bytes) = read_bytes(path).map_err(unreadable)? else {
        return Ok(Contents::Missing);
    };
    match read::load(&bytes, settings) {
        Ok(loaded) => Ok(Contents::Loaded(loaded)),
        // The rule of the settings file, which has the same limit of size.
        Err(problem) if settings::says_nothing(&bytes) => Ok(Contents::Blank(problem)),
        Err(problem) => Err(problem),
    }
}

/// Why what was opened is not read.
fn check_kind(is_dir: bool, is_file: bool) -> Result<(), &'static str> {
    // Where a directory can be opened like a file.
    if is_dir {
        Err("is a directory, not a file")
    } else if is_file {
        Ok(())
    } else {
        Err("is not a file")
    }
}

/// The content of the file, `None` if there is none; never more than one byte
/// beyond [`MAX_FILE_BYTES`], so that a file that is too large is told apart
/// without being held.
fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let failed = |error: io::Error| format!("cannot be read: {error}");
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        // Windows says "access denied" for a directory, which misleads.
        Err(_) if path.is_dir() => return Err("is a directory, not a file".to_owned()),
        Err(error) => return Err(failed(error)),
    };
    let metadata = file.metadata().map_err(failed)?;
    check_kind(metadata.is_dir(), metadata.is_file())?;
    let limit = u64::try_from(MAX_FILE_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes).map_err(failed)?;
    Ok(Some(bytes))
}
