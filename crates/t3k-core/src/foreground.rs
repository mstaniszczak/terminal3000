//! What runs in a pane right now: the shell that would read pasted text, and
//! whether the user is in a session on another machine.
//!
//! Windows has no call that names the process in the foreground of a console,
//! so [`foreground`] decides by the shape of the process tree below the pane's
//! program. Inside a WSL distribution nothing of that tree is visible from
//! Windows; [`wsl_probe`] asks the distribution itself and [`wsl_remote`] reads
//! the answer.
//!
//! Where the two cannot see, the answer is [`Remoteness::Unknown`] and not
//! [`Remoteness::Local`]. Both are still guesses: a program that goes to
//! another machine under a name not listed here passes for a local one.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;

use crate::ShellCommand;
use crate::json::{clean, json_string};
use crate::model::PaneId;
use crate::settings::{MAX_PROFILE_NAME, Settings};

/// One running process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub id: u32,
    pub parent: u32,
    /// The file name of the program, `ssh.exe` for one.
    pub name: String,
    /// When the process started, on any clock that only goes forward; zero if
    /// that cannot be read.
    pub created: u64,
}

/// Longest text [`wsl_probe`] takes for an application instance: a process id
/// and a 64-bit time in hex are 27 bytes.
const MAX_INSTANCE: usize = 32;

/// The kind of shell, as far as quoting a path for it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    PowerShell,
    Cmd,
    /// bash, zsh, sh or another shell with their quoting, running on Windows
    /// itself.
    Posix,
    /// csh or tcsh, which expand `!` even inside single quotes.
    Csh,
    /// `wsl.exe`; the distribution is not part of this.
    Wsl,
    /// A shell with other rules, or a program that is not a shell.
    Other,
}

/// A program that takes the user to another machine, a container or another
/// file system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Remote {
    name: &'static str,
    running: &'static str,
}

macro_rules! remote_programs {
    ($($name:literal),+ $(,)?) => {
        &[$(Remote {
            name: $name,
            running: concat!($name, " is running here"),
        }),+]
    };
}

/// Those that are known. Some of them often do their work here; taking such a
/// one for remote only makes the quoting more careful, while the other mistake
/// could run something far away. `az`, `gcloud` and others that are installed
/// as batch files cannot be told apart from what runs them and are not seen.
const REMOTE_PROGRAMS: &[Remote] = remote_programs![
    "ssh",
    "scp",
    "sftp",
    "plink",
    "mosh",
    "mosh-client",
    "telnet",
    "docker",
    "docker-compose",
    "podman",
    "nerdctl",
    "kubectl",
    "vagrant",
    "az",
    "gh",
    "gcloud",
    "aws",
];

/// Those of [`REMOTE_PROGRAMS`] whose whole job is to carry what is typed to a
/// shell elsewhere. The others may run without reading it, `docker compose up`
/// for one, and the shell of this machine gets it afterwards.
const KEYBOARD_CARRIERS: &[&str] = &["ssh", "plink", "mosh", "mosh-client", "telnet"];

impl Remote {
    /// Whether what is typed while it runs is read by a shell elsewhere, as far
    /// as its name tells.
    pub fn carries_the_keyboard(self) -> bool {
        KEYBOARD_CARRIERS.contains(&self.name)
    }

    /// The remote program named `name`, without an extension, in lower case.
    pub fn named(name: &str) -> Option<Self> {
        REMOTE_PROGRAMS
            .iter()
            .find(|program| program.name == name)
            .copied()
    }

    /// What is said of a pane in which it runs.
    pub fn running_here(self) -> &'static str {
        self.running
    }
}

impl fmt::Display for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name)
    }
}

/// Whether what the user talks to is on the machine and file system of the
/// shell's folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remoteness {
    Local,
    /// In a session of this program, somewhere else.
    Remote(Remote),
    /// Cannot be told. To be treated like a remote session.
    Unknown,
}

/// What [`foreground`] finds in a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Foreground {
    /// The deepest shell of the chain that starts at the pane's program.
    pub shell: ShellKind,
    pub remote: Remoteness,
}

/// One run of a remote program, told apart from every other one as far as the
/// list of processes can: by its id and by when it started, which is zero if
/// that could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    pub id: u32,
    pub created: u64,
}

/// What a program name means for the walk down the tree.
enum Program {
    Shell {
        kind: ShellKind,
        /// The list of Windows processes does not show all that runs below it.
        blind: bool,
    },
    Remote(Remote),
    /// Behind it the program the user talks to cannot be seen: it runs as
    /// another user, or in a terminal of its own.
    Hides,
    /// The host of a console window, which the user never talks to.
    ConsoleHost,
    Other,
}

