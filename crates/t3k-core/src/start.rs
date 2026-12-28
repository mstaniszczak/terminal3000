//! The directory a shell starts in, and how each shell is brought there.
//!
//! Nothing here touches the file system: [`place`] says what is to be done and
//! what has to be looked at before, and the pane does both on its own thread
//! when it is launched.
//!
//! - **wsl.exe** is told with `--cd`, and with `-d` when the directory is in a
//!   distribution and the command names none. A `--cd` or `~` of the command is
//!   replaced. It does not get the directory as its process directory.
//!   A folder written as inside WSL, `~` or a path from `/`, names no
//!   distribution and can be told to `wsl.exe` only, see [`place_linux`].
//! - Every other program gets it as its process directory, a directory inside
//!   WSL in its `\\wsl.localhost` form. A `-WorkingDirectory` of the command of
//!   `pwsh`, which would win over that, is removed.
//! - **cmd** cannot be in a network directory, so it cannot start inside WSL.
//!   Told to, it says so and goes on in the Windows directory, hence a refusal.
//! - Windows starts neither a process nor `wsl.exe --cd` in a path on a drive
//!   of more than [`MAX_DIRECTORY_UNITS`] units.
//!
//! `wsl.exe` does not split its command line as the C runtime does: a backslash
//! is never an escape and `\"` is not a quote. What [`crate::quote_argument`]
//! writes is read back as it was only for a value without a `"` and, when it
//! has to be quoted, without a backslash at its end. Both are seen to here.
//! The value of `--cd` is also quoted if it holds any white space of Unicode,
//! so that nothing rests on which of them `wsl.exe` splits at.
//!
//! The pane applies the placement at launch, after whatever the caller did to
//! the command, such as [`crate::integration::launch`]. The order of the two
//! does not change the result: the hook looks at the arguments of the user, and
//! the ones added here are among those it accepts.

use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf, Prefix};

use crate::ShellCommand;
use crate::cmdline::wsl_options;
use crate::directory::{Directory, is_distro, is_wsl_server};
use crate::integration::{self, Kind};

/// The longest directory a process can be started in, in UTF-16 units and
/// without a separator at its end.
const MAX_DIRECTORY_UNITS: usize = 258;

/// Where the shell of a pane starts.
///
/// A directory is looked at before the start, on the pane thread. Looking goes
/// wherever Windows goes: a mapped drive letter, `/mnt/<letter>` of a mapped
/// drive included, is looked at like a local folder, and a local link to a
/// network target is followed. Either can take long if the server is away.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum StartDirectory {
    /// In the directory the application itself runs in.
    #[default]
    Inherit,
    /// There if that can be done, otherwise as [`StartDirectory::Inherit`],
    /// and the user is told why in [`crate::Signals::notice`]. A network or
    /// device path outside WSL is never used, because looking at it can block
    /// for a long time.
    ///
    /// For every program but `wsl.exe` the directory has to be one, and a
    /// start that fails in it is tried once more without it.
    ///
    /// For `wsl.exe` less is certain. A Windows folder, and a folder under
    /// `/mnt/<letter>`, has to be one on that drive. Any other folder of a
    /// distribution is looked at name by name, and only these count against it:
    /// a name that is surely absent, a file in place of a folder, and a
    /// distribution that does not exist. The rest is left to `wsl.exe`: a
    /// symbolic link and what lies behind it, what cannot be read, a name that
    /// Windows cannot hold, a folder that may not be entered, and `/` itself,
    /// which is not looked at. Then nothing falls back and there is no notice.
    /// If the folder cannot be entered, `wsl.exe` prints its own error line in
    /// the pane and the shell is in `/`; if the distribution does not exist,
    /// it says so and ends.
    Preferred(Directory),
    /// There, or the pane is dead. A network or device path outside WSL is not
    /// looked at and is left to the start of the process.
    ///
    /// With `wsl.exe`, a folder that is told to it as one inside WSL, `--cd`
    /// with a path from `/`, is also asked for in the distribution, as the user
    /// of the command, once Windows has nothing against it. What Windows sees
    /// is not enough to know that `--cd` will succeed: it knows nothing of a
    /// `-u`, sees a folder that may not be entered as a folder, does not follow
    /// a Linux link, and for `/mnt/<letter>` looks at the drive and not at what
    /// the distribution has mounted. So each such folder is asked for, except
    /// `/`, where a shell that cannot enter its folder ends up anyway. A folder
    /// told as a Windows path is not asked for, so a drive that the
    /// distribution cannot reach is not noticed here.
    Required(Directory),
    /// In a folder written as inside WSL, `~` alone or a path from `/`, of the
    /// distribution that the `wsl.exe` of the command starts, see
    /// [`place_linux`]. There, or the pane is dead: a command that cannot be
    /// told such a folder is not started, and a path from `/` is asked for in
    /// the distribution before the shell is started. A folder that is not
    /// there or cannot be entered, and a question that gets no answer, stop the
    /// start. `~` is taken to be there.
    Linux(String),
    /// Like [`StartDirectory::Linux`], for a folder that is only followed, such
    /// as that of the pane a split is made from. It is not asked for: nothing
    /// was typed to be run there, and the question costs a process, which
    /// would delay every such pane. If it is gone, `wsl.exe` prints its own
    /// error line in the pane and the shell is in `/`.
    PreferredLinux(String),
}

impl StartDirectory {
    /// The Windows path `path`, and nowhere else.
    pub fn required(path: impl Into<PathBuf>) -> Self {
        Self::Required(Directory::Windows(path.into()))
    }
}

/// How a shell is started in a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placement {
    /// The command, with the arguments that name the directory if it takes any.
    pub shell: ShellCommand,
    /// The directory of the process; `None` for that of the application.
    pub process_directory: Option<PathBuf>,
    /// What has to be there for the start to make sense.
    pub check: Check,
}

/// What to look at before a shell is started in a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// A directory that Windows can look at.
    Folder(PathBuf),
    /// A directory inside a distribution that only `wsl.exe` is told about.
    Linux { distro: String, path: String },
    /// A network or device path, which must not be looked at.
    Network,
}

