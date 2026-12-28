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
//!
//! [`far_run`] and, inside WSL, [`wsl_far_run`] answer a narrower question, for
//! files that are to be sent through the terminal: which one run of a program
//! hands what is typed to another shell. [`command::suggest`] makes a command
//! that copies the files there instead.

pub mod command;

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

/// A program that takes the user to another machine, a container, another file
/// system or another user.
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

/// Those that [`far_run`] names beside [`REMOTE_PROGRAMS`]: they lead to another
/// shell on this machine, and [`foreground`] has its own answers for them.
const NEAR_PROGRAMS: &[Remote] = remote_programs!["wsl", "sudo", "su", "doas"];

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

/// A program in the foreground by which what is typed reaches another shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FarRun {
    pub program: Remote,
    /// The process whose command line tells where it leads. Inside a WSL
    /// distribution its id and time of start are those the distribution gives.
    pub run: Session,
}

/// What [`wsl_far_run`] finds inside a distribution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WslFarRun {
    pub far: FarRun,
    /// The command line of that process, for [`command::suggest`].
    pub argv: Vec<String>,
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
    let (pane, children) = linked(processes, pane_shell);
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
        let Some(next) = in_front(&children, current, &seen) else {
            break;
        };
        current = next;
    }
    if !blind && !inside_wsl {
        found.remote = Remoteness::Local;
    }
    (found, None)
}

/// The children of each process id.
type Children<'a> = HashMap<u32, Vec<&'a Process>>;

/// The process `pane_shell`, if it is in the list, and who is whose child.
fn linked(processes: &[Process], pane_shell: u32) -> (Option<&Process>, Children<'_>) {
    let mut pane = None;
    let mut children = Children::new();
    for process in processes {
        if process.id == pane_shell {
            pane = Some(process);
        }
        children.entry(process.parent).or_default().push(process);
    }
    (pane, children)
}

/// The child of `current` that is taken to be in the foreground, see
/// [`foreground`].
fn in_front<'a>(
    children: &Children<'a>,
    current: &Process,
    seen: &HashSet<u32>,
) -> Option<&'a Process> {
    children
        .get(&current.id)
        .into_iter()
        .flatten()
        .copied()
        .filter(|child| !seen.contains(&child.id))
        .filter(|child| child.created == 0 || child.created >= current.created)
        .filter(|child| !matches!(program(&child.name), Program::ConsoleHost))
        .max_by_key(|child| (child.created, child.id))
}

fn near(name: &str) -> Option<Remote> {
    NEAR_PROGRAMS
        .iter()
        .find(|program| program.name == name)
        .copied()
}

/// Whether `remote`, started with what `argv` gives, hands what is typed to a
/// shell elsewhere. `argv` is asked only where the name does not say it, and
/// where it cannot be read the answer is no. Whether `gcloud` does also depends
/// on what it started, which is for the caller.
fn leads_on(remote: Remote, argv: impl FnOnce() -> Option<Vec<String>>) -> bool {
    match remote.name {
        "ssh" => argv().is_some_and(|argv| command::ssh_opens_a_shell(&argv)),
        "docker" | "docker-compose" | "podman" => {
            argv().is_some_and(|argv| command::container(&argv).is_some())
        }
        "kubectl" => argv().is_some_and(|argv| command::kubectl_exec(&argv)),
        "gcloud" => argv().is_some_and(|argv| gcloud_shell(&argv)),
        _ => remote.carries_the_keyboard(),
    }
}

/// Whether the command line of `gcloud` is a `compute ssh` with a shell.
fn gcloud_shell(argv: &[String]) -> bool {
    command::gcloud_ssh(argv).is_some_and(|found| found.shell)
}

/// Whether a program by this name is what `gcloud compute ssh` leaves the
/// terminal to. PuTTY opens a window of its own instead.
fn holds_for_gcloud(name: &str) -> bool {
    matches!(
        program(name),
        Program::Remote(remote) if matches!(remote.name, "ssh" | "plink")
    )
}

