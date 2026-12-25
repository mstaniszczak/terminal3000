//! Building the command line of a shell.
//!
//! `alacritty_terminal` calls `CreateProcessW` without an application name and
//! puts the program into the command line as it is. An unquoted path with
//! spaces, or a bare name, lets Windows start a different executable, so the
//! program must be a full path and is always quoted here.
//!
//! Arguments are quoted by the `CommandLineToArgvW` rules only. `cmd.exe` does
//! not follow them, which has two consequences:
//!
//! - Batch files are refused as the program. `CreateProcessW` runs them through
//!   `cmd.exe`, where a quoted argument can still start other commands.
//! - A `cmd.exe /c <command>` argument that contains quotes is not supported
//!   yet: `cmd.exe` does not read `\"` as an escaped quote. This is planned with
//!   the command line work in milestone M3.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

/// A shell to run: the full path of the executable and its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// Why a shell command cannot be turned into a command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellError {
    NotAbsolute(PathBuf),
    NotUnicode(PathBuf),
    /// A quote or a NUL in the program path.
    InvalidProgram(PathBuf),
    /// A `.bat` or `.cmd` file as the program.
    BatchFile(PathBuf),
    /// An argument holds a NUL, which would cut the command line short.
    InvalidArgument(usize),
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAbsolute(path) => {
                write!(f, "shell path '{}' is not a full path", path.display())
            }
            Self::NotUnicode(path) => {
                write!(f, "shell path '{}' is not valid Unicode", path.display())
            }
            Self::InvalidProgram(path) => write!(
                f,
                "shell path '{}' contains a quote or a NUL character",
                path.display()
            ),
            Self::BatchFile(path) => write!(
                f,
                "shell path '{}' is a batch file, which is not supported: Windows runs it \
                 through cmd.exe, where its arguments could start other commands",
                path.display()
            ),
            Self::InvalidArgument(index) => {
                write!(f, "shell argument {} contains a NUL character", index + 1)
            }
        }
    }
}

impl std::error::Error for ShellError {}

/// Whether `CreateProcessW` would run `program` through `cmd.exe`.
fn is_batch_file(program: &Path) -> bool {
    // Windows normalises the path before it looks at the extension, so that
    // `x.bat.`, `x.bat\.` and `x.bat\y\..` all name `x.bat`. This is the same
    // normalisation; it does not touch the file system.
    let normalised = std::path::absolute(program);
    let path = normalised.as_deref().unwrap_or(program);
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| {
            // Verbatim (`\\?\`) paths are not normalised above.
            let name = name.trim_end_matches(['.', ' ']).as_bytes();
            name.last_chunk::<4>().is_some_and(|extension| {
                extension.eq_ignore_ascii_case(b".bat") || extension.eq_ignore_ascii_case(b".cmd")
            })
        })
}

/// Quotes the program of a command line. The path must be absolute and must not
/// name a batch file.
pub fn quote_program(program: &Path) -> Result<String, ShellError> {
    if !program.is_absolute() {
        return Err(ShellError::NotAbsolute(program.to_owned()));
    }
    let Some(text) = program.to_str() else {
        return Err(ShellError::NotUnicode(program.to_owned()));
    };
    if text.contains(['"', '\0']) {
        return Err(ShellError::InvalidProgram(program.to_owned()));
    }
    if is_batch_file(program) {
        return Err(ShellError::BatchFile(program.to_owned()));
    }
    // Backslashes are not escapes in the first token, so the path is wrapped
    // as it is.
    Ok(format!("\"{text}\""))
}

/// Quotes one argument by the rules of the Microsoft C runtime
/// (`CommandLineToArgvW`).
pub fn quote_argument(arg: &str) -> String {
    let quote = arg.is_empty() || arg.contains([' ', '\t', '\n', '\x0b']);
    let mut out = String::with_capacity(arg.len() + 2);
    if quote {
        out.push('"');
    }
    let mut backslashes = 0;
    for c in arg.chars() {
        if c == '\\' {
            backslashes += 1;
        } else {
            if c == '"' {
                // 2n + 1 backslashes in front of a literal quote.
                out.extend(std::iter::repeat_n('\\', backslashes + 1));
            }
            backslashes = 0;
        }
        out.push(c);
    }
    if quote {
        // 2n backslashes in front of the closing quote.
        out.extend(std::iter::repeat_n('\\', backslashes));
        out.push('"');
    }
    out
}

