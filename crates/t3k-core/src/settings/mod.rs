//! `settings.json`: what it can say and what is in force without it. No input or
//! output here; the application reads the file.

mod read;
mod shell;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use crate::alerts::DEFAULT_WAIT_MARKER;
use crate::command::Command;
use crate::json::{json_string, word};
use crate::jsonc;
use crate::keys::Chord;
use crate::pane::{DEFAULT_SCROLLBACK, PaneState};
use crate::text_size::DEFAULT_FONT_SIZE;
use crate::{Palette, ShellCommand};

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

/// When a pane whose program has ended closes by itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CloseOnExit {
    /// `"never"`: it stays and says how its program ended.
    #[default]
    Never,
    /// `"success"`: when its program ended with exit code 0.
    Success,
}

/// The longest font family name that is taken, in bytes.
pub const MAX_FONT_FAMILY_BYTES: usize = 128;

/// The longest wait marker that is taken, in bytes.
pub const MAX_WAIT_MARKER_BYTES: usize = 128;

/// How the alerts of Claude Code sessions are shown: the group `alerts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alerts {
    /// Whether the title of a tab that needs the user blinks. It is bold and
    /// coloured either way.
    pub blink: bool,
    /// The last line of an answer that says the session waits for the user;
    /// empty for none.
    pub wait_marker: String,
    /// Whether the taskbar button of a window that is not in front flashes
    /// when one of its panes comes to need the user.
    pub flash_taskbar: bool,
}

impl Default for Alerts {
    fn default() -> Self {
        Self {
            blink: true,
            wait_marker: DEFAULT_WAIT_MARKER.to_owned(),
            flash_taskbar: true,
        }
    }
}

/// A program that ends sooner than this after its start leaves its pane open,
/// whatever `close_on_exit` says: a shell that ends at once would otherwise
/// take the window, and with it the way to the settings, at every start.
pub const MIN_RUN_TO_CLOSE: Duration = Duration::from_secs(3);

/// The end of a program as far as it decides whether its pane closes.
#[derive(Debug, Clone, Copy)]
pub struct Ending<'a> {
    pub state: &'a PaneState,
    /// From the start of the program to its end, if both are known.
    pub ran_for: Option<Duration>,
    /// Dropped files are being copied into the folder of the pane.
    pub copying: bool,
    /// A question or a name field that concerns the pane waits for an answer.
    pub asked: bool,
}

impl CloseOnExit {
    /// Whether the pane closes by itself. One whose program failed, could not
    /// be started, ended without a code or ended at once never does, and
    /// neither does one that is still needed.
    pub fn closes(self, end: &Ending<'_>) -> bool {
        self == Self::Success
            && *end.state == PaneState::Exited(Some(0))
            && end.ran_for.is_some_and(|ran| ran >= MIN_RUN_TO_CLOSE)
            && !end.copying
            && !end.asked
    }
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
const CLOSE_ON_EXITS: &[(&str, CloseOnExit)] = &[
    ("never", CloseOnExit::Never),
    ("success", CloseOnExit::Success),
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
    /// The size of the text of the panes in points, from
    /// [`MIN_FONT_SIZE`](crate::text_size::MIN_FONT_SIZE) to
    /// [`MAX_FONT_SIZE`](crate::text_size::MAX_FONT_SIZE).
    pub font_size: u32,
    /// The family of the font of the panes; `None` is the built-in choice.
    /// Whether it is installed and can be used is for the application to say.
    pub font_family: Option<String>,
    /// The colours of the panes.
    pub colors: Palette,
    pub tab_bar: TabBar,
    pub pane_header: PaneHeader,
    pub menu_bar: bool,
    /// Whether a known shell that is started is made to report its working
    /// directory and its prompts; see [`integration`](crate::integration).
    pub shell_integration: bool,
    /// Whether a program may turn on the kitty keyboard protocol in a pane.
    /// Off unless it is asked for: a program that turns the protocol on and then
    /// reads the keys as console records gets nothing for those the protocol
    /// encodes.
    pub kitty_keyboard: bool,
    pub confirm_close: ConfirmClose,
    pub close_on_exit: CloseOnExit,
    /// Whether what is open when the program ends is opened again at its next
    /// start; see [`session`](crate::session).
    pub restore_session: bool,
    pub alerts: Alerts,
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
            font_size: DEFAULT_FONT_SIZE,
            font_family: None,
            colors: Palette::BUILT_IN,
            tab_bar: TabBar::default(),
            pane_header: PaneHeader::default(),
            menu_bar: true,
            shell_integration: true,
            kitty_keyboard: false,
            confirm_close: ConfirmClose::default(),
            close_on_exit: CloseOnExit::default(),
            restore_session: false,
            alerts: Alerts::default(),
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
/// - `shell_integration`, `kitty_keyboard` and `restore_session` are `true` or
///   `false`.
/// - `scrollback` is a whole number from 0 to [`MAX_SCROLLBACK`](crate::MAX_SCROLLBACK).
/// - `font_size` is a whole number of points from
///   [`MIN_FONT_SIZE`](crate::text_size::MIN_FONT_SIZE) to
///   [`MAX_FONT_SIZE`](crate::text_size::MAX_FONT_SIZE).
/// - `font_family` is `null` or a name of at most [`MAX_FONT_FAMILY_BYTES`],
///   without control characters and others that reorder or break a line.
/// - `colors` is an object; each key in it is one of
///   [`COLOR_NAMES`](crate::COLOR_NAMES) and its value `"#rrggbb"`. Any of them
///   may be left out, and anything wrong costs that one only.
/// - `alerts` is an object; `blink` and `flash_taskbar` in it are `true` or
///   `false`, and
///   `wait_marker` one line of at most [`MAX_WAIT_MARKER_BYTES`], empty for
///   none. Either may be left out, and anything wrong costs that one only.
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
/// - `//` and `/* */` comments and a comma after the last member are taken, as
///   [`jsonc::strip`] says.
pub fn load(bytes: &[u8]) -> (Settings, Vec<Problem>) {
    read::load(bytes)
}

/// Whether the content of a settings file says nothing at all: it is empty, or
/// holds only comments and blank space.
pub fn says_nothing(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    if bytes.len() > MAX_FILE_BYTES {
        return false;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // Blank space alone is left for [`load`] to report.
    jsonc::strip(text).is_ok_and(|plain| plain != text && plain.trim_ascii().is_empty())
}

/// The text of the settings file that is created when the user first opens it:
/// the basic keys with their defaults. It lists no shortcut, so that a later
/// change of the defaults reaches the user who has the file.
pub fn default_file() -> String {
    let defaults = Settings::default();
    format!(
        "{{\n  \"version\": {VERSION},\n  \"shell\": null,\n  \"profiles\": {{}},\n  \
         \"scrollback\": {},\n  \"tab_bar\": {}\n}}\n",
        defaults.scrollback,
        json_string(word(TAB_BARS, &defaults.tab_bar)),
    )
}
