//! Paths as text to type at a shell, for files dropped on a pane.
//!
//! A file name is hostile input: it may come from an archive or a download and
//! hold anything Windows allows, and the text lands on a command line. Every
//! path is therefore either written bare from a short list of characters or
//! quoted.
//!
//! The contract: the shell of the [`Target`] reads the text as exactly these
//! names, one word each, and runs nothing; the text holds no line end and no
//! character that would not show on that line as it is. A path for which that
//! cannot be done is refused. [`Target::Remote`] and [`Target::Unsure`] promise
//! less, as no one can know what reads the text there: only that the names run
//! nothing in a Posix shell, fish, PowerShell or `cmd.exe`, see them.
//!
//! The caller picks the target from what it can see of the pane, and that has
//! limits, each of which lets a name run something when the line is entered:
//!
//! - A Windows program started from inside WSL, `cmd.exe` at a bash prompt for
//!   one, is not seen and gets the quoting of a Posix shell, in which
//!   `cmd.exe` reads `&`.
//! - A session elsewhere that was started from Git Bash or another shell of its
//!   kind is not seen either and gets the quoting of a Posix shell: right for a
//!   Posix shell at the far end, and not for `cmd.exe` or PowerShell there.
//! - A session elsewhere that was started in a way the table of programs does
//!   not know, through a script or another program that wraps `ssh` for one,
//!   is taken for a local one and gets the quoting of the shell here. Where
//!   that is double quotes, a Posix shell at the far end reads `$(...)` and
//!   backticks in a name.
//!
//! Some things no quoting reaches: a
//! `.cmd` or `.bat` program started from PowerShell 5.1 reads its arguments
//! again by the rules of `cmd.exe`, where a name with `&` can be misread;
//! `cmd.exe` with delayed expansion on expands `!name!`; and a quote that the
//! user left open on the line turns any quoting inside out.
//!
//! Everything here works on text alone and never looks at the file system.

use std::borrow::Cow;
use std::fmt::{self, Write};
use std::path::{Path, PathBuf};

use crate::directory::{Directory, is_device};
use crate::json::disturbs;

/// Longest result, in bytes.
const RESULT_CAP: usize = 32 * 1024;
/// Longest result for `cmd.exe`, in UTF-16 units. Its line holds 8191, and the
/// user has a command to type as well.
const CMD_CAP: usize = 8000;
/// What PowerShell reads as a single quote: the apostrophe and four of the
/// typographic ones.
const POWERSHELL_QUOTES: [char; 5] = ['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'];
const SEPARATORS: [char; 2] = ['\\', '/'];

/// The kind of program that gets the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    PowerShell,
    Cmd,
    /// bash or zsh running on Windows itself, Git Bash for one.
    Posix,
    /// bash, zsh, fish or another shell of their kind at the far end of a
    /// session, named by the user. The path stays as it is written on this
    /// machine, in a form that all of them read alike: unlike the others, fish
    /// takes `\\` and `\'` inside single quotes for one character.
    FarPosix,
    /// A shell inside this WSL distribution.
    Wsl {
        distro: String,
    },
    /// A program that is not a known shell.
    Plain,
    /// The shell of a session on another machine or in a container, ssh or
    /// docker for two. It is taken for a Posix one. The path stays as it is
    /// written on this machine and is always in single quotes.
    ///
    /// The far end may be Windows all the same, so a path is refused if it holds
    /// a quote that PowerShell knows, which could end the quoting there, or one
    /// of `& | < >`, by which `cmd.exe`, to which single quotes mean nothing,
    /// would run something. `%NAME%` is left: `cmd.exe` puts the value of a
    /// variable of that machine in its place, which a file name cannot set, and
    /// `!NAME!` and `^` run nothing by themselves. A csh or tcsh at the far end
    /// expands `!` even inside quotes.
    Remote,
    /// It cannot be told what reads the text. The same as [`Target::Remote`].
    Unsure,
    /// csh or tcsh. As [`Target::Unsure`], and a path with a `!` is refused,
    /// which they expand even inside single quotes.
    Csh,
}

/// Why paths cannot be turned into text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuoteError {
    NoPaths,
    EmptyPath,
    NotUnicode(PathBuf),
    /// A control character, which a paste would drop without a word.
    ControlCharacter(PathBuf),
    /// An invisible character or one that reorders text, such as U+202E: the
    /// line would not show what is passed.
    HiddenCharacter(PathBuf, char),
    /// A quote or an operator of `cmd.exe`, which [`Target::Remote`] cannot
    /// quote.
    RemoteShell(PathBuf, char),
    /// The same for [`Target::Unsure`] and [`Target::Csh`].
    UnsureShell(PathBuf, char),
    /// A `!`, which [`Target::Csh`] cannot quote.
    CshHistory(PathBuf),
    /// A `"`, which [`Target::Cmd`] and [`Target::Plain`] cannot quote.
    DoubleQuote(PathBuf),
    /// A device or volume path such as `\\.\pipe\x`.
    DevicePath(PathBuf),
    /// A name that Windows resolves to another file than the one written: it
    /// ends in a dot or a space, or is a device name. Not for [`Target::Wsl`].
    MisreadName(PathBuf),
    /// A network share that is not one of WSL, for [`Target::Wsl`].
    NetworkShare(PathBuf),
    /// A file of another WSL distribution, for [`Target::Wsl`].
    OtherDistribution {
        path: PathBuf,
        distro: String,
    },
    /// No safe Linux form, for [`Target::Wsl`]: see [`Directory`].
    NoLinuxPath(PathBuf),
    /// The text would be longer than 32 KiB.
    TooLong,
    /// The text would not fit on a line of `cmd.exe`.
    TooLongForCmd,
}

/// A path inside a message, with what would not show spelled out.
pub struct Shown<'a>(pub &'a Path);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char('\'')?;
        for c in self.0.to_string_lossy().chars() {
            if disturbs(c) || is_stand_in(c) {
                write!(f, "{}", c.escape_unicode())?;
            } else {
                f.write_char(c)?;
            }
        }
        f.write_char('\'')
    }
}

