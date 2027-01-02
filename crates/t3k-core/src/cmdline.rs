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
//!   yet: `cmd.exe` does not read `\"` as an escaped quote.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

#[cfg(any(windows, test))]
use crate::integration::{self, Kind};

/// The options of `wsl.exe` that stand before the command it runs: where each
/// one is, its name and, if it takes one and it is there, its value. Ends at
/// `-e`, `--exec`, `--` and at any other word that is not one of these.
pub(crate) fn wsl_options(args: &[String]) -> impl Iterator<Item = (usize, &str, Option<&String>)> {
    let mut next = 0;
    std::iter::from_fn(move || {
        let index = next;
        let name = args.get(index)?.as_str();
        let takes_value = match name {
            "~" | "--system" => false,
            "--cd" | "-d" | "--distribution" | "--distribution-id" | "-u" | "--user"
            | "--shell-type" => true,
            _ => return None,
        };
        let value = if takes_value {
            args.get(index + 1)
        } else {
            None
        };
        next = index + 1 + usize::from(value.is_some());
        Some((index, name, value))
    })
}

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
    quote_when(
        arg,
        arg.is_empty() || arg.contains([' ', '\t', '\n', '\x0b']),
    )
}

/// [`quote_argument`] with the decision about the surrounding quotes made.
fn quote_when(arg: &str, quote: bool) -> String {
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
    #[cfg(any(windows, test))]
    pub(crate) fn quoted(&self) -> Result<(String, Vec<String>), ShellError> {
        let program = quote_program(&self.program)?;
        // `wsl.exe` parses its command line itself. The directory is quoted for
        // any white space, so that nothing rests on where it splits.
        // A `--cd` of the command that runs inside is not one of them.
        let cd_value = (integration::kind(self) == Some(Kind::Wsl))
            .then(|| wsl_options(&self.args).find(|(_, name, _)| *name == "--cd"))
            .flatten()
            .map(|(option, ..)| option + 1);
        let mut args = Vec::with_capacity(self.args.len());
        for (index, arg) in self.args.iter().enumerate() {
            if arg.contains('\0') {
                return Err(ShellError::InvalidArgument(index));
            }
            args.push(
                if cd_value == Some(index) && arg.contains(char::is_whitespace) {
                    quote_when(arg, true)
                } else {
                    quote_argument(arg)
                },
            );
        }
        Ok((program, args))
    }

    /// The program and the arguments as a Unix pseudoterminal is given them: as
    /// they are, because they are not joined into a command line there.
    #[cfg(any(not(windows), test))]
    pub(crate) fn raw(&self) -> Result<(String, Vec<String>), ShellError> {
        if !self.program.is_absolute() {
            return Err(ShellError::NotAbsolute(self.program.clone()));
        }
        let Some(program) = self.program.to_str() else {
            return Err(ShellError::NotUnicode(self.program.clone()));
        };
        if program.contains('\0') {
            return Err(ShellError::InvalidProgram(self.program.clone()));
        }
        if let Some(index) = self.args.iter().position(|arg| arg.contains('\0')) {
            return Err(ShellError::InvalidArgument(index));
        }
        Ok((program.to_owned(), self.args.clone()))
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
    fn the_directory_of_wsl_is_quoted_for_any_white_space() {
        const WSL: &str = r"C:\Windows\System32\wsl.exe";
        for space in [
            '\u{a0}', '\u{1680}', '\u{2003}', '\u{2028}', '\u{202f}', '\u{3000}',
        ] {
            let value = format!("/tmp/a{space}b");
            let args = ["-d", value.as_str(), "--cd", value.as_str(), value.as_str()];
            let quoted = format!("\"{value}\"");
            let (_, written) = ShellCommand::new(WSL, args).quoted().expect("quoted");
            assert_eq!(
                written,
                [
                    "-d",
                    value.as_str(),
                    "--cd",
                    quoted.as_str(),
                    value.as_str()
                ]
            );
            // Every other program gets what the general rule gives.
            for program in [
                r"C:\sh.exe",
                r"C:\Windows\System32\cmd.exe",
                r"C:\Program Files\PowerShell\7\pwsh.exe",
            ] {
                let (_, written) = ShellCommand::new(program, args).quoted().expect("quoted");
                assert_eq!(written, args.map(quote_argument), "{program}");
                assert_eq!(written, args, "{program}");
            }
        }
    }

    #[test]
    fn only_a_cd_of_wsl_itself_is_quoted_for_it() {
        const WSL: &str = r"C:\Windows\System32\wsl.exe";
        let value = "~/a\u{a0}b";
        for command in [
            &["--", "tool"][..],
            &["-e", "tool"],
            &["--exec", "tool"],
            &["tool"],
            &["-d", "Ubuntu", "tool"],
        ] {
            let mut args = command.to_vec();
            args.extend(["--cd", value]);
            let (_, written) = ShellCommand::new(WSL, args.clone())
                .quoted()
                .expect("quoted");
            assert_eq!(written, args, "{command:?}");
        }
        for options in [
            &["-d", "Ubuntu"][..],
            &["~", "--system"],
            &["-u", "me", "--shell-type", "login"],
        ] {
            let mut args = options.to_vec();
            args.extend(["--cd", value, "--", "tool", "--cd", value]);
            let (_, written) = ShellCommand::new(WSL, args.clone())
                .quoted()
                .expect("quoted");
            let mut expected: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
            expected[options.len() + 1] = format!("\"{value}\"");
            assert_eq!(written, expected, "{options:?}");
        }
    }

    #[test]
    fn a_unix_pseudoterminal_gets_the_words_as_they_are() {
        // A full path is what the system running the test takes for one.
        let program = if cfg!(windows) {
            r"C:\a dir\sh"
        } else {
            "/a dir/sh"
        };
        let args = ["-c", r#"echo "a b" \"#, ""];
        assert_eq!(
            ShellCommand::new(program, args).raw(),
            Ok((program.to_owned(), args.map(str::to_owned).to_vec()))
        );
        assert_eq!(
            ShellCommand::new("sh", args).raw(),
            Err(ShellError::NotAbsolute("sh".into()))
        );
        let cut = format!("{program}\0x");
        assert_eq!(
            ShellCommand::new(&cut, args).raw(),
            Err(ShellError::InvalidProgram(cut.clone().into()))
        );
        assert_eq!(
            ShellCommand::new(program, ["ok", "bad\0"]).raw(),
            Err(ShellError::InvalidArgument(1))
        );
    }

    #[test]
    fn nul_in_an_argument_is_rejected() {
        let command = ShellCommand::new(r"C:\sh.exe", ["ok", "bad\0"]);
        assert_eq!(command.quoted(), Err(ShellError::InvalidArgument(1)));
    }
}
