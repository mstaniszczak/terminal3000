//! What is added to a shell when the terminal starts it, so that the shell
//! reports its working directory (OSC 7, OSC 9;9) and where its prompts are
//! (OSC 133).
//!
//! The hook lives only in the arguments and the environment of the started
//! process; no file of the user is touched. A shell is recognised by the file
//! name of its program: `powershell`, `pwsh`, `cmd` and `wsl`, and `zsh` as
//! what `wsl.exe` is told to run.
//!
//! A directory whose path holds a control character is reported as empty, which
//! reads as a place that cannot be used: the one known before must not stand.
//!
//! - **PowerShell** takes arguments: `-NoExit -Command <one line>`, which runs
//!   after the profile and wraps the prompt it set. They are added only when
//!   every argument of the command is one that is known to leave that possible.
//!   A list of arguments to refuse would not do: PowerShell takes any prefix
//!   of a switch, so `-c`, `-com` and `/f` would all slip through.
//! - **cmd** takes the `PROMPT` variable, unless the command runs something and
//!   exits (`/c`). Programs started from the pane inherit the variable.
//! - **bash in WSL** takes `PROMPT_COMMAND` and `PS0`, which `WSLENV` carries
//!   to it, and only when `wsl.exe` is asked for nothing but its default shell.
//! - **zsh in WSL** has no such variable. It takes `ZDOTDIR`, which names a
//!   folder of Windows that holds [`ZSH_STARTUP`] as [`ZSH_STARTUP_FILE`]; the
//!   caller keeps that file there. `WSLENV` carries the path as WSL sees it,
//!   and drops it where the drive is not mounted, so that zsh then starts as
//!   without it. It is set when `wsl.exe` is told to run zsh, and also for the
//!   default shell, which may be zsh and cannot be told from here without
//!   asking the distribution. bash takes it back before its first prompt.
//!
//! Every shell, known or not, gets `T3K_PANE`, `T3K_INSTANCE` and `T3K_TOKEN`,
//! and `T3K_PIPE` while the application takes requests. `WSLENV` carries these
//! both ways: a program of WSL that starts a Windows program, such as a hook
//! that reports to the terminal, hands it the values of its own pane. Every
//! shell gets that list, not only `wsl.exe`: a WSL that is started by hand in
//! the pane of another shell takes the variables of the pane along as well.

use std::ffi::OsStr;

use crate::ShellCommand;

/// The variable that names the pane a program runs in.
pub const PANE_VARIABLE: &str = "T3K_PANE";
/// The variable that names the running application.
pub const INSTANCE_VARIABLE: &str = "T3K_INSTANCE";
/// The variable that names the pipe the running application takes requests
/// on.
pub const PIPE_VARIABLE: &str = "T3K_PIPE";
/// The variable that holds the secret of the pane, which an event about the
/// pane has to show.
pub const TOKEN_VARIABLE: &str = "T3K_TOKEN";
/// Where zsh looks for its start-up files.
const ZDOTDIR: &str = "ZDOTDIR";
/// The value `ZDOTDIR` got from here, which tells it from one of the user.
const OWN_ZDOTDIR: &str = "T3K_ZDOTDIR";

/// Carries the hook into PowerShell. It holds no `"` and no `\`, so the regular
/// expression for control characters is put together when it runs.
const POWERSHELL_HOOK: &str = r"$global:__t3k=@{p=$function:prompt;r=$function:PSConsoleHostReadLine;o=[string][char]27+']';b=[string][char]7;n=[string][char]92+'p{Cc}'};function global:prompt{$k=$?;Set-StrictMode -Off;$c=$global:LASTEXITCODE;$s=$global:__t3k;try{$d=$ExecutionContext.SessionState.Path.CurrentFileSystemLocation.ProviderPath;$t='';if($d){if($d -match $s.n){$d=''};$t=$s.o+'9;9;'+$d+$s.b};$Host.UI.Write($s.o+'133;D'+$s.b+$t+$s.o+'133;A'+$s.b)}catch{};$global:LASTEXITCODE=$c;if(!$k){Write-Error ' ' -ErrorAction Ignore};& $s.p};if($global:__t3k.r){function global:PSConsoleHostReadLine{$k=$?;$s=$global:__t3k;try{$Host.UI.Write($s.o+'133;B'+$s.b)}catch{};if(!$k){Write-Error ' ' -ErrorAction Ignore};$l=& $s.r;try{$Host.UI.Write($s.o+'133;C'+$s.b)}catch{};$l}}";

/// The marks and the report before the prompt of cmd, and the mark after it.
const CMD_BEFORE: &str = r"$E]133;D$E\$E]9;9;$P$E\$E]133;A$E\";
const CMD_AFTER: &str = r"$E]133;B$E\";
/// What cmd shows without a `PROMPT` variable.
const CMD_PROMPT: &str = "$P$G";

/// The report names the server under which Windows shows the files of the
/// distribution: a URL with the name of this computer would not say which
/// distribution it means.
///
/// The status of the last command is kept for what is added to the variable
/// after this: it is put aside first and a subshell ends with it, and `&&:`
/// keeps `set -e` from ending the shell over it.
///
/// Between the two, the `ZDOTDIR` that is there for zsh is taken back, so that
/// nothing that runs in bash takes it for where the files of the user are. One
/// with another value is left. A `.bash_profile` that starts zsh runs before
/// this and hands it on.
const BASH_PROMPT_COMMAND: &str = r#"__t3k=$?;[ "${ZDOTDIR-}" != "${T3K_ZDOTDIR-}" ]||unset ZDOTDIR T3K_ZDOTDIR;(case $PWD in *[[:cntrl:]]*)printf '\e]133;D\a\e]7;\a\e]133;A\a';;*)printf '\e]133;D\a\e]7;file://wsl.localhost/%s%s\a\e]133;A\a' "$WSL_DISTRO_NAME" "${PWD//%/%25}";;esac;exit "$__t3k")&&:"#;
const BASH_PS0: &str = r"\e]133;C\a";

/// The name under which [`ZSH_STARTUP`] is kept in its folder.
pub const ZSH_STARTUP_FILE: &str = ".zshenv";

/// The first file of the user's kind that zsh reads in a pane, in place of the
/// `.zshenv` of the user, which it reads itself after taking `ZDOTDIR` back.
/// A zsh that only carries the zsh asked for, which is how WSL starts
/// `wsl.exe -- zsh` for a user whose login shell is zsh, names the folder again
/// afterwards, unless the file of the user exported one of its own.
/// What it reports and when is what [`BASH_PROMPT_COMMAND`] and [`BASH_PS0`]
/// do for bash.
///
/// The hooks are added at the first prompt, after all start-up files, so that
/// they come last: a framework that reports the folder in its own way names
/// this computer and no distribution, and the last report counts.
pub const ZSH_STARTUP: &str = r#"# Written by the terminal. It names the folder of this file in ZDOTDIR, so
# that zsh in a pane reads this file first; changes made here are overwritten.