/// Why a shell cannot be told to start in a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// cmd and a directory inside WSL.
    CommandPrompt,
    /// cmd and a network path.
    CommandPromptNetwork,
    /// `wsl.exe` and a network path that is not one of WSL.
    WslNetwork,
    /// A device or volume path, where only a path on a drive will do.
    NotOnADrive,
    /// Longer than [`MAX_DIRECTORY_UNITS`].
    TooLong,
    /// The command starts another distribution than the one of the directory.
    OtherDistribution { folder: String, command: String },
    /// The command names its distribution in a way that cannot be compared.
    UnknownDistribution,
    /// The path holds something that would not arrive as it is written.
    UnsafePath,
    /// `wsl.exe` takes full paths only.
    NotFullPath,
    /// A name inside WSL that no Windows path can hold.
    NotForWindows,
    /// A folder written as inside WSL, and a program other than `wsl.exe`.
    NotWsl,
}

impl Refusal {
    /// The sentence for the user about the directory shown as `folder`.
    pub fn message(&self, folder: &str) -> String {
        let mut text = String::new();
        // Writing into a `String` cannot fail.
        let _ = match self {
            Self::CommandPrompt => {
                write!(text, "Command Prompt cannot start in a folder inside WSL")
            }
            Self::CommandPromptNetwork => {
                write!(text, "Command Prompt cannot start in a network folder")
            }
            Self::WslNetwork => write!(
                text,
                "the folder {folder} is on the network, and wsl.exe cannot start there"
            ),
            Self::NotOnADrive => write!(text, "the folder {folder} is not a path on a drive"),
            Self::TooLong => write!(
                text,
                "the folder {folder} has a path that is too long to start in"
            ),
            Self::OtherDistribution {
                folder: own,
                command,
            } => write!(
                text,
                "the folder {folder} is in the WSL distribution {own}, and this shell starts \
                 {command}"
            ),
            Self::UnknownDistribution => write!(
                text,
                "the folder {folder} is inside WSL, and it cannot be told whether this shell \
                 starts that distribution"
            ),
            Self::UnsafePath => write!(
                text,
                "the folder {folder} has a character in its path that cannot be passed to the \
                 shell"
            ),
            Self::NotFullPath => write!(text, "the folder {folder} is not a full path"),
            Self::NotForWindows => {
                write!(text, "the folder {folder} cannot be opened from Windows")
            }
            Self::NotWsl => write!(
                text,
                "the folder {folder} is written as inside WSL, and this shell is not wsl.exe"
            ),
        };
        text
    }
}

/// The folder that a placed command tells `wsl.exe` as one inside WSL: a value
/// of `--cd` from `/`. None for any other program, and for a folder of Windows.
pub(crate) fn told_linux_folder(shell: &ShellCommand) -> Option<&str> {
    if integration::kind(shell) != Some(Kind::Wsl) {
        return None;
    }
    wsl_options(&shell.args)
        .find(|(_, name, _)| *name == "--cd")
        .and_then(|(_, _, value)| value)
        .map(String::as_str)
        .filter(|folder| folder.starts_with('/'))
}

/// How `shell` is to be started in `directory`.
pub fn place(shell: &ShellCommand, directory: &Directory) -> Result<Placement, Refusal> {
    let directory = normalised(directory);
    match integration::kind(shell) {
        Some(Kind::Wsl) => place_wsl(shell, &directory),
        kind => {
            let path = process_directory(kind, &directory)?;
            let mut shell = shell.clone();
            if kind == Some(Kind::Pwsh) {
                shell.args = without_working_directory(&shell.args);
            }
            Ok(Placement {
                shell,
                check: check_of(&path),
                process_directory: Some(path),
            })
        }
    }
}

/// How `wsl.exe` is to be started in `folder`, written as inside WSL: `~`
/// alone or a full path from `/`. The folder is passed with `--cd` in place of
/// a `--cd` or `~` of the command. It is in the distribution that the command
/// starts: a `-d` of it stays, and none is added.
///
/// Checked here is what the text and the command tell: that the program is
/// `wsl.exe`, the form of the folder, and that it arrives as written (no quote,
/// no control character, no backslash).
///
/// Not checked here: whether the folder exists and can be entered. `wsl.exe`
/// would print an error of its own in the pane and start the shell in `/`, so
/// for [`StartDirectory::Linux`] the pane asks the distribution before it
/// starts the shell.
pub fn place_linux(shell: &ShellCommand, folder: &str) -> Result<ShellCommand, Refusal> {
    if integration::kind(shell) != Some(Kind::Wsl) {
        return Err(Refusal::NotWsl);
    }
    if folder != "~" && !is_linux_path(folder) {
        return Err(if folder.starts_with('/') {
            Refusal::UnsafePath
        } else {
            Refusal::NotFullPath
        });
    }
    let (kept, _) = without_directory(&shell.args);
    let mut args = Vec::with_capacity(kept.len() + 2);
    // First among the options, where its value is quoted for any white space.
    args.extend(["--cd".to_owned(), folder.to_owned()]);
    args.extend(kept);
    Ok(ShellCommand {
        program: shell.program.clone(),
        args,
    })
}

/// Whether the command says itself where its shell starts: with `--cd` or `~`
/// among the options of `wsl.exe`, or `-WorkingDirectory` among the switches
/// of `pwsh`. [`place`] takes that away for the directory it is given.
pub fn names_directory(shell: &ShellCommand) -> bool {
    let args = &shell.args;
    match integration::kind(shell) {
        Some(Kind::Wsl) => without_directory(args).0.len() != args.len(),
        Some(Kind::Pwsh) => without_working_directory(args).len() != args.len(),
        _ => false,
    }
}

/// The WSL distribution that the options of a `wsl.exe` command name; `None`
/// for any other program, for the default distribution and for one that is named
/// in another way.
pub fn named_distribution(shell: &ShellCommand) -> Option<&str> {
    if integration::kind(shell) != Some(Kind::Wsl) {
        return None;
    }
    match without_directory(&shell.args).1 {
        Named::Name(name) => Some(name),
        Named::Default | Named::Unknown => None,
    }
}

