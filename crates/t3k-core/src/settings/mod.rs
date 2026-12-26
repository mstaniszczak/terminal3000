//! `settings.json`: what it can say and what is in force without it. No input or
//! output here; the application reads the file.

mod read;
mod shell;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;

use crate::ShellCommand;
use crate::command::{self, Command};
use crate::json::{json_string, word};
use crate::keys::Chord;
use crate::pane::DEFAULT_SCROLLBACK;

pub use shell::{MAX_PROFILE_NAME, ResolveError, ShellRef, is_cmd, is_wsl};

/// The newest `version` this program understands.
pub const VERSION: u32 = 1;

/// The largest settings file [`load`] takes, byte order mark included. A reader
/// needs no more than one byte beyond it.
pub const MAX_FILE_BYTES: usize = 1 << 20;

/// When the tab bar is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TabBar {
    /// `"always"`.
    #[default]
    Always,
    /// `"auto"`: with more than one tab.
    Auto,
}

/// When a pane has a header.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PaneHeader {
    /// `"auto"`: in a tab with more than one pane, and on a pane with a name.
    #[default]
    Auto,
    /// `"always"`.
    Always,
    /// `"never"`.
    Never,
}

/// When closing a pane asks first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConfirmClose {
    /// `"alive"`: while its program runs.
    #[default]
    Alive,
    /// `"never"`.
    Never,
}

/// The values of the settings that are one of a few words.
const TAB_BARS: &[(&str, TabBar)] = &[("always", TabBar::Always), ("auto", TabBar::Auto)];
const PANE_HEADERS: &[(&str, PaneHeader)] = &[
    ("auto", PaneHeader::Auto),
    ("always", PaneHeader::Always),
    ("never", PaneHeader::Never),
];
const CONFIRM_CLOSES: &[(&str, ConfirmClose)] = &[
    ("alive", ConfirmClose::Alive),
    ("never", ConfirmClose::Never),
];

/// The settings in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub version: u32,
    /// What a new pane runs; `None` is the application's own default shell.
    pub shell: Option<ShellRef>,
    /// The shell profiles of the file, by name; see [`Settings::resolve`].
    pub profiles: BTreeMap<String, ShellCommand>,
    /// Lines of history of each pane.
    pub scrollback: usize,
    pub tab_bar: TabBar,
    pub pane_header: PaneHeader,
    pub menu_bar: bool,
    /// Whether a known shell that is started is made to report its working
    /// directory and its prompts; see [`integration`](crate::integration).
    pub shell_integration: bool,
    pub confirm_close: ConfirmClose,
    /// The commands the file binds, each with all its shortcuts; the input of
    /// [`Bindings::new`](crate::keys::Bindings::new), which adds the defaults.
    pub shortcuts: Vec<(Command, Vec<Chord>)>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: VERSION,
            shell: None,
            profiles: BTreeMap::new(),
            scrollback: DEFAULT_SCROLLBACK,
            tab_bar: TabBar::default(),
            pane_header: PaneHeader::default(),
            menu_bar: true,
            shell_integration: true,
            confirm_close: ConfirmClose::default(),
            shortcuts: Vec::new(),
        }
    }
}

/// Something in the settings file that was not taken, or advice about something
/// that was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Where: `line 12, column 3` or `shortcuts."tab.new"[0]` (counted from 0),
    /// or `file` when there is no place to name.
    pub at: String,
    pub text: String,
    /// The value **was** taken; this is advice, such as that programs receive
    /// Ctrl+letter as a control code. Never set together with `whole_file`.
    pub warning: bool,
    /// The file as a whole was not taken (syntax, size, encoding, a newer
    /// `version`) and the settings returned are the defaults. A reload then
    /// keeps the settings in force; any other problem costs one value only.
    pub whole_file: bool,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.at, self.text)
    }
}

/// Reads the content of a settings file. The settings returned are always
/// usable: a broken file or a newer `version` gives the defaults, a bad value
/// the default of that value only. An unknown key is a problem too.
///
/// At most 1 MiB of UTF-8, with or without a byte order mark. The column of a
/// syntax error counts bytes. At most 100 problems are listed, then their
/// number; [warnings](Problem::warning) come after all the others.
///
/// - Every key may be left out; `version` is then 1.
/// - `shell` is `null`, the name of a profile, or
///   `{"program": .., "args": [..]}`; `args` may be left out. `program` must be
///   a full path of something other than a batch file. Anything wrong in it, an
///   unknown key or name included, keeps the application's default shell.
/// - `profiles` maps a name to such an object. A name is up to
///   [`MAX_PROFILE_NAME`] letters, digits, spaces, `_`, `-` and `.`; it may be
///   that of a built-in profile, which it replaces. A profile with anything
///   wrong in it is left out.
/// - `shell_integration` is `true` or `false`.
/// - `scrollback` is a whole number from 0 to [`MAX_SCROLLBACK`](crate::MAX_SCROLLBACK).
/// - `shortcuts` maps a [command name](Command::parse) to a list of
///   [shortcuts](Chord::parse), or to one of them as a string. An empty list
///   unbinds the command. Up to 8 are taken.
/// - [`Bindings::new`](crate::keys::Bindings::new) says who gets a shortcut
///   that two commands ask for. A shortcut lost to another entry is reported;
///   a default lost to an entry is not, also when the file repeats that
///   default. An entry that loses one shortcut keeps the rest of its list.
/// - If none of a list that is not empty can be had, because each is refused,
///   unreadable or taken, the command is back on those of its defaults that no
///   other command has.
/// - A shortcut that [`check`](crate::keys::check) warns about is taken and
///   reported as a warning, and so is Alt+digit given to a command that does
///   not have it by default.
/// - Of a key written twice in one object the last one counts, silently: the
///   JSON reader does not tell.
pub fn load(bytes: &[u8]) -> (Settings, Vec<Problem>) {
    read::load(bytes)
}

/// The text of a settings file that holds the defaults, for creating the file
/// when the user first opens it.
pub fn default_file() -> String {
    let defaults = Settings::default();
    let shortcuts: Vec<String> = command::table()
        .iter()
        .filter(|(_, info)| !info.defaults.is_empty())
        .map(|(_, info)| {
            let chords: Vec<String> = info.defaults.iter().map(|c| json_string(c)).collect();
            format!("    {}: [{}]", json_string(info.id), chords.join(", "))
        })
        .collect();
    format!(
        "{{\n  \"version\": {VERSION},\n  \"shell\": null,\n  \"scrollback\": {},\n  \
         \"tab_bar\": {},\n  \"pane_header\": {},\n  \"menu_bar\": {},\n  \
         \"shell_integration\": {},\n  \"confirm_close\": {},\n  \"shortcuts\": {{\n{}\n  }}\n}}\n",
        defaults.scrollback,
        json_string(word(TAB_BARS, &defaults.tab_bar)),
        json_string(word(PANE_HEADERS, &defaults.pane_header)),
        defaults.menu_bar,
        defaults.shell_integration,
        json_string(word(CONFIRM_CLOSES, &defaults.confirm_close)),
        shortcuts.join(",\n"),
    )
}
