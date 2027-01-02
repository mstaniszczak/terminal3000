//! Command lines of the programs that lead to a shell elsewhere: whether one
//! carries what is typed there, and what the user could run instead to copy
//! files to where that shell is.
//!
//! The command lines are those of processes of this machine or of a WSL
//! distribution of it. They are read the way each program reads its own, as far
//! as that is needed here, and anything that is not understood gives no answer.

use std::path::{Path, PathBuf};

use crate::quote::{Target, paste_paths};

/// Longest host, container or folder that goes into a command.
const MAX_WORD: usize = 1024;
/// Longest command for `cmd.exe`, in UTF-16 units; its line holds 8191.
const CMD_CAP: usize = 8000;
/// Longest command for another shell, in UTF-16 units.
const COMMAND_CAP: usize = 32 * 1024;
/// The programs that are read here and may be installed as a script.
const SCRIPTS: [&str; 5] = ["docker", "docker-compose", "podman", "kubectl", "gcloud"];

/// The name of the program that `word` runs: without its folder, in lower case
/// and without a final `.exe`.
fn stem(word: &str) -> String {
    let file = word.rsplit(['\\', '/']).next().unwrap_or(word);
    let file = file.to_ascii_lowercase();
    match file.strip_suffix(".exe") {
        Some(name) => name.to_owned(),
        None => file,
    }
}

/// Whether `name`, the name of a program, is that of a Python interpreter.
pub(super) fn is_python(name: &str) -> bool {
    let name = stem(name);
    name.strip_prefix("python").is_some_and(|version| {
        let version = version.strip_prefix('w').unwrap_or(version);
        version.chars().all(|c| c.is_ascii_digit() || c == '.')
    })
}

/// The arguments from the program that is meant on, without what only starts it:
/// the interpreter of a script, and what WSL puts before the arguments of a
/// Windows program.
fn unwrapped(argv: &[String]) -> &[String] {
    let argv = match argv {
        [init, _, rest @ ..] if init == "/init" && !rest.is_empty() => rest,
        _ => argv,
    };
    let Some((first, rest)) = argv.split_first() else {
        return argv;
    };
    let script = if is_python(first) {
        // Python has options with values of their own before the script.
        rest.iter()
            .position(|word| word.to_ascii_lowercase().ends_with("gcloud.py"))
    } else if matches!(stem(first).as_str(), "sh" | "bash" | "dash") {
        // After a `-c` comes a command and not the file of a script.
        rest.iter()
            .position(|word| !word.starts_with('-'))
            .filter(|&at| !rest.iter().take(at).any(|option| option.contains('c')))
    } else {
        None
    };
    match script.and_then(|at| rest.get(at..)) {
        Some(from @ [script, ..]) => {
            let name = stem(script);
            let name = name.strip_suffix(".py").unwrap_or(&name);
            if SCRIPTS.contains(&name) { from } else { argv }
        }
        _ => argv,
    }
}

/// The shells whose prompt can be typed at, by the name of their program.
const SHELLS: [&str; 7] = ["sh", "bash", "zsh", "ash", "dash", "ksh", "fish"];

/// Whether `words`, a program and its arguments, start a shell that waits for
/// what is typed: one of [`SHELLS`], or `busybox` with such a name after it,
/// with no script and no command to run.
pub(super) fn starts_a_shell<S: AsRef<str>>(words: &[S]) -> bool {
    let mut words = words.iter().map(AsRef::as_ref);
    let Some(program) = words.next() else {
        return false;
    };
    let file = program.rsplit('/').next().unwrap_or(program);
    // A login shell is started with a `-` before its name.
    let mut name = file.strip_prefix('-').unwrap_or(file);
    if name == "busybox" {
        name = words.next().unwrap_or_default();
    }
    SHELLS.contains(&name)
        && words.all(|word| match word.strip_prefix('-') {
            Some(long) if long.starts_with('-') => matches!(
                long,
                "-login" | "-norc" | "-noprofile" | "-posix" | "-interactive"
            ),
            // `-c` brings a command with it.
            Some(letters) => !letters.is_empty() && !letters.contains('c'),
            // A script or a command.
            None => false,
        })
}

/// The letters of `ssh` that take no value.
const SSH_FLAGS: Flags = Flags {
    short: "46AaCfGgKkMNnqsTtVvXxYy",
    long: &[],
};

/// Whether the key and value of a `-o` of `ssh` leave no shell to type at.
fn keeps_the_shell_away(option: &str) -> bool {
    let mut parts = option
        .split(|c: char| c == '=' || c.is_whitespace())
        .filter(|part| !part.is_empty())
        .map(str::to_ascii_lowercase);
    let (Some(key), value) = (parts.next(), parts.next().unwrap_or_default()) else {
        return false;
    };
    match key.as_str() {
        "remotecommand" => value != "none",
        "requesttty" => matches!(value.as_str(), "no" | "false"),
        "sessiontype" => matches!(value.as_str(), "none" | "subsystem"),
        "forkafterauthentication" | "stdinnull" => matches!(value.as_str(), "yes" | "true"),
        _ => false,
    }
}

/// Reads arguments of `ssh`: the number of words among them that are no options,
/// or `None` if an option means that nothing typed reaches a shell: `-N`, `-f`,
/// `-n`, `-T`, `-W` and their like.
fn ssh_words(args: &[String]) -> Option<usize> {
    let mut words = Words::new(args);
    let mut count = 0;
    while let Some(token) = words.next(&SSH_FLAGS) {
        match token {
            Token::Word(_) => count += 1,
            Token::Flag("N" | "f" | "n" | "T" | "s" | "G" | "V", _) => return None,
            Token::Option("W" | "O" | "Q", _) | Token::Broken => return None,
            Token::Option("o", value) if keeps_the_shell_away(value) => return None,
            Token::Flag(..) | Token::Option(..) => {}
        }
    }
    Some(count)
}

/// Whether the command line of `ssh` opens a shell to type at: a destination
/// and no command, and no option against it.
pub(super) fn ssh_opens_a_shell(argv: &[String]) -> bool {
    unwrapped(argv)
        .split_first()
        .is_some_and(|(_, args)| ssh_words(args) == Some(1))
}

/// Whether the command line of `wsl.exe` starts the default shell of a
/// distribution: nothing but the choice of it, of the user and of the folder.
pub(super) fn wsl_starts_a_shell(argv: &[String]) -> bool {
    let Some((_, args)) = unwrapped(argv).split_first() else {
        return false;
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "~" => {}
            "-d" | "--distribution" | "-u" | "--user" | "--cd" => {
                if args.next().is_none() {
                    return false;
                }
            }
            // A command to run, or an option that is not known here.
            _ => return false,
        }
    }
    true
}

/// The options of a command that take no value. Every other one takes one.
struct Flags {
    short: &'static str,
    long: &'static [&'static str],
}

/// One part of a command line. Names of options are without their dashes.
enum Token<'a> {
    Word(&'a str),
    /// An option without a value of its own, with what follows a `=` if
    /// anything does.
    Flag(&'a str, Option<&'a str>),
    Option(&'a str, &'a str),
    /// The value of the last option is missing.
    Broken,
}

/// Reads a command line part by part, as `getopt` and the Go programs do.
struct Words<'a> {
    rest: std::slice::Iter<'a, String>,
    /// What is left of a `-abc`.
    cluster: &'a str,
    /// A `--` has been read, after which all are words.
    ended: bool,
}

impl<'a> Words<'a> {
    fn new(args: &'a [String]) -> Self {
        Self {
            rest: args.iter(),
            cluster: "",
            ended: false,
        }
    }

