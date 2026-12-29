//! `hooks install` and `hooks uninstall`: the entries in the settings file of
//! Claude Code, on Windows or in a WSL distribution, that make it report to the
//! terminal. Without `--apply` only the change is shown. `uninstall` takes out
//! the hooks of every copy of the program, or with `--this-program` those of
//! the running one alone. What the change is, is in
//! [`t3k_core::claude_settings`].

mod files;
mod wsl;

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use t3k_core::claude_settings::{
    CONFIG_DIR_VARIABLE, Operation, backup_suffix, change, diff_cut, windows_file,
};

use super::control::{self, EXIT_DONE, EXIT_REFUSED};
use super::{ParseError, Seen, invalid, option_path, value};
use crate::branding::EXE_NAME;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Install,
    Uninstall,
}

/// Which file is worked on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// On Windows; without a file the one Claude Code reads.
    Windows { file: Option<PathBuf> },
    /// In a WSL distribution; the file is a full Linux path.
    Wsl {
        distro: String,
        file: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub action: Action,
    pub target: Target,
    pub apply: bool,
    /// Uninstall only the hooks that run this very program, not another copy.
    pub this_program: bool,
}

/// What follows `hooks`.
pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Options, ParseError> {
    let action = match args.next() {
        None => return Err(invalid("'hooks' needs a command: install or uninstall")),
        Some(word) if word == "install" => Action::Install,
        Some(word) if word == "uninstall" => Action::Uninstall,
        Some(word) => return Err(ParseError::Unknown(word)),
    };
    let mut seen = Seen::default();
    let (mut distro, mut file, mut apply) = (None, None, false);
    let mut this_program = false;
    while let Some(argument) = args.next() {
        let Some(flag) = argument.to_str() else {
            return Err(ParseError::Unknown(argument));
        };
        seen.once(flag)?;
        match flag {
            "--wsl" => {
                let name = value(flag, args.next())?;
                // `wsl.exe` would take it for an option of its own.
                if name.is_empty() || name.starts_with('-') {
                    return Err(invalid(format!(
                        "--wsl needs the name of a distribution, got '{name}'"
                    )));
                }
                distro = Some(name);
            }
            "--file" => file = Some(option_path(flag, args.next())?),
            "--apply" => apply = true,
            "--this-program" => this_program = true,
            _ => return Err(ParseError::Unknown(argument)),
        }
    }
    if this_program && action == Action::Install {
        return Err(invalid("--this-program only applies to uninstall"));
    }
    let target = match distro {
        None => Target::Windows { file },
        Some(distro) => {
            let file = file
                .map(|file| match file.to_str() {
                    // A line end at the end of a path would be lost in the
                    // script that reads it.
                    Some(path) if path.starts_with('/') && !path.contains(char::is_control) => {
                        Ok(path.to_owned())
                    }
                    _ => Err(invalid(format!(
                        "--file with --wsl is a full Linux path, from '/', without control \
                         characters, got '{}'",
                        file.to_string_lossy().replace(char::is_control, "?")
                    ))),
                })
                .transpose()?;
            Target::Wsl { distro, file }
        }
    };
    Ok(Options {
        action,
        target,
        apply,
        this_program,
    })
}

/// The settings file of one run.
enum Place {
    Windows(PathBuf),
    Wsl { distro: wsl::Distro, file: String },
}

impl Place {
    fn of(target: &Target) -> Result<Self, String> {
        match target {
            Target::Windows { file: Some(file) } => std::path::absolute(file)
                .map(Self::Windows)
                .map_err(|e| format!("{}: is not a file name: {e}", file.display())),
            Target::Windows { file: None } => windows_file(
                std::env::var_os(CONFIG_DIR_VARIABLE).as_deref(),
                std::env::var_os("USERPROFILE").as_deref(),
            )
            .map(Self::Windows),
            Target::Wsl { distro, file } => {
                let distro = wsl::Distro::new(distro)?;
                let file = match file {
                    Some(file) => file.clone(),
                    None => distro.settings_file()?,
                };
                Ok(Self::Wsl { distro, file })
            }
        }
    }