/// `name` may be a full path. Upper case and a final `.exe` make no difference;
/// any other ending does.
fn program(name: &str) -> Program {
    let file = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let file = file.to_ascii_lowercase();
    let shell = |kind, blind| Program::Shell { kind, blind };
    match file.strip_suffix(".exe").unwrap_or(&file) {
        "powershell" | "pwsh" => shell(ShellKind::PowerShell, false),
        "cmd" => shell(ShellKind::Cmd, false),
        "nu" => shell(ShellKind::Other, false),
        // MSYS and Cygwin shells lose the parent link of what they start, and
        // what runs inside WSL is not a Windows process at all.
        "bash" | "zsh" | "sh" | "dash" | "ash" | "ksh" | "mksh" => shell(ShellKind::Posix, true),
        "csh" | "tcsh" => shell(ShellKind::Csh, true),
        // Their quoting differs from that of the shells above; `busybox` is a
        // shell or any of its other tools, after which the shell above it reads.
        "fish" | "xonsh" | "elvish" | "busybox" => shell(ShellKind::Other, true),
        "wsl" => shell(ShellKind::Wsl, true),
        // The last two are how Linux names the parts of tmux.
        "sudo" | "su" | "doas" | "sshpass" | "screen" | "tmux" | "tmux: client"
        | "tmux: server" => Program::Hides,
        "conhost" | "openconsole" => Program::ConsoleHost,
        other => Remote::named(other).map_or(Program::Other, Program::Remote),
    }
}

/// Looks at the chain of programs that starts at `pane_shell`, the process id of
/// the pane's program, in a list of the running processes.
///
/// The walk goes from a shell to its child for as long as that is a shell too.
/// The first child that is not ends it: a program that [`Remote::named`] knows,
/// `ssh` for one, makes the pane remote; any other leaves it local, whatever it
/// starts in turn. So an editor or a tool that runs `docker` as a helper does not
/// count.
///
/// The answer is [`Remoteness::Unknown`], unless a remote program is found,
///
/// - for `sudo`, `su`, `doas`, `sshpass`, `tmux` or `screen` in the chain,
/// - where the deepest shell is `bash`, `zsh`, `sh`, `fish` or another of their
///   kind, `csh` among them: a program that Git Bash or another MSYS shell starts
///   from its own installation, its `ssh` for one, is left with the id of a
///   parent that has already ended,
/// - where the deepest shell is `wsl`: ask [`wsl_probe`].
///
/// A pane program that is not in the list is local and gives
/// [`ShellKind::Other`], as a program started from a shell is.
///
/// Which child is in the foreground is a guess where a shell has several: console
/// hosts are ignored and the one created last is taken, of equal ones the one
/// with the higher id. A child whose creation time is unknown counts as the
/// oldest. A background job started after the program the user is in therefore
/// hides it.
///
/// A process id is used again once its process is gone, so a child that is older
/// than its parent is not its child. An unknown time rejects nothing.
pub fn foreground(processes: &[Process], pane_shell: u32) -> Foreground {
    walk(processes, pane_shell).0
}

/// The run of the program that carries what is typed to a shell elsewhere, see
/// [`Remote::carries_the_keyboard`], if it is the one for which [`foreground`]
/// calls the pane remote; `None` where there is none.
pub fn remote_session(processes: &[Process], pane_shell: u32) -> Option<Session> {
    walk(processes, pane_shell).1
}

fn walk(processes: &[Process], pane_shell: u32) -> (Foreground, Option<Session>) {
    let mut found = Foreground {
        shell: ShellKind::Other,
        remote: Remoteness::Unknown,
    };
    let mut pane = None;
    let mut children: HashMap<u32, Vec<&Process>> = HashMap::new();
    for process in processes {
        if process.id == pane_shell {
            pane = Some(process);
        }
        children.entry(process.parent).or_default().push(process);
    }
    let Some(mut current) = pane else {
        return (found, None);
    };

    // Ids that come round in a circle must end the walk.
    let mut seen = HashSet::new();
    // Of the deepest shell.
    let mut blind = false;
    // What runs inside WSL cannot be seen from here, whatever Windows program
    // shows below `wsl.exe`.
    let mut inside_wsl = false;
    loop {
        seen.insert(current.id);
        match program(&current.name) {
            Program::Shell {
                kind,
                blind: unseen,
            } => {
                found.shell = kind;
                blind = unseen;
                inside_wsl |= kind == ShellKind::Wsl;
            }
            Program::Remote(remote) => {
                found.remote = Remoteness::Remote(remote);
                let session = remote.carries_the_keyboard().then_some(Session {
                    id: current.id,
                    created: current.created,
                });
                return (found, session);
            }
            Program::Hides => return (found, None),
            Program::ConsoleHost | Program::Other => break,
        }
        let next = children
            .get(&current.id)
            .into_iter()
            .flatten()
            .copied()
            .filter(|child| !seen.contains(&child.id))
            .filter(|child| child.created == 0 || child.created >= current.created)
            .filter(|child| !matches!(program(&child.name), Program::ConsoleHost))
            .max_by_key(|child| (child.created, child.id));
        let Some(next) = next else {
            break;
        };
        current = next;
    }
    if !blind && !inside_wsl {
        found.remote = Remoteness::Local;
    }
    (found, None)
}