/// The run of the program in the foreground of the pane by which what is typed
/// reaches a shell elsewhere, found by the walk of [`foreground`]. It is meant
/// for typing into the pane, so the command line has to show that a shell is
/// there:
///
/// - `ssh` with a destination and no command, and none of `-N`, `-f`, `-n`,
///   `-T`, `-W` and their like;
/// - `docker` and `podman`, `compose` included, with an `exec` that has a
///   terminal, takes input and starts a shell by name, or such a `run`, which
///   may also leave the command to the image; never an `attach`;
/// - `kubectl exec` with a terminal that starts a shell by name;
/// - `gcloud compute ssh` without a command, run by Python or as a program of
///   its own, while an `ssh` or `plink` below it has the terminal;
/// - `wsl.exe` started from another shell for the default shell of a
///   distribution. A pane whose own program it is has a folder on this machine;
///   ask [`wsl_far_run`] what runs inside it;
/// - `plink`, `mosh`, `mosh-client` and `telnet` by their names alone.
///
/// `command_line` gives the arguments of one run of a process, the program
/// first. It is asked about `ssh`, `docker`, `podman`, `kubectl`, `gcloud`,
/// `wsl.exe` below a shell and Python with such an `ssh` below it, so it is for
/// a drop and not for a pointer that moves. Everything else is `None`, `scp`,
/// `sftp` and `sudo` of Windows among it, and so is what a command line that
/// cannot be read would have to decide.
///
/// The child that was created last counts, see [`foreground`]: an `ssh` that was
/// started in the background, by `Start-Process -NoNewWindow` for one, is taken
/// for the program in front while the user is at the prompt.
pub fn far_run(
    processes: &[Process],
    pane_shell: u32,
    mut command_line: impl FnMut(Session) -> Option<Vec<String>>,
) -> Option<FarRun> {
    let (pane, children) = linked(processes, pane_shell);
    let mut current = pane?;
    let mut seen = HashSet::new();
    // A shell other than `wsl.exe` stands above.
    let mut from_shell = false;
    loop {
        seen.insert(current.id);
        let run = Session {
            id: current.id,
            created: current.created,
        };
        let of = |program| Some(FarRun { program, run });
        let held = || {
            in_front(&children, current, &seen).is_some_and(|child| holds_for_gcloud(&child.name))
        };
        match program(&current.name) {
            Program::Shell {
                kind: ShellKind::Wsl,
                ..
            } => {
                let typed = from_shell
                    && command_line(run).is_some_and(|argv| command::wsl_starts_a_shell(&argv));
                return near("wsl").filter(|_| typed).and_then(of);
            }
            Program::Shell { .. } => from_shell = true,
            Program::Remote(remote) => {
                let leads =
                    leads_on(remote, || command_line(run)) && (remote.name != "gcloud" || held());
                return leads.then_some(remote).and_then(of);
            }
            Program::Other => {
                let wrapper = command::is_python(&current.name)
                    && held()
                    && command_line(run).is_some_and(|argv| gcloud_shell(&argv));
                return Remote::named("gcloud").filter(|_| wrapper).and_then(of);
            }
            Program::Hides | Program::ConsoleHost => return None,
        }
        current = in_front(&children, current, &seen)?;
    }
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

/// The start of a script for [`wsl_command`], which leaves in `a` the
/// `environ` files of the processes of one pane.
macro_rules! of_the_pane {
    () => {
        concat!(
            // One record with `-z`, two lines without it.
            r#"[ "$(printf 'a\nb\0' | grep -cz '' 2>/dev/null)" = 1 ] || exit 3; "#,
            r#"a=$(grep -lsz "^T3K_PANE=$1\$" /proc/[0-9]*/environ); "#,
            // Without a file to search, `grep` would read its input.
            r#"[ -n "$a" ] && a=$(grep -lsz "^T3K_INSTANCE=$2\$" $a); "#,
        )
    };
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
    of_the_pane!(),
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
    wsl_command(WSL_SCRIPT, distro, pane, instance)
}

/// The command that runs `script` for one pane in the distribution `distro`.
fn wsl_command(
    script: &str,
    distro: &str,
    pane: &str,
    instance: &str,
) -> Result<ShellCommand, ProbeError> {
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
        "-d", distro, "-e", "/bin/sh", "-c", script, "sh", pane, instance,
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

/// Run like [`WSL_SCRIPT`]. Of each terminal of the pane it prints the name of
/// the parent of its session, the leader of the foreground process group and its
/// parents up to the first that is no shell. Where the leader is `sudo`, `su`,
/// `doas` or what may be `gcloud`, the processes below it follow, five deep.
///
/// All fields end with a NUL: `t` and the name for a terminal; `p`, id, time of
/// start, name, number of arguments and the arguments; `k`, id, parent, `1` for
/// a process of the foreground group of a terminal other than this one and `0`
/// otherwise, name, number and arguments; `x` where there is more below than is
/// printed; `ok` last.
const WSL_FAR_SCRIPT: &str = concat!(
    of_the_pane!(),
    r#"name() { c=; read -r c 2>/dev/null <"/proc/$1/comm"; }; "#,
    r#"fields() { read -r s 2>/dev/null <"/proc/$1/stat"; }; "#,
    r#"kids() { cat "/proc/$1/task/$1/children" 2>/dev/null; }; "#,
    r#"words() { printf '%d\0' "$(tr -cd '\0' 2>/dev/null <"/proc/$1/cmdline" | wc -c)"; "#,
    r#"cat "/proc/$1/cmdline" 2>/dev/null; }; "#,
    r#"seen=' '; for e in $a; do "#,
    r#"read -r s 2>/dev/null <"${e%/environ}/stat" || continue; set -- ${s##*) }; "#,
    r#"[ "$5" -ne 0 ] && [ "$6" -gt 0 ] || continue; "#,
    r#"case $seen in *" $6 "*) continue;; esac; seen="$seen$6 "; g=$6; tty=$5; "#,
    // `$4` leads the session of the terminal, and `$2` of that one started it.
    r#"c=; if fields "$4"; then set -- ${s##*) }; name "$2"; fi; "#,
    r#"printf 't\0%s\0' "$c"; p=$g; n=0; "#,
    r#"while [ "$p" -gt 1 ] && [ $n -lt 8 ]; do "#,
    r#"fields "$p" || break; name "$p"; set -- ${s##*) }; "#,
    r#"printf 'p\0%s\0%s\0%s\0' "$p" "${20}" "$c"; words "$p"; "#,
    r#"[ $n -eq 0 ] || case $c in bash|zsh|sh|dash|ash|ksh|mksh|fish|csh|tcsh) ;; *) break;; esac; "#,
    r#"p=$2; n=$((n+1)); done; "#,
    r#"name "$g"; case $c in sudo|su|doas|gcloud|python*) "#,
    r#"q=$g; d=0; n=0; while [ -n "$q" ] && [ $d -lt 5 ] && [ $n -lt 32 ]; do next=; "#,
    r#"for p in $q; do for k in $(kids "$p"); do "#,
    r#"fields "$k" || continue; name "$k"; set -- ${s##*) }; "#,
    r#"f=0; [ "$5" -ne "$tty" ] && [ "$3" -eq "$6" ] && f=1; "#,
    r#"printf 'k\0%s\0%s\0%s\0%s\0' "$k" "$p" "$f" "$c"; words "$k"; "#,
    r#"next="$next $k"; n=$((n+1)); "#,
    r#"done; done; q=$next; d=$((d+1)); done; "#,
    // What is left of `q` when the depth ran out may have more below.
    r#"for p in $q; do [ -z "$(kids "$p")" ] || { printf 'x\0'; break; }; done; "#,
    r#"[ $n -lt 32 ] || printf 'x\0';; esac; "#,
    r#"done; printf 'ok\0'; exit 0"#,
);

/// The command that asks the distribution `distro` which program in the
/// foreground of the pane leads to another shell, for [`wsl_far_run`] to read.
/// The pane is found and the output counts as for [`wsl_probe`].
///
/// It reads command lines, so it is to be asked once, after files were dropped,
/// and not while the pointer moves or nothing happens.
pub fn wsl_far_probe(distro: &str, pane: &str, instance: &str) -> Result<ShellCommand, ProbeError> {
    wsl_command(WSL_FAR_SCRIPT, distro, pane, instance)
}

/// A process as [`WSL_FAR_SCRIPT`] prints it.
struct Linux<'a> {
    run: Session,
    name: &'a str,
    argv: Vec<String>,
}

/// A process below the leader of a foreground.
struct Below<'a> {
    id: u32,
    parent: u32,
    /// It is in the foreground of a terminal other than that of the leader.
    front: bool,
    name: &'a str,
    argv: Vec<String>,
}