    /// How the file is named to the user.
    fn shown(&self) -> String {
        match self {
            Self::Windows(path) => path.display().to_string(),
            Self::Wsl { distro, file } => {
                format!("{file} in the WSL distribution {}", distro.name())
            }
        }
    }

    /// The command of a hook: this program, as the file's side reaches it.
    fn command_of(&self, program: &Path) -> Result<String, String> {
        let program = plain(program)?;
        match self {
            Self::Windows(_) => Ok(program),
            Self::Wsl { distro, .. } => distro.linux_path(&program),
        }
    }

    /// The content of the file, or `None` if there is none.
    fn read(&self) -> Result<Option<Vec<u8>>, String> {
        match self {
            Self::Windows(path) => files::read(path),
            Self::Wsl { distro, file } => distro.read(file),
        }
    }

    /// Replaces the content `before` of the file with `after`, keeping a backup
    /// of what was there. Nothing is written if the file does not hold
    /// `before` any more.
    fn write(&self, before: Option<&[u8]>, after: &str) -> Result<Written, WriteError> {
        // A clock before 1970 only makes the name of the backup odd.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let suffix = backup_suffix(now.as_secs());
        match self {
            Self::Windows(path) => files::write(path, before, after, &suffix, &mut files::Real),
            Self::Wsl { distro, file } => distro.write(file, before, after.as_bytes(), &suffix),
        }
    }
}

/// What a writing left behind.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// The name of the backup of what was there.
    pub backup: Option<String>,
    /// The backup holds something else than what was read: another program
    /// wrote at the last moment.
    pub displaced: bool,
}

/// Why a new content did not get into its file.
#[derive(Debug, PartialEq, Eq)]
pub enum WriteError {
    /// The file is not what was read any more.
    Changed,
    /// The reason, as a whole message.
    Failed(String),
}