# WSL runs `wsl.exe -- zsh` through the login shell. A zsh there only carries
# the zsh that is asked for, and that one has to find this file too.
__t3k_carries() {
  builtin emulate -L zsh
  builtin local -a asked
  asked=(${=ZSH_EXECUTION_STRING-})
  [[ ${asked[1]:t} == zsh && -z ${asked[2,-1]:#(-l|-i|-il|-li|--login)} ]]
}
builtin typeset __t3k_carried=
if [[ ! -o interactive && ! -o login ]] && __t3k_carries; then
  __t3k_carried=$ZDOTDIR
fi
builtin unfunction __t3k_carries

# From here on zsh reads the start-up files of the user, as without it.
builtin unset ZDOTDIR T3K_ZDOTDIR

if [[ -o interactive ]]; then
  # zsh looks for start-up files before it reads this one, and found this one.
  # Asked again, it offers its setup to a user who has none. The setup runs
  # while the module loads and says on the error output what it cannot take,
  # so that output stays as it is.
  for __t3k_dir in $module_path; do
    if [[ -e $__t3k_dir/zsh/newuser.so ]]; then
      if builtin zmodload zsh/newuser; then
        builtin zmodload -u zsh/newuser
      fi
      break
    fi
  done
  builtin unset __t3k_dir

  __t3k_write() {
    # To the terminal itself: a prompt may hold the output back at the start.
    if [[ -w $TTY ]]; then
      builtin printf "$@" >$TTY
    else
      builtin printf "$@"
    fi
  }
  __t3k_precmd() {
    builtin emulate -L zsh
    local url=
    [[ $PWD == *[[:cntrl:]]* ]] ||
      url="file://wsl.localhost/$WSL_DISTRO_NAME${PWD//\%/%25}"
    __t3k_write '\e]133;D\a\e]7;%s\a\e]133;A\a' "$url"
  }
  __t3k_preexec() {
    builtin emulate -L zsh
    __t3k_write '\e]133;C\a'
  }
  __t3k_setup() {
    local -i last=$?
    builtin emulate -L zsh
    precmd_functions=(${precmd_functions:#__t3k_setup} __t3k_precmd)
    preexec_functions+=(__t3k_preexec)
    # The hooks of this prompt were listed before that. Run once they are done,
    # leaving the status as the prompt is to show it.
    if builtin zmodload zsh/sched 2>/dev/null; then
      builtin sched +0 "__t3k_precmd; () { return $last }"
    else
      __t3k_precmd
    fi
  }
  builtin typeset -ga precmd_functions preexec_functions
  precmd_functions+=(__t3k_setup)
fi

if [[ -z $__t3k_carried ]]; then
  builtin unset __t3k_carried
  [[ ! -r "$HOME/.zshenv" ]] || builtin source "$HOME/.zshenv"
else
  [[ ! -r "$HOME/.zshenv" ]] || builtin source "$HOME/.zshenv"
  # A folder that the file of the user hands on to that zsh stays. One that it
  # only sets for this shell is named again by the zsh that reads it next.
  [[ ${(t)ZDOTDIR-} == *export* ]] ||
    builtin export ZDOTDIR="$__t3k_carried" T3K_ZDOTDIR="$__t3k_carried"
  builtin unset __t3k_carried
fi
"#;

/// Who the started shell is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Identity<'a> {
    /// The pane, such as `p12`.
    pub pane: &'a str,
    /// Tells this run of the application from every other.
    pub instance: &'a str,
    /// The pipe of this run; `None` while it takes no requests.
    pub pipe: Option<&'a str>,
    /// The secret of the pane; empty if none could be made.
    pub token: &'a str,
}

/// What to start instead of the command of the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub shell: ShellCommand,
    /// Variables to add to the inherited environment, or to replace in it.
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    PowerShell,
    Pwsh,
    Cmd,
    Wsl,
}

/// How `shell` is to be started. With `enabled` false only the variables of
/// `identity` are added. `inherited` reads the environment that the shell
/// inherits.
///
/// `zsh_folder` is asked, only for a shell that may be zsh in WSL, for the full
/// Windows path of a folder that holds [`ZSH_STARTUP`] under
/// [`ZSH_STARTUP_FILE`]. Without one, such a shell starts as the user wrote it.
pub fn launch(
    shell: &ShellCommand,
    enabled: bool,
    identity: &Identity<'_>,
    inherited: &dyn Fn(&str) -> Option<String>,
    zsh_folder: &dyn Fn() -> Option<String>,
) -> Launch {
    let mut command = shell.clone();
    let mut env = vec![
        variable(PANE_VARIABLE, identity.pane),
        variable(INSTANCE_VARIABLE, identity.instance),
        variable(TOKEN_VARIABLE, identity.token),
    ];
    match identity.pipe {
        Some(pipe) => env.push(variable(PIPE_VARIABLE, pipe)),
        // That of an application this one was started from must not be passed
        // on. A variable cannot be removed, but an empty one counts as unset.
        None if inherited(PIPE_VARIABLE).is_some() => env.push(variable(PIPE_VARIABLE, "")),
        None => {}
    }
    let mut starts = WslStarts::Other;
    match kind(shell) {
        Some(Kind::PowerShell) if enabled && powershell_takes_hook(&shell.args, false) => {
            add_powershell_hook(&mut command.args);
        }
        Some(Kind::Pwsh) if enabled && powershell_takes_hook(&shell.args, true) => {
            add_powershell_hook(&mut command.args);
        }
        Some(Kind::Cmd) if enabled && !cmd_runs_and_exits(&shell.args) => {
            env.push(variable("PROMPT", &cmd_prompt(inherited("PROMPT"))));
        }
        // Without the hook, marks inherited from a pane of this program go. The
        // variable cannot be removed, but `$P$G` in it is what cmd does without.
        Some(Kind::Cmd) => {
            if let Some(own) = inherited("PROMPT").as_deref().and_then(unwrapped) {
                env.push(variable("PROMPT", own));
            }
        }
        Some(Kind::Wsl) if enabled => starts = wsl_starts(&shell.args),
        _ => {}
    }
    // For every shell: `wsl.exe` may be started in the pane of any of them.
    add_wsl(
        &mut env,
        starts,
        identity.pipe.is_some(),
        inherited,
        zsh_folder,
    );
    Launch {
        shell: command,
        env,
    }
}

fn variable(name: &str, value: &str) -> (String, String) {
    (name.to_owned(), value.to_owned())
}

pub(crate) fn kind(shell: &ShellCommand) -> Option<Kind> {
    let name = shell.program.file_name().and_then(OsStr::to_str)?;
    let name = name.to_ascii_lowercase();
    match name.strip_suffix(".exe").unwrap_or(&name) {
        "powershell" => Some(Kind::PowerShell),
        "pwsh" => Some(Kind::Pwsh),
        "cmd" => Some(Kind::Cmd),
        "wsl" => Some(Kind::Wsl),
        _ => None,
    }
}

fn add_powershell_hook(args: &mut Vec<String>) {
    args.extend(["-NoExit", "-Command", POWERSHELL_HOOK].map(str::to_owned));
}

/// A switch of PowerShell that leaves room for the hook.
struct Switch {
    name: &'static str,
    /// The shortest prefix of `name` that PowerShell reads as this switch.
    shortest: usize,
    takes_value: bool,
    /// Windows PowerShell 5.1 does not have it.
    pwsh_only: bool,
}

const fn switch(name: &'static str, shortest: usize) -> Switch {
    Switch {
        name,
        shortest,
        takes_value: false,
        pwsh_only: false,
    }
}

const fn with_value(name: &'static str, shortest: usize) -> Switch {
    Switch {
        takes_value: true,
        ..switch(name, shortest)
    }
}

const fn pwsh(switch: Switch) -> Switch {
    Switch {
        pwsh_only: true,
        ..switch
    }
}

const SWITCHES: [Switch; 11] = [
    switch("nologo", 3),
    switch("noprofile", 3),
    switch("noexit", 3),
    switch("sta", 3),
    switch("mta", 3),
    with_value("executionpolicy", 2),
    with_value("ep", 2),
    with_value("windowstyle", 1),
    pwsh(switch("login", 1)),
    pwsh(with_value("workingdirectory", 2)),
    pwsh(with_value("wd", 2)),
];

/// Whether every argument is a known harmless switch or the value of one.
fn powershell_takes_hook(args: &[String], is_pwsh: bool) -> bool {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(written) = arg.strip_prefix(['-', '/']) else {
            return false;
        };
        let written = written.to_ascii_lowercase();
        let known = SWITCHES.iter().find(|switch| {
            (is_pwsh || !switch.pwsh_only)
                && written.len() >= switch.shortest
                && switch.name.starts_with(&written)
        });
        match known {
            Some(switch) if !switch.takes_value || args.next().is_some_and(|v| is_value(v)) => {}
            _ => return false,
        }
    }
    true
}

/// Whether `arg` can be the value of a switch: there and not a switch itself.
fn is_value(arg: &str) -> bool {
    !arg.is_empty() && !arg.starts_with('-')
}

/// Whether cmd is told to run a command and end (`/c`, or its old form `/r`).
/// What follows the first `/k` is a command of its own and does not count.
/// Switches may be written together, as in `/d/c`, and the command right after
/// the letter.
fn cmd_runs_and_exits(args: &[String]) -> bool {
    args.iter()
        .flat_map(|arg| arg.split('/').skip(1))
        .find_map(|switch| match switch.chars().next()? {
            'c' | 'C' | 'r' | 'R' => Some(true),
            'k' | 'K' => Some(false),
            _ => None,
        })
        .unwrap_or(false)
}

/// What stands between the marks in a `PROMPT` that already has them, as an
/// application started from one of its own panes inherits it.
fn unwrapped(prompt: &str) -> Option<&str> {
    let own = prompt.strip_prefix(CMD_BEFORE)?.strip_suffix(CMD_AFTER)?;
    // Only a prompt of a lone `$`, which shows nothing, leaves no text.
    Some(if own.is_empty() { "$" } else { own })
}

/// The prompt of the user between the marks.
fn cmd_prompt(inherited: Option<String>) -> String {
    let inherited = inherited.unwrap_or_default();
    let own = unwrapped(&inherited).unwrap_or(&inherited);
    let own = if own.is_empty() { CMD_PROMPT } else { own };
    // cmd ignores a `$` with nothing after it. Here the first mark follows, whose
    // own `$` it would take, so that the mark would show as text.
    let dollars = own.len() - own.trim_end_matches('$').len();
    let own = &own[..own.len() - dollars % 2];
    format!("{CMD_BEFORE}{own}{CMD_AFTER}")
}

/// What `wsl.exe` is told to run, as far as the hooks go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WslStarts {
    /// The default shell of the distribution, wherever and as whomever.
    DefaultShell,
    /// zsh, reading its start-up files.
    Zsh,
    /// Anything else, or a command that is not understood.
    Other,
}

fn wsl_starts(args: &[String]) -> WslStarts {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let command = match arg.as_str() {
            "~" => continue,
            "-d" | "--distribution" | "--distribution-id" | "-u" | "--user" | "--cd" => {
                if args.next().is_some_and(|value| is_value(value)) {
                    continue;
                }
                return WslStarts::Other;
            }
            "-e" | "--exec" | "--" => args.next(),
            option if option.starts_with('-') => return WslStarts::Other,
            _ => Some(arg),
        };
        // A path of Linux. Only switches that leave the start-up files read may
        // follow: `-f` would leave `ZDOTDIR` as it is, and a script or `-c`
        // is no prompt.
        let is_zsh = command.is_some_and(|name| name.rsplit('/').next() == Some("zsh"));
        let switches = |arg: &String| matches!(&**arg, "-l" | "-i" | "-il" | "-li" | "--login");
        return if is_zsh && args.all(switches) {
            WslStarts::Zsh
        } else {
            WslStarts::Other
        };
    }
    WslStarts::DefaultShell
}