/// Whether the pane's program is a shell from which nothing is still running,
/// as far as the list shows: no child but the hosts of console windows. A
/// program left open beside the prompt counts too.
pub fn at_prompt(processes: &[Process], pane_shell: u32) -> bool {
    let Some(pane) = processes.iter().find(|process| process.id == pane_shell) else {
        return false;
    };
    matches!(program(&pane.name), Program::Shell { .. })
        && !processes.iter().any(|child| {
            child.parent == pane_shell
                && child.id != pane_shell
                && (child.created == 0 || child.created >= pane.created)
                && !matches!(program(&child.name), Program::ConsoleHost)
        })
}

/// The ids of `root` and of every process below it by parent id, each once:
/// all that [`foreground`] can look at, so only their creation times are needed.
/// Links are not checked against those times, so this may list more than
/// [`foreground`] visits. Empty if `root` is not in the list.
pub fn tree_ids(processes: &[Process], root: u32) -> Vec<u32> {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut found = Vec::new();
    for process in processes {
        if process.id == root {
            found = vec![root];
        }
        children.entry(process.parent).or_default().push(process.id);
    }
    let mut seen: HashSet<u32> = found.iter().copied().collect();
    let mut at = 0;
    while let Some(&parent) = found.get(at) {
        at += 1;
        for &child in children.get(&parent).into_iter().flatten() {
            if seen.insert(child) {
                found.push(child);
            }
        }
    }
    found
}

/// Run by `/bin/sh` inside a distribution with the pane id as `$1` and the
/// application instance as `$2`.
///
/// The processes that carry both in their environment only tell which terminals
/// are the pane's. Of each such terminal the leader of the foreground process
/// group is then named, whose `comm` anyone may read, so `sudo` and `su` show
/// although their environment cannot be read. After the name in
/// `/proc/<pid>/stat`, `$5` is the terminal and `$6` its foreground group.
///
/// It prints `fg <name>` for each terminal, `?` for a leader that has ended or
/// whose environment cannot be read, and `ok` last if it looked at a terminal at
/// all. Status 3 says that `grep` cannot search NUL-separated records.
const WSL_SCRIPT: &str = concat!(
    // One record with `-z`, two lines without it.
    r#"[ "$(printf 'a\nb\0' | grep -cz '' 2>/dev/null)" = 1 ] || exit 3; "#,
    r#"a=$(grep -lsz "^T3K_PANE=$1\$" /proc/[0-9]*/environ); "#,
    // Without a file to search, `grep` would read its input.
    r#"[ -n "$a" ] && a=$(grep -lsz "^T3K_INSTANCE=$2\$" $a); "#,
    r#"seen=' '; ok=; for e in $a; do "#,
    r#"read -r s 2>/dev/null <"${e%/environ}/stat" || { echo '?'; continue; }; set -- ${s##*) }; "#,
    r#"[ "$5" -ne 0 ] && [ "$6" -gt 0 ] || continue; "#,
    r#"case $seen in *" $6 "*) continue;; esac; seen="$seen$6 "; ok=1; "#,
    r#"if read -r c 2>/dev/null <"/proc/$6/comm"; then printf 'fg %s\n' "$c"; "#,
    r#"[ -r "/proc/$6/environ" ] || echo '?'; else echo '?'; fi; "#,
    r#"done; [ "$ok" ] && echo ok; exit 0"#,
);

/// Why there is no command for [`wsl_probe`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeError {
    /// The text cannot be the name of a distribution.
    Distribution(String),
    /// The text is not a pane id.
    Pane(String),
    /// The text cannot name an instance of the application.
    Instance(String),
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (text, what) = match self {
            Self::Distribution(text) => (text, "a distribution name"),
            Self::Pane(text) => (text, "a pane id"),
            Self::Instance(text) => (text, "an application instance"),
        };
        let quoted = json_string(&clean(text, MAX_PROFILE_NAME));
        write!(f, "cannot look into WSL: {quoted} is not {what}")
    }
}

impl std::error::Error for ProbeError {}