    fn value(&mut self, name: &'a str) -> Token<'a> {
        match self.rest.next() {
            Some(value) => Token::Option(name, value),
            None => Token::Broken,
        }
    }

    /// The next part, where `flags` are the options that take no value here.
    fn next(&mut self, flags: &Flags) -> Option<Token<'a>> {
        if self.cluster.is_empty() {
            let word = self.rest.next()?.as_str();
            if self.ended {
                return Some(Token::Word(word));
            }
            if word == "--" {
                self.ended = true;
                return self.next(flags);
            }
            if let Some(long) = word.strip_prefix("--") {
                let (name, value) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (long, None),
                };
                return Some(match value {
                    _ if flags.long.contains(&name) => Token::Flag(name, value),
                    Some(value) => Token::Option(name, value),
                    None => self.value(name),
                });
            }
            match word.strip_prefix('-') {
                Some(cluster) if !cluster.is_empty() => self.cluster = cluster,
                _ => return Some(Token::Word(word)),
            }
        }
        let letter = self.cluster.chars().next()?;
        let (name, rest) = self.cluster.split_at(letter.len_utf8());
        let attached = rest.strip_prefix('=');
        if flags.short.contains(letter) {
            self.cluster = if attached.is_some() { "" } else { rest };
            return Some(Token::Flag(name, attached));
        }
        self.cluster = "";
        let value = attached.unwrap_or(rest);
        Some(if rest.is_empty() {
            self.value(name)
        } else {
            Token::Option(name, value)
        })
    }
}

/// Whether a flag with what follows its `=` is set.
fn set(value: Option<&str>) -> bool {
    value != Some("false")
}

/// A `docker` or `podman` command line by which what is typed reaches a shell
/// in a container.
pub(super) struct Container<'a> {
    /// The options that say which daemon is asked, as written.
    connection: Vec<(&'a str, &'a str)>,
    /// There is another option before the command, which may change where it
    /// goes.
    other_options: bool,
    /// It is `exec` of the program itself, not of `compose`.
    exec: bool,
    /// Each option of the `exec` is one that is known to take a value or not to,
    /// so the word taken for the container is it.
    known_options: bool,
    /// The container, or the image or service.
    name: Option<&'a str>,
}

/// Reads the command line of `docker`, `docker-compose` or `podman`; `None`
/// unless it is an `exec` or `run` with a terminal and input that starts a shell,
/// see [`starts_a_shell`], or a `run` that leaves the command to the image.
/// What an `attach` reaches is not on its command line.
pub(super) fn container(argv: &[String]) -> Option<Container<'_>> {
    let (first, args) = unwrapped(argv).split_first()?;
    let program = stem(first);
    if !matches!(program.as_str(), "docker" | "docker-compose" | "podman") {
        return None;
    }
    let mut words = Words::new(args);
    let mut found = Container {
        connection: Vec::new(),
        other_options: false,
        exec: false,
        known_options: true,
        name: None,
    };
    let mut compose = program == "docker-compose";
    let global = Flags {
        short: "Dvhr",
        long: &[
            "debug",
            "tls",
            "tlsverify",
            "help",
            "version",
            "remote",
            "syslog",
            "compatibility",
            // Of the old `docker-compose`.
            "no-ansi",
            "skip-hostname-check",
            "dry-run",
            "all-resources",
            "verbose",
        ],
    };
    let verb = loop {
        match words.next(&global)? {
            Token::Word("compose") if !compose => compose = true,
            Token::Word("container") if !compose => {}
            Token::Word(verb) => break verb,
            // Also among the options of `compose`: `docker-compose -H`.
            Token::Option(
                name @ ("H" | "host" | "c" | "context" | "connection" | "url"),
                value,
            ) => {
                found.connection.push((name, value));
            }
            // The other options of `compose` say which project is meant.
            Token::Option(..) | Token::Flag(..) if compose => {}
            Token::Option("l" | "log-level", _) | Token::Flag("D" | "debug", _) => {}
            Token::Option(..) | Token::Flag(..) => found.other_options = true,
            Token::Broken => return None,
        }
    };
    let flags = match (verb, compose) {
        ("exec", false) => Flags {
            short: "ditl",
            long: &[
                "detach",
                "interactive",
                "tty",
                "privileged",
                "latest",
                "help",
            ],
        },
        ("run", false) => Flags {
            short: "ditPq",
            long: &[
                "detach",
                "interactive",
                "tty",
                "publish-all",
                "quiet",
                "rm",
                "rmi",
                "init",
                "privileged",
                "read-only",
                "read-only-tmpfs",
                "replace",
                "sig-proxy",
                "no-healthcheck",
                "oom-kill-disable",
                "disable-content-trust",
                "env-host",
                "passwd",
                "use-api-socket",
                "help",
            ],
        },
        ("exec" | "run", true) => Flags {
            short: "dTitPq",
            long: &[
                "detach",
                "no-TTY",
                "tty",
                "interactive",
                "privileged",
                "rm",
                "no-deps",
                "service-ports",
                "use-aliases",
                "remove-orphans",
                "build",
                "quiet",
                "quiet-pull",
                "quiet-build",
                "help",
            ],
        },
        _ => return None,
    };
    found.exec = verb == "exec" && !compose;
    // `compose` hands on what is typed and makes a terminal unless told not to.
    let (mut tty, mut input) = (compose, compose);
    let (mut detached, mut latest) = (false, false);
    let mut entrypoint = None;
    let name = loop {
        match words.next(&flags) {
            None => break None,
            Some(Token::Word(word)) => break Some(word),
            Some(Token::Flag(name, value)) => {
                found.known_options &= matches!(
                    name,
                    "i" | "t" | "d" | "interactive" | "tty" | "detach" | "privileged"
                );
                match name {
                    "t" | "tty" => tty = set(value),
                    "i" | "interactive" => input = set(value),
                    "d" | "detach" => detached = set(value),
                    "l" | "latest" => latest = set(value),
                    "T" | "no-TTY" => tty = !set(value),
                    _ => {}
                }
            }
            Some(Token::Option(name, value)) => {
                found.known_options &= matches!(
                    name,
                    "e" | "env"
                        | "env-file"
                        | "u"
                        | "user"
                        | "w"
                        | "workdir"
                        | "detach-keys"
                        | "preserve-fds"
                );
                if name == "entrypoint" {
                    entrypoint = Some(value);
                }
            }
            Some(Token::Broken) => return None,
        }
    };
    let name = name?;
    if !tty || !input || detached {
        return None;
    }
    let mut command: Vec<&str> = words.rest.map(String::as_str).collect();
    // With `--latest` the first word is the command.
    if latest {
        command.insert(0, name);
    }
    let shell = match entrypoint {
        Some(program) => {
            command.insert(0, program);
            starts_a_shell(&command)
        }
        // The image says what runs.
        None if verb == "run" && command.is_empty() => true,
        None => starts_a_shell(&command),
    };
    if !shell {
        return None;
    }
    found.name = (!latest).then_some(name);
    Some(found)
}

/// Whether the daemon that a command line of `docker` or `podman` talks to may
/// be one of another machine: the line names it, by a host, a context or a
/// connection, it has another option before the command that may change where
/// it goes, or it is not one that leads into a container. What the environment
/// or the configuration says of the daemon is not seen.
pub fn may_ask_a_far_daemon(argv: &[String]) -> bool {
    container(argv).is_none_or(|found| !found.connection.is_empty() || found.other_options)
}

