//! Looking for the directory a shell is to start in. Runs on the pane thread,
//! because a file system can take its time.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

use crate::ShellCommand;
use crate::directory::is_windows_name;
use crate::start::{Check, StartDirectory, place, place_linux};

/// `ERROR_FILE_NOT_FOUND`: the last name is not there. Through the share of a
/// distribution a missing parent and a Linux symbolic link give another code.
const FILE_NOT_FOUND: i32 = 2;
/// `ERROR_PATH_NOT_FOUND`.
const PATH_NOT_FOUND: i32 = 3;
/// `ERROR_BAD_NET_NAME`: there is no distribution of that name.
const BAD_NET_NAME: i32 = 67;
const DEFAULT_FOLDER: &str = "started in the default folder";

/// How a shell is started.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Resolved {
    pub shell: ShellCommand,
    pub process_directory: Option<PathBuf>,
    /// The sentence for a user whose directory was not used.
    pub notice: Option<String>,
    /// The directory, as shown, of a start that was placed in it.
    pub folder: Option<String>,
    /// Whether the shell may start elsewhere if it cannot start there.
    pub may_fall_back: bool,
}

/// The notice of a shell that started elsewhere than asked.
pub(super) fn fell_back(problem: &str) -> String {
    format!("{problem}; {DEFAULT_FOLDER}")
}

/// The command and the directory to start `shell` with. An error is the reason
/// why it must not be started.
pub(super) fn resolve(shell: &ShellCommand, start: &StartDirectory) -> Result<Resolved, String> {
    let default = |notice| Resolved {
        shell: shell.clone(),
        process_directory: None,
        notice,
        folder: None,
        may_fall_back: false,
    };
    let (directory, preferred) = match start {
        StartDirectory::Inherit => return Ok(default(None)),
        StartDirectory::Preferred(directory) => (directory, true),
        StartDirectory::Required(directory) => (directory, false),
        // Nothing can be looked at without the name of the distribution.
        StartDirectory::Linux(folder) => {
            return match place_linux(shell, folder) {
                Ok(shell) => Ok(Resolved {
                    shell,
                    ..default(None)
                }),
                Err(refusal) => Err(format!(
                    "cannot start {}: {}",
                    shell.program.display(),
                    refusal.message(&one_line(folder))
                )),
            };
        }
    };
    let shown = one_line(&directory.display());
    let problem = match place(shell, directory) {
        Err(refusal) => refusal.message(&shown),
        Ok(placement) => match examine(&placement.check, &shown, preferred) {
            Ok(()) => {
                return Ok(Resolved {
                    shell: placement.shell,
                    process_directory: placement.process_directory,
                    notice: None,
                    folder: Some(shown),
                    may_fall_back: preferred,
                });
            }
            Err(problem) => problem,
        },
    };
    if preferred {
        Ok(default(Some(fell_back(&problem))))
    } else {
        Err(format!(
            "cannot start {}: {problem}",
            shell.program.display()
        ))
    }
}

/// A directory as it is shown, on one line.
fn one_line(directory: &str) -> String {
    directory.replace(char::is_control, "?")
}

fn examine(check: &Check, shown: &str, preferred: bool) -> Result<(), String> {
    match check {
        Check::Network if preferred => Err(format!(
            "the folder {shown} is on the network and is not looked at"
        )),
        Check::Network => Ok(()),
        Check::Folder(path) => match fs::metadata(path) {
            Ok(found) if found.is_dir() => Ok(()),
            Ok(_) => Err(format!("{shown} is not a folder")),
            // Only a share of WSL gets here as a network path.
            Err(err) if err.raw_os_error() == Some(PATH_NOT_FOUND) && is_share(path) => Err(
                format!("the folder {shown} does not exist or cannot be opened from Windows"),
            ),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                Err(format!("the folder {shown} does not exist"))
            }
            Err(err) => Err(format!("the folder {shown} cannot be opened: {err}")),
        },
        // Reading the share starts a stopped distribution, which the shell is
        // about to do in any case.
        Check::Linux { distro, path } => {
            match look_inside(distro, path, |path| {
                fs::symlink_metadata(path).map(|found| {
                    if found.is_symlink() {
                        Entry::Link
                    } else if found.is_dir() {
                        Entry::Folder
                    } else {
                        Entry::Other
                    }
                })
            }) {
                Looked::Usable => Ok(()),
                Looked::Missing => Err(format!("the folder {shown} does not exist")),
                Looked::NotAFolder => Err(format!("{shown} is not a folder")),
                Looked::NoDistribution => {
                    Err(format!("the WSL distribution {distro} is not available"))
                }
            }
        }
    }
}

fn is_share(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
    )
}