/// The command that asks the distribution `distro` what is in the foreground of
/// the terminals of one pane, for [`wsl_remote`] to read.
///
/// It finds the pane by `T3K_PANE=<pane>` and `T3K_INSTANCE=<instance>` in the
/// environment of a process, so both variables have to reach the distribution
/// (`WSLENV`). The instance tells apart applications that run at the same time,
/// whose pane ids are alike; it is made of digits, hex letters and `-`.
///
/// Only the output of a run that ended with status 0 counts. After any other
/// status, or if it has not ended in the time the caller allows, the answer is
/// [`Remoteness::Unknown`]. It can take long where the distribution has to be
/// started, so it is not for a thread that must not wait.
///
/// The program is `wsl.exe` by name only; the caller supplies its full path.
pub fn wsl_probe(distro: &str, pane: &str, instance: &str) -> Result<ShellCommand, ProbeError> {
    // The rule for what follows `wsl:` in the name of a shell profile.
    if Settings::default()
        .check_profile(&format!("wsl:{distro}"))
        .is_err()
    {
        return Err(ProbeError::Distribution(distro.to_owned()));
    }
    // Both texts end up in a pattern that the script searches for. Only the
    // canonical spelling of a pane id parses, and neither alphabet has a
    // character with a meaning there.
    if pane.parse::<PaneId>().is_err() {
        return Err(ProbeError::Pane(pane.to_owned()));
    }
    let plain = |b: u8| b.is_ascii_hexdigit() || b == b'-';
    if instance.is_empty() || instance.len() > MAX_INSTANCE || !instance.bytes().all(plain) {
        return Err(ProbeError::Instance(instance.to_owned()));
    }
    let args = [
        "-d", distro, "-e", "/bin/sh", "-c", WSL_SCRIPT, "sh", pane, instance,
    ];
    Ok(ShellCommand {
        program: PathBuf::from("wsl.exe"),
        args: args.map(str::to_owned).to_vec(),
    })
}

/// Reads the output of [`wsl_probe`]. A remote program in the foreground of any
/// terminal of the pane makes it remote. It is local only if the script says it
/// looked, and every terminal shows a program behind which nothing is hidden.
/// Everything else is [`Remoteness::Unknown`]: no output, output that stops
/// short or cannot be read, `sudo` and its like, and `wsl.exe` run from inside.
pub fn wsl_remote(output: &str) -> Remoteness {
    let mut lines = output.lines();
    if lines.next_back() != Some("ok") {
        return Remoteness::Unknown;
    }
    let mut named = false;
    let mut unclear = false;
    for line in lines {
        let name = line.strip_prefix("fg ").filter(|name| !name.is_empty());
        // A Windows program started from inside: what it runs in turn is not
        // seen from Linux.
        let windows = name.is_some_and(|name| name.to_ascii_lowercase().ends_with(".exe"));
        match name.map(program) {
            Some(Program::Remote(remote)) => return Remoteness::Remote(remote),
            Some(_) if windows => unclear = true,
            None
            | Some(
                Program::Hides
                | Program::Shell {
                    kind: ShellKind::Wsl,
                    ..
                },
            ) => unclear = true,
            Some(_) => named = true,
        }
    }
    if named && !unclear {
        Remoteness::Local
    } else {
        Remoteness::Unknown
    }
}