/// `path` without the prefix of a verbatim path on a drive.
fn without_verbatim(path: &str) -> &str {
    path.strip_prefix(r"\\?\")
        .filter(|rest| rest.get(1..3) == Some(r":\"))
        .unwrap_or(path)
}

/// The path of this program as text.
fn plain(path: &Path) -> Result<String, String> {
    let text = path.to_str().ok_or_else(|| {
        format!(
            "the path of this program is not valid Unicode: {}",
            path.display()
        )
    })?;
    Ok(without_verbatim(text).to_owned())
}

/// Writes a line, or a text that ends its lines itself, to standard output.
fn say(text: &str) {
    let mut out = io::stdout().lock();
    let end = if text.ends_with('\n') { "" } else { "\n" };
    // Whoever reads the output is gone; the work goes on as asked.
    let _ = write!(out, "{text}{end}").and_then(|()| out.flush());
}

/// The names under which the program that is running is recognised in a hook.
fn program_names(program: Option<&Path>) -> Vec<String> {
    let mut names = vec![format!("{EXE_NAME}.exe")];
    // A copy under another name writes that name.
    let own = program.and_then(Path::file_name).and_then(|n| n.to_str());
    if let Some(own) = own
        && !names[0].eq_ignore_ascii_case(own)
    {
        names.push(own.to_owned());
    }
    names
}

fn execute(options: &Options) -> Result<(), String> {
    let place = Place::of(&options.target)?;
    let shown = place.shown();
    let program = std::env::current_exe();
    let names = program_names(program.as_deref().ok());
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    // Read first: that the file cannot be reached is the plainest thing to say.
    let before = place.read()?;
    let command;
    let own_command = || {
        let program = program.map_err(|e| format!("cannot find this program: {e}"))?;
        place.command_of(&program)
    };
    let operation = match options.action {
        Action::Install => {
            command = own_command()?;
            Operation::Install { command: &command }
        }
        Action::Uninstall if options.this_program => {
            command = own_command()?;
            Operation::UninstallOf { command: &command }
        }
        Action::Uninstall => Operation::Uninstall,
    };

    let change = change(before.as_deref(), operation, &names)
        .map_err(|refusal| format!("{shown}: {refusal}"))?;
    if change.hooks_off {
        control::print_failure(
            "warning: hooks are switched off in this file (\"disableAllHooks\" is true)",
        );
    }
    let Some(after) = change.after else {
        say(&match (&before, options.action) {
            (None, _) => format!("Nothing to change: {shown} does not exist."),
            (Some(_), Action::Install) => {
                format!("Nothing to change in {shown}: the hooks are there already.")
            }
            (Some(_), Action::Uninstall) => {
                format!("Nothing to change in {shown}: it holds no hooks of this program.")
            }
        });
        return Ok(());
    };
    say(&match (&before, options.apply) {
        (Some(_), _) => format!("Changes to {shown}:"),
        (None, false) => format!("{shown} does not exist and would be created:"),
        (None, true) => format!("{shown} does not exist and is created:"),
    });
    let old = before
        .as_deref()
        .map(String::from_utf8_lossy)
        .unwrap_or_default();
    let (changes, cut) = diff_cut(&old, &after);
    say(&changes);
    if cut {
        say("A long line is shown in part: more of it changes than is shown.");
    }
    if !options.apply {
        say("Nothing was written. Run the command again with --apply to make these changes.");
        return Ok(());
    }
    // Claude Code writes the file as well, and the new content is made of what
    // was read. The writing looks again at the last moment.
    let changed = || {
        format!(
            "{shown}: changed while it was worked on, so nothing was written; run the command again"
        )
    };
    if place.read()? != before {
        return Err(changed());
    }
    let written = place
        .write(before.as_deref(), &after)
        .map_err(|error| match error {
            WriteError::Changed => changed(),
            WriteError::Failed(why) => why,
        })?;
    if let Some(backup) = &written.backup {
        say(&format!("Backup of the file as it was: {backup}"));
    }
    if written.displaced {
        control::print_failure(
            "warning: the file was changed just before it was replaced; that change is not in \
             the new file but in the backup",
        );
    }
    say("Done.");
    Ok(())
}

/// Carries the command out. Returns the exit code.
pub fn run(options: Options) -> u8 {
    match execute(&options) {
        Ok(()) => EXIT_DONE,
        Err(message) => {
            control::print_failure(&message);
            EXIT_REFUSED
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(args: &[&str]) -> Result<Options, ParseError> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn hooks_are_installed_and_uninstalled_where_asked() {
        assert_eq!(
            parsed(&["install"]),
            Ok(Options {
                action: Action::Install,
                target: Target::Windows { file: None },
                apply: false,
                this_program: false,
            })
        );
        assert_eq!(
            parsed(&["uninstall", "--apply", "--file", "a b.json"]),
            Ok(Options {
                action: Action::Uninstall,
                target: Target::Windows {
                    file: Some(PathBuf::from("a b.json"))
                },
                apply: true,
                this_program: false,
            })
        );
        for (args, file) in [
            (&["install", "--wsl", "Ubuntu"][..], None),
            (
                &["install", "--file", "/tmp/a b.json", "--wsl", "Ubuntu"],
                Some("/tmp/a b.json"),
            ),
        ] {
            let target = Target::Wsl {
                distro: "Ubuntu".to_owned(),
                file: file.map(str::to_owned),
            };
            assert_eq!(parsed(args).expect("valid").target, target, "{args:?}");
        }
    }

    #[test]
    fn only_the_hooks_of_this_program_can_be_asked_for() {
        let file = || Some(PathBuf::from("a.json"));
        for (args, target, apply) in [
            (
                &["uninstall", "--this-program"][..],
                Target::Windows { file: None },
                false,
            ),
            (
                &["uninstall", "--apply", "--this-program", "--file", "a.json"],
                Target::Windows { file: file() },
                true,
            ),
            (
                &["uninstall", "--file", "a.json", "--this-program"],
                Target::Windows { file: file() },
                false,
            ),
            (
                &["uninstall", "--this-program", "--wsl", "Ubuntu", "--apply"],
                Target::Wsl {
                    distro: "Ubuntu".to_owned(),
                    file: None,
                },
                true,
            ),
            (
                &[
                    "uninstall",
                    "--wsl",
                    "Ubuntu",
                    "--file",
                    "/a.json",
                    "--this-program",
                ],
                Target::Wsl {
                    distro: "Ubuntu".to_owned(),
                    file: Some("/a.json".to_owned()),
                },
                false,
            ),
        ] {
            let wanted = Options {
                action: Action::Uninstall,
                target,
                apply,
                this_program: true,
            };
            assert_eq!(parsed(args), Ok(wanted), "{args:?}");
        }
    }

    #[test]
    fn what_does_not_make_sense_is_refused() {
        for (args, why) in [
            (&[][..], "'hooks' needs a command: install or uninstall"),
            (&["remove"], "unknown argument 'remove'"),
            (&["install", "now"], "unknown argument 'now'"),
            (&["install", "--force"], "unknown argument '--force'"),
            (
                &["install", "--apply", "--apply"],
                "--apply given more than once",
            ),
            (
                &["install", "--this-program"],
                "--this-program only applies to uninstall",
            ),
            (
                &["install", "--this-program", "--apply"],
                "--this-program only applies to uninstall",
            ),
            (
                &["uninstall", "--this-program", "--this-program"],
                "--this-program given more than once",
            ),
            (&["install", "--wsl"], "--wsl needs a value"),
            (
                &["install", "--wsl", "--apply"],
                "--wsl needs the name of a distribution, got '--apply'",
            ),
            (
                &["install", "--wsl", ""],
                "--wsl needs the name of a distribution, got ''",
            ),
            (&["install", "--file"], "--file needs a path"),
            (
                &["install", "--file", "--apply"],
                "--file needs a path, got '--apply'",
            ),
            (
                &["install", "--wsl", "U", "--file", "settings.json"],
                "--file with --wsl is a full Linux path, from '/', without control characters, got 'settings.json'",
            ),
            (
                &["install", "--wsl", "U", "--file", r"C:\a.json"],
                r"--file with --wsl is a full Linux path, from '/', without control characters, got 'C:\a.json'",
            ),
            (
                &["install", "--wsl", "U", "--file", "/a\nb"],
                "--file with --wsl is a full Linux path, from '/', without control characters, got '/a?b'",
            ),
            (
                &["install", "--wsl", "U", "--file", "/a.json\n"],
                "--file with --wsl is a full Linux path, from '/', without control characters, got '/a.json?'",
            ),
        ] {
            let refused = parsed(args).map_err(|e| e.to_string());
            assert_eq!(refused, Err(why.to_owned()), "{args:?}");
        }
    }

    #[test]
    fn the_program_is_named_in_a_hook_without_a_verbatim_prefix() {
        for (path, text) in [
            (r"C:\a b\t3k.exe", r"C:\a b\t3k.exe"),
            (r"\\?\C:\a\t3k.exe", r"C:\a\t3k.exe"),
            (r"\\?\UNC\host\a\t3k.exe", r"\\?\UNC\host\a\t3k.exe"),
            (r"\\host\a\t3k.exe", r"\\host\a\t3k.exe"),
        ] {
            assert_eq!(plain(Path::new(path)), Ok(text.to_owned()));
        }
    }

    #[test]
    fn a_renamed_copy_of_the_program_knows_its_own_hooks_too() {
        let usual = format!("{EXE_NAME}.exe");
        let upper = usual.to_uppercase();
        for own in [None, Some(usual.as_str()), Some(upper.as_str())] {
            let program = own.map(Path::new);
            assert_eq!(program_names(program), [usual.as_str()]);
        }
        assert_eq!(
            program_names(Some(Path::new(r"C:\x\other.exe"))),
            [usual.as_str(), "other.exe"]
        );
    }
}