impl fmt::Display for QuoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoPaths => f.write_str("there is no path to paste"),
            Self::EmptyPath => f.write_str("a path to paste is empty"),
            Self::NotUnicode(path) => write!(f, "{} is not valid Unicode", Shown(path)),
            Self::ControlCharacter(path) => write!(
                f,
                "{} holds a control character, which would be lost in a paste",
                Shown(path)
            ),
            Self::HiddenCharacter(path, c) => write!(
                f,
                "{} holds U+{:04X}, a character that does not show as it is",
                Shown(path),
                u32::from(*c)
            ),
            Self::RemoteShell(path, c) => write!(
                f,
                "{} holds {c} (U+{:04X}), which could run something at the far end of \
                 this session",
                Shown(path),
                u32::from(*c)
            ),
            Self::UnsureShell(path, c) => write!(
                f,
                "{} holds {c} (U+{:04X}), and it cannot be told what reads the text here",
                Shown(path),
                u32::from(*c)
            ),
            Self::CshHistory(path) => write!(
                f,
                "{} holds a !, which csh expands even inside quotes",
                Shown(path)
            ),
            Self::DoubleQuote(path) => write!(
                f,
                "{} holds a double quote, which cannot be quoted here",
                Shown(path)
            ),
            Self::DevicePath(path) => write!(f, "{} is not a file on a drive", Shown(path)),
            Self::MisreadName(path) => write!(
                f,
                "Windows would read {} as another file: a name in it ends in a dot or a space, \
                 or is a device name",
                Shown(path)
            ),
            Self::NetworkShare(path) => write!(
                f,
                "{} is on a network share, which WSL cannot reach by this name",
                Shown(path)
            ),
            Self::OtherDistribution { path, distro } => write!(
                f,
                "{} belongs to another WSL distribution, {distro}",
                Shown(path)
            ),
            Self::NoLinuxPath(path) => write!(
                f,
                "{} has a character or a length that WSL paths are not given here",
                Shown(path)
            ),
            Self::TooLong => write!(
                f,
                "the paths are too long to paste: the limit is {RESULT_CAP} bytes"
            ),
            Self::TooLongForCmd => write!(
                f,
                "the paths are too long for cmd.exe: the limit is {CMD_CAP} characters"
            ),
        }
    }
}

impl std::error::Error for QuoteError {}

/// The text that names `paths` at a `target` prompt: each one quoted as needed
/// and followed by a space. It holds no line end. One refused path refuses the
/// whole list.
///
/// A verbatim prefix (`\\?\`) is taken off. A network path is written like any
/// other, except for [`Target::Wsl`].
pub fn paste_paths(paths: &[PathBuf], target: &Target) -> Result<String, QuoteError> {
    if paths.is_empty() {
        return Err(QuoteError::NoPaths);
    }
    let mut out = String::new();
    let mut units = 0;
    for path in paths {
        let start = out.len();
        write_path(&mut out, path, target)?;
        out.push(' ');
        // Checked for every path, so that a long list does not grow the text far
        // past the limit.
        if *target == Target::Cmd {
            units += out[start..].encode_utf16().count();
            if units > CMD_CAP {
                return Err(QuoteError::TooLongForCmd);
            }
        }
        if out.len() > RESULT_CAP {
            return Err(QuoteError::TooLong);
        }
    }
    Ok(out)
}

fn write_path(out: &mut String, path: &Path, target: &Target) -> Result<(), QuoteError> {
    let Some(text) = path.to_str() else {
        return Err(QuoteError::NotUnicode(path.to_owned()));
    };
    if text.is_empty() {
        return Err(QuoteError::EmptyPath);
    }
    // Control characters cover CR and LF.
    if let Some(c) = text.chars().find(|&c| disturbs(c)) {
        return Err(if c.is_control() {
            QuoteError::ControlCharacter(path.to_owned())
        } else {
            QuoteError::HiddenCharacter(path.to_owned(), c)
        });
    }
    let text = without_verbatim_prefix(text);
    if is_device_path(&text) {
        return Err(QuoteError::DevicePath(path.to_owned()));
    }
    // Only a file inside a distribution, pasted into one, has names that stand
    // for others. Anywhere else such a character names nothing the user sees.
    let inside_wsl = matches!(target, Target::Wsl { .. })
        && matches!(Directory::from_text(&text), Some(Directory::Wsl { .. }));
    if !inside_wsl && let Some(c) = text.chars().find(|&c| is_stand_in(c)) {
        return Err(QuoteError::HiddenCharacter(path.to_owned(), c));
    }
    // Inside a distribution these are ordinary names.
    if !matches!(target, Target::Wsl { .. }) && is_misread(&text) {
        return Err(QuoteError::MisreadName(path.to_owned()));
    }
    let refuse_double_quote = || {
        if text.contains('"') {
            Err(QuoteError::DoubleQuote(path.to_owned()))
        } else {
            Ok(())
        }
    };
    match target {
        // A bare `-x` is the name of a parameter to PowerShell, and the quotes
        // make it a value. They do not keep the program that gets it from
        // taking it for an option.
        Target::PowerShell if is_bare(&text) && !text.starts_with('-') => out.push_str(&text),
        Target::PowerShell => quote_powershell(out, &text),
        Target::Cmd => {
            refuse_double_quote()?;
            // `del C:/q` is read as `C:` and the switch `/q`.
            if is_bare(&text) && !text.contains('/') {
                out.push_str(&text);
            } else {
                quote_cmd(out, &text);
            }
        }
        Target::Posix => write_posix(out, &text),
        Target::FarPosix => write_far_posix(out, &text),
        Target::Wsl { distro } => {
            let mut linux = linux_path(path, &text, distro)?;
            // Only now: a `\` that a name stands for is not a separator.
            if inside_wsl {
                linux = linux.chars().map(stood_for).collect();
                if linux.chars().any(char::is_control) {
                    return Err(QuoteError::ControlCharacter(path.to_owned()));
                }
            }
            write_posix(out, &linux);
        }
        Target::Plain => {
            refuse_double_quote()?;
            if is_bare(&text) {
                out.push_str(&text);
            } else {
                out.push('"');
                out.push_str(&text);
                out.push('"');
            }
        }
        Target::Remote => {
            if let Some(c) = text.chars().find(|&c| could_run(c)) {
                return Err(QuoteError::RemoteShell(path.to_owned(), c));
            }
            quote_elsewhere(out, &text);
        }
        Target::Unsure | Target::Csh => {
            if let Some(c) = text.chars().find(|&c| could_run(c)) {
                return Err(QuoteError::UnsureShell(path.to_owned(), c));
            }
            if *target == Target::Csh && text.contains('!') {
                return Err(QuoteError::CshHistory(path.to_owned()));
            }
            quote_elsewhere(out, &text);
        }
    }
    Ok(())
}