struct Terminal<'a> {
    /// The name of the parent of the terminal's session.
    started_by: &'a str,
    /// The leader of the foreground, then its parents.
    chain: Vec<Linux<'a>>,
    below: Vec<Below<'a>>,
}

/// A count and that many arguments.
fn arguments<'a>(fields: &mut impl Iterator<Item = &'a str>) -> Option<Vec<String>> {
    let count: usize = fields.next()?.parse().ok()?;
    (0..count)
        .map(|_| fields.next().map(str::to_owned))
        .collect()
}

fn terminals(output: &str) -> Option<Vec<Terminal<'_>>> {
    // Whole or not at all.
    let body = output.strip_suffix("ok\0")?;
    if !body.is_empty() && !body.ends_with('\0') {
        return None;
    }
    let mut fields = body.split_terminator('\0');
    let mut terminals: Vec<Terminal<'_>> = Vec::new();
    while let Some(tag) = fields.next() {
        match tag {
            "t" => terminals.push(Terminal {
                started_by: fields.next()?,
                chain: Vec::new(),
                below: Vec::new(),
            }),
            "p" => {
                let id = fields.next()?.parse().ok()?;
                let created = fields.next()?.parse().ok()?;
                let name = fields.next()?;
                let argv = arguments(&mut fields)?;
                terminals.last_mut()?.chain.push(Linux {
                    run: Session { id, created },
                    name,
                    argv,
                });
            }
            "k" => {
                let id = fields.next()?.parse().ok()?;
                let parent = fields.next()?.parse().ok()?;
                let front = match fields.next()? {
                    "0" => false,
                    "1" => true,
                    _ => return None,
                };
                let name = fields.next()?;
                let argv = arguments(&mut fields)?;
                terminals.last_mut()?.below.push(Below {
                    id,
                    parent,
                    front,
                    name,
                    argv,
                });
            }
            _ => return None,
        }
    }
    Some(terminals)
}

/// Whether a terminal whose session was started by a process of this name is one
/// that WSL made for the pane, and not one of an editor, `script`, `tmux` or
/// another program inside it.
fn is_of_the_pane(started_by: &str) -> bool {
    matches!(started_by, "init" | "SessionLeader")
        || ["init(", "Relay("]
            .iter()
            .any(|start| started_by.starts_with(start))
}

/// `sudo`, `su` or `doas`, if a program by this name is one of them.
fn as_another_user(name: &str) -> Option<Remote> {
    near(name).filter(|program| matches!(program.name, "sudo" | "su" | "doas"))
}

/// Whether what is typed at this process is read by a shell: it is one that
/// waits for it, or an `ssh` that opens one.
fn is_typed_at(name: &str, argv: &[String]) -> bool {
    match program(name) {
        Program::Shell { kind, .. } => kind != ShellKind::Wsl && command::starts_a_shell(argv),
        Program::Remote(remote) => remote.name == "ssh" && command::ssh_opens_a_shell(argv),
        _ => false,
    }
}

