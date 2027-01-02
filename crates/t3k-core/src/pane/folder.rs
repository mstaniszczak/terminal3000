//! Looking for the directory a shell is to start in. Runs on the pane thread,
//! because a file system can take its time.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

#[cfg(windows)]
use super::linux_folder::require;
use crate::ShellCommand;
use crate::directory::is_windows_name;
use crate::start::{Check, StartDirectory, place, place_linux, told_linux_folder};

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
    resolve_asking(shell, start, require)
}

/// There is no distribution to ask outside Windows.
#[cfg(not(windows))]
fn require(_: &ShellCommand, _: &str, shown: &str) -> Result<(), String> {
    Err(format!(
        "the folder {shown} cannot be checked: WSL is a part of Windows"
    ))
}

/// [`resolve`] with the question to a distribution, which is given the command,
/// the folder and the folder as shown, and put for a required folder only.
pub(super) fn resolve_asking(
    shell: &ShellCommand,
    start: &StartDirectory,
    require: impl FnOnce(&ShellCommand, &str, &str) -> Result<(), String>,
) -> Result<Resolved, String> {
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
        // Nothing can be looked at without the name of the distribution, which
        // only its `wsl.exe` knows.
        StartDirectory::Linux(folder) | StartDirectory::PreferredLinux(folder) => {
            let shown = one_line(folder);
            let required = matches!(start, StartDirectory::Linux(_)) && folder != "~";
            return place_linux(shell, folder)
                .map_err(|refusal| refusal.message(&shown))
                .and_then(|placed| {
                    if required {
                        require(shell, folder, &shown)?;
                    }
                    Ok(Resolved {
                        shell: placed,
                        ..default(None)
                    })
                })
                .map_err(|problem| format!("cannot start {}: {problem}", shell.program.display()));
        }
    };
    let shown = one_line(&directory.display());
    let problem = match place(shell, directory) {
        Err(refusal) => refusal.message(&shown),
        Ok(placement) => match examine(&placement.check, &shown, preferred).and_then(|()| {
            // What Windows saw does not say that `wsl.exe` can go there, see
            // [`StartDirectory::Required`].
            match told_linux_folder(&placement.shell) {
                Some(folder) if !preferred && folder != "/" => {
                    require(&placement.shell, folder, &shown)
                }
                _ => Ok(()),
            }
        }) {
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

    /// What is resolved, and the folders that were asked for, when a
    /// distribution answers with `answer`.
    fn asking(
        shell: &ShellCommand,
        start: &StartDirectory,
        answer: Result<(), &str>,
    ) -> (Result<Resolved, String>, Vec<String>) {
        let mut asked = Vec::new();
        let resolved = resolve_asking(shell, start, |command, folder, shown| {
            assert_eq!(command, shell);
            assert_eq!(shown, one_line(folder));
            asked.push(folder.to_owned());
            answer.map_err(str::to_owned)
        });
        (resolved, asked)
    }

    #[test]
    fn a_required_folder_written_as_inside_wsl_is_asked_for() {
        let wsl = ShellCommand::new(r"C:\wsl.exe", ["-d", "Ubuntu"]);
        let folder = "/srv/project-a".to_owned();
        let required = StartDirectory::Linux(folder.clone());
        let (resolved, asked) = asking(&wsl, &required, Ok(()));
        let resolved = resolved.expect("placed");
        assert_eq!(resolved.shell.args, ["--cd", &folder, "-d", "Ubuntu"]);
        assert_eq!(resolved.process_directory, None);
        assert_eq!(resolved.notice, None);
        assert!(!resolved.may_fall_back);
        assert_eq!(asked, [folder.as_str()]);

        let (resolved, _) = asking(&wsl, &required, Err("the folder is gone"));
        assert_eq!(
            resolved,
            Err(r"cannot start C:\wsl.exe: the folder is gone".to_owned())
        );
    }

    #[test]
    fn a_home_and_a_followed_folder_are_not_asked_for() {
        let wsl = ShellCommand::new(r"C:\wsl.exe", Vec::<String>::new());
        for start in [
            StartDirectory::Linux("~".to_owned()),
            StartDirectory::PreferredLinux("~".to_owned()),
            StartDirectory::PreferredLinux("/no/such".to_owned()),
        ] {
            let (resolved, asked) = asking(&wsl, &start, Err("asked"));
            let resolved = resolved.expect("placed");
            assert_eq!(resolved.shell.args[0], "--cd", "{start:?}");
            assert_eq!(resolved.notice, None, "{start:?}");
            assert_eq!(asked, Vec::<String>::new(), "{start:?}");
        }
    }

    #[test]
    fn a_required_folder_of_a_distribution_is_asked_for_after_the_look() {
        // A drive of Windows, so that the look needs no distribution.
        let target = std::env::current_dir().expect("a current directory");
        let inside = Directory::Windows(target)
            .to_linux("Ubuntu")
            .expect("on a drive");
        let directory = |path: &str| Directory::Wsl {
            distro: "Ubuntu".to_owned(),
            path: path.to_owned(),
        };
        let wsl = ShellCommand::new(r"C:\wsl.exe", ["-u", "me"]);
        let mut asked = Vec::new();
        let mut ask = |start: &StartDirectory, answer: Result<(), &str>| {
            resolve_asking(&wsl, start, |command, folder, _| {
                asked.push((command.args.clone(), folder.to_owned()));
                answer.map_err(str::to_owned)
            })
        };

        let required = StartDirectory::Required(directory(&inside));
        let placed = ask(&required, Ok(())).expect("placed");
        let refused = ask(&required, Err("gone"));
        assert_eq!(refused, Err(r"cannot start C:\wsl.exe: gone".to_owned()));
        // Neither a followed folder nor `/`.
        ask(&StartDirectory::Preferred(directory(&inside)), Err("asked")).expect("placed");
        ask(&StartDirectory::Required(directory("/")), Err("asked")).expect("placed");
        // With the options that name who answers, as the shell has them.
        let asked_once = (placed.shell.args.clone(), inside);
        assert_eq!(asked, [asked_once.clone(), asked_once]);
        assert!(
            placed
                .shell
                .args
                .ends_with(&["-u".to_owned(), "me".to_owned()])
        );
    }

    #[test]
    fn a_folder_told_as_a_windows_path_is_not_asked_for() {
        let target = std::env::current_dir().expect("a current directory");
        for program in [r"C:\wsl.exe", r"C:\sh.exe"] {
            let shell = ShellCommand::new(program, Vec::<String>::new());
            let start = StartDirectory::required(&target);
            let (resolved, asked) = asking(&shell, &start, Err("asked"));
            resolved.expect("placed");
            assert_eq!(asked, Vec::<String>::new(), "{program}");
        }
    }

    #[test]
    fn a_folder_written_as_inside_wsl_needs_wsl() {
        let start = StartDirectory::Linux("/no/such".to_owned());
        let other = ShellCommand::new(r"C:\sh.exe", Vec::<String>::new());
        let (resolved, asked) = asking(&other, &start, Ok(()));
        assert_eq!(
            resolved,
            Err(r"cannot start C:\sh.exe: the folder /no/such is written as inside WSL, and this shell is not wsl.exe".to_owned())
        );
        assert_eq!(asked, Vec::<String>::new());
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