/// `\\?\C:\x` as `C:\x`, and `\\?\UNC\server\share` as `\\server\share`. Other
/// verbatim paths have no shorter form and stay.
fn without_verbatim_prefix(text: &str) -> Cow<'_, str> {
    let Some(rest) = text.strip_prefix(r"\\?\") else {
        return Cow::Borrowed(text);
    };
    if let Some((head, share)) = rest.split_at_checked(4)
        && head.eq_ignore_ascii_case(r"UNC\")
    {
        return Cow::Owned(format!(r"\\{share}"));
    }
    match rest.as_bytes() {
        [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic() => Cow::Borrowed(rest),
        _ => Cow::Borrowed(text),
    }
}

/// Whether the path names a device or a volume. The verbatim prefix of a drive
/// or a share is gone by now.
fn is_device_path(text: &str) -> bool {
    let mut parts = text.split(SEPARATORS);
    let first = [parts.next(), parts.next(), parts.next()];
    matches!(
        first,
        [Some(""), Some(""), Some("." | "?")] | [Some(""), Some("??"), _]
    )
}

/// Whether Windows takes a name in the path for another one: it drops a dot or
/// a space at the end of a name, and reads a device name as the device.
fn is_misread(text: &str) -> bool {
    text.split(SEPARATORS)
        .filter(|name| !matches!(*name, "." | ".."))
        .any(|name| name.ends_with(['.', ' ']) || is_device(name))
}

/// Whether the text is made of characters that shells read as they stand. Some
/// shells need more than that, see the callers.
fn is_bare(text: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '\\' | '/' | ':' | '.' | '_' | '-'))
}

