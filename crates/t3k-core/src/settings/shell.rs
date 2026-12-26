//! Naming a shell: the built-in profiles, those of the settings, and which
//! command a name stands for.

use std::fmt;
use std::path::{Path, PathBuf};

use super::Settings;
use crate::ShellCommand;
use crate::json::{clean, json_string};

/// The longest name of a profile, and of a distribution after `wsl:`.
pub const MAX_PROFILE_NAME: usize = 64;

/// The built-in profiles without the `wsl:<distribution>` form.
const BUILT_IN: [&str; 4] = ["powershell", "pwsh", "cmd", "wsl"];

/// A shell as a file names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellRef {
    /// A profile of the settings, or a built-in one: `powershell`, `pwsh`,
    /// `cmd`, `wsl`, `wsl:<distribution>`.
    Profile(String),
    /// A program and its arguments, written out.
    Command(ShellCommand),
}

/// Why a [`ShellRef`] gives no command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    /// No profile has the name.
    Unknown { name: String, known: Vec<String> },
    /// What follows `wsl:` cannot be the name of a distribution.
    Distribution { name: String },
    /// A built-in profile whose program is not on this machine.
    NotFound { name: String, program: &'static str },
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let quoted = |name: &str| json_string(&clean(name, MAX_PROFILE_NAME));
        match self {
            Self::Unknown { name, known } => {
                let known: Vec<String> = known.iter().map(|n| clean(n, MAX_PROFILE_NAME)).collect();
                write!(
                    f,
                    "unknown shell profile {}; known: {}, wsl:<distribution>",
                    quoted(name),
                    known.join(", ")
                )
            }
            Self::Distribution { name } => write!(
                f,
                "shell profile {}: a distribution name is 1 to {MAX_PROFILE_NAME} letters, \
                 digits, '.', '_' or '-' and starts with a letter or a digit",
                quoted(name)
            ),
            Self::NotFound { name, program } => write!(
                f,
                "shell profile {}: {program} was not found on this machine",
                quoted(name)
            ),
        }
    }
}

impl std::error::Error for ResolveError {}

/// Whether `command` starts WSL: its program is `wsl`.
pub fn is_wsl(command: &ShellCommand) -> bool {
    has_stem(&command.program, "wsl")
}

/// Whether `command` starts the command prompt: its program is `cmd`.
pub fn is_cmd(command: &ShellCommand) -> bool {
    has_stem(&command.program, "cmd")
}

fn has_stem(program: &Path, name: &str) -> bool {
    program
        .file_stem()
        .is_some_and(|stem| stem.eq_ignore_ascii_case(name))
}

/// Why `name` cannot be the name of a profile of the settings.
pub(super) fn bad_profile_name(name: &str) -> Option<String> {
    if name.starts_with("wsl:") {
        return Some("names starting with \"wsl:\" are built in".to_owned());
    }
    let fits = !name.is_empty()
        && name.chars().count() <= MAX_PROFILE_NAME
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'));
    (!fits).then(|| {
        format!(
            "a profile name is 1 to {MAX_PROFILE_NAME} letters, digits, spaces, '_', '-' or '.'"
        )
    })
}

/// The name goes to `wsl.exe` as an argument, so it must not look like an
/// option of it.
fn is_distribution(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name.len() <= MAX_PROFILE_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The program file and the arguments of a built-in profile.
fn built_in(name: &str) -> Option<(&'static str, Vec<String>)> {
    let no_logo = || vec!["-NoLogo".to_owned()];
    match name {
        "powershell" => Some(("powershell.exe", no_logo())),
        "pwsh" => Some(("pwsh.exe", no_logo())),
        "cmd" => Some(("cmd.exe", Vec::new())),
        "wsl" => Some(("wsl.exe", Vec::new())),
        _ => {
            let distribution = name.strip_prefix("wsl:")?;
            is_distribution(distribution).then(|| {
                let args = vec!["-d".to_owned(), distribution.to_owned()];
                ("wsl.exe", args)
            })
        }
    }
}

impl Settings {
    /// The command of `shell`. `find` is asked for the full path of the program
    /// of a built-in profile: `powershell.exe`, `pwsh.exe`, `cmd.exe` or
    /// `wsl.exe`. A profile of the settings replaces a built-in one of its name.
    pub fn resolve(
        &self,
        shell: &ShellRef,
        find: impl FnOnce(&str) -> Option<PathBuf>,
    ) -> Result<ShellCommand, ResolveError> {
        let name = match shell {
            ShellRef::Command(command) => return Ok(command.clone()),
            ShellRef::Profile(name) => name,
        };
        if let Some(command) = self.profiles.get(name) {
            return Ok(command.clone());
        }
        let (program, args) = built_in(name).ok_or_else(|| self.unknown(name))?;
        let program = find(program).ok_or_else(|| ResolveError::NotFound {
            name: name.clone(),
            program,
        })?;
        Ok(ShellCommand { program, args })
    }

    /// Why `name` stands for no profile, if it does for none. Says nothing about
    /// the program being on the machine.
    pub fn check_profile(&self, name: &str) -> Result<(), ResolveError> {
        if self.profiles.contains_key(name) || built_in(name).is_some() {
            Ok(())
        } else {
            Err(self.unknown(name))
        }
    }

    /// Whether `shell` starts WSL; `None` is the shell of these settings.
    pub fn runs_wsl(&self, shell: Option<&ShellRef>) -> bool {
        self.program_of(shell)
            .is_some_and(|program| has_stem(program, "wsl"))
    }

    /// Whether `shell` starts the command prompt; `None` is the shell of these
    /// settings.
    pub fn runs_cmd(&self, shell: Option<&ShellRef>) -> bool {
        self.program_of(shell)
            .is_some_and(|program| has_stem(program, "cmd"))
    }

    /// The program of `shell`, or of the shell of these settings; of a built-in
    /// profile the file name only. `None` for the application's default shell,
    /// which is PowerShell, and for a name no profile has.
    fn program_of<'a>(&'a self, shell: Option<&'a ShellRef>) -> Option<&'a Path> {
        match shell.or(self.shell.as_ref())? {
            ShellRef::Command(command) => Some(&command.program),
            ShellRef::Profile(name) => match self.profiles.get(name) {
                Some(command) => Some(&command.program),
                None => built_in(name).map(|(program, _)| Path::new(program)),
            },
        }
    }

    fn unknown(&self, name: &str) -> ResolveError {
        if name.starts_with("wsl:") {
            return ResolveError::Distribution {
                name: name.to_owned(),
            };
        }
        let mut known: Vec<String> = BUILT_IN.iter().map(|&n| n.to_owned()).collect();
        let own = self.profiles.keys();
        known.extend(own.filter(|n| !BUILT_IN.contains(&n.as_str())).cloned());
        ResolveError::Unknown {
            name: name.to_owned(),
            known,
        }
    }
}