/// Whether the command line of `kubectl` is an `exec` with a terminal and input
/// that starts a shell, see [`starts_a_shell`].
pub(super) fn kubectl_exec(argv: &[String]) -> bool {
    let Some((first, args)) = unwrapped(argv).split_first() else {
        return false;
    };
    if stem(first) != "kubectl" {
        return false;
    }
    let mut words = Words::new(args);
    let global = Flags {
        short: "h",
        long: &[
            "insecure-skip-tls-verify",
            "match-server-version",
            "warnings-as-errors",
            "disable-compression",
            "help",
        ],
    };
    loop {
        match words.next(&global) {
            Some(Token::Word("exec")) => break,
            Some(Token::Option(..) | Token::Flag(..)) => {}
            _ => return false,
        }
    }
    let flags = Flags {
        short: "itqh",
        long: &[
            "stdin",
            "tty",
            "quiet",
            "insecure-skip-tls-verify",
            "match-server-version",
            "warnings-as-errors",
            "disable-compression",
            "help",
        ],
    };
    let (mut tty, mut input) = (false, false);
    // The pod and, without a `--`, the command; after it, the command.
    let (mut before, mut after) = (Vec::new(), Vec::new());
    loop {
        match words.next(&flags) {
            Some(Token::Word(word)) if words.ended => after.push(word),
            Some(Token::Word(word)) => before.push(word),
            Some(Token::Flag("t" | "tty", value)) => tty = set(value),
            Some(Token::Flag("i" | "stdin", value)) => input = set(value),
            Some(Token::Broken) => return false,
            Some(_) => {}
            None => break,
        }
    }
    let command = if words.ended {
        after.as_slice()
    } else {
        before.get(1..).unwrap_or_default()
    };
    tty && input && starts_a_shell(command)
}

/// A `gcloud compute ssh` command line.
pub(super) struct Gcloud<'a> {
    /// `alpha` or `beta`.
    track: Option<&'a str>,
    instance: &'a str,
    project: Option<&'a str>,
    zone: Option<&'a str>,
    iap: bool,
    /// There is nothing else that could change where it goes or what runs.
    plain: bool,
    /// Nothing says that there is no shell to type at: no `--command`, and
    /// nothing handed to `ssh` that would keep one away.
    pub(super) shell: bool,
}

/// Reads the command line of `gcloud`; `None` unless it is a `compute ssh` to an
/// instance.
pub(super) fn gcloud_ssh(argv: &[String]) -> Option<Gcloud<'_>> {
    let (first, args) = unwrapped(argv).split_first()?;
    if !matches!(stem(first).as_str(), "gcloud" | "gcloud.py") {
        return None;
    }
    let flags = Flags {
        short: "qh",
        long: &[
            "quiet",
            "help",
            "log-http",
            "user-output-enabled",
            "no-user-output-enabled",
            "tunnel-through-iap",
            "internal-ip",
            "plain",
            "dry-run",
            "force-key-file-overwrite",
            "troubleshoot",
        ],
    };
    let mut words = Words::new(args);
    let mut found = Vec::new();
    let (mut project, mut zone, mut iap, mut plain) = (None, None, false, true);
    let mut shell = true;
    let mut passed = Vec::new();
    while let Some(token) = words.next(&flags) {
        match token {
            // What follows `--` is handed to `ssh`.
            Token::Word(word) if words.ended => {
                plain = false;
                passed.push(word.to_owned());
            }
            Token::Word(word) => found.push(word),
            Token::Option("project", value) => project = Some(value),
            Token::Option("zone", value) => zone = Some(value),
            Token::Flag("tunnel-through-iap", value) => iap = set(value),
            Token::Flag("q" | "quiet" | "user-output-enabled" | "no-user-output-enabled", _)
            | Token::Option("verbosity", _) => {}
            Token::Option("command", _) => (plain, shell) = (false, false),
            Token::Option("ssh-flag", value) => {
                plain = false;
                let flags: Vec<String> = value.split_whitespace().map(str::to_owned).collect();
                shell &= ssh_words(&flags).is_some();
            }
            Token::Flag(..) | Token::Option(..) => plain = false,
            Token::Broken => return None,
        }
    }
    let (track, words) = match found.as_slice() {
        [track @ ("alpha" | "beta"), rest @ ..] => (Some(*track), rest),
        all => (None, all),
    };
    let ["compute", "ssh", instance, more @ ..] = words else {
        return None;
    };
    Some(Gcloud {
        track,
        instance,
        project,
        zone,
        iap,
        plain: plain && more.is_empty(),
        // A word there is a command.
        shell: shell && ssh_words(&passed) == Some(0),
    })
}

/// What of an `ssh` command line `scp` takes too.
struct Ssh<'a> {
    /// Options as `scp` writes them, with their values.
    options: Vec<(&'static str, Option<&'a str>)>,
    user: Option<&'a str>,
    destination: &'a str,
}

/// Reads the command line of `ssh`; `None` if it runs a command at the far end,
/// is no session, or has an option whose meaning for `scp` is not known.
fn ssh(args: &[String]) -> Option<Ssh<'_>> {
    let mut words = Words::new(args);
    let mut options = Vec::new();
    let (mut user, mut destination, mut port) = (None, None, false);
    while let Some(token) = words.next(&SSH_FLAGS) {
        match token {
            Token::Word(word) if destination.is_none() => destination = Some(word),
            // A command.
            Token::Word(_) | Token::Broken => return None,
            Token::Flag("4", _) => options.push(("-4", None)),
            Token::Flag("6", _) => options.push(("-6", None)),
            Token::Flag("C", _) => options.push(("-C", None)),
            // These do not open a shell.
            Token::Flag("s" | "G" | "V", _) => return None,
            Token::Flag(..) => {}
            Token::Option("i", value) => options.push(("-i", Some(value))),
            // `none` is no file but the word for none.
            Token::Option("F", value) => options.push(("-F", Some(value))),
            Token::Option("J", value) => options.push(("-J", Some(value))),
            Token::Option("c", value) => options.push(("-c", Some(value))),
            Token::Option("o", value) => {
                let key = value
                    .split(|c: char| c == '=' || c.is_whitespace())
                    .find(|part| !part.is_empty());
                if key.is_some_and(|key| key.eq_ignore_ascii_case("RemoteCommand")) {
                    return None;
                }
                options.push(("-o", Some(value)));
            }
            Token::Option("p", value) => {
                let number = value.parse::<u16>().is_ok_and(|port| port != 0);
                if port || !number {
                    return None;
                }
                port = true;
                options.push(("-P", Some(value)));
            }
            Token::Option("l", value) if user.is_none() => user = Some(value),
            // Forwarding and what concerns the terminal here only.
            Token::Option("L" | "R" | "D" | "e" | "E", _) => {}
            Token::Option(..) => return None,
        }
    }
    Some(Ssh {
        options,
        user,
        destination: destination?,
    })
}

/// Whether the file that `word` names is the same one wherever a command is run
/// in the local shell: a full path, one from the home folder, or the word
/// `none`.
fn from_anywhere(word: &str, shell: &Target) -> bool {
    let full = match shell {
        Target::PowerShell | Target::Cmd => {
            let drive = matches!(
                word.as_bytes(),
                [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic()
            );
            drive || word.starts_with(r"\\")
        }
        _ => word.starts_with('/'),
    };
    full || word == "none" || word.starts_with("~/") || word.starts_with(r"~\")
}

/// Whether an option of `scp` names a file by a path that only holds where the
/// session was started.
fn names_a_relative_file(option: &str, argument: &str, shell: &Target) -> bool {
    let file = match option {
        "-i" | "-F" => argument,
        "-o" => {
            let at = argument.find(|c: char| c == '=' || c.is_whitespace());
            let Some((key, file)) = at.and_then(|at| argument.split_at_checked(at)) else {
                return false;
            };
            if !["IdentityFile", "CertificateFile"]
                .iter()
                .any(|name| key.eq_ignore_ascii_case(name))
            {
                return false;
            }
            file.trim_start_matches(|c: char| c == '=' || c.is_whitespace())
        }
        _ => return false,
    };
    !from_anywhere(file, shell)
}

/// Whether the text is made only of characters that no shell and none of the
/// copying programs reads as anything but themselves.
fn is_plain(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_WORD
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-@:~".contains(&b))
}

/// Whether the text can stand for one host, user, container or project: it is
/// not taken for an option, and holds no path.
fn is_name(text: &str) -> bool {
    is_plain(text) && !text.contains(['/', ':']) && !text.starts_with(['-', '@', '~'])
}

/// `[user@]host`, the user being the one given apart if there is one.
fn destination(written: &str, apart: Option<&str>) -> Option<String> {
    let (user, host) = match written.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, written),
    };
    // Which of two users counts depends on the order of the arguments.
    if apart.is_some() && user.is_some() && user != apart {
        return None;
    }
    let user = user.or(apart);
    let user_fits = user.is_none_or(|user| {
        is_plain(user) && !user.contains(['/', ':']) && !user.starts_with(['-', '@', '~'])
    });
    if !is_name(host) || !user_fits {
        return None;
    }
    match user {
        Some(user) => Some(format!("{user}@{host}")),
        // One letter before a `:` is a drive.
        None if host.len() == 1 => None,
        None => Some(host.to_owned()),
    }
}