/// One name of a path inside a distribution.
#[derive(Debug, Clone, Copy)]
enum Entry {
    Folder,
    Link,
    Other,
}

#[derive(Debug, PartialEq, Eq)]
enum Looked {
    /// There, or Windows cannot tell, which leaves it to `wsl.exe`.
    Usable,
    Missing,
    NotAFolder,
    NoDistribution,
}

/// Looks at a directory inside a distribution name by name. Windows reports a
/// Linux symbolic link, followed, as a path that is not there, so the look
/// stops at one without saying anything against it.
fn look_inside(distro: &str, path: &str, stat: impl Fn(&Path) -> io::Result<Entry>) -> Looked {
    let mut current = PathBuf::from(format!(r"\\wsl.localhost\{distro}"));
    for name in path.split('/').filter(|name| !name.is_empty()) {
        if !is_windows_name(name) {
            return Looked::Usable;
        }
        current.push(name);
        match stat(&current) {
            Ok(Entry::Folder) => {}
            Ok(Entry::Link) => return Looked::Usable,
            Ok(Entry::Other) => return Looked::NotAFolder,
            Err(err) => {
                return match err.raw_os_error() {
                    Some(FILE_NOT_FOUND) => Looked::Missing,
                    Some(BAD_NET_NAME) => Looked::NoDistribution,
                    _ => Looked::Usable,
                };
            }
        }
    }
    Looked::Usable
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directory::Directory;

    const DENIED: i32 = 5;

    /// What a distribution with `/a/b`, the link `/a/link`, the file `/a/file`
    /// and the unreadable `/a/locked` answers.
    fn stat(path: &Path) -> io::Result<Entry> {
        let text = path.to_string_lossy().replace('\\', "/");
        let text = text
            .strip_prefix("//wsl.localhost/Ubuntu")
            .expect("the share of the distribution");
        match text {
            "/a" | "/a/b" | "/a/locked" => Ok(Entry::Folder),
            "/a/link" => Ok(Entry::Link),
            "/a/file" => Ok(Entry::Other),
            "/a/locked/in" => Err(io::Error::from_raw_os_error(DENIED)),
            _ => Err(io::Error::from_raw_os_error(FILE_NOT_FOUND)),
        }
    }

    #[test]
    fn only_a_name_that_is_surely_absent_is_missing() {
        for (path, expected) in [
            ("/", Looked::Usable),
            ("/a/b", Looked::Usable),
            ("/a/gone", Looked::Missing),
            ("/gone/deeper", Looked::Missing),
            ("/a/file", Looked::NotAFolder),
            ("/a/link/gone", Looked::Usable),
            ("/a/locked/in", Looked::Usable),
            ("/a/b:c", Looked::Usable),
        ] {
            assert_eq!(look_inside("Ubuntu", path, stat), expected, "{path}");
        }
        let gone = |_: &Path| Err(io::Error::from_raw_os_error(BAD_NET_NAME));
        assert_eq!(look_inside("Ubuntu", "/a", gone), Looked::NoDistribution);
    }

    #[test]
    fn a_folder_written_as_inside_wsl_is_passed_on_without_a_look() {
        let wsl = ShellCommand::new(r"C:\wsl.exe", Vec::<String>::new());
        let start = StartDirectory::Linux("/no/such".to_owned());
        let resolved = resolve(&wsl, &start).expect("placed");
        assert_eq!(resolved.shell.args, ["--cd", "/no/such"]);
        assert_eq!(resolved.process_directory, None);
        assert_eq!(resolved.notice, None);
        assert!(!resolved.may_fall_back);

        let other = ShellCommand::new(r"C:\sh.exe", Vec::<String>::new());
        assert_eq!(
            resolve(&other, &start),
            Err(r"cannot start C:\sh.exe: the folder /no/such is written as inside WSL, and this shell is not wsl.exe".to_owned())
        );
    }

    #[test]
    fn a_network_folder_is_left_alone() {
        let shell = ShellCommand::new(r"C:\sh.exe", Vec::<String>::new());
        let network = Directory::Windows(PathBuf::from(r"\\t3k-no-such-server\share"));
        let preferred =
            resolve(&shell, &StartDirectory::Preferred(network.clone())).expect("starts elsewhere");
        assert_eq!(preferred.process_directory, None);
        assert_eq!(
            preferred.notice.as_deref(),
            Some(
                r"the folder \\t3k-no-such-server\share is on the network and is not looked at; started in the default folder"
            )
        );
        let required =
            resolve(&shell, &StartDirectory::Required(network)).expect("passed on as it is");
        assert_eq!(
            required.process_directory,
            Some(PathBuf::from(r"\\t3k-no-such-server\share"))
        );
        assert!(!required.may_fall_back);
    }
}
