//! The grammar of the user commands (`open`, `split`, `focus` ...): arguments
//! in, an [`Invocation`] out. Nothing here sends or starts anything, and what
//! the grammar needs to know about the machine comes through [`Lookup`].
//!
//! The rules follow from how shells hand over arguments; in particular
//! Windows PowerShell 5.1 splits `-x.y` in two, drops an empty `''` and does
//! not escape quotes. So options are `--option value` only, no value starts
//! with `--`, and a quote is refused in a path.
//!
//! Also the output convention of the commands: one line of JSON on stdout, a
//! readable message on stderr and the exit codes below.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use t3k_core::layout::{MAX_NAME_CHARS, MAX_PATH_CHARS, MAX_RUN_CHARS};
use t3k_core::model::{PaneId, Side, TabId, Tint, WindowId};
use t3k_core::quote_program;
use t3k_core::settings::MAX_PROFILE_NAME;

use super::{ParseError, Seen, invalid, value};
use crate::branding::EXE_NAME;

/// The command was carried out.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "for the client that reports what was done")
)]
pub const EXIT_DONE: u8 = 0;
/// The command was understood and not carried out.
pub const EXIT_REFUSED: u8 = 1;
/// The command line could not be understood.
pub const EXIT_USAGE: u8 = 2;
/// The command needs a running terminal and there is none.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "for the client that looks for the terminal")
)]
pub const EXIT_NOT_RUNNING: u8 = 3;
/// No answer that can be trusted, or none in time.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "for the client that waits for an answer")
)]
pub const EXIT_NO_ANSWER: u8 = 4;

/// The longest name of a layout.
const MAX_LAYOUT_NAME_CHARS: usize = 64;
/// The longest `--shell`: a profile name, possibly after `wsl:`.
const MAX_SHELL_CHARS: usize = MAX_PROFILE_NAME + "wsl:".len();

/// One user command, checked. An id or a name may still refer to nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    Open {
        layout: LayoutRef,
    },
    SaveLayout {
        layout: LayoutRef,
        /// `None` is all windows.
        window: Option<WindowId>,
        /// Overwrite a file that is there.
        force: bool,
    },
    NewWindow {
        pane: PaneArgs,
    },
    NewTab {
        window: Option<WindowId>,
        tab_name: Option<String>,
        tab_color: Option<Tint>,
        pane: PaneArgs,
    },
    Split {
        /// The pane to split; `None` is for the receiver to choose.
        target: Option<PaneId>,
        side: Side,
        /// The share of the new pane in percent, 1 to 99.
        size: Option<u8>,
        pane: PaneArgs,
    },
    Focus {
        target: FocusTarget,
    },
}

impl Invocation {
    /// The word of the command line that asks for this.
    pub fn verb(&self) -> &'static str {
        match self {
            Self::Open { .. } => Verb::Open,
            Self::SaveLayout { .. } => Verb::SaveLayout,
            Self::NewWindow { .. } => Verb::NewWindow,
            Self::NewTab { .. } => Verb::NewTab,
            Self::Split { .. } => Verb::Split,
            Self::Focus { .. } => Verb::Focus,
        }
        .word()
    }
}

/// What the new pane of `new-window`, `new-tab` and `split` is like. `None`
/// leaves the choice to the receiver.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneArgs {
    /// A full Windows path, or `~` or a path from `/` for a WSL shell. A full
    /// path is kept as typed: whether it is a usable directory is for the
    /// receiving side to check.
    pub cwd: Option<String>,
    /// The name of a shell profile.
    pub shell: Option<String>,
    pub name: Option<String>,
    pub color: Option<Tint>,
    /// The quick jump slot, 1 to 9.
    pub jump: Option<u8>,
    /// The focus stays where it is.
    pub no_focus: bool,
    pub start: Start,
}