/// The folder at the far end as the target of a copy, with a `/` at its end.
/// It has to start at the root or at the home folder.
fn far_folder(folder: &str) -> Option<String> {
    let anchored = folder.starts_with('/') || folder == "~" || folder.starts_with("~/");
    if !anchored || !is_plain(folder) {
        return None;
    }
    let end = if folder.ends_with('/') { "" } else { "/" };
    Some(format!("{folder}{end}"))
}

/// One path as one word for the local shell.
fn quoted(path: &Path, shell: &Target) -> Option<String> {
    let text = paste_paths(&[path.to_owned()], shell).ok()?;
    text.strip_suffix(' ').map(str::to_owned)
}

/// The value of an option as one word for the local shell. It is not a file
/// that was dropped, so it is not turned into a path of a WSL distribution. It
/// is still quoted by the rules of one, which refuse some values, a device name
/// for one.
fn value(word: &str, shell: &Target) -> Option<String> {
    // Windows PowerShell hands a `"` or a last `\` on as something else.
    if matches!(shell, Target::PowerShell | Target::Cmd)
        && (word.contains('"') || word.ends_with('\\'))
    {
        return None;
    }
    let shell = match shell {
        Target::Wsl { .. } => &Target::Posix,
        other => other,
    };
    quoted(Path::new(word), shell)
}

fn scp(args: &[String], files: &[String], folder: &str, shell: &Target) -> Option<String> {
    // The paths of this machine are not written in a form of their own for a
    // Posix shell on Windows, and its `scp` may take the drive for a host.
    if *shell == Target::Posix {
        return None;
    }
    let found = ssh(args)?;
    let destination = destination(found.destination, found.user)?;
    let mut command = vec!["scp".to_owned()];
    for (option, argument) in found.options {
        command.push(option.to_owned());
        if let Some(argument) = argument {
            if names_a_relative_file(option, argument, shell) {
                return None;
            }
            command.push(value(argument, shell)?);
        }
    }
    command.extend_from_slice(files);
    command.push(format!("{destination}:{folder}"));
    Some(command.join(" "))
}

fn container_cp(argv: &[String], files: &[String], folder: &str, shell: &Target) -> Option<String> {
    let program = stem(argv.first()?);
    let found = container(argv)?;
    let name = found.name.filter(|name| is_name(name))?;
    // `docker cp` does not know what `~` stands for, and takes one letter
    // before a `:` for a drive.
    if !found.exec
        || !found.known_options
        || found.other_options
        || name.len() == 1
        || !folder.starts_with('/')
    {
        return None;
    }
    let mut start = vec![program];
    for (option, argument) in found.connection {
        let dashes = if option.len() == 1 { "-" } else { "--" };
        start.push(format!("{dashes}{option}"));
        start.push(value(argument, shell)?);
    }
    let start = start.join(" ");
    let separator = if *shell == Target::Cmd { " & " } else { "; " };
    let commands: Vec<String> = files
        .iter()
        .map(|file| format!("{start} cp {file} {name}:{folder}"))
        .collect();
    Some(commands.join(separator))
}

fn gcloud_scp(
    argv: &[String],
    dropped: &[PathBuf],
    files: &[String],
    folder: &str,
    shell: &Target,
) -> Option<String> {
    let found = gcloud_ssh(argv)?;
    if !found.plain {
        return None;
    }
    // On Windows `gcloud` is a script, which hands its arguments to `cmd.exe`
    // again, where these may act although the shell has quoted them.
    let acts = |file: &PathBuf| {
        let name = file.to_string_lossy();
        name.contains(['&', '|', '<', '>', '^', '%', '!', '"'])
    };
    if matches!(shell, Target::PowerShell | Target::Cmd) && dropped.iter().any(acts) {
        return None;
    }
    let instance = destination(found.instance, None)?;
    let mut command = vec!["gcloud".to_owned()];
    command.extend(found.track.map(str::to_owned));
    command.extend(["compute".to_owned(), "scp".to_owned()]);
    for (option, argument) in [("--project", found.project), ("--zone", found.zone)] {
        if let Some(argument) = argument {
            // A project may be named with its domain, `example.com:name`.
            if !is_plain(argument) || argument.starts_with(['-', '@', '~']) {
                return None;
            }
            command.extend([option.to_owned(), argument.to_owned()]);
        }
    }
    if found.iap {
        command.push("--tunnel-through-iap".to_owned());
    }
    command.extend_from_slice(files);
    command.push(format!("{instance}:{folder}"));
    Some(command.join(" "))
}