/// Whether `shell` is a `wsl.exe` that leaves the distribution to the default,
/// so that only what runs inside knows which one it is.
pub fn starts_default_distribution(shell: &ShellCommand) -> bool {
    integration::kind(shell) == Some(Kind::Wsl)
        && matches!(without_directory(&shell.args).1, Named::Default)
}

/// Whether giving `shell` a folder of the distribution `distro` leaves it to
/// start what its command says: true for every program but `wsl.exe`, and for a
/// `wsl.exe` that names `distro` itself. For any other `wsl.exe`, [`place`]
/// would add the distribution or refuse the folder.
pub fn keeps_distribution(shell: &ShellCommand, distro: &str) -> bool {
    integration::kind(shell) != Some(Kind::Wsl)
        || named_distribution(shell).is_some_and(|name| name.eq_ignore_ascii_case(distro))
}

/// The process directory of a program other than `wsl.exe`.
fn process_directory(kind: Option<Kind>, directory: &Directory) -> Result<PathBuf, Refusal> {
    let is_cmd = kind == Some(Kind::Cmd);
    let path = match directory {
        Directory::Windows(path) => {
            if is_cmd {
                match begins(path) {
                    Begins::Server { .. } => return Err(Refusal::CommandPromptNetwork),
                    Begins::Device => return Err(Refusal::NotOnADrive),
                    Begins::Drive | Begins::VerbatimDrive | Begins::Relative => {}
                }
            }
            path.clone()
        }
        Directory::Wsl { distro, .. } => {
            if !is_distro(distro) {
                return Err(Refusal::UnsafePath);
            }
            let path = directory.to_windows().ok_or(Refusal::NotForWindows)?;
            // A mounted drive of Windows is a path on that drive.
            if is_cmd && !is_on_a_drive(&path) {
                return Err(Refusal::CommandPrompt);
            }
            path
        }
    };
    // A NUL would cut the path short.
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(Refusal::UnsafePath);
    }
    if is_too_long(&path) {
        return Err(Refusal::TooLong);
    }
    Ok(path)
}

fn is_too_long(path: &Path) -> bool {
    let text = path.to_string_lossy();
    text.trim_end_matches(['\\', '/']).encode_utf16().count() > MAX_DIRECTORY_UNITS
}

/// The arguments of `pwsh` without `-WorkingDirectory` and its value. Only what
/// stands before a command or a script is a switch of `pwsh`.
fn without_working_directory(args: &[String]) -> Vec<String> {
    // Names and shortest prefixes as `CommandLineParameterParser.cs` of
    // PowerShell 7.5.0 matches them.
    /// Switches that take a value, with the shortest way to write each.
    const WITH_VALUE: [(&str, usize); 11] = [
        ("executionpolicy", 2),
        ("ep", 2),
        ("windowstyle", 1),
        ("inputformat", 3),
        ("if", 2),
        ("outputformat", 1),
        ("of", 2),
        ("settingsfile", 8),
        // In full only: `-config` and on name a configuration.
        ("configurationfile", 17),
        ("configurationname", 6),
        ("custompipename", 3),
    ];
    /// Switches after which everything belongs to what is run.
    const RUNS: [(&str, usize); 8] = [
        ("command", 1),
        ("commandwithargs", 15),
        ("cwa", 3),
        ("file", 1),
        ("encodedcommand", 1),
        ("ec", 2),
        ("encodedarguments", 8),
        ("ea", 2),
    ];
    let is = |written: &str, list: &[(&str, usize)]| {
        list.iter()
            .any(|(name, shortest)| written.len() >= *shortest && name.starts_with(written))
    };

    let mut kept = Vec::with_capacity(args.len());
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        // PowerShell takes these dashes and `/`, and `--` as well.
        let dashes = ['-', '/', '\u{2013}', '\u{2014}', '\u{2015}'];
        let trimmed = arg.trim();
        if trimmed.is_empty() {
            kept.push(arg.clone());
            continue;
        }
        let Some(written) = trimmed.strip_prefix(dashes) else {
            // A script, whose arguments stay.
            kept.push(arg.clone());
            break;
        };
        let written = written
            .strip_prefix('-')
            .unwrap_or(written)
            .to_ascii_lowercase();
        if written == "wd" || is(&written, &[("workingdirectory", 2)]) {
            args.next();
            continue;
        }
        kept.push(arg.clone());
        if is(&written, &RUNS) {
            break;
        }
        if is(&written, &WITH_VALUE) {
            kept.extend(args.next().cloned());
        }
    }
    kept.extend(args.cloned());
    kept
}

/// A WSL network path given as a Windows path, as the directory it names.
fn normalised(directory: &Directory) -> Directory {
    if let Directory::Windows(path) = directory
        && let Some(inside @ Directory::Wsl { .. }) = path.to_str().and_then(Directory::from_text)
    {
        return inside;
    }
    directory.clone()
}

/// What a Windows path names, by how it begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Begins {
    /// With a drive letter.
    Drive,
    /// With `\\?\` and a drive letter.
    VerbatimDrive,
    /// With two separators and no drive: a server, whether a share follows it
    /// or not. `wsl` for a share of WSL.
    Server { wsl: bool },
    /// With the prefix of a device or a volume.
    Device,
    /// Relative, or from the root of the current drive.
    Relative,
}

fn begins(path: &Path) -> Begins {
    let prefix = match path.components().next() {
        Some(Component::Prefix(prefix)) => Some(prefix.kind()),
        _ => None,
    };
    match prefix {
        Some(Prefix::Disk(_)) => Begins::Drive,
        Some(Prefix::VerbatimDisk(_)) => Begins::VerbatimDrive,
        Some(Prefix::DeviceNS(_) | Prefix::Verbatim(_)) => Begins::Device,
        Some(Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share)) => Begins::Server {
            wsl: !share.is_empty() && server.to_str().is_some_and(is_wsl_server),
        },
        // `\\server` alone has no prefix to the standard library.
        None if matches!(
            path.as_os_str().as_encoded_bytes(),
            [b'\\' | b'/', b'\\' | b'/', ..]
        ) =>
        {
            Begins::Server { wsl: false }
        }
        None => Begins::Relative,
    }
}