/// What happens in the new pane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Start {
    /// The shell, nothing typed into it.
    #[default]
    Shell,
    /// The shell, with this line typed into it.
    Run(RunLine),
    /// This program instead of a shell.
    Program {
        /// A full path.
        program: PathBuf,
        args: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunLine {
    Text(String),
    /// `--run -`: the caller reads it with [`read_run_line`].
    Stdin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusTarget {
    Pane(PaneId),
    Tab(TabId),
    Window(WindowId),
    /// The pane in this quick jump slot.
    Jump(u8),
}

/// A layout as the command line names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutRef {
    /// A layout kept in the data folder of the application.
    Name(String),
    /// A file, as a full path.
    File(PathBuf),
}

impl LayoutRef {
    /// The file of the layout; `data_dir` is the data folder of the
    /// application.
    pub fn file(&self, data_dir: &Path) -> PathBuf {
        match self {
            Self::Name(name) => data_dir.join("layouts").join(format!("{name}.json")),
            Self::File(path) => path.clone(),
        }
    }
}

/// What the grammar asks of the machine.
pub trait Lookup {
    /// Where relative paths start from.
    fn current_dir(&self) -> Result<PathBuf, String>;
    /// The value of `PATH`.
    fn search_path(&self) -> Option<OsString>;
    /// Whether there is something to run at this path.
    fn is_file(&self, path: &Path) -> bool;
}

/// The real machine.
pub struct System;

impl Lookup for System {
    fn current_dir(&self) -> Result<PathBuf, String> {
        std::env::current_dir().map_err(|e| format!("the current directory is not known: {e}"))
    }

    fn search_path(&self) -> Option<OsString> {
        std::env::var_os("PATH")
    }

    fn is_file(&self, path: &Path) -> bool {
        match std::fs::metadata(path) {
            Ok(found) => found.is_file(),
            // The aliases of Store programs cannot be followed this way, only
            // looked at.
            Err(_) => std::fs::symlink_metadata(path).is_ok_and(|found| !found.is_dir()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verb {
    Open,
    SaveLayout,
    NewWindow,
    NewTab,
    Split,
    Focus,
}

impl Verb {
    const ALL: [Self; 6] = [
        Self::Open,
        Self::SaveLayout,
        Self::NewWindow,
        Self::NewTab,
        Self::Split,
        Self::Focus,
    ];

    fn word(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::SaveLayout => "save-layout",
            Self::NewWindow => "new-window",
            Self::NewTab => "new-tab",
            Self::Split => "split",
            Self::Focus => "focus",
        }
    }

    pub(super) fn from_word(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|verb| verb.word() == word)
    }

    fn opens_a_pane(self) -> bool {
        matches!(self, Self::NewWindow | Self::NewTab | Self::Split)
    }
}

/// The value of an option. One that starts with `--` is the next option.
fn option(flag: &str, argument: Option<OsString>) -> Result<String, ParseError> {
    let text = value(flag, argument)?;
    if text.starts_with("--") {
        return Err(invalid(format!(
            "{flag} needs a value, got '{text}' (PowerShell drops an empty '' argument, so the \
             next option takes its place)"
        )));
    }
    Ok(text)
}

/// A text of one line: not empty, no control characters, at most `max`
/// characters.
fn one_line(what: &str, text: String, max: usize) -> Result<String, ParseError> {
    if text.is_empty() {
        return Err(invalid(format!("{what} is empty")));
    }
    if text.chars().any(char::is_control) {
        return Err(invalid(format!("{what} holds a control character")));
    }
    if text.chars().count() > max {
        return Err(invalid(format!("{what} is longer than {max} characters")));
    }
    Ok(text)
}

fn text_option(flag: &str, argument: Option<OsString>, max: usize) -> Result<String, ParseError> {
    one_line(flag, option(flag, argument)?, max)
}

fn colour(flag: &str, argument: Option<OsString>) -> Result<Tint, ParseError> {
    if argument.is_none() {
        return Err(invalid(format!(
            "{flag} needs a value (in PowerShell quote '#rrggbb', or '#' starts a comment)"
        )));
    }
    let text = option(flag, argument)?;
    text.parse()
        .map_err(|e| invalid(format!("{flag}: {e}, got '{text}'")))
}

fn id<T>(flag: &str, argument: Option<OsString>) -> Result<T, ParseError>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let text = option(flag, argument)?;
    text.parse()
        .map_err(|e| invalid(format!("{flag}: {e}, got '{text}'")))
}

/// A plain whole number in `1..=max`: digits only.
fn plain_number(text: &str, max: u8) -> Option<u8> {
    Some(text)
        .filter(|text| text.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|text| text.parse().ok())
        .filter(|n| (1..=max).contains(n))
}

fn jump(flag: &str, argument: Option<OsString>) -> Result<u8, ParseError> {
    let text = option(flag, argument)?;
    plain_number(&text, 9)
        .ok_or_else(|| invalid(format!("{flag}: expected a slot from 1 to 9, got '{text}'")))
}

fn size(flag: &str, argument: Option<OsString>) -> Result<u8, ParseError> {
    let text = option(flag, argument)?;
    plain_number(&text, 99).ok_or_else(|| {
        invalid(format!(
            "{flag}: expected the share of the new pane in percent, a whole number from 1 to 99 \
             without '%', got '{text}'"
        ))
    })
}

/// A quote cannot be part of a Windows path, and there is one way it gets there.
fn no_quote(what: &str, path: &str) -> Result<(), ParseError> {
    if path.contains('"') {
        return Err(invalid(format!(
            "{what}: the path holds a '\"'. PowerShell and cmd turn a quoted path that ends in a \
             backslash into one argument with everything after it: leave out the trailing \
             backslash"
        )));
    }
    Ok(())
}

/// `path` as a full path, seen from the directory `current`. Lexical: the file
/// system is not looked at.
fn absolute(path: &str, current: &Path) -> Result<PathBuf, ParseError> {
    let typed = Path::new(path);
    if typed.is_absolute() {
        return Ok(typed.to_owned());
    }
    // `C:dir` depends on a directory that each drive has and nobody sees.
    if matches!(typed.components().next(), Some(Component::Prefix(_))) {
        return Err(invalid(format!(
            "'{path}' names a drive without saying where on it: give a full path"
        )));
    }
    std::path::absolute(current.join(typed))
        .map_err(|e| invalid(format!("'{path}' is not a usable path: {e}")))
}

fn current_dir(lookup: &dyn Lookup) -> Result<PathBuf, ParseError> {
    lookup.current_dir().map_err(invalid)
}

/// The directory of `--cwd`: as typed, except that a relative path is made
/// absolute.
fn directory(text: String, lookup: &dyn Lookup) -> Result<String, ParseError> {
    no_quote("--cwd", &text)?;
    // Neither the program nor PowerShell 5.1 expands `~`, so `~/dir` would be
    // taken for a directory named `~`.
    if text != "~" && text.starts_with('~') {
        return Err(invalid(
            "--cwd: of the paths with \"~\" only \"~\" alone is understood; write the full path",
        ));
    }
    // `~` and paths from `/` are those of a WSL distribution, not relative.
    let linux = text == "~" || (text.starts_with('/') && !text.starts_with("//"));
    if linux || Path::new(&text).is_absolute() {
        return Ok(text);
    }
    absolute(&text, &current_dir(lookup)?)?
        .into_os_string()
        .into_string()
        .map_err(|_| invalid("--cwd: the current directory is not valid Unicode"))
}

/// Tells a layout name from a path: a value with `\`, `/` or `:`, or ending in
/// `.json`, is a path, relative to `current`.
fn layout_ref(
    text: &str,
    current: impl FnOnce() -> Result<PathBuf, ParseError>,
) -> Result<LayoutRef, ParseError> {
    let json = text
        .len()
        .checked_sub(".json".len())
        .and_then(|at| text.as_bytes().get(at..))
        .is_some_and(|end| end.eq_ignore_ascii_case(b".json"));
    if json || text.contains(['\\', '/', ':']) {
        no_quote("the layout file", text)?;
        if text.chars().any(char::is_control) {
            return Err(invalid("the layout file holds a control character"));
        }
        return absolute(text, &current()?).map(LayoutRef::File);
    }
    layout_name(text).map(LayoutRef::Name)
}

fn layout_name(name: &str) -> Result<String, ParseError> {
    let refused = |why: &str| Err(invalid(format!("'{name}' is not a layout name: {why}")));
    if name.is_empty() {
        return Err(invalid("the layout name is empty"));
    }
    if name.chars().count() > MAX_LAYOUT_NAME_CHARS {
        return refused(&format!("longer than {MAX_LAYOUT_NAME_CHARS} characters"));
    }
    if !name
        .chars()
        .all(|c| c.is_alphabetic() || c.is_ascii_digit() || matches!(c, ' ' | '_' | '-' | '.'))
    {
        return refused("only letters, digits, spaces, '_', '-' and '.' are taken");
    }
    if name.ends_with(['.', ' ']) {
        return refused("it ends in a dot or a space");
    }
    if is_device_name(name) {
        return refused("Windows keeps it for a device");
    }
    Ok(name.to_owned())
}

/// Whether Windows takes a file of this name, whatever its extension, for a
/// device.
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || stem
            .strip_prefix("com")
            .or_else(|| stem.strip_prefix("lpt"))
            .is_some_and(|port| {
                matches!(
                    port,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
}

/// The file that `open` and `save-layout` mean by `name_or_path`.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "for the client that reads and writes layouts")
)]
pub fn layout_path(
    name_or_path: &str,
    current_dir: &Path,
    data_dir: &Path,
) -> Result<PathBuf, ParseError> {
    layout_ref(name_or_path, || Ok(current_dir.to_owned())).map(|layout| layout.file(data_dir))
}

fn batch_file(word: &str) -> ParseError {
    invalid(format!(
        "'{word}' is a batch file: cmd.exe would read its arguments as commands (one with '&' \
         runs another command). Use --run to type the line into the shell instead"
    ))
}

/// The full path of the program after `--`. A bare name is looked up on `PATH`
/// only, never in the current directory.
fn program(word: &str, lookup: &dyn Lookup) -> Result<PathBuf, ParseError> {
    if word.is_empty() {
        return Err(invalid("'--' needs a program"));
    }
    let path = if word.contains(['\\', '/', ':']) {
        if Path::new(word).is_absolute() {
            PathBuf::from(word)
        } else {
            absolute(word, &current_dir(lookup)?)?
        }
    } else {
        search(word, lookup)?
    };
    match quote_program(&path) {
        Ok(_) => Ok(path),
        Err(t3k_core::ShellError::BatchFile(_)) => Err(batch_file(word)),
        Err(error) => Err(invalid(error.to_string())),
    }
}

fn search(name: &str, lookup: &dyn Lookup) -> Result<PathBuf, ParseError> {
    let extension = Path::new(name.trim_end_matches(['.', ' ']))
        .extension()
        .and_then(OsStr::to_str)
        .map(str::to_ascii_lowercase);
    let candidates = match extension.as_deref() {
        Some("bat" | "cmd") => return Err(batch_file(name)),
        Some("exe" | "com") => vec![name.to_owned()],
        _ => vec![format!("{name}.exe"), format!("{name}.com")],
    };
    let path = lookup.search_path().unwrap_or_default();
    // A relative entry would be searched from the current directory.
    let directories: Vec<PathBuf> = std::env::split_paths(&path)
        .filter(|directory| directory.is_absolute())
        .collect();
    let found = |names: &[String]| {
        directories.iter().find_map(|directory| {
            names
                .iter()
                .map(|name| directory.join(name))
                .find(|file| lookup.is_file(file))
        })
    };
    if let Some(file) = found(&candidates) {
        return Ok(file);
    }
    if found(&[format!("{name}.cmd"), format!("{name}.bat")]).is_some() {
        return Err(batch_file(name));
    }
    Err(invalid(format!(
        "program '{name}' was not found on PATH (only .exe and .com files; the current directory \
         is not searched, write .\\{name} for a file there)"
    )))
}

/// Parses what follows the word of a user command.
pub(super) fn parse(
    verb: Verb,
    mut args: impl Iterator<Item = OsString>,
    lookup: &dyn Lookup,
) -> Result<Invocation, ParseError> {
    let mut seen = Seen::default();
    let mut layout = None;
    let mut force = false;
    let mut window = None;
    let mut tab_name = None;
    let mut tab_color = None;
    let mut target = None;
    let mut side = None;
    let mut share = None;
    let mut targets = Vec::new();
    let mut pane = PaneArgs::default();
    let mut run = None;
    let mut command = None;
    while let Some(argument) = args.next() {
        let Some(flag) = argument.to_str() else {
            return Err(ParseError::Unknown(argument));
        };
        if flag == "--" && verb.opens_a_pane() {
            let word = args.next().ok_or_else(|| invalid("'--' needs a program"))?;
            let word = value("'--'", Some(word))?;
            // What follows belongs to the program, whatever it looks like.
            let rest = args
                .by_ref()
                .map(|argument| value("an argument of the program", Some(argument)))
                .collect::<Result<Vec<_>, _>>()?;
            command = Some((word, rest));
            break;
        }
        // The one argument that is no option.
        if verb == Verb::SaveLayout && !flag.starts_with('-') {
            if layout.is_some() {
                return Err(ParseError::Unexpected(argument));
            }
            layout = Some(flag.to_owned());
            continue;
        }
        if flag.starts_with("--")
            && let Some((name, value)) = flag.split_once('=')
        {
            return Err(invalid(format!("write '{name} {value}', not '{flag}'")));
        }
        seen.once(flag)?;
        let pane_option = verb.opens_a_pane();
        match flag {
            "--layout" if verb == Verb::Open => layout = Some(option(flag, args.next())?),
            "--force" if verb == Verb::SaveLayout => force = true,
            "--window" if matches!(verb, Verb::SaveLayout | Verb::NewTab) => {
                window = Some(id::<WindowId>(flag, args.next())?);
            }
            "--tab-name" if verb == Verb::NewTab => {
                tab_name = Some(text_option(flag, args.next(), MAX_NAME_CHARS)?);
            }
            "--tab-color" if verb == Verb::NewTab => tab_color = Some(colour(flag, args.next())?),
            "--pane" if verb == Verb::Split => target = Some(id::<PaneId>(flag, args.next())?),
            "--right" | "--down" | "--left" | "--up" if verb == Verb::Split => {
                let chosen = match flag {
                    "--down" => Side::Down,
                    "--left" => Side::Left,
                    "--up" => Side::Up,
                    _ => Side::Right,
                };
                if side.replace(chosen).is_some() {
                    return Err(invalid(
                        "--right, --down, --left and --up exclude each other",
                    ));
                }
            }
            "--size" if verb == Verb::Split => share = Some(size(flag, args.next())?),
            "--pane" if verb == Verb::Focus => {
                targets.push(FocusTarget::Pane(id(flag, args.next())?));
            }
            "--tab" if verb == Verb::Focus => {
                targets.push(FocusTarget::Tab(id(flag, args.next())?));
            }
            "--window" if verb == Verb::Focus => {
                targets.push(FocusTarget::Window(id(flag, args.next())?));
            }
            "--jump" if verb == Verb::Focus => {
                targets.push(FocusTarget::Jump(jump(flag, args.next())?));
            }
            "--cwd" if pane_option => {
                let text = text_option(flag, args.next(), MAX_PATH_CHARS)?;
                pane.cwd = Some(directory(text, lookup)?);
            }
            "--shell" if pane_option => {
                pane.shell = Some(text_option(flag, args.next(), MAX_SHELL_CHARS)?);
            }
            "--name" if pane_option => {
                pane.name = Some(text_option(flag, args.next(), MAX_NAME_CHARS)?);
            }
            "--color" if pane_option => pane.color = Some(colour(flag, args.next())?),
            "--jump" if pane_option => pane.jump = Some(jump(flag, args.next())?),
            "--no-focus" if pane_option => pane.no_focus = true,
            "--run" if pane_option => {
                let text = text_option(flag, args.next(), MAX_RUN_CHARS)?;
                run = Some(if text == "-" {
                    RunLine::Stdin
                } else {
                    RunLine::Text(text)
                });
            }
            _ => return Err(ParseError::Unknown(argument)),
        }
    }

    if let Some((word, args)) = command {
        if run.is_some() || pane.shell.is_some() {
            return Err(invalid(
                "'-- PROGRAM' runs instead of a shell, so --run and --shell do not apply",
            ));
        }
        pane.start = Start::Program {
            program: program(&word, lookup)?,
            args,
        };
    } else if let Some(line) = run {
        pane.start = Start::Run(line);
    }

    let named = |missing: &str| {
        let text = layout.as_deref().ok_or_else(|| invalid(missing))?;
        layout_ref(text, || current_dir(lookup))
    };
    Ok(match verb {
        Verb::Open => Invocation::Open {
            layout: named("'open' needs --layout")?,
        },
        Verb::SaveLayout => Invocation::SaveLayout {
            layout: named("'save-layout' needs a name or a path")?,
            window,
            force,
        },
        Verb::NewWindow => Invocation::NewWindow { pane },
        Verb::NewTab => Invocation::NewTab {
            window,
            tab_name,
            tab_color,
            pane,
        },
        Verb::Split => Invocation::Split {
            target,
            side: side.unwrap_or(Side::Right),
            size: share,
            pane,
        },
        Verb::Focus => match targets[..] {
            [target] => Invocation::Focus { target },
            _ => {
                return Err(invalid(
                    "'focus' needs exactly one of --pane, --tab, --window and --jump",
                ));
            }
        },
    })
}

/// Writes `json` with every character outside ASCII as `\uXXXX`. Valid JSON has
/// such characters inside strings only, so the value stays the same.
pub fn ascii_json(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                // Writing into a `String` cannot fail.
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out
}

/// The answer of a command: one line of JSON on stdout, in ASCII, because
/// PowerShell decodes it in the OEM code page.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "for the client that receives the answer")
)]
pub fn print_reply(json_line: &str) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", ascii_json(json_line))?;
    out.flush()
}