/// Whether the output of [`wsl_probe`] shows a shell of Linux in the foreground
/// of every terminal of the pane: nothing was started from a prompt that is
/// still in front.
pub fn wsl_at_prompt(output: &str) -> bool {
    let mut lines = output.lines();
    if lines.next_back() != Some("ok") {
        return false;
    }
    let mut any = false;
    for line in lines {
        let Some(name) = line.strip_prefix("fg ") else {
            return false;
        };
        let shell = matches!(
            program(name),
            Program::Shell { kind, .. } if kind != ShellKind::Wsl
        );
        if !shell || name.to_ascii_lowercase().ends_with(".exe") {
            return false;
        }
        any = true;
    }
    any
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    const PANE: u32 = 100;

    #[test]
    fn a_shell_is_at_its_prompt_while_it_has_no_child() {
        for shell in ["cmd.exe", "powershell.exe", "bash.exe"] {
            assert!(at_prompt(&chain(&[shell]), PANE), "{shell}");
            assert!(at_prompt(&chain(&[shell, "conhost.exe"]), PANE), "{shell}");
            for child in ["cmd.exe", "ping.exe", "claude.exe", "ssh.exe"] {
                assert!(!at_prompt(&chain(&[shell, child]), PANE), "{shell} {child}");
            }
        }
        // A program that is no shell, and a pane that is not in the list.
        assert!(!at_prompt(&chain(&["ping.exe"]), PANE));
        assert!(!at_prompt(&chain(&["cmd.exe"]), PANE + 7));
        // An older process with the same parent id is not a child.
        let mut list = chain(&["cmd.exe", "ping.exe"]);
        list[1].created = 1;
        assert!(at_prompt(&list, PANE));
    }

    #[test]
    fn a_linux_shell_is_at_its_prompt_when_every_terminal_shows_one() {
        for yes in ["fg bash\nok\n", "fg zsh\nfg fish\nok\n"] {
            assert!(wsl_at_prompt(yes), "{yes:?}");
        }
        for no in [
            "fg vim\nok\n",
            "fg bash\nfg sleep\nok\n",
            "fg bash\n?\nok\n",
            "fg cmd.exe\nok\n",
            "fg bash\n",
            "ok\n",
            "",
        ] {
            assert!(!wsl_at_prompt(no), "{no:?}");
        }
    }

    fn known(name: &str) -> Remote {
        Remote::named(name).expect(name)
    }

    fn process(id: u32, parent: u32, name: &str, created: u64) -> Process {
        Process {
            id,
            parent,
            name: name.to_owned(),
            created,
        }
    }

    /// The pane's program and below it one child after the other.
    fn chain(names: &[&str]) -> Vec<Process> {
        (0u32..)
            .zip(names)
            .map(|(at, name)| {
                let parent = if at == 0 { 1 } else { PANE + at - 1 };
                process(PANE + at, parent, name, 1000 + u64::from(at))
            })
            .collect()
    }

    fn local(shell: ShellKind) -> Foreground {
        Foreground {
            shell,
            remote: Remoteness::Local,
        }
    }

    fn remote(shell: ShellKind, remote: Remote) -> Foreground {
        Foreground {
            shell,
            remote: Remoteness::Remote(remote),
        }
    }

    fn unknown(shell: ShellKind) -> Foreground {
        Foreground {
            shell,
            remote: Remoteness::Unknown,
        }
    }

    #[test]
    fn chains() {
        #[allow(non_snake_case)]
        let [Ssh, Docker, Kubectl] = [known("ssh"), known("docker"), known("kubectl")];
        use ShellKind::{Cmd, Csh, Other, Posix, PowerShell, Wsl};

        let cases: &[(&[&str], Foreground)] = &[
            (&["powershell.exe"], local(PowerShell)),
            (&["pwsh.exe"], local(PowerShell)),
            (&["powershell.exe", "cmd.exe"], local(Cmd)),
            (&["cmd.exe", "powershell.exe"], local(PowerShell)),
            (&["powershell.exe", "nu.exe"], local(Other)),
            (&["powershell.exe", "ssh.exe"], remote(PowerShell, Ssh)),
            (&["powershell.exe", "cmd.exe", "ssh.exe"], remote(Cmd, Ssh)),
            (
                &["powershell.exe", "node.exe", "docker.exe"],
                local(PowerShell),
            ),
            (
                &["powershell.exe", "python.exe", "ssh.exe"],
                local(PowerShell),
            ),
            (
                &["powershell.exe", "bash.exe", "kubectl.exe"],
                remote(Posix, Kubectl),
            ),
            (&["powershell.exe", "fish.exe", "ssh"], remote(Other, Ssh)),
            (&["cmd.exe", "wsl.exe", "ssh.exe"], remote(Wsl, Ssh)),
            // What such a shell starts may not show.
            (&["bash.exe"], unknown(Posix)),
            (&["bash.exe", "bash.exe"], unknown(Posix)),
            (&["powershell.exe", "zsh.exe"], unknown(Posix)),
            (&["powershell.exe", "sh.exe"], unknown(Posix)),
            (&["bash.exe", "vim.exe"], unknown(Posix)),
            (&["powershell.exe", "fish.exe"], unknown(Other)),
            (&["powershell.exe", "dash.exe"], unknown(Posix)),
            (&["cmd.exe", "ash"], unknown(Posix)),
            (&["cmd.exe", "ksh.exe"], unknown(Posix)),
            (&["cmd.exe", "MKSH.EXE"], unknown(Posix)),
            (&["cmd.exe", r"C:\tools\busybox.exe"], unknown(Other)),
            (&["cmd.exe", "csh.exe"], unknown(Csh)),
            (&["cmd.exe", "TCSH"], unknown(Csh)),
            (&["cmd.exe", "xonsh.exe"], unknown(Other)),
            (&["cmd.exe", "elvish"], unknown(Other)),
            // A shell below it that shows its children settles it.
            (&["bash.exe", "cmd.exe"], local(Cmd)),
            (&["cmd.exe", "wsl.exe"], unknown(Wsl)),
            // The store version of WSL runs a second `wsl.exe` below the first.
            (&["cmd.exe", "wsl.exe", "wsl.exe"], unknown(Wsl)),
            (&["powershell.exe", "wsl.exe", "cmd.exe"], unknown(Cmd)),
            // Behind these nothing can be told.
            (&["powershell.exe", "sudo.exe"], unknown(PowerShell)),
            (
                &["powershell.exe", "sudo.exe", "ssh.exe"],
                unknown(PowerShell),
            ),
            (&["cmd.exe", "tmux.exe"], unknown(Cmd)),
            (&["cmd.exe", "screen"], unknown(Cmd)),
            (&["cmd.exe", "su"], unknown(Cmd)),
            (&["cmd.exe", "doas"], unknown(Cmd)),
            (&["cmd.exe", "sshpass.exe"], unknown(Cmd)),
            (&["sudo.exe"], unknown(Other)),
            // Not in the chain of shells.
            (&["cmd.exe", "node.exe", "sudo.exe"], local(Cmd)),
            // Upper case, no extension, a full path.
            (&["POWERSHELL.EXE", "CMD", "SSH.EXE"], remote(Cmd, Ssh)),
            (&["PwSh", "Docker"], remote(PowerShell, Docker)),
            (&["Bash", "KUBECTL"], remote(Posix, Kubectl)),
            (&["WSL.EXE"], unknown(Wsl)),
            (
                &[r"C:\Windows\System32\cmd.exe", "/usr/bin/ssh"],
                remote(Cmd, Ssh),
            ),
            (&[r"D:\tools\PWSH.EXE"], local(PowerShell)),
            // Names that only look alike.
            (&["powershell.exe", "ssh-agent.exe"], local(PowerShell)),
            (&["powershell.exe", "docker-desktop.exe"], local(PowerShell)),
            (&["powershell.exe", "putty.exe"], local(PowerShell)),
            (&["powershell.exe", "ssh-keygen.exe"], local(PowerShell)),
            (&["powershell.exe", "cmd.scr", "ssh.exe"], local(PowerShell)),
            (&["powershell.exe", "wsl.tmp"], local(PowerShell)),
            (&["powershell.exe", "ssh.com"], local(PowerShell)),
            // The pane runs something else than a shell.
            (&["ssh.exe"], remote(Other, Ssh)),
            (&["node.exe", "docker.exe"], local(Other)),
            (&["editor.exe", "cmd.exe", "ssh.exe"], local(Other)),
        ];
        for (names, expected) in cases {
            assert_eq!(foreground(&chain(names), PANE), *expected, "{names:?}");
        }
    }

    #[test]
    fn every_remote_program_is_found_however_it_is_written() {
        for name in [
            "ssh",
            "scp",
            "sftp",
            "plink",
            "mosh",
            "mosh-client",
            "telnet",
            "docker",
            "docker-compose",
            "podman",
            "nerdctl",
            "kubectl",
            "vagrant",
            "az",
            "gh",
            "gcloud",
            "aws",
        ] {
            let program = known(name);
            assert_eq!(program.to_string(), name);
            assert_eq!(program.running_here(), format!("{name} is running here"));
            let upper = name.to_ascii_uppercase();
            for written in [
                name.to_owned(),
                format!("{name}.exe"),
                format!("{upper}.EXE"),
                upper,
                format!(r"C:\Program Files\project-a\{name}.exe"),
                format!("/usr/bin/{name}"),
            ] {
                let processes = chain(&["cmd.exe", &written]);
                assert_eq!(
                    foreground(&processes, PANE),
                    remote(ShellKind::Cmd, program),
                    "{written}"
                );
                assert_eq!(
                    wsl_remote(&format!("fg {written}\nok\n")),
                    Remoteness::Remote(program),
                    "{written}"
                );
            }
            // Another ending makes it another program.
            let other = format!("{name}.cmd");
            assert_eq!(
                foreground(&chain(&["cmd.exe", &other]), PANE),
                local(ShellKind::Cmd)
            );
        }
        assert_eq!(Remote::named("putty"), None);
        assert_eq!(Remote::named("wsl"), None);
    }

    #[test]
    fn nothing_below_a_remote_program_counts() {
        // `ssh` runs a `cmd.exe` for a `ProxyCommand`.
        let processes = chain(&["powershell.exe", "ssh.exe", "cmd.exe"]);
        assert_eq!(
            foreground(&processes, PANE),
            remote(ShellKind::PowerShell, known("ssh"))
        );
    }

    #[test]
    fn of_equal_times_the_higher_id_wins() {
        for created in [20, 0] {
            let mut processes = vec![
                process(PANE, 1, "cmd.exe", 10),
                process(300, PANE, "ssh.exe", created),
                process(200, PANE, "node.exe", created),
            ];
            for _ in 0..2 {
                assert_eq!(
                    foreground(&processes, PANE),
                    remote(ShellKind::Cmd, known("ssh")),
                    "{created}"
                );
                // The order of the list makes no difference.
                processes.reverse();
            }
        }
    }

    #[test]
    fn console_hosts_are_not_the_foreground() {
        let mut processes = chain(&["powershell.exe", "cmd.exe"]);
        // Both are younger than the shell that counts.
        processes.push(process(200, PANE, "conhost.exe", 5000));
        processes.push(process(201, PANE, "OpenConsole.exe", 6000));
        assert_eq!(foreground(&processes, PANE), local(ShellKind::Cmd));
        processes.push(process(202, PANE + 1, "ssh.exe", 7000));
        processes.push(process(203, PANE + 1, "CONHOST.EXE", 8000));
        assert_eq!(
            foreground(&processes, PANE),
            remote(ShellKind::Cmd, known("ssh"))
        );
    }

    #[test]
    fn the_newest_of_several_children_wins() {
        let mut processes = vec![
            process(PANE, 1, "powershell.exe", 10),
            process(300, PANE, "ssh.exe", 30),
            process(200, PANE, "cmd.exe", 20),
        ];
        assert_eq!(
            foreground(&processes, PANE),
            remote(ShellKind::PowerShell, known("ssh"))
        );
        processes.push(process(150, PANE, "node.exe", 40));
        assert_eq!(foreground(&processes, PANE), local(ShellKind::PowerShell));
        // A child whose time is unknown counts as the oldest.
        processes.push(process(400, PANE, "docker.exe", 0));
        assert_eq!(foreground(&processes, PANE), local(ShellKind::PowerShell));
    }

    #[test]
    fn a_child_older_than_its_parent_is_not_its_child() {
        let processes = [
            process(PANE, 1, "cmd.exe", 50),
            process(200, PANE, "ssh.exe", 49),
        ];
        assert_eq!(foreground(&processes, PANE), local(ShellKind::Cmd));
    }

    #[test]
    fn an_unknown_time_rejects_no_link() {
        for (parent, child) in [(50, 0), (0, 49), (0, 0), (50, 50)] {
            let processes = [
                process(PANE, 1, "cmd.exe", parent),
                process(200, PANE, "ssh.exe", child),
            ];
            assert_eq!(
                foreground(&processes, PANE),
                remote(ShellKind::Cmd, known("ssh")),
                "{parent} {child}"
            );
        }
    }

    #[test]
    fn circles_end() {
        let processes = [
            process(PANE, 300, "cmd.exe", 0),
            process(200, PANE, "powershell.exe", 0),
            process(300, 200, "bash.exe", 0),
        ];
        assert_eq!(foreground(&processes, PANE), unknown(ShellKind::Posix));

        let own_parent = [process(PANE, PANE, "cmd.exe", 10)];
        assert_eq!(foreground(&own_parent, PANE), local(ShellKind::Cmd));
    }

    #[test]
    fn a_missing_pane_process_is_nothing_known() {
        let processes = [process(200, PANE, "ssh.exe", 10)];
        assert_eq!(foreground(&processes, PANE), unknown(ShellKind::Other));
        assert_eq!(foreground(&[], PANE), unknown(ShellKind::Other));
    }

    #[test]
    fn a_remote_session_is_one_run_of_a_program() {
        let session = |id, created| Some(Session { id, created });
        let ssh = chain(&["cmd.exe", "ssh.exe"]);
        assert_eq!(remote_session(&ssh, PANE), session(PANE + 1, 1001));
        // The same program started again, by the same id too.
        let again = [
            process(PANE, 1, "cmd.exe", 1000),
            process(PANE + 1, PANE, "ssh.exe", 2000),
        ];
        assert_eq!(remote_session(&again, PANE), session(PANE + 1, 2000));
        // What runs below it is of the same session.
        let helper = chain(&["cmd.exe", "ssh.exe", "cmd.exe"]);
        assert_eq!(remote_session(&helper, PANE), session(PANE + 1, 1001));
        // Where nothing remote is found there is none.
        for names in [
            &["cmd.exe"][..],
            &["cmd.exe", "node.exe", "ssh.exe"],
            &["cmd.exe", "sudo.exe", "ssh.exe"],
            &["bash.exe"],
        ] {
            assert_eq!(remote_session(&chain(names), PANE), None, "{names:?}");
        }
        assert_eq!(remote_session(&ssh, 999), None);
    }

    #[test]
    fn only_what_carries_the_keyboard_has_a_far_shell() {
        let carriers = ["ssh", "plink", "mosh", "mosh-client", "telnet"];
        for known in REMOTE_PROGRAMS {
            let name = format!("{}.exe", known.name);
            let processes = chain(&["cmd.exe", &name]);
            let carries = carriers.contains(&known.name);
            assert_eq!(known.carries_the_keyboard(), carries, "{name}");
            assert_eq!(
                remote_session(&processes, PANE).is_some(),
                carries,
                "{name}"
            );
            // Each of them makes the pane remote all the same.
            assert_eq!(
                foreground(&processes, PANE).remote,
                Remoteness::Remote(*known),
                "{name}"
            );
        }
        // What one of them starts to carry it for itself does not count.
        let inside = chain(&["cmd.exe", "gh.exe", "ssh.exe"]);
        assert_eq!(remote_session(&inside, PANE), None);
    }

    #[test]
    fn the_tree_below_a_process() {
        let mut processes = chain(&["cmd.exe", "node.exe", "docker.exe"]);
        processes.push(process(200, PANE, "conhost.exe", 1));
        processes.push(process(300, 1, "other.exe", 1));
        let mut ids = tree_ids(&processes, PANE);
        ids.sort_unstable();
        assert_eq!(ids, [PANE, PANE + 1, PANE + 2, 200]);
        assert_eq!(tree_ids(&processes, 999), [0u32; 0]);
        // The root's parent is one of its descendants.
        let circle = [process(1, 2, "cmd.exe", 0), process(2, 1, "cmd.exe", 0)];
        assert_eq!(tree_ids(&circle, 1), [1, 2]);
    }

    #[test]
    fn many_processes_take_little_time() {
        // A chain as long as the list, the worst case for a walk that searches
        // the list at every step.
        let mut names = vec!["cmd.exe"; 9_999];
        names.push("ssh.exe");
        let processes = chain(&names);
        let started = Instant::now();
        assert_eq!(
            foreground(&processes, PANE),
            remote(ShellKind::Cmd, known("ssh"))
        );
        let taken = started.elapsed();
        assert!(taken < Duration::from_secs(1), "{taken:?}");
    }

    #[test]
    fn the_probe_is_separate_arguments() {
        let command = wsl_probe("Ubuntu-22.04", "p12", "4242-1dc0ffee").expect("a command");
        assert_eq!(command.program, PathBuf::from("wsl.exe"));
        assert_eq!(
            command.args,
            [
                "-d",
                "Ubuntu-22.04",
                "-e",
                "/bin/sh",
                "-c",
                WSL_SCRIPT,
                "sh",
                "p12",
                "4242-1dc0ffee"
            ]
        );
    }

    #[test]
    fn the_probe_refuses_what_is_no_name() {
        for distro in ["", "-u", "a b", "a;b", "..", &"a".repeat(65)] {
            assert_eq!(
                wsl_probe(distro, "p1", "1-a"),
                Err(ProbeError::Distribution(distro.to_owned())),
                "{distro:?}"
            );
        }
        for pane in [
            "", "p", "p0", "p01", "1", "w1", "p1 ", "p1$", "p.*", "p+1", "P1",
        ] {
            assert_eq!(
                wsl_probe("Ubuntu", pane, "1-a"),
                Err(ProbeError::Pane(pane.to_owned())),
                "{pane:?}"
            );
        }
        for instance in ["", "1 a", "1-g", "1.*", "1$", "1\n", &"a".repeat(33)] {
            assert_eq!(
                wsl_probe("Ubuntu", "p1", instance),
                Err(ProbeError::Instance(instance.to_owned())),
                "{instance:?}"
            );
        }
        let longest = format!("{}-{:X}", u32::MAX, u64::MAX);
        assert!(wsl_probe("Ubuntu", "p1", &longest).is_ok(), "{longest}");
        let shown = ProbeError::Pane("p\n1".to_owned()).to_string();
        assert!(!shown.contains('\n'), "{shown:?}");
    }

    #[test]
    fn the_output_of_the_probe() {
        use Remoteness::{Local, Unknown};
        let remote = Remoteness::Remote;

        let cases = [
            ("fg bash\nok\n", Local),
            ("fg bash\r\nok\r\n", Local),
            ("fg vim\nfg bash\nok\n", Local),
            ("fg ssh-agent\nfg sshd\nfg dockerd\nok\n", Local),
            ("fg ssh\nok\n", remote(known("ssh"))),
            ("fg bash\nfg docker\nok\n", remote(known("docker"))),
            ("fg kubectl\nok\n", remote(known("kubectl"))),
            // Windows programs started from inside the distribution.
            ("fg ssh.exe\nok\n", remote(known("ssh"))),
            ("fg docker.exe\nok\n", remote(known("docker"))),
            ("fg KUBECTL.EXE\nok\n", remote(known("kubectl"))),
            // A remote program is named even next to what cannot be told.
            ("fg tmux: client\nfg ssh\nok\n", remote(known("ssh"))),
            ("fg ssh\n?\nok\n", remote(known("ssh"))),
            ("fg sudo\n?\nok\n", Unknown),
            ("fg sudo\nok\n", Unknown),
            ("fg su\nok\n", Unknown),
            ("fg doas\nok\n", Unknown),
            ("fg sshpass\nok\n", Unknown),
            ("fg tmux: client\nfg bash\nok\n", Unknown),
            ("fg screen\nfg bash\nok\n", Unknown),
            ("fg wsl.exe\nok\n", Unknown),
            ("fg cmd.exe\nok\n", Unknown),
            ("fg powershell.exe\nok\n", Unknown),
            ("fg bash.exe\nok\n", Unknown),
            ("fg PING.EXE\nfg bash\nok\n", Unknown),
            ("fg tmux: server\nok\n", Unknown),
            ("fg bash\nfg ok\n", Unknown),
            // A leader that has ended, or runs as another user.
            ("?\nok\n", Unknown),
            ("fg bash\n?\nok\n", Unknown),
            // No marker, nothing looked at, or not what the script prints.
            ("", Unknown),
            ("\n", Unknown),
            ("ok\n", Unknown),
            ("fg bash\n", Unknown),
            ("fg ssh\n", Unknown),
            ("fg bash\nok\nfg bash\n", Unknown),
            ("bash\nok\n", Unknown),
            ("fg \nok\n", Unknown),
            ("wsl: warning\nfg bash\nok\n", Unknown),
            ("o\0k\0", Unknown),
        ];
        for (output, expected) in cases {
            assert_eq!(wsl_remote(output), expected, "{output:?}");
        }
    }
}