impl ShellCommand {
    pub fn new<I>(program: impl Into<PathBuf>, args: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<String>,
    {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }

    /// The quoted program and the quoted arguments.
    pub(crate) fn quoted(&self) -> Result<(String, Vec<String>), ShellError> {
        let program = quote_program(&self.program)?;
        let mut args = Vec::with_capacity(self.args.len());
        for (index, arg) in self.args.iter().enumerate() {
            if arg.contains('\0') {
                return Err(ShellError::InvalidArgument(index));
            }
            args.push(quote_argument(arg));
        }
        Ok((program, args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_is_always_quoted() {
        assert_eq!(
            quote_program(Path::new(r"C:\Windows\System32\cmd.exe")),
            Ok(r#""C:\Windows\System32\cmd.exe""#.to_owned())
        );
        assert_eq!(
            quote_program(Path::new(r"C:\Program Files\shell dir\sh.exe")),
            Ok(r#""C:\Program Files\shell dir\sh.exe""#.to_owned())
        );
        assert_eq!(
            quote_program(Path::new(r"\\server\share\sh.exe")),
            Ok(r#""\\server\share\sh.exe""#.to_owned())
        );
    }

    #[test]
    fn program_must_be_a_full_path() {
        for path in [
            "powershell.exe",
            r".\cmd.exe",
            r"bin\sh.exe",
            r"\no\drive",
            "C:cmd.exe",
            "",
        ] {
            assert_eq!(
                quote_program(Path::new(path)),
                Err(ShellError::NotAbsolute(path.into())),
                "{path}"
            );
        }
    }

    #[test]
    fn program_with_a_quote_or_nul_is_rejected() {
        for path in ["C:\\a\" & calc \"\\sh.exe", "C:\\a\0b.exe"] {
            assert_eq!(
                quote_program(Path::new(path)),
                Err(ShellError::InvalidProgram(path.into()))
            );
        }
    }

    #[test]
    fn batch_file_as_the_program_is_rejected() {
        for path in [
            r"C:\t\x.bat",
            r"C:\t\x.cmd",
            r"C:\t\X.BAT",
            r"C:\t\x.CmD",
            r"C:\t\x.cmd.",
            r"C:\t\x.bat  ",
            r"C:\t\x.bat. .",
            r"C:\t\x.bat\",
            r"C:\t\x.bat\.",
            r"C:\t\x.bat\. ",
            r"C:\t\x.bat\y\..",
            r"C:/t/x.bat",
            r"C:\t\.cmd",
            r"\\server\share\x.bat",
            r"\\?\C:\t\x.cmd.",
        ] {
            assert_eq!(
                quote_program(Path::new(path)),
                Err(ShellError::BatchFile(path.into())),
                "{path:?}"
            );
        }
        let command = ShellCommand::new(r"C:\t\x.bat", ["x&echo,INJECTED"]);
        assert_eq!(
            command.quoted(),
            Err(ShellError::BatchFile(r"C:\t\x.bat".into()))
        );
    }

    #[test]
    fn names_that_only_resemble_a_batch_file_are_accepted() {
        for path in [
            r"C:\t\x.exe",
            r"C:\t\x.bat.exe",
            r"C:\t\x.batx",
            r"C:\t\xbat",
            r"C:\t\cmd",
            r"C:\x.cmd\sh.exe",
        ] {
            assert!(quote_program(Path::new(path)).is_ok(), "{path:?}");
        }
    }

    /// `cmd.exe` does not understand this output, see the module documentation.
    /// Change it on purpose only.
    #[test]
    fn quotes_in_a_cmd_command_are_escaped_the_c_runtime_way() {
        let command =
            ShellCommand::new(r"C:\Windows\System32\cmd.exe", ["/c", r#"type "a b.txt""#]);
        assert_eq!(
            command.quoted(),
            Ok((
                r#""C:\Windows\System32\cmd.exe""#.to_owned(),
                vec!["/c".to_owned(), r#""type \"a b.txt\"""#.to_owned()]
            ))
        );
    }

    #[test]
    fn arguments_follow_the_c_runtime_rules() {
        let cases = [
            ("abc", "abc"),
            ("", r#""""#),
            ("a b", r#""a b""#),
            ("a\tb", "\"a\tb\""),
            (r"a\b", r"a\b"),
            (r#"a"b"#, r#"a\"b"#),
            (r#"a\"b"#, r#"a\\\"b"#),
            (r#"a "b" c"#, r#""a \"b\" c""#),
            (r"C:\Program Files\", r#""C:\Program Files\\""#),
            (r"trailing\", r"trailing\"),
        ];
        for (input, expected) in cases {
            assert_eq!(quote_argument(input), expected, "{input:?}");
        }
    }

    #[test]
    fn nul_in_an_argument_is_rejected() {
        let command = ShellCommand::new(r"C:\sh.exe", ["ok", "bad\0"]);
        assert_eq!(command.quoted(), Err(ShellError::InvalidArgument(1)));
    }
}