/// Why a command failed, for a person, on stderr.
pub fn print_failure(message: &str) {
    // Nothing is left to do if stderr itself is gone.
    let _ = writeln!(std::io::stderr(), "{EXE_NAME}: {message}");
}

/// The line of `--run -`: all of `input`, which is one line of UTF-8, or of
/// UTF-16LE with a byte order mark, with or without its line end.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "for the client that sends the line")
)]
pub fn read_run_line(input: impl Read) -> Result<String, String> {
    const ENCODING: &str = "standard input is neither UTF-8 nor UTF-16; for characters outside \
                            ASCII set $OutputEncoding to UTF-8 in PowerShell";
    // No character takes more than four bytes; the rest is the mark and the
    // line end.
    let limit = MAX_RUN_CHARS * 4 + 8;
    let mut bytes = Vec::new();
    input
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("reading standard input failed: {e}"))?;
    if bytes.len() > limit {
        return Err(format!(
            "the line on standard input is longer than {MAX_RUN_CHARS} characters"
        ));
    }
    let text = match bytes.strip_prefix(&[0xFF, 0xFE]) {
        Some(wide) => {
            let (units, rest) = wide.as_chunks::<2>();
            if !rest.is_empty() {
                return Err(ENCODING.to_owned());
            }
            String::from_utf16(
                &units
                    .iter()
                    .map(|&unit| u16::from_le_bytes(unit))
                    .collect::<Vec<_>>(),
            )
            .map_err(|_| ENCODING.to_owned())?
        }
        None => {
            let plain = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
            std::str::from_utf8(plain)
                .map_err(|_| ENCODING.to_owned())?
                .to_owned()
        }
    };
    let line = match text.strip_suffix('\n') {
        Some(line) => line.strip_suffix('\r').unwrap_or(line),
        None => &text,
    };
    if line.contains('\n') {
        return Err("standard input holds more than one line".to_owned());
    }
    one_line("the line on standard input", line.to_owned(), MAX_RUN_CHARS)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