/// The command a user could run to copy `files` to `folder` at the far end of
/// the session that the command line `argv` opened: `scp` for `ssh`,
/// `docker cp` for `docker exec` and `gcloud compute scp` for
/// `gcloud compute ssh`. It is one line for the shell `local_shell`, which is
/// PowerShell, `cmd.exe`, a Posix shell of Windows or one of a WSL
/// distribution. A Posix shell of Windows gets no `scp`.
///
/// `files` are full paths on this machine, of files and not of folders: nothing
/// is added that would copy a folder, and the file system is not looked at.
/// `folder` is what the far shell said
/// its folder is; it has to start with `/` or `~` and to be made of ASCII
/// letters, digits and `/ . _ - @ : ~`, as has each host and container name.
///
/// `None` wherever a right command cannot be made: for `kubectl` and other
/// programs, for another kind of shell, for a program of Windows that was started
/// inside WSL and is to be repeated by one of Linux, for a key or configuration
/// file named from the folder the session was started in, and for anything that
/// is not understood. The command is wrong if the user went on from the far end
/// of that session to yet another place. It is also wrong if the session was
/// started with a variable of the environment that leads elsewhere,
/// `DOCKER_HOST=…` or `DOCKER_CONTEXT=…` for two: only the command line is seen.
pub fn suggest(
    argv: &[String],
    files: &[PathBuf],
    folder: &str,
    local_shell: &Target,
) -> Option<String> {
    let cap = match local_shell {
        Target::Cmd => CMD_CAP,
        Target::PowerShell | Target::Posix | Target::Wsl { .. } => COMMAND_CAP,
        _ => return None,
    };
    if files.is_empty() || !files.iter().all(|file| file.is_absolute()) {
        return None;
    }
    let folder = far_folder(folder)?;
    let dropped = files;
    let files: Vec<String> = dropped
        .iter()
        .map(|file| quoted(file, local_shell))
        .collect::<Option<_>>()?;
    // What WSL runs for Windows reads the settings of Windows.
    if matches!(local_shell, Target::Wsl { .. }) && argv.first().is_some_and(|a| a == "/init") {
        return None;
    }
    let argv = unwrapped(argv);
    let (first, args) = argv.split_first()?;
    let command = match stem(first).as_str() {
        "ssh" => scp(args, &files, &folder, local_shell),
        "docker" | "podman" => container_cp(argv, &files, &folder, local_shell),
        "gcloud" | "gcloud.py" => gcloud_scp(argv, dropped, &files, &folder, local_shell),
        _ => None,
    }?;
    (command.encode_utf16().count() <= cap).then_some(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r"C:\work\project-a\notes.txt";

    /// The words of `line`, split at its spaces.
    fn words(line: &str) -> Vec<String> {
        line.split(' ').map(str::to_owned).collect()
    }

    fn owned(words: &[&str]) -> Vec<String> {
        words.iter().map(|&word| word.to_owned()).collect()
    }

    fn files(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn wsl() -> Target {
        Target::Wsl {
            distro: "Ubuntu".to_owned(),
        }
    }

    /// The command for one file, folder `/srv/app`, typed into PowerShell.
    fn for_one(argv: &[String]) -> Option<String> {
        suggest(argv, &files(&[FILE]), "/srv/app", &Target::PowerShell)
    }

    #[test]
    fn what_starts_a_shell_to_type_at() {
        for line in [
            "sh",
            "bash",
            "/bin/bash -l",
            "-bash",
            "zsh -il",
            "ash",
            "dash",
            "ksh",
            "/usr/bin/fish",
            "bash --norc --noprofile",
            "busybox sh",
            "/bin/busybox ash -l",
        ] {
            assert!(starts_a_shell(&words(line)), "{line}");
        }
        for line in [
            "bash -c ls",
            "bash -lc ls",
            "sh script.sh",
            "bash --version",
            "fish --command=ls",
            "sh -",
            "busybox",
            "busybox ls",
            "vim",
            "apt upgrade",
            "python3",
            "ssh web1",
            "csh",
        ] {
            assert!(!starts_a_shell(&words(line)), "{line}");
        }
        assert!(!starts_a_shell::<String>(&[]));
    }

    #[test]
    fn which_ssh_command_lines_open_a_shell() {
        for line in [
            "ssh web1",
            "ssh.exe -p 22 -L 80:a:80 deploy@web1",
            "ssh -tt -J a@b -i key web1",
            "ssh -o RemoteCommand=none -b 10.0.0.1 web1",
            "ssh -o RequestTTY=true -o StdinNull=false -o ForkAfterAuthentication=no web1",
            "ssh web1 -v",
            "/init /mnt/c/x/ssh.exe ssh.exe web1",
        ] {
            assert!(ssh_opens_a_shell(&words(line)), "{line}");
        }
        for line in [
            "ssh",
            "ssh -N -L 80:a:80 web1",
            "ssh -fN web1",
            "ssh -f web1 sleep",
            "ssh -W a:22 web1",
            "ssh -T web1",
            "ssh -n web1",
            "ssh web1 -N",
            "ssh web1 less log",
            "ssh web1 bash",
            "ssh -- web1 ls",
            "ssh -s web1 sftp",
            "ssh -O check web1",
            "ssh -V",
            "ssh -o RemoteCommand=top web1",
            "ssh -oRequestTTY=no web1",
            "ssh -o SessionType=none web1",
            "ssh -o ForkAfterAuthentication=yes web1",
            "ssh -o requesttty=FALSE web1",
            "ssh -oREQUESTTTY=No web1",
            "ssh -o StdinNull=true web1",
            "ssh -o stdinnull=YES web1",
            "ssh -o ForkAfterAuthentication=true web1",
            "ssh -o FORKAFTERAUTHENTICATION=True web1",
            "ssh -o sessiontype=NONE web1",
            "ssh -o remoteCOMMAND=top web1",
            "ssh -tN web1",
            "ssh -NT web1",
            "ssh -p",
        ] {
            assert!(!ssh_opens_a_shell(&words(line)), "{line}");
        }
    }

    #[test]
    fn which_wsl_command_lines_start_the_default_shell() {
        for line in [
            "wsl",
            "wsl.exe ~",
            "wsl -d Ubuntu -u root",
            "wsl --distribution Ubuntu --user u --cd /tmp",
        ] {
            assert!(wsl_starts_a_shell(&words(line)), "{line}");
        }
        for line in [
            "wsl ls",
            "wsl -e bash",
            "wsl --exec vim",
            "wsl -- bash",
            "wsl -d",
            "wsl -d Ubuntu top",
            "wsl --list",
            "wsl --shutdown",
        ] {
            assert!(!wsl_starts_a_shell(&words(line)), "{line}");
        }
        assert!(!wsl_starts_a_shell(&[]));
    }

    #[test]
    fn a_posix_shell_of_windows_gets_no_scp() {
        let argv = words("ssh web1");
        let dropped = files(&[r"D:\a.log"]);
        assert_eq!(suggest(&argv, &dropped, "/srv", &Target::Posix), None);
        let argv = words("docker exec -it web sh");
        assert_eq!(
            suggest(&argv, &dropped, "/srv", &Target::Posix).as_deref(),
            Some(r"docker cp 'D:\a.log' web:/srv/")
        );
    }

    #[test]
    fn a_program_of_windows_started_inside_wsl_is_not_repeated_by_one_of_linux() {
        for line in [
            "/init /mnt/c/x/ssh.exe ssh.exe web1",
            "/init /mnt/c/x/docker.exe docker.exe exec -it web sh",
        ] {
            let found = suggest(&words(line), &files(&[FILE]), "/srv", &wsl());
            assert_eq!(found, None, "{line}");
        }
    }

    #[test]
    fn a_file_named_from_the_folder_of_the_session_gives_nothing() {
        for option in [
            "-i key.pem",
            "-i .ssh/key",
            r"-i C:key",
            "-F cfg",
            "-F ./cfg",
            "-o IdentityFile=key",
            "-oCertificateFile=sub/cert",
        ] {
            let argv = words(&format!("ssh {option} web1"));
            for shell in [Target::PowerShell, Target::Cmd, wsl()] {
                let found = suggest(&argv, &files(&[FILE]), "/srv", &shell);
                assert_eq!(found, None, "{option} {shell:?}");
            }
        }
        for (option, shell) in [
            (r"-i C:\k", Target::PowerShell),
            ("-i C:/k", Target::Cmd),
            (r"-i \\server\share\k", Target::PowerShell),
            (r"-i ~\k", Target::Cmd),
            ("-i ~/.ssh/k", wsl()),
            ("-F none", Target::PowerShell),
            ("-F /dev/null", wsl()),
            ("-o IdentityFile=/k", wsl()),
            ("-o UserKnownHostsFile=hosts", wsl()),
        ] {
            let argv = words(&format!("ssh {option} web1"));
            let found = suggest(&argv, &files(&[FILE]), "/srv", &shell);
            assert!(found.is_some(), "{option} {shell:?}");
        }
        // A path of Windows is none for Linux, and the other way round.
        for (option, shell) in [(r"-i C:\k", wsl()), ("-i /k", Target::PowerShell)] {
            let argv = words(&format!("ssh {option} web1"));
            let found = suggest(&argv, &files(&[FILE]), "/srv", &shell);
            assert_eq!(found, None, "{option} {shell:?}");
        }
    }

    #[test]
    fn an_option_of_exec_that_is_not_known_gives_no_docker_cp() {
        for line in [
            // Were it a flag that took no value, `web` would be the container.
            "docker exec -it --new-option web bash sh",
            "docker exec -it --env-new=1 web sh",
            "docker exec -itx web bash sh",
            "docker exec -it --latest web sh",
        ] {
            assert_eq!(for_one(&words(line)), None, "{line}");
        }
        let line = "docker exec -dit=false --privileged --env A=1 --env-file f --user u \
                    --workdir /w --detach-keys x --preserve-fds 1 --interactive --tty web sh";
        let argv: Vec<String> = line
            .replace("-dit=false", "-it")
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        assert!(for_one(&argv).is_some(), "{argv:?}");
    }

    #[test]
    fn scp_for_ssh() {
        let target = r"C:\work\project-a\notes.txt deploy@web1:/srv/app/";
        let cases = [
            ("ssh deploy@web1", format!("scp {target}")),
            ("ssh -l deploy web1", format!("scp {target}")),
            ("ssh -ldeploy web1", format!("scp {target}")),
            ("ssh web1 -l deploy", format!("scp {target}")),
            ("ssh -l deploy deploy@web1", format!("scp {target}")),
            (
                r"C:\Windows\System32\OpenSSH\SSH.EXE -p 2222 deploy@web1",
                format!("scp -P 2222 {target}"),
            ),
            (
                "/usr/bin/ssh -p2222 deploy@web1",
                format!("scp -P 2222 {target}"),
            ),
            ("ssh deploy@web1 -p 2222", format!("scp -P 2222 {target}")),
            // A flag and an option with its value in one word.
            ("ssh -tAp 22 deploy@web1", format!("scp -P 22 {target}")),
            ("ssh -46C deploy@web1", format!("scp -4 -6 -C {target}")),
            (
                r"ssh -i C:\keys\id -F C:\cfg -J jump@bastion:22 -c aes128-ctr deploy@web1",
                format!(r"scp -i C:\keys\id -F C:\cfg -J 'jump@bastion:22' -c aes128-ctr {target}"),
            ),
            (
                "ssh -o ServerAliveInterval=60 -oStrictHostKeyChecking=no -- deploy@web1",
                format!("scp -o 'ServerAliveInterval=60' -o 'StrictHostKeyChecking=no' {target}"),
            ),
            // Forwarding and the terminal do not matter for a copy.
            (
                "ssh -tt -L 8080:localhost:80 -R9:a:9 -D 1080 -e none -E log.txt -v deploy@web1",
                format!("scp {target}"),
            ),
        ];
        for (line, command) in cases {
            assert_eq!(for_one(&words(line)), Some(command), "{line}");
        }
        let without_user = for_one(&words("ssh web1.example.com"));
        assert_eq!(
            without_user.as_deref(),
            Some(r"scp C:\work\project-a\notes.txt web1.example.com:/srv/app/")
        );
    }

    #[test]
    fn what_ssh_does_that_scp_cannot_repeat() {
        for line in [
            "ssh",
            "ssh -t",
            // A command, after which the folder may be anywhere.
            "ssh web1 bash",
            "ssh -t web1 sudo -i",
            "ssh web1 -- -l",
            "ssh -- web1 ls",
            "ssh -o RemoteCommand=bash web1",
            "ssh -o remotecommand=bash web1",
            // No shell.
            "ssh -s web1 sftp",
            "ssh -s web1",
            "ssh -G web1",
            "ssh -V",
            // Options whose meaning for `scp` is not known, with a value.
            "ssh -W host:22 web1",
            "ssh -b 10.0.0.1 web1",
            "ssh -S /tmp/socket web1",
            "ssh -I lib.so web1",
            "ssh -z web1",
            "ssh --port 22 web1",
            "ssh -p",
            "ssh -p x web1",
            "ssh -p 0 web1",
            "ssh -p 65536 web1",
            "ssh -p 22 -p 23 web1",
            "ssh -l a -l b web1",
            "ssh -l a b@web1",
            // Forms of a destination that `scp` writes differently.
            "ssh ssh://deploy@web1:22",
            "ssh fe80::1",
            "ssh @web1",
            "ssh deploy@",
            // One letter before a `:` is a drive.
            "ssh w",
        ] {
            assert_eq!(for_one(&words(line)), None, "{line}");
        }
    }

    #[test]
    fn hostile_names_of_hosts_and_folders_give_nothing() {
        let hostile = [
            "",
            "-oProxyCommand=calc",
            "-rf",
            "a b",
            "a;calc",
            "a&calc",
            "a|calc",
            "a>b",
            "a<b",
            "$(calc)",
            "`calc`",
            "a'b",
            "a\"b",
            "a\u{2019}b",
            "a%PATH%",
            "a!b",
            "a^b",
            "a(b)",
            "a{b}",
            "a*",
            "a?",
            "a[1]",
            "a#b",
            "a,b",
            "a=b",
            "a+b",
            r"a\b",
            "a\nb",
            "a\r",
            "a\0",
            "a\tb",
            "zażółć",
            "a\u{202e}b",
        ];
        for text in hostile {
            // As the folder, alone and below a good start.
            for folder in [text.to_owned(), format!("/srv/{text}"), format!("~/{text}")] {
                let good = matches!(folder.as_str(), "/srv/" | "~/" | "/srv/-oProxyCommand=calc")
                    || matches!(
                        folder.as_str(),
                        "/srv/-rf" | "~/-rf" | "~/-oProxyCommand=calc"
                    );
                // `=` and `\` and the rest are refused wherever they stand.
                if good && !folder.contains('=') {
                    continue;
                }
                let found = suggest(
                    &words("ssh web1"),
                    &files(&[FILE]),
                    &folder,
                    &Target::PowerShell,
                );
                assert_eq!(found, None, "folder {folder:?}");
            }
            // As the destination, the user and the container.
            for argv in [
                owned(&["ssh", "--", text]),
                owned(&["ssh", "-l", text, "web1"]),
                owned(&["docker", "exec", "-it", "--", text, "sh"]),
                owned(&["gcloud", "compute", "ssh", "--", text]),
            ] {
                assert_eq!(for_one(&argv), None, "{argv:?}");
            }
        }
        // What does not start at the root or at home.
        for folder in ["srv/app", "-r", ".", "..", "C:/x", "~root", "@x", ":x"] {
            let found = suggest(&words("ssh web1"), &files(&[FILE]), folder, &Target::Cmd);
            assert_eq!(found, None, "{folder:?}");
        }
        let long = format!("/{}", "a".repeat(MAX_WORD));
        let found = suggest(&words("ssh web1"), &files(&[FILE]), &long, &Target::Cmd);
        assert_eq!(found, None);
    }

    #[test]
    fn folders_that_are_taken() {
        for (folder, written) in [
            ("/", "/"),
            ("~", "~/"),
            ("~/", "~/"),
            ("~/a.b_c-d@e:f", "~/a.b_c-d@e:f/"),
            ("/srv/app/", "/srv/app/"),
        ] {
            let found = suggest(
                &words("ssh web1"),
                &files(&[FILE]),
                folder,
                &Target::PowerShell,
            );
            let expected = format!(r"scp C:\work\project-a\notes.txt web1:{written}");
            assert_eq!(found, Some(expected), "{folder}");
        }
    }

    #[test]
    fn files_are_quoted_for_the_local_shell() {
        let dropped = files(&[r"C:\work\it's 50%.txt", r"D:\a&b $(x).log"]);
        let argv = words("ssh web1");
        for (shell, command) in [
            (
                Target::PowerShell,
                r"scp 'C:\work\it''s 50%.txt' 'D:\a&b $(x).log' web1:/srv/",
            ),
            (
                Target::Cmd,
                r#"scp "C:\work\it's 50"^%".txt" "D:\a&b $(x).log" web1:/srv/"#,
            ),
            (
                wsl(),
                r"scp '/mnt/c/work/it'\''s 50%.txt' '/mnt/d/a&b $(x).log' web1:/srv/",
            ),
        ] {
            let found = suggest(&argv, &dropped, "/srv", &shell);
            assert_eq!(found.as_deref(), Some(command), "{shell:?}");
        }
    }

    #[test]
    fn what_cannot_be_written_for_the_local_shell_gives_nothing() {
        let argv = words("ssh web1");
        // A shell that is not one of this machine.
        for shell in [
            Target::Remote,
            Target::Unsure,
            Target::Csh,
            Target::Plain,
            Target::FarPosix,
        ] {
            assert_eq!(suggest(&argv, &files(&[FILE]), "/", &shell), None);
        }
        for dropped in [
            files(&[]),
            files(&["notes.txt"]),
            files(&["-r"]),
            files(&[FILE, "relative.txt"]),
            files(&["C:\\a\nb"]),
            files(&["C:\\a\u{202e}b"]),
        ] {
            let found = suggest(&argv, &dropped, "/", &Target::PowerShell);
            assert_eq!(found, None, "{dropped:?}");
        }
        assert_eq!(for_one(&[]), None);
    }

    #[test]
    fn option_values_that_a_windows_shell_would_change_give_nothing() {
        for value in [r#"ProxyCommand=a "b" c"#, "ControlPath=C:\\x\\", "X=\n"] {
            let argv = owned(&["ssh", "-o", value, "web1"]);
            for shell in [Target::PowerShell, Target::Cmd] {
                let found = suggest(&argv, &files(&[FILE]), "/", &shell);
                assert_eq!(found, None, "{value:?}");
            }
        }
        // A Posix shell takes the quote as it is, and a path of Linux stays.
        let argv = owned(&[
            "ssh",
            "-i",
            "/home/u/id",
            "-o",
            r#"ProxyCommand=a "b""#,
            "web1",
        ]);
        assert_eq!(
            suggest(&argv, &files(&[FILE]), "/", &wsl()).as_deref(),
            Some(concat!(
                r#"scp -i /home/u/id -o 'ProxyCommand=a "b"' "#,
                "/mnt/c/work/project-a/notes.txt web1:/"
            ))
        );
        // Spaces and what `cmd.exe` expands stay inside one word.
        let argv = owned(&["ssh", "-o", "ProxyCommand=ssh -W %h:%p jump", "web1"]);
        assert_eq!(
            suggest(&argv, &files(&[FILE]), "/", &Target::Cmd).as_deref(),
            Some(concat!(
                r#"scp -o "ProxyCommand=ssh -W "^%"h:"^%"p jump" "#,
                r"C:\work\project-a\notes.txt web1:/"
            ))
        );
    }

    #[test]
    fn docker_cp_for_docker_exec() {
        let two = files(&[r"C:\a.txt", r"C:\b c.txt"]);
        let found = |line: &str, shell: &Target| suggest(&words(line), &two, "/srv", shell);
        assert_eq!(
            found("docker exec -it web bash", &Target::PowerShell).as_deref(),
            Some(r"docker cp C:\a.txt web:/srv/; docker cp 'C:\b c.txt' web:/srv/")
        );
        assert_eq!(
            found("docker.exe exec -i -t web sh", &Target::Cmd).as_deref(),
            Some(r#"docker cp C:\a.txt web:/srv/ & docker cp "C:\b c.txt" web:/srv/"#)
        );
        assert_eq!(
            found("podman exec -ti web sh", &wsl()).as_deref(),
            Some("podman cp /mnt/c/a.txt web:/srv/; podman cp '/mnt/c/b c.txt' web:/srv/")
        );
        let one = |line: &str| for_one(&words(line));
        let copy = |start: &str| Some(format!(r"{start} cp {FILE} web:/srv/app/"));
        for (line, start) in [
            ("docker container exec -it web sh", "docker"),
            (
                "docker -H ssh://u@host exec -it web sh",
                "docker -H 'ssh://u@host'",
            ),
            (
                "docker --host=tcp://h:2375 --context lab exec -it web sh",
                "docker --host tcp://h:2375 --context lab",
            ),
            ("docker -c lab -D -l debug exec -it web sh", "docker -c lab"),
            (
                "docker exec -u root -w /tmp -e A=1 --tty --interactive web sh",
                "docker",
            ),
            ("docker exec -uroot -it web bash -l", "docker"),
            ("/usr/bin/sh /usr/bin/docker exec -it web sh", "docker"),
        ] {
            assert_eq!(one(line), copy(start), "{line}");
        }
        for line in [
            "docker exec -it -- -v sh",
            "docker exec -it a:b sh",
            "docker exec -it w sh",
            "docker --config dir exec -it web sh",
            "docker --tlscacert ca.pem exec -it web sh",
            "docker run -it --name web ubuntu",
            "docker attach web",
            "docker exec -it web sh -c ls",
            "docker exec -it web ssh other",
            "docker compose exec web sh",
            "docker-compose exec web sh",
            "docker exec web sh",
            "docker ps",
            "kubectl exec -it pod -- sh",
            "nerdctl exec -it web sh",
            "plink deploy@web1",
            "mosh web1",
            "telnet web1",
            "wsl.exe",
            "sudo -i",
            "scp a web1:",
            "python gcloud compute ssh vm",
        ] {
            assert_eq!(one(line), None, "{line}");
        }
        // No home folder to `docker cp`.
        let argv = words("docker exec -it web sh");
        let home = suggest(&argv, &two, "~/app", &Target::PowerShell);
        assert_eq!(home, None);
    }

    #[test]
    fn which_docker_command_lines_hand_on_what_is_typed() {
        for line in [
            "docker exec -it web sh",
            "docker exec --interactive --tty web sh",
            "docker exec -i -t=true web sh",
            "docker run -it ubuntu",
            "docker run --rm -itp 80:80 --name x -v a:/b ubuntu bash",
            "docker run -it --entrypoint /bin/sh ubuntu -l",
            "docker container run -ti --entrypoint sh ubuntu",
            "docker compose exec web sh",
            "docker compose exec -it web sh",
            "docker compose exec --interactive --tty web sh",
            "docker-compose exec -it web sh",
            "docker compose -f a.yml -p x run --rm web",
            "docker-compose --project-name x exec web sh",
            "podman exec -itl sh",
            "podman --remote -c lab exec -it web sh",
        ] {
            assert!(container(&words(line)).is_some(), "{line}");
        }
        for line in [
            "docker",
            "docker exec",
            "docker exec web sh",
            "docker exec -i web sh",
            "docker exec -t web sh",
            "docker exec -itd web sh",
            "docker exec -it --detach web sh",
            "docker exec -it --tty=false web sh",
            // The flags belong to what runs in the container.
            "docker exec web sh -it",
            "docker run ubuntu -it",
            "docker run -d -it ubuntu",
            "docker run -e -it ubuntu",
            "docker run -it",
            "docker attach",
            "docker attach web",
            "docker attach --detach-keys ctrl-x web",
            "podman attach -l",
            "docker exec -it web",
            "docker exec -it web vim",
            "docker exec -it web sh -c ls",
            "docker exec -it web busybox top",
            "docker run -it ubuntu vim",
            "docker run -it --entrypoint vim ubuntu",
            "docker run -it --entrypoint sh ubuntu -c ls",
            "docker compose exec web psql",
            "docker compose run -it web python",
            "docker-compose exec -it web psql",
            "docker compose run web pytest",
            "podman exec -itl top",
            "docker compose exec -T web sh",
            "docker compose exec --no-TTY web sh",
            "docker compose exec -d web sh",
            "docker compose up",
            "docker compose logs -f",
            "docker logs -f web",
            "docker build -t name .",
            "docker images",
            "docker-compose up",
            "dockerd -it exec web",
        ] {
            assert!(container(&words(line)).is_none(), "{line}");
        }
    }

    #[test]
    fn a_daemon_that_is_named_may_be_a_far_one() {
        for line in [
            "docker exec -it web sh",
            "docker run -it ubuntu",
            // After the command `-c` is the share of the processor.
            "docker run -it -c 512 ubuntu",
            "docker -D -l debug exec -it web sh",
            "docker --debug --log-level=debug exec -it web sh",
            "docker compose -f a.yml -p x exec web sh",
            "docker-compose --project-name x exec web sh",
            "docker-compose --no-ansi exec web sh",
            "podman exec -itl sh",
        ] {
            assert!(!may_ask_a_far_daemon(&words(line)), "{line}");
        }
        for line in [
            "docker -H ssh://me@web1 exec -it web sh",
            "docker --host=tcp://10.0.0.1:2375 run -it ubuntu",
            "docker --context lab compose exec web sh",
            "docker-compose -H ssh://me@web1 exec web sh",
            "podman -c lab exec -it web sh",
            "podman --url ssh://me@web1/run/podman.sock exec -it web sh",
            "podman --remote exec -it web sh",
            "podman -r exec -it web sh",
            "podman --identity key exec -it web sh",
            "docker --config dir exec -it web sh",
            "docker --config dir compose exec web sh",
            // Flags without a value, which take no word with them.
            "docker-compose --no-ansi --host=ssh://me@web1 exec web sh",
            "docker-compose --skip-hostname-check -H tcp://10.0.0.1:2376 exec web sh",
            "docker-compose --no-ansi -H ssh://me@web1 exec web sh",
            // Not a line that leads into a container.
            "docker ps",
        ] {
            assert!(may_ask_a_far_daemon(&words(line)), "{line}");
        }
    }

    #[test]
    fn which_kubectl_command_lines_hand_on_what_is_typed() {
        for line in [
            "kubectl exec -it pod -- sh",
            "kubectl exec -i -t pod sh",
            "kubectl -n ns --context=x exec -it pod -c app -- bash",
            "kubectl --kubeconfig cfg exec pod --stdin --tty -- sh",
            "kubectl exec -it pod -- busybox sh",
            "kubectl exec -it -f pod.yaml -- /bin/ash",
            "kubectl -v=4 exec -itn ns deploy/web -- sh",
            r"C:\tools\kubectl.exe --insecure-skip-tls-verify exec -ti pod -- sh",
        ] {
            assert!(kubectl_exec(&words(line)), "{line}");
        }
        for line in [
            "kubectl",
            "kubectl exec pod -- ls",
            "kubectl exec -i pod -- sh",
            "kubectl exec -t pod -- sh",
            "kubectl exec pod -- sh -it",
            "kubectl exec -it --tty=false pod -- sh",
            "kubectl exec -it pod -- vim",
            "kubectl exec -it pod -- sh -c ls",
            "kubectl exec -it pod",
            "kubectl exec -it pod top",
            "kubectl logs -f pod",
            "kubectl get pods",
            "kubectl -n exec get pods",
            "kubectl run -it x --image=y",
            "docker exec -it pod sh",
        ] {
            assert!(!kubectl_exec(&words(line)), "{line}");
        }
    }

    #[test]
    fn gcloud_compute_scp_for_gcloud_compute_ssh() {
        let target = r"C:\work\project-a\notes.txt";
        for (line, command) in [
            (
                "gcloud compute ssh vm-1",
                format!("gcloud compute scp {target} vm-1:/srv/app/"),
            ),
            (
                "gcloud compute ssh --zone europe-west1-b --project=project-a u@vm-1",
                format!(
                    "gcloud compute scp --project project-a --zone europe-west1-b {target} \
                     u@vm-1:/srv/app/"
                ),
            ),
            (
                "gcloud --project example.com:p beta compute ssh vm --tunnel-through-iap -q",
                format!(
                    "gcloud beta compute scp --project example.com:p --tunnel-through-iap \
                     {target} vm:/srv/app/"
                ),
            ),
            (
                r"C:\sdk\python.exe -S C:\sdk\lib\gcloud.py compute ssh vm --verbosity debug",
                format!("gcloud compute scp {target} vm:/srv/app/"),
            ),
            (
                "/bin/sh /usr/bin/gcloud compute ssh vm",
                format!("gcloud compute scp {target} vm:/srv/app/"),
            ),
        ] {
            assert_eq!(for_one(&words(line)), Some(command), "{line}");
        }
        for line in [
            "gcloud compute ssh",
            "gcloud compute ssh vm extra",
            "gcloud compute ssh vm --command=bash",
            "gcloud compute ssh vm --command bash",
            "gcloud compute ssh vm -- -L 80:a:80",
            "gcloud compute ssh vm --account u@example.com",
            "gcloud compute ssh vm --configuration other",
            "gcloud compute ssh vm --internal-ip",
            "gcloud compute ssh vm --ssh-flag=-t",
            "gcloud compute ssh vm --container app",
            "gcloud compute ssh vm --zone -x",
            "gcloud compute ssh vm --project",
            "gcloud compute scp a vm:",
            "gcloud alloydb ssh vm",
        ] {
            assert_eq!(for_one(&words(line)), None, "{line}");
        }
    }

    #[test]
    fn a_gcloud_command_line_says_whether_there_is_a_shell() {
        let shell = |line: &str| gcloud_ssh(&words(line)).is_some_and(|found| found.shell);
        for line in [
            "gcloud compute ssh vm",
            "gcloud compute ssh vm --account a --ssh-flag=-v",
            "gcloud compute ssh vm -- -L 80:a:80",
        ] {
            assert!(shell(line), "{line}");
        }
        for line in [
            "gcloud compute ssh vm --command=bash",
            "gcloud compute ssh vm --command ls",
            "gcloud compute ssh vm --ssh-flag=-N",
            "gcloud compute ssh vm --ssh-flag -T",
            "gcloud compute ssh vm -- -N",
            "gcloud compute ssh vm -- ls",
        ] {
            assert!(!shell(line), "{line}");
        }
    }

    #[test]
    fn a_script_on_windows_gets_no_file_that_cmd_could_act_on() {
        let argv = words("gcloud compute ssh vm");
        for name in ["a&calc.txt", "a^b", "a%PATH%", "a!b"] {
            let dropped = files(&[&format!(r"C:\{name}")]);
            for shell in [Target::PowerShell, Target::Cmd] {
                assert_eq!(suggest(&argv, &dropped, "/", &shell), None, "{name}");
            }
            assert!(suggest(&argv, &dropped, "/", &wsl()).is_some(), "{name}");
        }
        let spaced = files(&[r"C:\a b (1).txt"]);
        assert_eq!(
            suggest(&argv, &spaced, "/", &Target::Cmd).as_deref(),
            Some(r#"gcloud compute scp "C:\a b (1).txt" vm:/"#)
        );
    }

    #[test]
    fn a_command_too_long_for_cmd_gives_nothing() {
        let many: Vec<PathBuf> = (0..400)
            .map(|at| PathBuf::from(format!(r"C:\work\project-a\file-{at:04}.txt")))
            .collect();
        let argv = words("ssh web1");
        assert_eq!(suggest(&argv, &many, "/", &Target::Cmd), None);
        assert!(suggest(&argv, &many, "/", &Target::PowerShell).is_some());
        let argv = words("docker exec -it web sh");
        assert_eq!(suggest(&argv, &many[..200], "/", &Target::Cmd), None);
    }

    #[test]
    fn what_starts_a_program_is_taken_off() {
        for (line, first) in [
            ("/init /mnt/c/x/ssh.exe ssh.exe web1", "ssh.exe"),
            ("/bin/sh /usr/bin/docker exec", "/usr/bin/docker"),
            (
                "python3.12 -W x /a/lib/gcloud.py compute",
                "/a/lib/gcloud.py",
            ),
            ("bash -x ./kubectl exec", "./kubectl"),
            // Not a script of a program that is read here.
            ("/bin/sh -c docker exec", "/bin/sh"),
            ("bash deploy.sh", "bash"),
            ("python3 tool.py gcloud", "python3"),
            ("ssh web1", "ssh"),
        ] {
            let argv = words(line);
            assert_eq!(
                unwrapped(&argv).first().map(String::as_str),
                Some(first),
                "{line}"
            );
        }
        assert!(unwrapped(&[]).is_empty());
        for name in ["python", "python3", "PYTHONW.EXE", "python3.12"] {
            assert!(is_python(name), "{name}");
        }
        for name in ["pythonista", "py", "node"] {
            assert!(!is_python(name), "{name}");
        }
    }
}