fn is_on_a_drive(path: &Path) -> bool {
    matches!(begins(path), Begins::Drive | Begins::VerbatimDrive)
}

fn check_of(path: &Path) -> Check {
    match begins(path) {
        Begins::Server { wsl: false } | Begins::Device => Check::Network,
        Begins::Server { wsl: true } | Begins::Drive | Begins::VerbatimDrive | Begins::Relative => {
            Check::Folder(path.to_owned())
        }
    }
}

/// The distribution that the options of `wsl.exe` name.
enum Named<'a> {
    Default,
    Name(&'a str),
    Unknown,
}

/// The arguments without the directory they name, and the distribution they
/// name.
fn without_directory(args: &[String]) -> (Vec<String>, Named<'_>) {
    let mut kept = Vec::with_capacity(args.len() + 4);
    let mut named = Named::Default;
    let mut options = 0;
    for (index, name, value) in wsl_options(args) {
        options = index + 1 + usize::from(value.is_some());
        if matches!(name, "~" | "--cd") {
            continue;
        }
        kept.push(name.to_owned());
        kept.extend(value.cloned());
        match (name, value) {
            ("-d" | "--distribution", Some(value)) => named = Named::Name(value),
            ("--distribution-id" | "--system", _) => named = Named::Unknown,
            _ => {}
        }
    }
    // The command, or an option that is not known: the rest stays.
    kept.extend(args.iter().skip(options).cloned());
    (kept, named)
}

fn place_wsl(shell: &ShellCommand, directory: &Directory) -> Result<Placement, Refusal> {
    let (kept, named) = without_directory(&shell.args);
    let mut args = Vec::with_capacity(kept.len() + 4);
    let check = match directory {
        Directory::Windows(path) => {
            let value = windows_value(path)?;
            let check = Check::Folder(PathBuf::from(&value));
            args.extend(["--cd".to_owned(), value]);
            check
        }
        Directory::Wsl { distro, path } => {
            if !is_distro(distro) || !is_linux_path(path) {
                return Err(Refusal::UnsafePath);
            }
            match named {
                Named::Default => args.extend(["-d".to_owned(), distro.clone()]),
                Named::Name(name) if name.eq_ignore_ascii_case(distro) => {}
                Named::Name(name) => {
                    return Err(Refusal::OtherDistribution {
                        folder: distro.clone(),
                        command: name.to_owned(),
                    });
                }
                Named::Unknown => return Err(Refusal::UnknownDistribution),
            }
            args.extend(["--cd".to_owned(), path.clone()]);
            match directory.to_windows() {
                Some(drive) if is_on_a_drive(&drive) => Check::Folder(drive),
                _ => Check::Linux {
                    distro: distro.clone(),
                    path: path.clone(),
                },
            }
        }
    };
    args.extend(kept);
    Ok(Placement {
        shell: ShellCommand {
            program: shell.program.clone(),
            args,
        },
        process_directory: None,
        check,
    })
}

fn is_safe(value: &str) -> bool {
    !value.chars().any(|c| c == '"' || c.is_control())
}

/// Whether `path` is one from `/` that arrives at `wsl.exe` as it is written. A
/// backslash at the end of a quoted value would be doubled, and one anywhere is
/// not a name that a shell reports.
fn is_linux_path(path: &str) -> bool {
    path.starts_with('/') && is_safe(path) && !path.contains('\\')
}