fn quote_powershell(out: &mut String, text: &str) {
    out.push('\'');
    for c in text.chars() {
        // Doubled, a quote stands for itself.
        if POWERSHELL_QUOTES.contains(&c) {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
}

/// `"…"` for `cmd.exe`, which expands `%NAME%` even inside quotes: every `%`
/// goes outside them, behind a caret.
///
/// A `\` in front of a closing quote would escape it for a program that reads
/// its arguments by the C runtime rules, so such backslashes go outside too.
fn quote_cmd(out: &mut String, text: &str) {
    for (index, part) in text.split('%').enumerate() {
        if index > 0 {
            out.push_str("^%");
        }
        let quoted = part.trim_end_matches('\\');
        out.push('"');
        out.push_str(quoted);
        out.push('"');
        out.push_str(&part[quoted.len()..]);
    }
}

/// A `\` is an escape to a Posix shell, so a path that holds one is quoted.
fn write_posix(out: &mut String, text: &str) {
    if is_bare(text) && !text.contains('\\') {
        out.push_str(text);
        return;
    }
    out.push('\'');
    for (index, part) in text.split('\'').enumerate() {
        if index > 0 {
            out.push_str(r"'\''");
        }
        out.push_str(part);
    }
    out.push('\'');
}

/// Single quotes that bash, zsh and fish read alike. A run of backslashes that
/// is two or longer, or that stands before an apostrophe or the end, is written
/// outside them, each one escaped, and so is every apostrophe. A single one
/// before any other character stays inside, where all of them take it as it is.
fn write_far_posix(out: &mut String, text: &str) {
    if is_bare(text) && !text.contains('\\') {
        out.push_str(text);
        return;
    }
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let outside = match c {
            '\'' => Some((r"\'", 1)),
            '\\' => {
                let mut run = 1;
                while chars.next_if_eq(&'\\').is_some() {
                    run += 1;
                }
                let escaped = run > 1 || matches!(chars.peek(), None | Some('\''));
                escaped.then_some((r"\\", run))
            }
            _ => None,
        };
        if quoted == outside.is_some() {
            out.push('\'');
            quoted = !quoted;
        }
        match outside {
            Some((escaped, times)) => (0..times).for_each(|_| out.push_str(escaped)),
            None => out.push(c),
        }
    }
    if quoted {
        out.push('\'');
    }
}

/// What a path for a shell that may not be the one of this machine must not
/// hold: the single quotes of PowerShell, its double ones, and the operators of
/// `cmd.exe`.
fn could_run(c: char) -> bool {
    POWERSHELL_QUOTES.contains(&c)
        || matches!(
            c,
            '"' | '\u{201c}' | '\u{201d}' | '\u{201e}' | '&' | '|' | '<' | '>'
        )
}

/// Single quotes around a text that holds none. A `\` that would stand before
/// the closing quote is written outside, doubled: a Posix shell and fish both
/// read that as one `\`, while fish takes `\'` inside quotes for a quote of the
/// name and leaves the string open.
fn quote_elsewhere(out: &mut String, text: &str) {
    let quoted = text.trim_end_matches('\\');
    if !quoted.is_empty() {
        out.push('\'');
        out.push_str(quoted);
        out.push('\'');
    }
    for _ in quoted.len()..text.len() {
        out.push_str(r"\\");
    }
}

/// Whether `c` is one of those that WSL shows to Windows in place of a character
/// that a Windows name cannot hold: U+F000 and the character.
fn is_stand_in(c: char) -> bool {
    matches!(c, '\u{f000}'..='\u{f0ff}')
}

/// The character of a Linux name that `c` is shown for, or `c` itself. WSL does
/// this for the controls below U+0020 and for `" * : < > ? \ |`.
fn stood_for(c: char) -> char {
    u32::from(c)
        .checked_sub(0xf000)
        .and_then(|code| u8::try_from(code).ok())
        .map(char::from)
        .filter(|real| {
            matches!(
                real,
                '\u{1}'..='\u{1f}' | '"' | '*' | ':' | '<' | '>' | '?' | '\\' | '|'
            )
        })
        .unwrap_or(c)
}

/// The path inside the distribution `distro`. `text` is `path` without a
/// verbatim prefix.
fn linux_path(path: &Path, text: &str, distro: &str) -> Result<String, QuoteError> {
    // `from_text` would take a pair of double quotes off.
    let directory = (!text.contains('"'))
        .then(|| Directory::from_text(text))
        .flatten();
    if let Some(Directory::Wsl { distro: own, .. }) = &directory
        && !own.eq_ignore_ascii_case(distro)
    {
        return Err(QuoteError::OtherDistribution {
            path: path.to_owned(),
            distro: own.clone(),
        });
    }
    match directory.and_then(|directory| directory.to_linux(distro)) {
        Some(linux) => Ok(linux),
        None if is_foreign_share(text) => Err(QuoteError::NetworkShare(path.to_owned())),
        None => Err(QuoteError::NoLinuxPath(path.to_owned())),
    }
}

/// Whether the text names a server other than those of WSL.
fn is_foreign_share(text: &str) -> bool {
    let Some(rest) = text
        .strip_prefix(SEPARATORS)
        .and_then(|rest| rest.strip_prefix(SEPARATORS))
    else {
        return false;
    };
    let server = rest.split(SEPARATORS).next().unwrap_or_default();
    // Only the servers of WSL are read as a directory.
    Directory::from_text(&format!(r"\\{server}\x")).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wsl() -> Target {
        Target::Wsl {
            distro: "Ubuntu".to_owned(),
        }
    }

    fn all_targets() -> [Target; 9] {
        [
            Target::PowerShell,
            Target::Cmd,
            Target::Posix,
            wsl(),
            Target::Plain,
            Target::Remote,
            Target::Unsure,
            Target::Csh,
            Target::FarPosix,
        ]
    }

    fn paste(path: &str, target: &Target) -> Result<String, QuoteError> {
        paste_paths(&[PathBuf::from(path)], target)
    }

    /// The text for one path, without its trailing space.
    fn written(path: &str, target: &Target) -> String {
        let mut text = paste(path, target).expect(path);
        assert_eq!(text.pop(), Some(' '), "{path:?}");
        assert!(!text.contains(['\r', '\n']), "{path:?}");
        text
    }

    /// One path for each target.
    struct Case {
        path: &'static str,
        powershell: &'static str,
        cmd: &'static str,
        posix: &'static str,
        wsl: &'static str,
        plain: &'static str,
    }

    /// The five forms of a file in `C:\d` whose name needs quoting, where no
    /// target has to escape anything.
    macro_rules! quoted {
        ($name:literal) => {
            Case {
                path: concat!(r"C:\d\", $name),
                powershell: concat!(r"'C:\d\", $name, "'"),
                cmd: concat!(r#""C:\d\"#, $name, r#"""#),
                posix: concat!(r"'C:\d\", $name, "'"),
                wsl: concat!("'/mnt/c/d/", $name, "'"),
                plain: concat!(r#""C:\d\"#, $name, r#"""#),
            }
        };
    }

    /// A path that only the Posix shells have to quote, for its backslashes.
    macro_rules! bare {
        ($path:literal, $posix:literal, $wsl:literal) => {
            Case {
                path: $path,
                powershell: $path,
                cmd: $path,
                posix: $posix,
                wsl: $wsl,
                plain: $path,
            }
        };
    }

    #[test]
    fn a_path_for_a_shell_elsewhere_is_always_quoted_and_left_as_it_is() {
        for (path, expected) in [
            (r"C:\d\a.txt", r"'C:\d\a.txt'"),
            ("C:/d/a", "'C:/d/a'"),
            (r"\\wsl.localhost\Debian\x", r"'\\wsl.localhost\Debian\x'"),
            (r"\\?\C:\d\a", r"'C:\d\a'"),
            (r"C:\d\$(x) `y` %PATH% !z!", r"'C:\d\$(x) `y` %PATH% !z!'"),
            (r"C:\d\a^b (1) %x%", r"'C:\d\a^b (1) %x%'"),
            // No `\` stands before a closing quote.
            (r"C:\", r"'C:'\\"),
            (r"C:\d\", r"'C:\d'\\"),
        ] {
            assert_eq!(written(path, &Target::Remote), expected, "{path}");
        }
    }

    #[test]
    fn an_unsure_reader_is_given_nothing_it_could_run() {
        for path in [r"C:\d\a b", r"C:\d\$(x)^%y%!z!;(1)", r"C:\"] {
            let elsewhere = written(path, &Target::Remote);
            assert_eq!(written(path, &Target::Unsure), elsewhere);
            if !path.contains('!') {
                assert_eq!(written(path, &Target::Csh), elsewhere);
            }
        }
        for c in [
            '\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}', '"', '\u{201c}', '\u{201d}',
            '\u{201e}', '&', '|', '<', '>',
        ] {
            let path = PathBuf::from(format!(r"C:\d\a{c}b"));
            let all = [PathBuf::from(r"C:\d\fine"), path.clone()];
            assert_eq!(
                paste_paths(&all, &Target::Remote),
                Err(QuoteError::RemoteShell(path.clone(), c))
            );
            for target in [Target::Unsure, Target::Csh] {
                assert_eq!(
                    paste_paths(&all, &target),
                    Err(QuoteError::UnsureShell(path.clone(), c))
                );
            }
        }
        let error = paste(r"C:\d\R&D.txt", &Target::Remote).expect_err("refused");
        assert_eq!(
            error.to_string(),
            r"'C:\d\R&D.txt' holds & (U+0026), which could run something at the far end of this session"
        );
        let error = paste(r"C:\d\it's.txt", &Target::Unsure).expect_err("refused");
        assert_eq!(
            error.to_string(),
            r"'C:\d\it's.txt' holds ' (U+0027), and it cannot be told what reads the text here"
        );
    }

    #[test]
    fn csh_is_given_no_exclamation_mark() {
        let path = r"C:\d\Yahoo!.txt";
        assert_eq!(
            paste(path, &Target::Csh),
            Err(QuoteError::CshHistory(path.into()))
        );
        assert_eq!(written(path, &Target::Unsure), r"'C:\d\Yahoo!.txt'");
    }

    #[test]
    fn names_that_stand_for_others_are_read_back_inside_their_distribution() {
        let inside = |name: &str| format!(r"\\wsl.localhost\Ubuntu\tmp\{name}");
        for (name, expected) in [
            ("a\u{f022}b", "'/tmp/a\"b'"),
            ("a\u{f022}'$b", "'/tmp/a\"'\\''$b'"),
            ("a\u{f05c}b", r"'/tmp/a\b'"),
            ("a\u{f05c}'b", r"'/tmp/a\'\''b'"),
            ("\u{f05c}", r"'/tmp/\'"),
            ("a\u{f02a}b", "'/tmp/a*b'"),
            (
                "a\u{f03a}b\u{f03c}\u{f03e}\u{f03f}\u{f07c}",
                "'/tmp/a:b<>?|'",
            ),
            // Not one that WSL uses: it is a character of the name.
            ("a\u{f041}", "'/tmp/a\u{f041}'"),
        ] {
            assert_eq!(written(&inside(name), &wsl()), expected, "{name:?}");
        }
        for c in ['\u{f001}', '\u{f009}', '\u{f00a}', '\u{f00d}', '\u{f01f}'] {
            let path = inside(&format!("a{c}b"));
            assert_eq!(
                paste(&path, &wsl()),
                Err(QuoteError::ControlCharacter(path.clone().into())),
                "{c:?}"
            );
        }
    }

    #[test]
    fn a_stand_in_anywhere_else_is_refused() {
        let inside = "\\\\wsl.localhost\\Ubuntu\\tmp\\a\u{f022}b";
        for target in all_targets() {
            if matches!(target, Target::Wsl { .. }) {
                // Also on a drive, which a distribution reaches under /mnt.
                for path in ["C:\\d\\a\u{f022}b", "C:\\d\\a\u{f0ff}b"] {
                    assert!(matches!(
                        paste(path, &target),
                        Err(QuoteError::HiddenCharacter(..))
                    ));
                }
                continue;
            }
            assert_eq!(
                paste(inside, &target),
                Err(QuoteError::HiddenCharacter(inside.into(), '\u{f022}')),
                "{target:?}"
            );
        }
        let other = Target::Wsl {
            distro: "Debian".to_owned(),
        };
        assert!(matches!(
            paste(inside, &other),
            Err(QuoteError::OtherDistribution { .. })
        ));
        let error = paste(inside, &Target::PowerShell).expect_err("refused");
        assert_eq!(
            error.to_string(),
            r"'\\wsl.localhost\Ubuntu\tmp\a\u{f022}b' holds U+F022, a character that does not show as it is"
        );
    }

    #[test]
    fn a_character_that_does_not_show_is_refused_and_named() {
        for c in [
            '\u{202e}', '\u{2066}', '\u{200b}', '\u{feff}', '\u{2029}', '\u{ad}',
        ] {
            let path = format!(r"C:\d\a{c}b");
            for target in all_targets() {
                assert_eq!(
                    paste(&path, &target),
                    Err(QuoteError::HiddenCharacter(path.clone().into(), c)),
                    "{target:?}"
                );
            }
        }
        let error = paste("C:\\d\\a\u{202e}gpj.exe", &Target::PowerShell).expect_err("refused");
        assert_eq!(
            error.to_string(),
            r"'C:\d\a\u{202e}gpj.exe' holds U+202E, a character that does not show as it is"
        );
        // A variation selector and a combining accent are parts of a letter.
        assert!(paste("C:\\d\\a\u{301}\u{fe0f}", &Target::PowerShell).is_ok());
    }

    #[test]
    fn names_for_every_target() {
        let cases = [
            bare!(r"C:\d\a.txt", r"'C:\d\a.txt'", "/mnt/c/d/a.txt"),
            bare!(r"C:\d\A_b-9.x", r"'C:\d\A_b-9.x'", "/mnt/c/d/A_b-9.x"),
            // `cmd.exe` would take `/d` for a switch.
            Case {
                path: "C:/d/a",
                powershell: "C:/d/a",
                cmd: r#""C:/d/a""#,
                posix: "C:/d/a",
                wsl: "/mnt/c/d/a",
                plain: "C:/d/a",
            },
            bare!(r"C:\", r"'C:\'", "/mnt/c"),
            bare!(r"D:\", r"'D:\'", "/mnt/d"),
            bare!(r"C:\a\", r"'C:\a\'", "/mnt/c/a"),
            quoted!("with space.txt"),
            quoted!("zażółć.txt"),
            quoted!("😀.txt"),
            quoted!("a & b.txt"),
            quoted!("a^b"),
            quoted!("a!b!"),
            quoted!("$HOME"),
            quoted!("`id`"),
            quoted!("$(x)"),
            quoted!("a;b"),
            quoted!("(1)"),
            quoted!("[a]"),
            quoted!("#x"),
            quoted!("~x"),
            quoted!("a,b=c"),
            // Alone, `,` and `=` split an argument of `cmd.exe`, as `;` does
            // above; PowerShell reads `,` and `@` in its own way.
            quoted!("a,b"),
            quoted!("a=b"),
            quoted!("a@b"),
            Case {
                path: r"C:\d\it's.txt",
                powershell: r"'C:\d\it''s.txt'",
                cmd: r#""C:\d\it's.txt""#,
                posix: r"'C:\d\it'\''s.txt'",
                wsl: r"'/mnt/c/d/it'\''s.txt'",
                plain: r#""C:\d\it's.txt""#,
            },
            Case {
                path: "C:\\d\\it\u{2019}s.txt",
                powershell: "'C:\\d\\it\u{2019}\u{2019}s.txt'",
                cmd: "\"C:\\d\\it\u{2019}s.txt\"",
                posix: "'C:\\d\\it\u{2019}s.txt'",
                wsl: "'/mnt/c/d/it\u{2019}s.txt'",
                plain: "\"C:\\d\\it\u{2019}s.txt\"",
            },
            Case {
                path: "C:\\d\\\u{2018}\u{201a}\u{201b}",
                powershell: "'C:\\d\\\u{2018}\u{2018}\u{201a}\u{201a}\u{201b}\u{201b}'",
                cmd: "\"C:\\d\\\u{2018}\u{201a}\u{201b}\"",
                posix: "'C:\\d\\\u{2018}\u{201a}\u{201b}'",
                wsl: "'/mnt/c/d/\u{2018}\u{201a}\u{201b}'",
                plain: "\"C:\\d\\\u{2018}\u{201a}\u{201b}\"",
            },
            Case {
                path: r"C:\d\100%PATH%.txt",
                powershell: r"'C:\d\100%PATH%.txt'",
                cmd: r#""C:\d\100"^%"PATH"^%".txt""#,
                posix: r"'C:\d\100%PATH%.txt'",
                wsl: "'/mnt/c/d/100%PATH%.txt'",
                plain: r#""C:\d\100%PATH%.txt""#,
            },
            Case {
                path: r"C:\d\50%.txt",
                powershell: r"'C:\d\50%.txt'",
                cmd: r#""C:\d\50"^%".txt""#,
                posix: r"'C:\d\50%.txt'",
                wsl: "'/mnt/c/d/50%.txt'",
                plain: r#""C:\d\50%.txt""#,
            },
            // The backslash before the `%` must not meet the closing quote.
            Case {
                path: r"C:\d\%x%",
                powershell: r"'C:\d\%x%'",
                cmd: r#""C:\d"\^%"x"^%"""#,
                posix: r"'C:\d\%x%'",
                wsl: "'/mnt/c/d/%x%'",
                plain: r#""C:\d\%x%""#,
            },
            // Nor the one at the end of a folder.
            Case {
                path: r"C:\a b\",
                powershell: r"'C:\a b\'",
                cmd: r#""C:\a b"\"#,
                posix: r"'C:\a b\'",
                wsl: "'/mnt/c/a b'",
                plain: r#""C:\a b\""#,
            },
            // Both of two.
            Case {
                path: r"C:\a b\\",
                powershell: r"'C:\a b\\'",
                cmd: r#""C:\a b"\\"#,
                posix: r"'C:\a b\\'",
                wsl: "'/mnt/c/a b'",
                plain: r#""C:\a b\\""#,
            },
            Case {
                path: r"\\?\C:\x",
                powershell: r"C:\x",
                cmd: r"C:\x",
                posix: r"'C:\x'",
                wsl: "/mnt/c/x",
                plain: r"C:\x",
            },
            Case {
                path: r"\\?\C:\a b",
                powershell: r"'C:\a b'",
                cmd: r#""C:\a b""#,
                posix: r"'C:\a b'",
                wsl: "'/mnt/c/a b'",
                plain: r#""C:\a b""#,
            },
        ];
        for case in &cases {
            let expected = [case.powershell, case.cmd, case.posix, case.wsl, case.plain];
            for (target, expected) in all_targets().iter().zip(expected) {
                assert_eq!(
                    written(case.path, target),
                    expected,
                    "{:?} for {target:?}",
                    case.path
                );
            }
        }
    }

    #[test]
    fn a_leading_dash_is_quoted_for_powershell_only() {
        assert_eq!(written("-x", &Target::PowerShell), "'-x'");
        for target in [Target::Cmd, Target::Posix, Target::Plain] {
            assert_eq!(written("-x", &target), "-x", "{target:?}");
        }
        // Not a full path, so it has no Linux form.
        assert_eq!(
            paste("-x", &wsl()),
            Err(QuoteError::NoLinuxPath("-x".into()))
        );
    }

    fn windows_targets() -> impl Iterator<Item = Target> {
        all_targets().into_iter().filter(|target| *target != wsl())
    }

    #[test]
    fn names_that_windows_reads_as_another_file() {
        for path in [
            r"C:\d\report.txt.",
            r"C:\d\a ",
            r"C:\d.\a",
            r"C:\d \a",
            r"C:\d\...",
            r"C:/d/a./b",
            r"C:\d\nul",
            r"C:\d\CON",
            r"C:\aux.txt",
            r"C:\d\prn .log",
            r"C:\com1\x",
            r"C:\d\LPT9.dat",
            r"C:\d\conin$",
            r"\\?\C:\d\a.",
            r"\\s\share\a.",
            r"\\?\UNC\s\share\nul",
            r"\\wsl$\Ubuntu\d\a.",
        ] {
            for target in windows_targets() {
                assert_eq!(
                    paste(path, &target),
                    Err(QuoteError::MisreadName(path.into())),
                    "{path:?} {target:?}"
                );
            }
        }
        // Names that only look like those, and the two that Windows means as
        // they are written.
        for path in [
            r"C:\d\.a",
            r"C:\d\a. b",
            r"C:\d\console",
            r"C:\d\nul_",
            r"C:\d\com10",
            r"C:\a\.\b",
            r"C:\a\..\b",
        ] {
            for target in windows_targets() {
                assert!(paste(path, &target).is_ok(), "{path:?} {target:?}");
            }
        }
    }

    #[test]
    fn such_names_and_wsl() {
        // On a drive they have no Linux form.
        for path in [r"C:\d\a.", r"C:\d\a ", r"\\?\C:\d\nul"] {
            assert_eq!(
                paste(path, &wsl()),
                Err(QuoteError::NoLinuxPath(path.into())),
                "{path:?}"
            );
        }
        // Inside a distribution they are ordinary ones.
        assert_eq!(written(r"\\wsl$\Ubuntu\d\a.", &wsl()), "/d/a.");
        assert_eq!(written(r"\\wsl$\Ubuntu\d\a ", &wsl()), "'/d/a '");
        assert_eq!(written(r"\\wsl$\Ubuntu\d\nul", &wsl()), "/d/nul");
    }

    #[test]
    fn device_paths_are_refused() {
        for path in [
            r"\\.\pipe\x",
            r"\\.\C:\x",
            r"\\.\nul",
            "//./pipe/x",
            r"\\?\Volume{0}\x",
            r"\\?\GLOBALROOT\Device\x",
            r"\\?\C:",
            "//?/C:/x",
            r"\\?\UNC\.\pipe\x",
            r"\??\C:\x",
            r"\\.",
        ] {
            for target in all_targets() {
                assert_eq!(
                    paste(path, &target),
                    Err(QuoteError::DevicePath(path.into())),
                    "{path:?} {target:?}"
                );
            }
        }
    }

    #[test]
    fn network_paths() {
        for (path, plain, posix) in [
            (r"\\s\share\x", r"\\s\share\x", r"'\\s\share\x'"),
            (r"\\?\UNC\s\x", r"\\s\x", r"'\\s\x'"),
            (r"\\?\unc\s\x", r"\\s\x", r"'\\s\x'"),
        ] {
            for target in [Target::PowerShell, Target::Cmd, Target::Plain] {
                assert_eq!(written(path, &target), plain, "{path:?} {target:?}");
            }
            assert_eq!(written(path, &Target::Posix), posix, "{path:?}");
            assert_eq!(
                paste(path, &wsl()),
                Err(QuoteError::NetworkShare(path.into())),
                "{path:?}"
            );
        }
        assert_eq!(
            paste("//evil/share", &wsl()),
            Err(QuoteError::NetworkShare("//evil/share".into()))
        );
        assert_eq!(written("//s/share", &Target::Cmd), r#""//s/share""#);
    }

    #[test]
    fn files_of_a_distribution() {
        for path in [
            r"\\wsl.localhost\Ubuntu\home\m",
            r"\\wsl$\Ubuntu\home\m",
            r"\\WSL.LOCALHOST\ubuntu\home\m",
            r"\\wsl$\UBUNTU\home\m\",
            r"\\?\UNC\wsl.localhost\Ubuntu\home\m",
        ] {
            assert_eq!(written(path, &wsl()), "/home/m", "{path:?}");
        }
        assert_eq!(written(r"\\wsl$\Ubuntu", &wsl()), "/");
        assert_eq!(
            written(r"\\wsl.localhost\Ubuntu\a b\it's", &wsl()),
            r"'/a b/it'\''s'"
        );
        // To a Windows shell it is a network path like any other.
        assert_eq!(
            written(r"\\wsl.localhost\Ubuntu\home", &Target::Cmd),
            r"\\wsl.localhost\Ubuntu\home"
        );
        let path = r"\\wsl.localhost\Debian\home";
        assert_eq!(
            paste(path, &wsl()),
            Err(QuoteError::OtherDistribution {
                path: path.into(),
                distro: "Debian".to_owned(),
            })
        );
    }

    #[test]
    fn paths_without_a_linux_form() {
        for path in [
            "a",
            r"C:\a\..\b",
            r"C:\nul",
            r#"C:\a"b"#,
            r#""C:\a""#,
            r"\\wsl$\Ubuntu\a\..",
            r"\\wsl$\My Distro\a",
        ] {
            assert_eq!(
                paste(path, &wsl()),
                Err(QuoteError::NoLinuxPath(path.into())),
                "{path:?}"
            );
        }
    }

    #[test]
    fn a_double_quote() {
        let path = r#"C:\a"b"#;
        for target in [Target::Cmd, Target::Plain] {
            assert_eq!(
                paste(path, &target),
                Err(QuoteError::DoubleQuote(path.into()))
            );
        }
        // No Windows file has such a name, but these quotes would hold it.
        assert_eq!(written(path, &Target::PowerShell), r#"'C:\a"b'"#);
        assert_eq!(written(path, &Target::Posix), r#"'C:\a"b'"#);
    }

    #[test]
    fn several_paths_and_no_path() {
        let paths = [r"C:\a", r"C:\b c"].map(PathBuf::from);
        assert_eq!(
            paste_paths(&paths, &Target::Cmd),
            Ok(r#"C:\a "C:\b c" "#.to_owned())
        );
        assert_eq!(
            paste_paths(&paths, &wsl()),
            Ok("/mnt/c/a '/mnt/c/b c' ".to_owned())
        );
        for target in all_targets() {
            assert_eq!(paste_paths(&[], &target), Err(QuoteError::NoPaths));
            assert_eq!(paste("", &target), Err(QuoteError::EmptyPath));
        }
    }

    #[test]
    fn one_refused_path_refuses_all() {
        let paths = [r"C:\a", "C:\\b\n", r"C:\c"].map(PathBuf::from);
        for target in all_targets() {
            assert_eq!(
                paste_paths(&paths, &target),
                Err(QuoteError::ControlCharacter("C:\\b\n".into())),
                "{target:?}"
            );
        }
    }

    #[test]
    fn control_characters_are_refused() {
        for c in (0..=0x9f_u8).map(char::from).filter(|c| c.is_control()) {
            let path = format!("C:\\a{c}b");
            for target in all_targets() {
                assert_eq!(
                    paste(&path, &target),
                    Err(QuoteError::ControlCharacter(path.clone().into())),
                    "{path:?} {target:?}"
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_path_that_is_not_unicode_is_refused() {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;

        let units: Vec<u16> = "C:\\a"
            .encode_utf16()
            .chain([0xd800])
            .chain("b".encode_utf16())
            .collect();
        let path = PathBuf::from(OsString::from_wide(&units));
        for target in all_targets() {
            assert_eq!(
                paste_paths(std::slice::from_ref(&path), &target),
                Err(QuoteError::NotUnicode(path.clone())),
                "{target:?}"
            );
        }
    }

    #[test]
    fn a_thousand_files() {
        let paths: Vec<PathBuf> = (0..1000)
            .map(|number| PathBuf::from(format!(r"C:\d\file {number:04}")))
            .collect();
        for target in [Target::PowerShell, Target::Posix, wsl(), Target::Plain] {
            let text = paste_paths(&paths, &target).expect("it fits");
            assert_eq!(text.matches("file ").count(), 1000, "{target:?}");
            assert!(!text.contains(['\r', '\n']));
            assert!(text.ends_with(' ') && !text.ends_with("  "));
        }
        assert_eq!(
            paste_paths(&paths, &Target::Cmd),
            Err(QuoteError::TooLongForCmd)
        );
    }

    #[test]
    fn the_longest_text() {
        // The result is the path and a space.
        let longest = "a".repeat(RESULT_CAP - 1);
        for target in [Target::PowerShell, Target::Posix, Target::Plain] {
            assert_eq!(written(&longest, &target).len(), RESULT_CAP - 1);
            assert_eq!(
                paste(&format!("{longest}a"), &target),
                Err(QuoteError::TooLong),
                "{target:?}"
            );
        }
        // In bytes, over several paths.
        let half = PathBuf::from("ą".repeat(RESULT_CAP / 4));
        let paths = [half.clone(), half];
        assert_eq!(
            paste_paths(&paths, &Target::PowerShell),
            Err(QuoteError::TooLong)
        );
    }

    #[test]
    fn the_longest_text_for_cmd() {
        let longest = "a".repeat(CMD_CAP - 1);
        assert_eq!(written(&longest, &Target::Cmd).len(), CMD_CAP - 1);
        assert_eq!(
            paste(&format!("{longest}a"), &Target::Cmd),
            Err(QuoteError::TooLongForCmd)
        );
        // Characters as Windows counts them: two for an emoji, one for `ą`. The
        // quotes and the space make up three.
        for (name, fits) in [
            ("ą".repeat(CMD_CAP - 3), true),
            ("ą".repeat(CMD_CAP - 2), false),
            (format!("{}a", "😀".repeat((CMD_CAP - 4) / 2)), true),
            ("😀".repeat((CMD_CAP - 2) / 2), false),
        ] {
            assert_eq!(paste(&name, &Target::Cmd).is_ok(), fits);
        }
        // Over several paths: each takes its space along.
        let half = PathBuf::from("a".repeat(CMD_CAP / 2 - 1));
        let mut paths = vec![half.clone(), half];
        let text = paste_paths(&paths, &Target::Cmd).expect("it fits");
        assert_eq!(text.len(), CMD_CAP);
        paths.push("a".into());
        assert_eq!(
            paste_paths(&paths, &Target::Cmd),
            Err(QuoteError::TooLongForCmd)
        );
    }

    #[test]
    fn no_result_ever_holds_a_line_end() {
        let names = [
            "a", "a b", "%", "'", "\"", "\\", "a\rb", "a\nb", "\u{85}", "\u{2028}", "\u{2029}",
        ];
        for name in names {
            for prefix in [r"C:\d\", r"\\wsl$\Ubuntu\", r"\\s\x\", ""] {
                for target in all_targets() {
                    if let Ok(text) = paste(&format!("{prefix}{name}"), &target) {
                        assert!(!text.contains(['\r', '\n']), "{text:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_far_linux_shell_gets_backslashes_that_fish_would_join_outside_the_quotes() {
        for (path, expected) in [
            (r"C:\dl\';reboot;#", r"'C:\dl'\\\'';reboot;#'"),
            (r"C:\", r"'C:'\\"),
            (r"C:\dl\", r"'C:\dl'\\"),
            (r"\\server\share\x", r"\\\\'server\share\x'"),
            (r"C:\a\\b", r"'C:\a'\\\\'b'"),
            (r"C:\dl\rock'", r"'C:\dl\rock'\'"),
            (r"C:\dl\'n'", r"'C:\dl'\\\''n'\'"),
            (r"C:\w\it's.txt", r"'C:\w\it'\''s.txt'"),
            (r"C:\w\two words.txt", r"'C:\w\two words.txt'"),
            ("plain.txt", "plain.txt"),
        ] {
            assert_eq!(written(path, &Target::FarPosix), expected, "{path:?}");
        }
        // The shells of this machine get what they always got.
        assert_eq!(written(r"C:\", &Target::Posix), r"'C:\'");
        assert_eq!(
            paste("C:\\a\nb", &Target::FarPosix),
            Err(QuoteError::ControlCharacter("C:\\a\nb".into()))
        );
    }

    /// The words a shell reads in `text`, for text that holds nothing but
    /// quotes, escapes, spaces and characters that stand for themselves; `None`
    /// for anything else, which the shell would act on, and for a quote left
    /// open. Inside single quotes a Posix shell takes every character as it is,
    /// while fish (`fish`) reads `\'` and `\\` as one character.
    fn read_words(text: &str, fish: bool) -> Option<Vec<String>> {
        let mut words = Vec::new();
        let mut word: Option<String> = None;
        let mut quoted = false;
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\'' => {
                    quoted = !quoted;
                    word.get_or_insert_default();
                }
                ' ' if !quoted => words.extend(word.take()),
                '\\' if !quoted => {
                    let next = chars.next()?;
                    // fish gives `\n` and others a meaning of their own.
                    if fish && !matches!(next, '\\' | '\'') {
                        return None;
                    }
                    word.get_or_insert_default().push(next);
                }
                '\\' if fish => {
                    let next = chars.next_if(|&next| matches!(next, '\\' | '\''));
                    word.get_or_insert_default().push(next.unwrap_or('\\'));
                }
                _ if quoted || is_bare(c.encode_utf8(&mut [0; 4])) => {
                    word.get_or_insert_default().push(c);
                }
                _ => return None,
            }
        }
        words.extend(word);
        (!quoted).then_some(words)
    }

    #[test]
    fn a_far_linux_shell_reads_hostile_names_back() {
        let names = [
            r"';reboot;#",
            r"'start",
            r"end'",
            r"''",
            r"'",
            r"a;b",
            r"#x",
            r"$(reboot)",
            r"`reboot`",
            r"a b & c | d",
            r"-x",
            r"~x",
            "zażółć 😀",
            r"x\'y",
            r"x\\y",
            r"x\\\'",
            r"x'\y",
            r"n\n",
        ];
        let folders = [r"C:\dl\", r"C:\dl\\", r"\\server\share\", "C:/dl/", ""];
        let mut paths: Vec<String> = folders
            .iter()
            .flat_map(|folder| names.iter().map(move |name| format!("{folder}{name}")))
            .collect();
        paths.extend([r"C:\", r"C:\dl\", r"\\s\x\", r"C:\a'\"].map(str::to_owned));
        let list: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        let text = paste_paths(&list, &Target::FarPosix).expect("all can be written");
        for fish in [false, true] {
            assert_eq!(
                read_words(&text, fish).as_ref(),
                Some(&paths),
                "fish: {fish}"
            );
        }
        // Why the form of the shells of this machine will not do there.
        let local = written(r"C:\dl\';reboot;#", &Target::Posix);
        assert_eq!(read_words(&local, true), None, "{local}");
        assert_eq!(read_words(&written(r"C:\", &Target::Posix), true), None);
    }

    #[test]
    fn messages_name_the_path_and_stay_on_one_line() {
        let error = paste("C:\\a\r\n\u{1b}b", &Target::Cmd).expect_err("refused");
        assert_eq!(
            error.to_string(),
            r"'C:\a\u{d}\u{a}\u{1b}b' holds a control character, which would be lost in a paste"
        );
        for (path, target, message) in [
            (
                r"\\wsl$\Debian\x",
                wsl(),
                r"'\\wsl$\Debian\x' belongs to another WSL distribution, Debian",
            ),
            (
                r"\\.\pipe\x",
                Target::Cmd,
                r"'\\.\pipe\x' is not a file on a drive",
            ),
            (
                r"C:\a.",
                Target::Cmd,
                r"Windows would read 'C:\a.' as another file: a name in it ends in a dot or a space, or is a device name",
            ),
            (
                r"C:\a.",
                wsl(),
                r"'C:\a.' has a character or a length that WSL paths are not given here",
            ),
        ] {
            let error = paste(path, &target).expect_err("refused");
            assert_eq!(error.to_string(), message);
        }
    }
}