/// Whether `shell` is a `wsl.exe` that is told to run zsh, so that a failure to
/// prepare its hook is one the user of the pane should be told of.
pub fn names_zsh(shell: &ShellCommand) -> bool {
    kind(shell) == Some(Kind::Wsl) && wsl_starts(&shell.args) == WslStarts::Zsh
}

/// Adds what crosses over to WSL: the hooks that `starts` allows, and the list
/// in `WSLENV`. A shell that is not `wsl.exe` comes here as
/// [`WslStarts::Other`] and gets the list alone.
fn add_wsl(
    env: &mut Vec<(String, String)>,
    starts: WslStarts,
    pipe: bool,
    inherited: &dyn Fn(&str) -> Option<String>,
    zsh_folder: &dyn Fn() -> Option<String>,
) {
    let hooks = [("PROMPT_COMMAND", BASH_PROMPT_COMMAND), ("PS0", BASH_PS0)];
    // Variables that the user set on the Windows side stay as they are. Those
    // with our own values come from an application started from a pane.
    let bash = starts == WslStarts::DefaultShell
        && hooks
            .iter()
            .all(|&(name, own)| inherited(name).is_none_or(|value| value == own));
    // Without the hook such a value must not cross over either.
    let mut inherited_own: Vec<&str> = hooks
        .iter()
        .filter(|&&(name, own)| inherited(name).is_some_and(|value| value == own))
        .map(|&(name, _)| name)
        .collect();
    let zdotdir = inherited(ZDOTDIR);
    let own_zdotdir = zdotdir.is_some() && zdotdir == inherited(OWN_ZDOTDIR);
    if own_zdotdir {
        inherited_own.extend([ZDOTDIR, OWN_ZDOTDIR]);
    }
    // With the default shell only along with the hook of bash, which is what
    // takes the variable back if that shell is bash.
    let zsh = (bash || starts == WslStarts::Zsh) && (zdotdir.is_none() || own_zdotdir);

    // Each name with the flags of `WSLENV`: `u` is from Windows to Linux only,
    // `p` says that the value is a path, and without a flag it crosses both
    // ways. Those that name the pane go back to a Windows program that is
    // started from WSL: without that it would have those of whatever started
    // `wsl.exe`, which need not be its pane.
    let mut shared = Vec::new();
    if bash {
        for (name, value) in hooks {
            env.push(variable(name, value));
            shared.push((name, "u"));
        }
    }
    if let Some(folder) = if zsh { zsh_folder() } else { None } {
        for name in [ZDOTDIR, OWN_ZDOTDIR] {
            env.push(variable(name, &folder));
            shared.push((name, "up"));
        }
    }
    shared.extend([PANE_VARIABLE, INSTANCE_VARIABLE, TOKEN_VARIABLE].map(|name| (name, "")));
    if pipe {
        shared.push((PIPE_VARIABLE, ""));
    }

    // `WSLENV` names what crosses over.
    let before = inherited("WSLENV").unwrap_or_default();
    let kept = before.split(':').filter(|entry| {
        let name = entry.split('/').next().unwrap_or_default();
        !name.is_empty()
            && name != PIPE_VARIABLE
            && !shared.iter().any(|&(own, _)| own == name)
            && !inherited_own.contains(&name)
    });
    let added = shared.iter().map(|&(name, flags)| match flags {
        "" => name.to_owned(),
        flags => format!("{name}/{flags}"),
    });
    let list: Vec<String> = kept.map(str::to_owned).chain(added).collect();
    env.push(variable("WSLENV", &list.join(":")));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quote_argument;

    const IDENTITY: Identity<'static> = Identity {
        pane: "p12",
        instance: "4321-1dc0ffee",
        pipe: None,
        token: "a1b2",
    };

    fn shell(program: &str, args: &[&str]) -> ShellCommand {
        ShellCommand::new(program, args.iter().copied())
    }

    const ZSH_FOLDER: &str = r"C:\Users\me\AppData\Local\app\shell\zsh";

    fn zsh_folder() -> Option<String> {
        Some(ZSH_FOLDER.to_owned())
    }

    fn start(command: &ShellCommand, enabled: bool, environment: &[(&str, &str)]) -> Launch {
        let inherited = |name: &str| {
            environment
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, value)| (*value).to_owned())
        };
        launch(command, enabled, &IDENTITY, &inherited, &zsh_folder)
    }

    fn pairs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(n, v)| variable(n, v)).collect()
    }

    /// The names of the pane as `WSLENV` lists them.
    const SHARED: &str = "T3K_PANE:T3K_INSTANCE:T3K_TOKEN";

    /// What a shell gets that takes no hook: who it is, and the list that
    /// carries that into a WSL started in its pane.
    fn identity_only() -> Vec<(String, String)> {
        with_identity(&[("WSLENV", SHARED)])
    }

    fn with_identity(more: &[(&str, &str)]) -> Vec<(String, String)> {
        let mut env = pairs(&[
            ("T3K_PANE", "p12"),
            ("T3K_INSTANCE", "4321-1dc0ffee"),
            ("T3K_TOKEN", "a1b2"),
        ]);
        env.extend(pairs(more));
        env
    }

    /// Nothing but the variables of the pane, and the command as the user wrote it.
    fn assert_untouched(program: &str, args: &[&str]) {
        let command = shell(program, args);
        let launch = start(&command, true, &[]);
        assert_eq!(launch.shell, command, "{program} {args:?}");
        assert_eq!(launch.env, identity_only(), "{program} {args:?}");
    }

    fn assert_powershell_hooked(program: &str, args: &[&str]) {
        let launch = start(&shell(program, args), true, &[]);
        let mut expected = args.to_vec();
        expected.extend(["-NoExit", "-Command", POWERSHELL_HOOK]);
        assert_eq!(
            launch.shell,
            shell(program, &expected),
            "{program} {args:?}"
        );
        assert_eq!(launch.env, identity_only());
    }

    #[test]
    fn powershell_gets_the_hook_after_its_harmless_arguments() {
        for program in ["powershell.exe", "pwsh.exe"] {
            for args in [
                &[][..],
                &["-NoLogo"],
                &["-NoProfile"],
                &["-NoExit"],
                &["-Sta"],
                &["-Mta"],
                &["-ExecutionPolicy", "Bypass"],
                &["-ep", "RemoteSigned"],
                &["-WindowStyle", "Hidden"],
                // Prefixes, either lead and any case.
                &["-nop"],
                &["-NoE"],
                &["-nol"],
                &["/NoLogo"],
                &["/NOPROFILE", "-ex", "Bypass", "-w", "Normal"],
                &["-EXEC", "Bypass"],
            ] {
                assert_powershell_hooked(program, args);
            }
        }
        for args in [
            &["-Login"][..],
            &["-l"],
            &["-WorkingDirectory", r"C:\work\project-a"],
            &["-wo", "~"],
            &["-wd", r"C:\work\project a"],
        ] {
            assert_powershell_hooked("pwsh.exe", args);
            assert_untouched("powershell.exe", args);
        }
    }

    #[test]
    fn any_other_argument_keeps_the_hook_out_of_powershell() {
        for args in [
            &["-Command", "Get-Date"][..],
            &["-c", "Get-Date"],
            &["-com", "Get-Date"],
            &["/c", "Get-Date"],
            &["-File", "a.ps1"],
            &["-f", "a.ps1"],
            &["/File", "a.ps1"],
            &["a.ps1"],
            &["Get-Date"],
            &["-EncodedCommand", "AA=="],
            &["-e", "AA=="],
            &["-ec", "AA=="],
            &["-NonInteractive"],
            &["-noni"],
            &["-Version", "2"],
            &["-Help"],
            &["-?"],
            // Too short to be one switch.
            &["-n"],
            &["-no"],
            &["-e"],
            &["-s"],
            // Not understood.
            &["--NoLogo"],
            &["-NoLogo:$true"],
            &["-NoLogos"],
            &["\u{2013}NoLogo"],
            &["-"],
            &[""],
            // A value that is missing would take what the hook adds.
            &["-ExecutionPolicy"],
            &["-ExecutionPolicy", ""],
            &["-WindowStyle", "-NoLogo"],
            // One among harmless ones.
            &["-NoLogo", "-NoProfile", "-c", "exit"],
        ] {
            assert_untouched("powershell.exe", args);
            assert_untouched("pwsh.exe", args);
        }
    }

    #[test]
    fn the_shell_is_known_by_the_name_of_its_program() {
        for program in [
            r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe",
            r"C:\Program Files\PowerShell\7\PWSH.EXE",
            r"D:\tools\PowerShell",
            "pwsh",
        ] {
            assert_powershell_hooked(program, &["-NoLogo"]);
        }
        for program in [r"C:\Windows\System32\CMD.EXE", r"C:\x\Cmd", "cmd"] {
            let launch = start(&shell(program, &[]), true, &[]);
            assert!(launch.env.iter().any(|(name, _)| name == "PROMPT"));
        }
        for program in [r"C:\Windows\System32\WSL.exe", "wsl"] {
            let launch = start(&shell(program, &[]), true, &[]);
            assert!(launch.env.iter().any(|(name, _)| name == "PS0"));
        }
        for program in [
            r"C:\Program Files\Git\bin\bash.exe",
            r"C:\x\powershell_ise.exe",
            r"C:\x\powershell.com",
            r"C:\x\cmd.exe.old",
            r"C:\cmd\sh.exe",
            r"C:\x\wslhost.exe",
            "",
        ] {
            assert_untouched(program, &[]);
        }
    }

    /// The hook has to reach PowerShell as one argument, unchanged.
    #[test]
    fn the_powershell_command_line_is_one_quoted_argument() {
        // Without a quote or a backslash nothing needs an escape.
        assert!(!POWERSHELL_HOOK.contains(['"', '\\', '\n', '\r', '\0']));
        assert_eq!(
            quote_argument(POWERSHELL_HOOK),
            format!("\"{POWERSHELL_HOOK}\"")
        );
        assert_eq!(
            quote_argument(POWERSHELL_HOOK),
            concat!(
                r#""$global:__t3k=@{p=$function:prompt;r=$function:PSConsoleHostReadLine;"#,
                r#"o=[string][char]27+']';b=[string][char]7;n=[string][char]92+'p{Cc}'};"#,
                r#"function global:prompt{$k=$?;Set-StrictMode -Off;$c=$global:LASTEXITCODE;"#,
                r#"$s=$global:__t3k;try{$d=$ExecutionContext.SessionState.Path."#,
                r#"CurrentFileSystemLocation.ProviderPath;$t='';"#,
                r#"if($d){if($d -match $s.n){$d=''};$t=$s.o+'9;9;'+$d+$s.b};"#,
                r#"$Host.UI.Write($s.o+'133;D'+$s.b+$t+$s.o+'133;A'+$s.b)}catch{};"#,
                r#"$global:LASTEXITCODE=$c;if(!$k){Write-Error ' ' -ErrorAction Ignore};& $s.p};"#,
                r#"if($global:__t3k.r){function global:PSConsoleHostReadLine{$k=$?;"#,
                r#"$s=$global:__t3k;try{$Host.UI.Write($s.o+'133;B'+$s.b)}catch{};"#,
                r#"if(!$k){Write-Error ' ' -ErrorAction Ignore};$l=& $s.r;"#,
                r#"try{$Host.UI.Write($s.o+'133;C'+$s.b)}catch{};$l}}""#,
            )
        );
    }

    fn cmd_env(prompt: &str) -> Vec<(String, String)> {
        with_identity(&[("PROMPT", prompt), ("WSLENV", SHARED)])
    }

    #[test]
    fn cmd_gets_a_prompt_and_no_arguments() {
        let marked = r"$E]133;D$E\$E]9;9;$P$E\$E]133;A$E\$P$G$E]133;B$E\";
        for args in [
            &[][..],
            &["/d"],
            &["/q", "/v:on", "/e:off"],
            &["/k", "title project-a"],
            &["/d/k", "echo"],
            // What `/k` runs is not read.
            &["/k", "ping /c 1"],
            &["/K", "type", "/c"],
        ] {
            let command = shell("cmd.exe", args);
            let launch = start(&command, true, &[]);
            assert_eq!(launch.shell, command, "{args:?}");
            assert_eq!(launch.env, cmd_env(marked), "{args:?}");
        }
        for args in [
            &["/c", "exit 3"][..],
            &["/C", "dir"],
            &["/d", "/c", "dir"],
            &["/d/c", "dir"],
            &["/s/C\"dir\""],
            &["/cdir"],
            &["/r", "dir"],
            &["/c", "cmd /k"],
        ] {
            assert_untouched("cmd.exe", args);
        }
    }

    #[test]
    fn the_prompt_of_the_user_stays_between_the_marks() {
        let command = shell("cmd.exe", &[]);
        let marked = |own: &str| format!("{CMD_BEFORE}{own}{CMD_AFTER}");
        for (inherited, own) in [
            ("$T $P$G", "$T $P$G"),
            ("", "$P$G"),
            // Inherited from a pane of this program: not marked twice.
            (marked("$N>").as_str(), "$N>"),
            (marked("").as_str(), ""),
            // A `$` with nothing after it would take that of the next mark.
            ("$P $", "$P "),
            ("$", ""),
            ("$P$$", "$P$$"),
            ("$P$$$", "$P$$"),
            (marked("$P $").as_str(), "$P "),
        ] {
            let launch = start(&command, true, &[("PROMPT", inherited)]);
            assert_eq!(launch.env, cmd_env(&marked(own)), "{inherited}");
        }
    }

    /// What the default shell of a distribution gets.
    fn wsl_env(shared_before: &str) -> Vec<(String, String)> {
        let list = format!(
            "{shared_before}PROMPT_COMMAND/u:PS0/u:ZDOTDIR/up:T3K_ZDOTDIR/up:\
             T3K_PANE:T3K_INSTANCE:T3K_TOKEN"
        );
        with_identity(&[
            ("PROMPT_COMMAND", BASH_PROMPT_COMMAND),
            ("PS0", BASH_PS0),
            ("ZDOTDIR", ZSH_FOLDER),
            ("T3K_ZDOTDIR", ZSH_FOLDER),
            ("WSLENV", &list),
        ])
    }

    /// What `wsl.exe` told to run zsh gets.
    fn zsh_env(shared_before: &str) -> Vec<(String, String)> {
        let list =
            format!("{shared_before}ZDOTDIR/up:T3K_ZDOTDIR/up:T3K_PANE:T3K_INSTANCE:T3K_TOKEN");
        with_identity(&[
            ("ZDOTDIR", ZSH_FOLDER),
            ("T3K_ZDOTDIR", ZSH_FOLDER),
            ("WSLENV", &list),
        ])
    }

    fn wsl_bare_env(list: &str) -> Vec<(String, String)> {
        with_identity(&[("WSLENV", list)])
    }

    #[test]
    fn wsl_gets_the_variables_and_their_way_across() {
        assert_eq!(
            BASH_PROMPT_COMMAND,
            "__t3k=$?;[ \"${ZDOTDIR-}\" != \"${T3K_ZDOTDIR-}\" ]||unset ZDOTDIR T3K_ZDOTDIR;\
             (case $PWD in *[[:cntrl:]]*)\
             printf '\\e]133;D\\a\\e]7;\\a\\e]133;A\\a';;\
             *)printf '\\e]133;D\\a\\e]7;file://wsl.localhost/%s%s\\a\\e]133;A\\a' \
             \"$WSL_DISTRO_NAME\" \"${PWD//%/%25}\";;esac;exit \"$__t3k\")&&:"
        );
        assert_eq!(BASH_PS0, "\\e]133;C\\a");
        for args in [
            &[][..],
            &["~"],
            &["-d", "Ubuntu-22.04"],
            &["--distribution", "Debian"],
            &[
                "--distribution-id",
                "{0b6a0000-0000-0000-0000-000000000000}",
            ],
            &["-u", "root"],
            &["--user", "root"],
            &["--cd", "/tmp"],
            &["--cd", "~"],
            &["-d", "Debian", "--cd", r"C:\work\project a", "-u", "me"],
        ] {
            let command = shell("wsl.exe", args);
            let launch = start(&command, true, &[]);
            assert_eq!(launch.shell, command, "{args:?}");
            assert_eq!(launch.env, wsl_env(""), "{args:?}");
        }
        for args in [
            &["-e", "top"][..],
            &["--exec", "/bin/bash"],
            &["--", "ls"],
            &["ls"],
            &["-d", "Debian", "htop"],
            &["--shell-type", "login"],
            &["--system"],
            &["-D", "Debian"],
            &["-d"],
            &["--cd", ""],
            &["-u", "--exec"],
        ] {
            let command = shell("wsl.exe", args);
            let launch = start(&command, true, &[]);
            assert_eq!(launch.shell, command, "{args:?}");
            assert_eq!(
                launch.env,
                wsl_bare_env("T3K_PANE:T3K_INSTANCE:T3K_TOKEN"),
                "{args:?}"
            );
        }
    }

    #[test]
    fn what_wslenv_named_before_stays() {
        let command = shell("wsl.exe", &[]);
        let launch = start(&command, true, &[("WSLENV", "GOPATH/l:USERPROFILE/p")]);
        assert_eq!(launch.env, wsl_env("GOPATH/l:USERPROFILE/p:"));
        // Our own names are not listed twice.
        let inherited = "PS0/u:A::T3K_PANE/u:T3K_INSTANCE/w:T3K_TOKEN/u:PROMPT_COMMAND";
        let launch = start(&command, true, &[("WSLENV", inherited)]);
        assert_eq!(launch.env, wsl_env("A:"));
        assert_eq!(start(&command, true, &[("WSLENV", "")]).env, wsl_env(""));
    }

    #[test]
    fn a_prompt_command_of_the_user_is_not_replaced() {
        let command = shell("wsl.exe", &[]);
        for name in ["PROMPT_COMMAND", "PS0"] {
            let environment = [(name, "mine"), ("WSLENV", "PS0/u")];
            let launch = start(&command, true, &environment);
            // The entry of the user stays, ours are only the two names.
            let list = "PS0/u:T3K_PANE:T3K_INSTANCE:T3K_TOKEN";
            assert_eq!(launch.env, wsl_bare_env(list), "{name}");
        }
        // Our own values, inherited from a pane, are no reason to skip.
        let environment = [("PROMPT_COMMAND", BASH_PROMPT_COMMAND), ("PS0", BASH_PS0)];
        assert_eq!(start(&command, true, &environment).env, wsl_env(""));
    }

    #[test]
    fn without_the_hook_an_inherited_marked_prompt_loses_its_marks() {
        let marked = |own: &str| format!("{CMD_BEFORE}{own}{CMD_AFTER}");
        for (inherited, own) in [
            (marked("$N>"), "$N>"),
            // What the marks were put around when there was no prompt.
            (marked("$P$G"), "$P$G"),
            (marked(""), "$"),
        ] {
            for (enabled, args) in [(false, &["/d"][..]), (true, &["/c", "dir"])] {
                let command = shell("cmd.exe", args);
                let launch = start(&command, enabled, &[("PROMPT", &inherited)]);
                assert_eq!(launch.shell, command);
                assert_eq!(launch.env, cmd_env(own), "{inherited} {args:?}");
            }
        }
        // A prompt without them is left alone, whatever it ends in.
        for own in ["$P $", CMD_BEFORE, CMD_AFTER] {
            let launch = start(&shell("cmd.exe", &[]), false, &[("PROMPT", own)]);
            assert_eq!(launch.env, identity_only(), "{own}");
        }
    }

    #[test]
    fn without_the_hook_our_own_variables_do_not_cross_over() {
        let ours = [
            ("PROMPT_COMMAND", BASH_PROMPT_COMMAND),
            ("PS0", BASH_PS0),
            (
                "WSLENV",
                "A/u:PROMPT_COMMAND/u:PS0/u:T3K_PANE:T3K_INSTANCE:T3K_TOKEN:B",
            ),
        ];
        let list = "A/u:B:T3K_PANE:T3K_INSTANCE:T3K_TOKEN";
        for (enabled, args) in [(false, &[][..]), (true, &["-e", "top"])] {
            let launch = start(&shell("wsl.exe", args), enabled, &ours);
            assert_eq!(launch.env, wsl_bare_env(list), "{args:?}");
        }
        // Only the one with our value goes; what the user set is listed by the user.
        let mixed = [
            ("PROMPT_COMMAND", BASH_PROMPT_COMMAND),
            ("PS0", "mine"),
            ("WSLENV", "PROMPT_COMMAND/u:PS0/u"),
        ];
        for enabled in [false, true] {
            let launch = start(&shell("wsl.exe", &[]), enabled, &mixed);
            let list = "PS0/u:T3K_PANE:T3K_INSTANCE:T3K_TOKEN";
            assert_eq!(launch.env, wsl_bare_env(list), "{enabled}");
        }
    }

    #[test]
    fn wsl_told_to_run_zsh_gets_the_folder_of_its_start_up_file() {
        for args in [
            &["-e", "zsh"][..],
            &["--exec", "zsh", "-l"],
            &["--", "zsh", "-l"],
            &["zsh"],
            &["zsh", "-i", "--login"],
            &["-e", "/usr/bin/zsh", "-il"],
            &["-e", "/bin/zsh", "-li"],
            &["-d", "Debian", "-u", "me", "--cd", "~", "-e", "zsh", "-l"],
            &["~", "--", "zsh"],
        ] {
            let command = shell("wsl.exe", args);
            let launch = start(&command, true, &[]);
            assert_eq!(launch.shell, command, "{args:?}");
            assert_eq!(launch.env, zsh_env(""), "{args:?}");
            assert!(names_zsh(&command), "{args:?}");
        }
        for args in [
            // Reads no start-up file, or runs no prompt.
            &["-e", "zsh", "-f"][..],
            &["-e", "zsh", "--no-rcs"],
            &["-e", "zsh", "-c", "exit"],
            &["-e", "zsh", "script.zsh"],
            &["--", "zsh", "-l;", "top"],
            &["-e", "ZSH"],
            &["-e", "zsh-static"],
            &["-e", "bash"],
            &["-e", "env", "zsh"],
            &["-e"],
            &["--system", "-e", "zsh"],
            &["--shell-type", "login", "-e", "zsh"],
            &["-d", "-e", "zsh"],
            &["--exec", "-e", "zsh"],
            &[],
        ] {
            let command = shell("wsl.exe", args);
            assert!(!names_zsh(&command), "{args:?}");
        }
        // Only `wsl.exe` takes the name of a Linux program this way.
        for program in ["cmd.exe", "zsh.exe", "bash.exe"] {
            assert!(!names_zsh(&shell(program, &["-e", "zsh"])), "{program}");
        }
    }

    /// The folder is asked for, so written, only where zsh may run.
    #[test]
    fn the_folder_of_zsh_is_asked_for_only_where_it_is_used() {
        let asked = std::cell::Cell::new(0);
        let folder = || {
            asked.set(asked.get() + 1);
            None
        };
        let count = |program: &str, args: &[&str], enabled| {
            asked.set(0);
            launch(
                &shell(program, args),
                enabled,
                &IDENTITY,
                &|_| None,
                &folder,
            );
            asked.get()
        };
        for program in ["powershell.exe", "pwsh.exe", "cmd.exe", "bash.exe"] {
            assert_eq!(count(program, &[], true), 0, "{program}");
        }
        assert_eq!(count("wsl.exe", &["-e", "top"], true), 0);
        assert_eq!(count("wsl.exe", &[], false), 0);
        assert_eq!(count("wsl.exe", &["-e", "zsh"], false), 0);
        assert_eq!(count("wsl.exe", &[], true), 1);
        assert_eq!(count("wsl.exe", &["-e", "zsh"], true), 1);
    }

    /// Without the folder bash is served as before and zsh runs as written.
    #[test]
    fn without_a_folder_zsh_gets_nothing() {
        let none = || None;
        let env =
            |args: &[&str]| launch(&shell("wsl.exe", args), true, &IDENTITY, &|_| None, &none).env;
        assert_eq!(
            env(&["-e", "zsh"]),
            wsl_bare_env("T3K_PANE:T3K_INSTANCE:T3K_TOKEN")
        );
        let list = "PROMPT_COMMAND/u:PS0/u:T3K_PANE:T3K_INSTANCE:T3K_TOKEN";
        assert_eq!(
            env(&[]),
            with_identity(&[
                ("PROMPT_COMMAND", BASH_PROMPT_COMMAND),
                ("PS0", BASH_PS0),
                ("WSLENV", list),
            ])
        );
    }

    #[test]
    fn a_zdotdir_of_the_user_is_not_replaced() {
        let mine = [("ZDOTDIR", r"C:\mine"), ("WSLENV", "ZDOTDIR/up")];
        for args in [&["-e", "zsh"][..], &[]] {
            let env = start(&shell("wsl.exe", args), true, &mine).env;
            let named: Vec<&str> = env.iter().map(|(name, _)| name.as_str()).collect();
            assert!(!named.contains(&"ZDOTDIR"), "{args:?}");
            let (_, list) = env.iter().find(|(name, _)| name == "WSLENV").expect("list");
            assert!(list.starts_with("ZDOTDIR/up:"), "{list}");
        }
        // One inherited from a pane of this program is replaced, or taken off
        // the list where zsh gets none.
        let ours = [
            ("ZDOTDIR", r"C:\old"),
            ("T3K_ZDOTDIR", r"C:\old"),
            ("WSLENV", "A:ZDOTDIR/up:T3K_ZDOTDIR/up"),
        ];
        assert_eq!(
            start(&shell("wsl.exe", &[]), true, &ours).env,
            wsl_env("A:")
        );
        let off = start(&shell("wsl.exe", &["-e", "zsh"]), false, &ours);
        assert_eq!(off.env, wsl_bare_env("A:T3K_PANE:T3K_INSTANCE:T3K_TOKEN"));
        // Where the bash hook is left out for a variable of the user, nothing
        // could take the folder back, so the default shell gets none.
        let prompt = [("PROMPT_COMMAND", "mine")];
        let env = start(&shell("wsl.exe", &[]), true, &prompt).env;
        assert_eq!(env, wsl_bare_env("T3K_PANE:T3K_INSTANCE:T3K_TOKEN"));
        let env = start(&shell("wsl.exe", &["-e", "zsh"]), true, &prompt).env;
        assert_eq!(env, zsh_env(""));
    }

    /// The parts of the start-up file that the behaviour rests on. What it does
    /// is tried with zsh in `tests/shells.rs`.
    #[test]
    fn the_start_up_file_of_zsh() {
        assert_eq!(ZSH_STARTUP_FILE, ".zshenv");
        // zsh would take a carriage return as part of a word.
        assert!(!ZSH_STARTUP.contains('\r'));
        assert!(ZSH_STARTUP.is_ascii());
        let at = |part: &str| ZSH_STARTUP.find(part).unwrap_or_else(|| panic!("{part}"));
        // `ZDOTDIR` goes back first, and the file of the user comes last.
        assert!(at("builtin unset ZDOTDIR T3K_ZDOTDIR") < at("zmodload zsh/newuser"));
        assert!(at("zmodload zsh/newuser") < at("builtin source \"$HOME/.zshenv\""));
        // It is named again only for a zsh that carries another, and only
        // after the file of the user had its say.
        let again = at("builtin export ZDOTDIR=\"$__t3k_carried\"");
        assert!(
            ZSH_STARTUP
                .rfind("builtin source \"$HOME/.zshenv\"")
                .unwrap()
                < again
        );
        // The setup that zsh offers runs inside the load and writes what is
        // wrong to the error output.
        let loads = ZSH_STARTUP
            .lines()
            .filter(|line| line.contains("zsh/newuser"));
        assert!(loads.into_iter().all(|line| !line.contains("2>")));
        // The sequences are those of bash.
        for part in [r"\e]133;D\a\e]7;", r"\a\e]133;A\a", r"\e]133;C\a"] {
            assert!(BASH_PROMPT_COMMAND.contains(part) || BASH_PS0.contains(part));
            at(part);
        }
        at("file://wsl.localhost/$WSL_DISTRO_NAME${PWD//\\%/%25}");
        at("[[ $PWD == *[[:cntrl:]]* ]]");
    }

    #[test]
    fn disabled_adds_only_who_the_shell_is() {
        for program in ["powershell.exe", "pwsh.exe", "cmd.exe", "bash.exe"] {
            let command = shell(program, &[]);
            let launch = start(&command, false, &[("PROMPT", "$G")]);
            assert_eq!(launch.shell, command, "{program}");
            assert_eq!(launch.env, identity_only(), "{program}");
        }
        let command = shell("wsl.exe", &[]);
        let launch = start(&command, false, &[("WSLENV", "A/u")]);
        assert_eq!(launch.shell, command);
        assert_eq!(
            launch.env,
            wsl_bare_env("A/u:T3K_PANE:T3K_INSTANCE:T3K_TOKEN")
        );
    }

    /// A WSL that is started by hand in the pane of another shell has to learn
    /// which pane that is.
    #[test]
    fn every_shell_lists_the_names_of_the_pane_for_wsl() {
        let served = Identity {
            pipe: Some(r"\\.\pipe\own"),
            ..IDENTITY
        };
        let list = |launch: &Launch| {
            let found = launch.env.iter().find(|(name, _)| name == "WSLENV");
            found.map(|(_, list)| list.clone())
        };
        for program in [
            "powershell.exe",
            "pwsh.exe",
            "cmd.exe",
            "bash.exe",
            "ssh.exe",
        ] {
            for enabled in [false, true] {
                let command = shell(program, &[]);
                // What the user listed stays; our names are listed once, both ways.
                let before = [("WSLENV", "GOPATH/l:T3K_PANE/u::T3K_PIPE/u:B")];
                let launch = start(&command, enabled, &before);
                let expected = format!("GOPATH/l:B:{SHARED}");
                assert_eq!(list(&launch), Some(expected), "{program}");
                let launch = launch_served(&command, enabled, &served);
                let expected = format!("{SHARED}:T3K_PIPE");
                assert_eq!(list(&launch), Some(expected), "{program}");
                // The hooks of bash and zsh are for a pane of `wsl.exe` alone,
                // also those inherited from such a pane.
                let ours = [
                    ("PROMPT_COMMAND", BASH_PROMPT_COMMAND),
                    ("PS0", BASH_PS0),
                    ("ZDOTDIR", ZSH_FOLDER),
                    ("T3K_ZDOTDIR", ZSH_FOLDER),
                    (
                        "WSLENV",
                        "A/u:PROMPT_COMMAND/u:PS0/u:ZDOTDIR/up:T3K_ZDOTDIR/up",
                    ),
                ];
                let launch = start(&command, enabled, &ours);
                assert_eq!(list(&launch), Some(format!("A/u:{SHARED}")), "{program}");
                for name in ["PROMPT_COMMAND", "PS0", "ZDOTDIR", "T3K_ZDOTDIR"] {
                    let added = launch.env.iter().any(|(own, _)| own == name);
                    assert!(!added, "{program} {name}");
                }
            }
        }
    }

    fn launch_served(command: &ShellCommand, enabled: bool, served: &Identity<'_>) -> Launch {
        launch(command, enabled, served, &|_| None, &zsh_folder)
    }

    #[test]
    fn the_pipe_is_named_only_while_there_is_one() {
        let inherited = |name: &str| match name {
            "T3K_PIPE" => Some(r"\\.\pipe\other".to_owned()),
            "WSLENV" => Some("T3K_PIPE/u:A".to_owned()),
            _ => None,
        };
        let value = |launch: &Launch, name: &str| {
            let found = launch.env.iter().find(|(own, _)| own == name);
            found.map(|(_, value)| value.clone())
        };
        let wsl = shell(r"C:\Windows\System32\wsl.exe", &[]);
        let served = Identity {
            pipe: Some(r"\\.\pipe\own"),
            ..IDENTITY
        };
        let with = launch(&wsl, false, &served, &inherited, &zsh_folder);
        assert_eq!(value(&with, "T3K_PIPE").as_deref(), Some(r"\\.\pipe\own"));
        assert_eq!(
            value(&with, "WSLENV").as_deref(),
            Some("A:T3K_PANE:T3K_INSTANCE:T3K_TOKEN:T3K_PIPE")
        );
        let without = launch(&wsl, false, &IDENTITY, &inherited, &zsh_folder);
        assert_eq!(value(&without, "T3K_PIPE").as_deref(), Some(""));
        assert_eq!(
            value(&without, "WSLENV").as_deref(),
            Some("A:T3K_PANE:T3K_INSTANCE:T3K_TOKEN")
        );
        let clean = launch(&wsl, false, &IDENTITY, &|_| None, &zsh_folder);
        assert_eq!(value(&clean, "T3K_PIPE"), None);
    }
}