/// Whether all that stands between `process` and the leader of the id `leader`
/// runs as another user or is a shell. A terminal that an editor or a file
/// manager opened is not the one that is typed at.
fn only_shells_between(leader: u32, process: &Below<'_>, below: &[Below<'_>]) -> bool {
    let mut at = process.parent;
    // Ids that come round in a circle must end the walk.
    for _ in below {
        if at == leader {
            return true;
        }
        let Some(parent) = below.iter().find(|other| other.id == at) else {
            return false;
        };
        let shell = matches!(
            program(parent.name),
            Program::Shell { kind, .. } if kind != ShellKind::Wsl
        );
        if !shell && as_another_user(parent.name).is_none() {
            return false;
        }
        at = parent.parent;
    }
    false
}

/// Whether the `sudo`, `su` or `doas` of this id, in the foreground, has a shell
/// in front below it.
fn has_a_shell_below(leader: u32, below: &[Below<'_>]) -> bool {
    let mut elsewhere = below.iter().filter(|process| process.front);
    if let Some(front) = elsewhere.next() {
        // It runs what it was told in a terminal of its own: what is in front
        // there counts, if it is one process.
        return elsewhere.next().is_none()
            && is_typed_at(front.name, &front.argv)
            && only_shells_between(leader, front, below);
    }
    // In the same terminal: down through what runs as another user.
    let mut at = leader;
    for _ in below {
        let mut children = below.iter().filter(|process| process.parent == at);
        let (Some(child), None) = (children.next(), children.next()) else {
            return false;
        };
        if as_another_user(child.name).is_none() {
            return is_typed_at(child.name, &child.argv);
        }
        at = child.id;
    }
    false
}

/// The program that leads on from one terminal and the process it is.
fn leading_on<'a, 'b>(terminal: &'b Terminal<'a>) -> Option<(Remote, &'b Linux<'a>)> {
    let (leader, parents) = terminal.chain.split_first()?;
    let argv = || Some(leader.argv.clone());
    let held = || {
        terminal
            .below
            .iter()
            .any(|process| holds_for_gcloud(process.name))
    };
    match program(leader.name) {
        Program::Remote(remote) => {
            let leads = leads_on(remote, argv) && (remote.name != "gcloud" || held());
            leads.then_some((remote, leader))
        }
        // The Windows program, started from inside.
        Program::Shell {
            kind: ShellKind::Wsl,
            ..
        } => {
            let typed = command::wsl_starts_a_shell(&leader.argv);
            Some((near("wsl").filter(|_| typed)?, leader))
        }
        // A shell that `sudo` or its like started, with other shells between.
        Program::Shell { .. } => {
            if !command::starts_a_shell(&leader.argv) {
                return None;
            }
            let above = parents.iter().find(|parent| {
                !matches!(
                    program(parent.name),
                    Program::Shell { kind, .. } if kind != ShellKind::Wsl
                )
            })?;
            Some((as_another_user(above.name)?, above))
        }
        Program::Hides => {
            let program = as_another_user(leader.name)?;
            has_a_shell_below(leader.run.id, &terminal.below).then_some((program, leader))
        }
        Program::Other => {
            let wrapper = command::is_python(leader.name) && held() && gcloud_shell(&leader.argv);
            Some((Remote::named("gcloud").filter(|_| wrapper)?, leader))
        }
        Program::ConsoleHost => None,
    }
}

/// Reads the output of [`wsl_far_probe`]: what [`far_run`] is for Windows, with
/// `sudo`, `su` and `doas` added, by which what is typed reaches the shell of
/// another user. One of these counts only while a shell, or an `ssh` that opens
/// one, is in front below it, and is then named itself.
///
/// Only the terminals that WSL made for the pane count: what runs in a terminal
/// that an editor, `script`, `dtach` or `zellij` opened inside it gives `None`.
/// So do `tmux` or `screen` in the foreground, two of these terminals that
/// differ, and output that stops short or cannot be read.
pub fn wsl_far_run(output: &str) -> Option<WslFarRun> {
    let mut found: Option<WslFarRun> = None;
    for terminal in terminals(output)? {
        if !is_of_the_pane(terminal.started_by) {
            continue;
        }
        let leader = terminal.chain.first();
        if leader.is_some_and(|leader| {
            matches!(program(leader.name), Program::Hides) && as_another_user(leader.name).is_none()
        }) {
            return None;
        }
        let Some((program, process)) = leading_on(&terminal) else {
            continue;
        };
        let this = WslFarRun {
            far: FarRun {
                program,
                run: process.run,
            },
            argv: process.argv.clone(),
        };
        if found.as_ref().is_some_and(|other| *other != this) {
            return None;
        }
        found = Some(this);
    }
    found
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

    /// The command lines of the processes of a chain, by their place in it.
    fn lines<'a>(lines: &'a [&'a str]) -> impl FnMut(Session) -> Option<Vec<String>> + 'a {
        move |run| {
            let at = usize::try_from(run.id.checked_sub(PANE)?).ok()?;
            assert_eq!(run.created, 1000 + at as u64);
            let line = lines.get(at).filter(|line| !line.is_empty())?;
            Some(line.split(' ').map(str::to_owned).collect())
        }
    }

    /// The name of the program that leads on and its place in the chain.
    fn far(names: &[&str], argv: &[&str]) -> Option<(String, u32)> {
        let processes = chain(names);
        let found = far_run(&processes, PANE, lines(argv))?;
        let at = found.run.id - PANE;
        assert_eq!(found.run.created, 1000 + u64::from(at));
        Some((found.program.to_string(), at))
    }

    fn named(name: &str, at: u32) -> Option<(String, u32)> {
        Some((name.to_owned(), at))
    }

    #[test]
    fn far_runs_are_known_by_their_names() {
        for name in ["plink", "mosh", "mosh-client", "telnet"] {
            let exe = format!("{name}.exe");
            let names = ["powershell.exe", "cmd.exe", &exe, "cmd.exe"];
            // No command line is needed.
            assert_eq!(far(&names, &[]), named(name, 2), "{name}");
            assert_eq!(far(&[&exe], &[]), named(name, 0), "{name}");
        }
        for names in [
            &["cmd.exe"][..],
            &["cmd.exe", "node.exe", "ssh.exe"],
            &["cmd.exe", "scp.exe"],
            &["cmd.exe", "scp.exe", "ssh.exe"],
            &["cmd.exe", "sftp.exe", "ssh.exe"],
            &["cmd.exe", "az.exe"],
            &["cmd.exe", "gh.exe", "ssh.exe"],
            &["cmd.exe", "vagrant.exe", "ssh.exe"],
            &["cmd.exe", "sudo.exe", "ssh.exe"],
            &["cmd.exe", "su"],
            &["cmd.exe", "tmux.exe"],
            // Git Bash, with and without a child that can be seen.
            &["bash.exe"],
            &["powershell.exe", "bash.exe"],
            &["bash.exe", "vim.exe"],
        ] {
            let argv = ["ssh web1"; 4];
            assert_eq!(far(names, &argv), None, "{names:?}");
        }
        assert_eq!(far_run(&[], PANE, lines(&[])), None);
    }

    #[test]
    fn ssh_leads_on_by_its_command_line() {
        for names in [
            &["cmd.exe", "ssh.exe", "cmd.exe"][..],
            &["bash.exe", "ssh.exe"],
        ] {
            assert_eq!(far(names, &["", "ssh -p 22 u@web1"]), named("ssh", 1));
        }
        assert_eq!(far(&["ssh.exe"], &["ssh web1"]), named("ssh", 0));
        for line in [
            "ssh -N -L 80:a:80 web1",
            "ssh -f web1 sleep 60",
            "ssh -W a:22 web1",
            "ssh -T web1",
            "ssh web1 less log",
            "ssh -o RemoteCommand=top web1",
            // A command line that cannot be read says nothing.
            "",
        ] {
            assert_eq!(far(&["cmd.exe", "ssh.exe"], &["", line]), None, "{line}");
        }
        // The hover look does not read command lines and is as it was.
        let processes = chain(&["cmd.exe", "ssh.exe"]);
        assert!(remote_session(&processes, PANE).is_some());
    }

    #[test]
    fn wsl_is_a_far_run_only_below_another_shell() {
        let argv = ["wsl", "wsl -d Ubuntu", "wsl ~", "wsl"];
        for names in [
            &["wsl.exe"][..],
            &["wsl.exe", "wsl.exe"],
            // Programs of Windows started from inside the pane's own WSL.
            &["wsl.exe", "ssh.exe"],
            &["wsl.exe", "cmd.exe", "ssh.exe"],
            &["node.exe", "wsl.exe"],
        ] {
            assert_eq!(far(names, &argv), None, "{names:?}");
        }
        for names in [
            &["cmd.exe", "wsl.exe"][..],
            &["powershell.exe", "wsl.exe", "wsl.exe"],
            &["powershell.exe", "wsl.exe", "ssh.exe"],
            &["bash.exe", "wsl.exe"],
        ] {
            assert_eq!(far(names, &argv), named("wsl", 1), "{names:?}");
        }
        assert_eq!(
            far(&["powershell.exe", "cmd.exe", "wsl.exe"], &argv),
            named("wsl", 2)
        );
        for line in ["wsl -e vim", "wsl -- bash", "wsl top", "wsl --list", ""] {
            assert_eq!(far(&["cmd.exe", "wsl.exe"], &["", line]), None, "{line}");
        }
    }

    #[test]
    fn docker_and_kubectl_lead_on_by_their_command_lines() {
        for (name, line, leads) in [
            ("docker.exe", "docker exec -it web sh", true),
            ("docker.exe", "docker compose exec web sh", true),
            ("podman.exe", "podman run -it alpine", true),
            ("docker-compose.exe", "docker-compose exec web sh", true),
            ("docker.exe", "docker logs -f web", false),
            ("docker.exe", "docker exec web ls", false),
            ("docker.exe", "docker exec -it web vim", false),
            ("docker.exe", "docker attach web", false),
            ("kubectl.exe", "kubectl exec -it pod -- top", false),
            ("kubectl.exe", "kubectl exec -it pod -- sh", true),
            ("kubectl.exe", "kubectl logs -f pod", false),
            // A command line that cannot be read says nothing.
            ("docker.exe", "", false),
            ("kubectl.exe", "", false),
        ] {
            let found = far(&["cmd.exe", name], &["", line]);
            let expected = leads.then(|| (name.trim_end_matches(".exe").to_owned(), 1));
            assert_eq!(found, expected, "{line}");
        }
        // What `docker` starts to do its work does not count.
        let line = "docker compose exec web sh";
        let names = ["cmd.exe", "docker.exe", "docker-compose.exe"];
        assert_eq!(far(&names, &["", line]), named("docker", 1));
    }

    #[test]
    fn gcloud_leads_on_while_ssh_below_it_has_the_terminal() {
        let gcloud = r"C:\sdk\python.exe C:\sdk\lib\gcloud.py compute ssh vm";
        for child in ["ssh.exe", "plink.exe"] {
            // From PowerShell through the batch file, and from `cmd.exe`.
            let names = ["powershell.exe", "cmd.exe", "python.exe", child];
            assert_eq!(far(&names, &["", "", gcloud]), named("gcloud", 2));
            let names = ["cmd.exe", "python.exe", child];
            assert_eq!(far(&names, &["", gcloud]), named("gcloud", 1));
            let command = format!("{gcloud} --command top");
            assert_eq!(far(&names, &["", &command]), None);
        }
        let native = "gcloud compute ssh vm";
        let names = ["cmd.exe", "gcloud.exe", "ssh.exe"];
        assert_eq!(far(&names, &["", native]), named("gcloud", 1));
        // PuTTY has a window of its own, and without a child nothing is held.
        for names in [
            &["cmd.exe", "python.exe", "putty.exe"][..],
            &["cmd.exe", "python.exe"],
            &["cmd.exe", "gcloud.exe"],
            &["cmd.exe", "node.exe", "ssh.exe"],
        ] {
            assert_eq!(far(names, &["", gcloud]), None, "{names:?}");
        }
        let names = ["cmd.exe", "python.exe", "ssh.exe"];
        for line in [
            "python gcloud.py compute scp a vm:",
            "python gcloud.py auth login",
            "python tool.py compute ssh vm",
            "",
        ] {
            assert_eq!(far(&names, &["", line]), None, "{line}");
        }
    }

    #[test]
    fn a_command_line_is_asked_only_where_the_name_does_not_say() {
        let mut asked = Vec::new();
        for names in [
            &["cmd.exe", "plink.exe"][..],
            &["cmd.exe", "vim.exe"],
            &["wsl.exe"],
            &["cmd.exe", "python.exe"],
        ] {
            far_run(&chain(names), PANE, |run| {
                asked.push(run.id);
                None
            });
        }
        assert_eq!(asked, [0u32; 0]);
    }

    /// A process record of the script for [`wsl_far_probe`].
    fn record(id: u32, name: &str, argv: &[&str]) -> String {
        let mut out = format!("p\0{id}\0{}\0{name}\0{}\0", id * 10, argv.len());
        for word in argv {
            out.push_str(word);
            out.push('\0');
        }
        out
    }

    /// What the script prints for one terminal: the parent of its session, its
    /// leader and the parents.
    fn terminal_of(started_by: &str, chain: &[(&str, &str)]) -> String {
        let mut out = format!("t\0{started_by}\0");
        for (id, (name, line)) in (500..).zip(chain) {
            let argv: Vec<&str> = line.split(' ').collect();
            out.push_str(&record(id, name, &argv));
        }
        out
    }

    /// A terminal that WSL made for the pane.
    fn terminal(chain: &[(&str, &str)]) -> String {
        terminal_of("Relay(499)", chain)
    }

    /// The record of a process below the leader.
    fn below(id: u32, parent: u32, front: bool, name: &str, line: &str) -> String {
        let argv: Vec<&str> = line.split(' ').collect();
        let front = u8::from(front);
        let mut out = format!("k\0{id}\0{parent}\0{front}\0{name}\0{}\0", argv.len());
        for word in argv {
            out.push_str(word);
            out.push('\0');
        }
        out
    }

    /// The program found in the output, and the id of its process.
    fn found(output: &str) -> Option<(String, u32)> {
        let found = wsl_far_run(output)?;
        assert_eq!(found.far.run.created, u64::from(found.far.run.id) * 10);
        Some((found.far.program.to_string(), found.far.run.id))
    }

    type Chain<'a> = &'a [(&'a str, &'a str)];
    /// A terminal and what is to be found in it.
    type Case<'a> = (Chain<'a>, Option<(&'a str, u32)>);

    fn check(cases: &[Case<'_>]) {
        for (chain, expected) in cases {
            let output = format!("{}ok\0", terminal(chain));
            let expected = expected.map(|(name, id)| (name.to_owned(), id));
            assert_eq!(found(&output), expected, "{chain:?}");
        }
    }

    #[test]
    fn what_leads_on_inside_wsl() {
        let shell: (&str, &str) = ("bash", "-bash");
        check(&[
            (&[("ssh", "ssh web1"), shell], Some(("ssh", 500))),
            (&[("ssh", "ssh -N web1"), shell], None),
            (&[("ssh", "ssh web1 top"), shell], None),
            (&[("telnet", "telnet h"), shell], Some(("telnet", 500))),
            (
                &[("mosh-client", "mosh-client")],
                Some(("mosh-client", 500)),
            ),
            // Windows programs started from inside.
            (
                &[("ssh.exe", "/init /mnt/c/x/ssh.exe ssh.exe web1")],
                Some(("ssh", 500)),
            ),
            (
                &[("wsl.exe", "/init /mnt/c/x/wsl.exe wsl.exe")],
                Some(("wsl", 500)),
            ),
            (
                &[("wsl.exe", "/init /mnt/c/x/wsl.exe wsl.exe -e top")],
                None,
            ),
            (&[("cmd.exe", "/init cmd.exe"), shell], None),
            (
                &[("docker", "docker exec -it web sh")],
                Some(("docker", 500)),
            ),
            (&[("docker", "docker ps"), shell], None),
            (
                &[("kubectl", "kubectl exec -it p -- sh")],
                Some(("kubectl", 500)),
            ),
            (&[("scp", "scp a b:"), shell], None),
            (&[("vim", "vim x"), shell], None),
            // A shell of one's own is where it should be.
            (&[shell, ("init", "/init")], None),
            (&[shell, shell, ("sshd", "sshd")], None),
            // The shell that they started has the terminal.
            (&[shell, ("su", "su -"), shell], Some(("su", 501))),
            (
                &[("sh", "sh"), shell, ("sudo", "sudo -s")],
                Some(("sudo", 502)),
            ),
            (
                &[shell, ("su", "su"), ("sudo", "sudo su")],
                Some(("su", 501)),
            ),
            // But not where something else is in front of such a shell, or the
            // shell runs a script.
            (&[("vim", "vim"), shell, ("sudo", "sudo -s")], None),
            (&[("bash", "bash x.sh"), shell, ("sudo", "sudo -s")], None),
            (&[shell, ("script", "script"), ("sudo", "sudo x")], None),
        ]);
    }

    #[test]
    fn sudo_and_its_like_need_a_shell_in_front_below_them() {
        // What is below the leader, which has the id 500: parent, whether it
        // is in front of another terminal, and the command line.
        type Under<'a> = &'a [(u32, bool, &'a str)];
        let cases: &[(Under<'_>, bool)] = &[
            (&[], false),
            // In the terminal of `sudo` itself.
            (&[(500, false, "bash")], true),
            (&[(500, false, "su"), (600, false, "-bash")], true),
            (&[(500, false, "ssh web1")], true),
            (&[(500, false, "ssh -N web1")], false),
            (&[(500, false, "vim x")], false),
            (&[(500, false, "apt upgrade")], false),
            // What that starts is not asked, a shell of its own neither.
            (&[(500, false, "apt upgrade"), (600, false, "sh")], false),
            (&[(500, false, "sh -c apt")], false),
            (&[(500, false, "bash"), (500, false, "tee log")], false),
            // In a terminal that `sudo` made for it.
            (&[(500, false, "sudo -i"), (600, true, "-bash")], true),
            (
                &[
                    (500, false, "sudo su"),
                    (600, false, "su"),
                    (601, true, "bash"),
                ],
                true,
            ),
            (&[(500, false, "sudo ssh a"), (600, true, "ssh a")], true),
            (
                &[
                    (500, false, "sudo -i"),
                    (600, false, "-bash"),
                    (601, true, "vim"),
                ],
                false,
            ),
            (&[(500, false, "sudo vim"), (600, true, "vim")], false),
            (&[(500, true, "bash"), (600, true, "sh")], false),
            // A pipeline, and a pager whose group leader has ended.
            (
                &[
                    (500, false, "sudo -i"),
                    (600, false, "-bash"),
                    (601, true, "seq 9"),
                    (601, true, "less"),
                ],
                false,
            ),
            (
                &[
                    (500, false, "sudo -i"),
                    (600, false, "-bash"),
                    (601, true, "less"),
                ],
                false,
            ),
            // A shell below shells and what runs as another user.
            (
                &[
                    (500, false, "sudo -i"),
                    (600, false, "-bash"),
                    (601, false, "su"),
                    (602, false, "sh"),
                    (603, true, "bash"),
                ],
                true,
            ),
            // The terminal of an editor or a file manager.
            (
                &[
                    (500, false, "sudo nvim"),
                    (600, false, "nvim"),
                    (601, true, "bash"),
                ],
                false,
            ),
            (&[(500, false, "mc"), (600, true, "bash")], false),
            // What started it is not among what was printed.
            (&[(500, false, "sudo -i"), (999, true, "bash")], false),
        ];
        for leader in ["sudo", "su", "doas"] {
            for (under, leads) in cases {
                let mut output = terminal(&[(leader, leader), ("bash", "-bash")]);
                for (id, (parent, front, line)) in (600..).zip(*under) {
                    let name = line.split(' ').next().unwrap_or_default();
                    let name = name.trim_start_matches('-');
                    output.push_str(&below(id, *parent, *front, name, line));
                }
                output.push_str("ok\0");
                let expected = leads.then(|| (leader.to_owned(), 500));
                assert_eq!(found(&output), expected, "{leader} {under:?}");
            }
        }
    }

    #[test]
    fn gcloud_inside_wsl() {
        let python = "python3 /l/gcloud.py compute ssh vm";
        for (name, line, child, leads) in [
            ("python3", python, "ssh", true),
            (
                "gcloud",
                "/bin/sh /usr/bin/gcloud compute ssh vm",
                "ssh",
                true,
            ),
            ("python3", python, "putty.exe", false),
            ("python3", "python3 app.py", "ssh", false),
            (
                "python3",
                "python3 /l/gcloud.py compute ssh vm --command=ls",
                "ssh",
                false,
            ),
        ] {
            let output = format!(
                "{}{}ok\0",
                terminal(&[(name, line)]),
                below(600, 500, false, child, child)
            );
            let expected = leads.then(|| ("gcloud".to_owned(), 500));
            assert_eq!(found(&output), expected, "{line} {child}");
        }
    }

    #[test]
    fn the_command_line_of_a_far_run_inside_wsl_comes_whole() {
        // Arguments that look like the fields around them.
        let argv = [
            "ssh",
            "-o",
            "ProxyCommand=a b\nc",
            "-i",
            "",
            "-l",
            "ok",
            "t",
        ];
        let output = format!("t\0init\0{}ok\0", record(500, "ssh", &argv));
        let found = wsl_far_run(&output).expect("a far run");
        assert_eq!(found.argv, argv);
    }

    #[test]
    fn several_terminals_of_one_pane_inside_wsl() {
        let bash = [("bash", "bash")];
        let shell = terminal(&bash);
        let ssh = terminal(&[("ssh", "ssh web1")]);
        let other = terminal(&[]) + &record(900, "ssh", &["ssh", "web2"]);
        let tmux = terminal(&[("tmux: client", "tmux")]);
        let ssh_found = named("ssh", 500);
        let whole = |terminals: &[&str]| found(&format!("{}ok\0", terminals.concat()));
        assert_eq!(whole(&[&shell, &ssh]), ssh_found);
        assert_eq!(whole(&[&ssh, &shell]), ssh_found);
        // The same process seen twice is one.
        assert_eq!(whole(&[&ssh, &ssh]), ssh_found);
        // Two that differ, and it cannot be told which gets the keys.
        assert_eq!(whole(&[&ssh, &other]), None);
        assert_eq!(whole(&[&ssh, &tmux]), None);
        assert_eq!(whole(&[&tmux, &ssh]), None);
        // A terminal that a program inside the pane opened is not the pane's,
        // whatever runs in it.
        for opener in ["script", "node", "dtach", "zellij", "tmux: server", ""] {
            let inner = terminal_of(opener, &[("ssh", "ssh web1")]);
            assert_eq!(whole(&[&inner]), None, "{opener:?}");
            assert_eq!(whole(&[&shell, &inner]), None, "{opener:?}");
            let inner_other = terminal_of(opener, &[("tmux: client", "tmux")]);
            assert_eq!(whole(&[&ssh, &inner_other]), ssh_found, "{opener:?}");
        }
        for relay in ["init", "init(Ubuntu-22.", "Relay(12)", "SessionLeader"] {
            let own = terminal_of(relay, &[("ssh", "ssh web1")]);
            assert_eq!(whole(&[&own]), ssh_found, "{relay}");
        }
    }

    #[test]
    fn output_of_the_far_probe_that_is_not_whole_says_nothing() {
        let whole = format!(
            "{}{}ok\0",
            terminal(&[("ssh", "ssh web1")]),
            below(600, 500, false, "sh", "sh")
        );
        assert!(wsl_far_run(&whole).is_some());
        for cut in 0..whole.len() {
            assert_eq!(wsl_far_run(&whole[..cut]), None, "{cut}");
        }
        let ssh = terminal(&[("ssh", "ssh web1")]);
        // More below than was printed.
        assert_eq!(wsl_far_run(&format!("{ssh}x\0ok\0")), None);
        for output in [
            "ok\0",
            "t\0ok\0",
            "t\0init\0ok\0",
            "k\x001\x002\x000\0ssh\x000\0ok\0",
            "t\0init\0k\x001\x002\x002\0ssh\x000\0ok\0",
            "p\x001\x002\0ssh\x000\0ok\0",
            "t\0init\0p\0x\x002\0ssh\x000\0ok\0",
            "t\0init\0p\x001\x002\0ssh\x009\0ssh\0ok\0",
            "t\0init\0p\x001\x002\0ssh\x0099999999999999999999\0ok\0",
            "t\0init\0p\x001\x002\0ssh\x00-1\0ok\0",
            "wsl: warning\nt\0init\0ok\0",
            "fg ssh\nok\n",
        ] {
            assert_eq!(wsl_far_run(output), None, "{output:?}");
        }
    }

    #[test]
    fn the_far_probe_is_checked_like_the_other_one() {
        let command = wsl_far_probe("Ubuntu-22.04", "p12", "1-a").expect("a command");
        let near = wsl_probe("Ubuntu-22.04", "p12", "1-a").expect("a command");
        assert_eq!(command.args[5], WSL_FAR_SCRIPT);
        assert_eq!(command.args[..5], near.args[..5]);
        assert_eq!(command.args[6..], near.args[6..]);
        assert!(wsl_far_probe("a b", "p1", "1-a").is_err());
        assert!(wsl_far_probe("Ubuntu", "p.*", "1-a").is_err());
        assert!(wsl_far_probe("Ubuntu", "p1", "1$").is_err());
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
