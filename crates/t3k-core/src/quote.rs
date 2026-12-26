//! Paths as text to type at a shell, for files dropped on a pane.
//!
//! A file name is hostile input: it may come from an archive or a download and
//! hold anything Windows allows, and the text lands on a command line. Every
//! path is therefore either written bare from a short list of characters or
//! quoted.
//!
//! The contract: the shell of the [`Target`] reads the text as exactly these
//! names, one word each, and runs nothing; the text holds no line end. A path
//! for which that cannot be done is refused. Some things no quoting reaches: a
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
    /// A shell inside this WSL distribution.
    Wsl {
        distro: String,
    },
    /// A program that is not a known shell.
    Plain,
}

/// Why paths cannot be turned into text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuoteError {
    NoPaths,
    EmptyPath,
    NotUnicode(PathBuf),
    /// A control character, which a paste would drop without a word.
    ControlCharacter(PathBuf),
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

/// A path inside a message, with control characters spelled out.
struct Shown<'a>(&'a Path);

impl fmt::Display for Shown<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char('\'')?;
        for c in self.0.to_string_lossy().chars() {
            if c.is_control() {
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
    // This covers CR and LF.
    if text.chars().any(char::is_control) {
        return Err(QuoteError::ControlCharacter(path.to_owned()));
    }
    let text = without_verbatim_prefix(text);
    if is_device_path(&text) {
        return Err(QuoteError::DevicePath(path.to_owned()));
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
        Target::Wsl { distro } => write_posix(out, &linux_path(path, &text, distro)?),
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
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    use super::*;

    fn wsl() -> Target {
        Target::Wsl {
            distro: "Ubuntu".to_owned(),
        }
    }

    fn all_targets() -> [Target; 5] {
        [
            Target::PowerShell,
            Target::Cmd,
            Target::Posix,
            wsl(),
            Target::Plain,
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

    #[test]
    fn a_path_that_is_not_unicode_is_refused() {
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