/// The value of `--cd` for a Windows path: `<letter>:\...` and nothing else,
/// because `wsl.exe` reads a value that begins with `/` as a Linux path.
/// Without a separator at its end unless it is the root of a drive.
fn windows_value(path: &Path) -> Result<String, Refusal> {
    let text = path
        .to_str()
        .filter(|text| is_safe(text))
        .ok_or(Refusal::UnsafePath)?;
    match begins(path) {
        Begins::Drive if path.has_root() => {}
        Begins::Server { .. } => return Err(Refusal::WslNetwork),
        Begins::VerbatimDrive | Begins::Device => return Err(Refusal::NotOnADrive),
        Begins::Drive | Begins::Relative => return Err(Refusal::NotFullPath),
    }
    if is_too_long(path) {
        return Err(Refusal::TooLong);
    }
    let value = text.replace('/', "\\");
    let trimmed = value.trim_end_matches('\\');
    Ok(if trimmed.ends_with(':') {
        format!("{trimmed}\\")
    } else {
        trimmed.to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integration::Identity;

    const CMD: &str = r"C:\Windows\System32\cmd.exe";
    const WSL: &str = r"C:\Windows\System32\wsl.exe";
    const OTHERS: [&str; 3] = [
        r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
        r"C:\Program Files\PowerShell\7\pwsh.exe",
        r"C:\Program Files\project-a\sh.exe",
    ];

    fn shell(program: &str, args: &[&str]) -> ShellCommand {
        ShellCommand::new(program, args.iter().copied())
    }

    fn windows(path: &str) -> Directory {
        Directory::Windows(PathBuf::from(path))
    }

    fn inside(distro: &str, path: &str) -> Directory {
        Directory::Wsl {
            distro: distro.to_owned(),
            path: path.to_owned(),
        }
    }

    fn folder(path: &str) -> Check {
        Check::Folder(PathBuf::from(path))
    }

    fn linux(distro: &str, path: &str) -> Check {
        Check::Linux {
            distro: distro.to_owned(),
            path: path.to_owned(),
        }
    }

    /// The placement of a program that gets a process directory.
    fn assert_in_process(program: &str, args: &[&str], directory: &Directory, path: &str) {
        let command = shell(program, args);
        assert_eq!(
            place(&command, directory),
            Ok(Placement {
                shell: command.clone(),
                process_directory: Some(PathBuf::from(path)),
                check: folder(path),
            }),
            "{program} {directory:?}"
        );
    }

    fn assert_wsl(args: &[&str], directory: &Directory, expected: &[&str], check: Check) {
        assert_eq!(
            place(&shell(WSL, args), directory),
            Ok(Placement {
                shell: shell(WSL, expected),
                process_directory: None,
                check,
            }),
            "{args:?} {directory:?}"
        );
    }

    fn assert_refused(program: &str, args: &[&str], directory: &Directory, refusal: Refusal) {
        assert_eq!(
            place(&shell(program, args), directory),
            Err(refusal),
            "{program} {args:?} {directory:?}"
        );
    }

    #[test]
    fn the_distribution_is_the_one_the_command_names() {
        let named =
            |program, args: &[&str]| named_distribution(&shell(program, args)).map(str::to_owned);
        let debian = Some("Debian".to_owned());
        assert_eq!(named(WSL, &["-d", "Debian"]), debian);
        assert_eq!(
            named(WSL, &["--cd", "/tmp", "--distribution", "Debian"]),
            debian
        );
        assert_eq!(named(WSL, &[]), None);
        assert_eq!(named(WSL, &["-d"]), None);
        assert_eq!(named(WSL, &["--distribution-id", "{0}"]), None);
        // What follows the command is not an option of `wsl.exe`.
        assert_eq!(named(WSL, &["ls", "-d", "Debian"]), None);
        assert_eq!(named(CMD, &["-d", "Debian"]), None);
    }

    #[test]
    fn a_windows_folder_is_the_directory_of_the_process() {
        for program in OTHERS.into_iter().chain([CMD]) {
            let path = r"C:\work\project a";
            assert_in_process(program, &["-x"], &windows(path), path);
        }
    }

    #[test]
    fn a_folder_inside_wsl_is_its_network_path() {
        for program in OTHERS {
            assert_in_process(
                program,
                &[],
                &inside("Ubuntu-22.04", "/home/me/project-a"),
                r"\\wsl.localhost\Ubuntu-22.04\home\me\project-a",
            );
            assert_in_process(program, &[], &inside("Ubuntu", "/mnt/c/work"), r"C:\work");
            assert_refused(
                program,
                &[],
                &inside("Ubuntu", "/tmp/a:b"),
                Refusal::NotForWindows,
            );
        }
    }

    #[test]
    fn cmd_takes_no_folder_inside_wsl_but_a_drive_of_windows() {
        for directory in [
            inside("Ubuntu", "/home/me"),
            windows(r"\\wsl.localhost\Ubuntu\home"),
            windows(r"\\wsl$\Ubuntu\home"),
        ] {
            assert_refused(CMD, &["/d"], &directory, Refusal::CommandPrompt);
        }
        assert_in_process(CMD, &[], &inside("Ubuntu", "/mnt/c/work"), r"C:\work");
        assert_eq!(
            Refusal::CommandPrompt.message("Ubuntu:/home/me"),
            "Command Prompt cannot start in a folder inside WSL"
        );
    }

    /// Network paths, and the spellings of the share of WSL that do not name a
    /// directory of a distribution.
    const NETWORK: [&str; 7] = [
        r"\\server\share",
        r"\\server\share\dir",
        "//server/share/dir",
        r"\\?\UNC\server\share",
        r"\\?\UNC\wsl.localhost\Ubuntu\x",
        r"\\wsl.localhost\Ubuntu\a\..\b",
        "//wsl$/Ubuntu/a/../b",
    ];
    const DEVICES: [&str; 2] = [r"\\.\C:\work", r"\\?\Volume{0}\work"];
    /// A server without a share, which the standard library gives no prefix.
    const SERVERS: [&str; 4] = [r"\\server", r"\\server\", "//server", r"\\wsl.localhost"];

    #[test]
    fn a_server_without_a_share_is_a_network_path() {
        for path in SERVERS {
            let placement = place(&shell(OTHERS[0], &[]), &windows(path)).expect("placed");
            assert_eq!(placement.check, Check::Network, "{path}");
            assert_refused(CMD, &[], &windows(path), Refusal::CommandPromptNetwork);
            assert_refused(WSL, &[], &windows(path), Refusal::WslNetwork);
        }
    }

    #[test]
    fn network_folders_are_not_to_be_looked_at() {
        for path in NETWORK.into_iter().chain(DEVICES) {
            let placement = place(&shell(OTHERS[0], &[]), &windows(path)).expect("placed");
            let expected = if path.contains("wsl") {
                folder(path)
            } else {
                Check::Network
            };
            assert_eq!(placement.check, expected, "{path}");
            assert_eq!(placement.process_directory, Some(PathBuf::from(path)));
        }
    }

    #[test]
    fn cmd_takes_no_network_folder() {
        for path in NETWORK {
            assert_refused(CMD, &[], &windows(path), Refusal::CommandPromptNetwork);
        }
        for path in DEVICES {
            assert_refused(CMD, &[], &windows(path), Refusal::NotOnADrive);
        }
        for path in [r"\\?\C:\work", r"C:\work", "relative", r"\rooted"] {
            assert_in_process(CMD, &[], &windows(path), path);
        }
        assert_eq!(
            Refusal::CommandPromptNetwork.message(r"\\server\share"),
            "Command Prompt cannot start in a network folder"
        );
    }

    #[test]
    fn wsl_takes_a_path_on_a_drive_and_no_other_windows_path() {
        for path in NETWORK {
            assert_refused(WSL, &[], &windows(path), Refusal::WslNetwork);
        }
        for path in DEVICES.into_iter().chain([r"\\?\C:\work"]) {
            assert_refused(WSL, &[], &windows(path), Refusal::NotOnADrive);
        }
        assert_wsl(
            &[],
            &windows("C:/work/project a/"),
            &["--cd", r"C:\work\project a"],
            folder(r"C:\work\project a"),
        );
        assert_wsl(&[], &windows("c:/"), &["--cd", r"c:\"], folder(r"c:\"));
    }

    #[test]
    fn a_path_too_long_to_start_in_is_refused() {
        // One unit for every `ż`, two for every `😀`.
        for (name, units) in [("a", 1), ("ż", 1), ("😀", 2)] {
            let longest = format!(r"C:\{}", name.repeat((MAX_DIRECTORY_UNITS - 3) / units));
            let longest = format!("{longest}{}", "a".repeat((MAX_DIRECTORY_UNITS - 3) % units));
            for path in [
                longest.clone(),
                format!(r"{longest}\"),
                format!("{longest}/"),
            ] {
                for program in [OTHERS[0], CMD] {
                    assert_in_process(program, &[], &windows(&path), &path);
                }
                assert_wsl(&[], &windows(&path), &["--cd", &longest], folder(&longest));
            }
            let over = windows(&format!("{longest}a"));
            for program in [OTHERS[0], CMD, WSL] {
                assert_refused(program, &[], &over, Refusal::TooLong);
            }
        }
        // The path inside a distribution is not one of Windows.
        let path = format!("/tmp/{}", "a".repeat(400));
        assert_wsl(
            &[],
            &inside("Ubuntu", &path),
            &["-d", "Ubuntu", "--cd", &path],
            linux("Ubuntu", &path),
        );
    }

    /// A folder of a distribution is measured as the network path that the
    /// process gets, and one of a mounted drive as the path on the drive.
    #[test]
    fn the_length_of_a_folder_inside_wsl_is_that_of_its_windows_form() {
        let share = r"\\wsl.localhost\Ubuntu\";
        let fits = "a".repeat(MAX_DIRECTORY_UNITS - share.len());
        let over = format!("{fits}a");
        // Short enough as the path inside the distribution.
        assert!(format!("/{over}").len() <= MAX_DIRECTORY_UNITS);
        for program in OTHERS {
            assert_in_process(
                program,
                &[],
                &inside("Ubuntu", &format!("/{fits}")),
                &format!("{share}{fits}"),
            );
            assert_refused(
                program,
                &[],
                &inside("Ubuntu", &format!("/{over}")),
                Refusal::TooLong,
            );
        }
        // Too long inside the distribution, and not on the drive.
        let name = "a".repeat(MAX_DIRECTORY_UNITS - r"C:\".len());
        let path = format!("/mnt/c/{name}");
        assert!(path.len() > MAX_DIRECTORY_UNITS);
        for program in OTHERS.into_iter().chain([CMD]) {
            assert_in_process(
                program,
                &[],
                &inside("Ubuntu", &path),
                &format!(r"C:\{name}"),
            );
        }
    }

    fn assert_linux(args: &[&str], folder: &str, expected: &[&str]) {
        assert_eq!(
            place_linux(&shell(WSL, args), folder),
            Ok(shell(WSL, expected)),
            "{args:?} {folder}"
        );
    }

    #[test]
    fn wsl_is_told_a_folder_written_as_inside_wsl() {
        assert_linux(&[], "~", &["--cd", "~"]);
        assert_linux(&[], "/", &["--cd", "/"]);
        assert_linux(
            &[],
            "/home/user/project a",
            &["--cd", "/home/user/project a"],
        );
        // What Windows cannot hold, and what is too long for it, are names
        // inside the distribution.
        assert_linux(&[], "/tmp/a:b|c", &["--cd", "/tmp/a:b|c"]);
        let long = format!("/tmp/{}", "a".repeat(400));
        assert_linux(&[], &long, &["--cd", &long]);
        // A program in any spelling of its name.
        let command = shell("WSL", &[]);
        let placed = place_linux(&command, "~").expect("placed");
        assert_eq!(placed.args, ["--cd", "~"]);
    }

    #[test]
    fn a_folder_written_as_inside_wsl_replaces_that_of_the_command() {
        for args in [
            &["~"][..],
            &["--cd", "~"],
            &["--cd", "/old"],
            &["~", "--cd", r"C:\old"],
        ] {
            assert_linux(args, "/tmp", &["--cd", "/tmp"]);
        }
        // A distribution of the command stays, and none is added.
        for option in ["-d", "--distribution", "--distribution-id"] {
            assert_linux(
                &[option, "Debian", "--cd", "/old"],
                "~",
                &["--cd", "~", option, "Debian"],
            );
        }
        assert_linux(
            &["-u", "root", "--", "tool", "--cd", "/x", "~"],
            "/tmp",
            &[
                "--cd", "/tmp", "-u", "root", "--", "tool", "--cd", "/x", "~",
            ],
        );
    }

    #[test]
    fn what_wsl_would_not_read_back_is_not_passed_on() {
        for (folder, refusal) in [
            ("~/x", Refusal::NotFullPath),
            ("~user", Refusal::NotFullPath),
            ("project-a", Refusal::NotFullPath),
            (r"C:\work", Refusal::NotFullPath),
            ("", Refusal::NotFullPath),
            ("/tmp/a\"b", Refusal::UnsafePath),
            ("/tmp/a\\", Refusal::UnsafePath),
            (r"/tmp\a", Refusal::UnsafePath),
            ("/tmp/a\nb", Refusal::UnsafePath),
            ("/tmp/a\tb", Refusal::UnsafePath),
            ("/tmp/a\0b", Refusal::UnsafePath),
        ] {
            let placed = place_linux(&shell(WSL, &[]), folder);
            assert_eq!(placed, Err(refusal), "{folder:?}");
        }
        for program in OTHERS.into_iter().chain([CMD]) {
            let placed = place_linux(&shell(program, &[]), "~");
            assert_eq!(placed, Err(Refusal::NotWsl), "{program}");
        }
    }

    /// The line that `wsl.exe` gets: white space of any kind stays one value.
    #[test]
    fn a_folder_written_as_inside_wsl_is_one_argument() {
        for folder in ["/tmp/a b", "/tmp/a\u{a0}b", "/tmp/a\u{3000}b"] {
            let placed = place_linux(&shell(WSL, &["-d", "Ubuntu"]), folder).expect("placed");
            let (_, written) = placed.quoted().expect("a command line");
            let quoted = format!("\"{folder}\"");
            assert_eq!(written, ["--cd", &quoted, "-d", "Ubuntu"]);
        }
        let placed = place_linux(&shell(WSL, &[]), "~").expect("placed");
        let (_, written) = placed.quoted().expect("a command line");
        assert_eq!(written, ["--cd", "~"]);
    }

    #[test]
    fn only_a_wsl_that_names_none_starts_the_default_distribution() {
        let default = |program, args: &[&str]| starts_default_distribution(&shell(program, args));
        assert!(default(WSL, &[]));
        assert!(default(WSL, &["--cd", "~"]));
        assert!(default(WSL, &["--", "tool", "-d", "Debian"]));
        assert!(!default(WSL, &["-d", "Debian"]));
        assert!(!default(WSL, &["--distribution-id", "{0}"]));
        assert!(!default(WSL, &["--system"]));
        assert!(!default(CMD, &[]));
    }

    #[test]
    fn only_a_wsl_that_names_the_distribution_keeps_it_for_its_folder() {
        let keeps = |program: &str, args: &[&str]| {
            keeps_distribution(&shell(program, args), "Ubuntu-22.04")
        };
        for args in [
            &["-d", "Ubuntu-22.04"][..],
            &["--distribution", "ubuntu-22.04"],
            &["--cd", "~", "-d", "Ubuntu-22.04", "--", "-d", "Debian"],
            &["-d", "Debian", "-d", "Ubuntu-22.04"],
        ] {
            assert!(keeps(WSL, args), "{args:?}");
        }
        for args in [
            &[][..],
            &["--cd", "~"],
            &["-d", "Debian"],
            &["-d"],
            &["--distribution-id", "{0}"],
            &["--system"],
            // Of what runs inside.
            &["--", "tool", "-d", "Ubuntu-22.04"],
        ] {
            assert!(!keeps(WSL, args), "{args:?}");
        }
        for program in OTHERS.into_iter().chain([CMD]) {
            assert!(keeps(program, &[]), "{program}");
        }
    }

    #[test]
    fn a_command_that_names_its_directory_is_known() {
        let names = |program: &str, args: &[&str]| {
            names_directory(&ShellCommand::new(program, args.iter().copied()))
        };
        let (wsl, pwsh) = (r"C:\Windows\System32\wsl.exe", r"C:\tools\pwsh.exe");
        for args in [
            &["--cd", "~"][..],
            &["~"],
            &["-d", "Ubuntu", "--cd", "/tmp"],
        ] {
            assert!(names(wsl, args), "{args:?}");
        }
        // After the options the words belong to what runs inside.
        for args in [&[][..], &["-d", "Ubuntu"], &["--", "tool", "--cd", "/tmp"]] {
            assert!(!names(wsl, args), "{args:?}");
        }
        for args in [
            &["-wd", r"C:\work"][..],
            &["-NoLogo", "-WorkingDirectory", "~"],
        ] {
            assert!(names(pwsh, args), "{args:?}");
        }
        for args in [&[][..], &["-NoLogo"], &["-Command", "tool -wd x"]] {
            assert!(!names(pwsh, args), "{args:?}");
        }
        // No other program is known to take one.
        assert!(!names(r"C:\Windows\System32\cmd.exe", &["--cd", "~"]));
        let powershell = r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe";
        assert!(!names(powershell, &["-wd", "x"]));
    }

    #[test]
    fn pwsh_loses_its_own_working_directory() {
        const PWSH: &str = OTHERS[1];
        let there = windows(r"C:\x");
        let placed = |program: &str, args: &[&str]| {
            let placement = place(&shell(program, args), &there).expect("placed");
            placement.shell.args
        };
        for (args, kept) in [
            (&["-WorkingDirectory", r"C:\old"][..], &[][..]),
            (&["-wd", "~", "-NoLogo"], &["-NoLogo"]),
            (&["/wo", "~"], &[]),
            (&["--WorkingDirectory", "~"], &[]),
            (&["\u{2013}wd", "~"], &[]),
            (
                &["-ep", "Bypass", "-wd", "~", "-w", "Hidden"],
                &["-ep", "Bypass", "-w", "Hidden"],
            ),
            (&["-NoLogo", "-wd"], &["-NoLogo"]),
            (
                &["-ExecutionPolicy", "Bypass", "-wd", "x"],
                &["-ExecutionPolicy", "Bypass"],
            ),
            (
                &["-SettingsFile", "s.json", "-wd", "x"],
                &["-SettingsFile", "s.json"],
            ),
            (
                &["-settings", "s.json", "-wd", "x"],
                &["-settings", "s.json"],
            ),
            (
                &["-ConfigurationFile", "c.pssc", "-wd", r"C:\old"],
                &["-ConfigurationFile", "c.pssc"],
            ),
            (&["-config", "name", "-wd", "x"], &["-config", "name"]),
            (&["", " -wd", "x"], &[""]),
            // What is run keeps its arguments.
            (
                &["-Command", "x", "-wd", "~"],
                &["-Command", "x", "-wd", "~"],
            ),
            (&["-f", "a.ps1", "-wd", "~"], &["-f", "a.ps1", "-wd", "~"]),
            (&["a.ps1", "-wd", "~"], &["a.ps1", "-wd", "~"]),
        ] {
            assert_eq!(placed(PWSH, args), kept, "{args:?}");
        }
        // Windows PowerShell has no such switch.
        assert_eq!(placed(OTHERS[0], &["-wd", "~"]), ["-wd", "~"]);
    }

    #[test]
    fn options_of_wsl_with_a_value_keep_it() {
        for option in ["-u", "--user", "--shell-type"] {
            assert_wsl(
                &[option, "login", "--cd", "/old"],
                &windows(r"C:\x"),
                &["--cd", r"C:\x", option, "login"],
                folder(r"C:\x"),
            );
        }
    }

    #[test]
    fn a_nul_is_refused_for_every_shell() {
        for program in OTHERS.into_iter().chain([CMD, WSL]) {
            assert_refused(program, &[], &windows("C:\\a\0b"), Refusal::UnsafePath);
        }
    }

    #[test]
    fn wsl_is_told_a_windows_folder_with_cd() {
        for (path, value) in [
            (r"C:\work\project a", r"C:\work\project a"),
            (r"C:\work\zażółć 100% %TEMP%", r"C:\work\zażółć 100% %TEMP%"),
            (r"C:\work\a b\", r"C:\work\a b"),
            (r"C:\", r"C:\"),
            (r"C:\\", r"C:\"),
        ] {
            assert_wsl(&[], &windows(path), &["--cd", value], folder(value));
        }
        assert_wsl(
            &["-d", "Debian"],
            &windows(r"C:\x"),
            &["--cd", r"C:\x", "-d", "Debian"],
            folder(r"C:\x"),
        );
    }

    #[test]
    fn wsl_is_told_a_folder_of_its_distribution() {
        let there = inside("Ubuntu", "/tmp/a b");
        let check = linux("Ubuntu", "/tmp/a b");
        assert_wsl(
            &[],
            &there,
            &["-d", "Ubuntu", "--cd", "/tmp/a b"],
            check.clone(),
        );
        for option in ["-d", "--distribution"] {
            assert_wsl(
                &[option, "ubuntu"],
                &there,
                &["--cd", "/tmp/a b", option, "ubuntu"],
                check.clone(),
            );
        }
        assert_wsl(
            &[],
            &windows(r"\\wsl.localhost\Ubuntu\tmp\a b"),
            &["-d", "Ubuntu", "--cd", "/tmp/a b"],
            check,
        );
        assert_wsl(
            &[],
            &inside("Ubuntu", "/mnt/c/work"),
            &["-d", "Ubuntu", "--cd", "/mnt/c/work"],
            folder(r"C:\work"),
        );
        // A name Windows cannot hold is for `wsl.exe` to judge.
        assert_wsl(
            &[],
            &inside("Ubuntu", "/tmp/a:b"),
            &["-d", "Ubuntu", "--cd", "/tmp/a:b"],
            linux("Ubuntu", "/tmp/a:b"),
        );
    }

    #[test]
    fn a_directory_of_the_command_is_replaced() {
        let there = windows(r"C:\x");
        for args in [
            &["~"][..],
            &["--cd", "~"],
            &["--cd", "/tmp"],
            &["~", "--cd", r"C:\old"],
        ] {
            assert_wsl(args, &there, &["--cd", r"C:\x"], folder(r"C:\x"));
        }
        assert_wsl(
            &["~", "-u", "root", "--cd", "/tmp", "-d", "Ubuntu"],
            &there,
            &["--cd", r"C:\x", "-u", "root", "-d", "Ubuntu"],
            folder(r"C:\x"),
        );
    }

    #[test]
    fn what_follows_the_command_is_left_alone() {
        for command in [
            &["--exec", "ls", "--cd", "/", "~"][..],
            &["-e", "ls", "~"],
            &["--", "cd", "~"],
            &["ls", "--cd", "~", "-d", "Other"],
        ] {
            let mut expected = vec!["-d", "Ubuntu", "--cd", "/tmp"];
            expected.extend(command);
            assert_wsl(
                command,
                &inside("Ubuntu", "/tmp"),
                &expected,
                linux("Ubuntu", "/tmp"),
            );
        }
    }

    #[test]
    fn another_distribution_takes_no_folder() {
        let there = inside("Ubuntu", "/tmp");
        for args in [
            &["-d", "Debian"][..],
            &["--distribution", "Debian", "--cd", "/"],
            &["-d", "Ubuntu", "-d", "Debian"],
        ] {
            assert_refused(
                WSL,
                args,
                &there,
                Refusal::OtherDistribution {
                    folder: "Ubuntu".to_owned(),
                    command: "Debian".to_owned(),
                },
            );
        }
        for args in [&["--distribution-id", "{0}"][..], &["--system"]] {
            assert_refused(WSL, args, &there, Refusal::UnknownDistribution);
        }
    }

    #[test]
    fn what_wsl_would_not_read_back_is_refused() {
        for directory in [
            inside("Ubuntu", "/tmp/a\"b"),
            inside("Ubuntu", "/tmp/a\\"),
            inside("Ubuntu", "/tmp/a\nb"),
            inside("Ubuntu", "/tmp/a\tb"),
            inside("Ubuntu", "relative"),
            inside("-x", "/tmp"),
            inside("a b", "/tmp"),
            windows("C:\\a\"b"),
            windows("C:\\a\tb"),
        ] {
            assert_refused(WSL, &[], &directory, Refusal::UnsafePath);
        }
        for path in ["relative", "C:", "C:x", r"\x", ""] {
            assert_refused(WSL, &[], &windows(path), Refusal::NotFullPath);
        }
    }

    #[test]
    fn the_hook_and_the_placement_can_come_in_either_order() {
        let identity = Identity {
            pane: "p1",
            instance: "i",
            pipe: None,
            token: "",
        };
        let hooked = |command: &ShellCommand| {
            integration::launch(command, true, &identity, &|_| None, &|| None)
        };
        for args in [&[][..], &["~"], &["-d", "Ubuntu"]] {
            let command = shell(WSL, args);
            let linux = place_linux(&command, "~").expect("placed");
            let after = place_linux(&hooked(&command).shell, "~").expect("placed");
            assert_eq!(hooked(&linux).shell, after, "{args:?}");
            assert_eq!(hooked(&linux).env, hooked(&command).env, "{args:?}");

            let there = inside("Ubuntu", "/tmp");
            let placed = place(&command, &there).expect("placed");
            let first = hooked(&placed.shell);
            let after = place(&hooked(&command).shell, &there).expect("placed");
            assert_eq!(first.shell, after.shell, "{args:?}");
            assert_eq!(first.env, hooked(&command).env, "{args:?}");
            assert!(first.env.iter().any(|(name, _)| name == "PROMPT_COMMAND"));
        }

        let command = shell(OTHERS[1], &["-NoLogo", "-wd", "~"]);
        let there = windows(r"C:\x");
        let placed = place(&command, &there).expect("placed");
        let after = place(&hooked(&command).shell, &there).expect("placed");
        assert_eq!(hooked(&placed.shell).shell, after.shell);
        assert!(after.shell.args.iter().any(|arg| arg == "-NoExit"));
    }
}
