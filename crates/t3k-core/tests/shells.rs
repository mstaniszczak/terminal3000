//! Panes running the shells installed on this machine.

#![forbid(unsafe_code)]

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use common::*;
use t3k_core::directory::{self, Directory, DirectoryReport, Reported};
use t3k_core::integration::{self, Identity};
use t3k_core::{PaneConfig, PaneSize, PaneState, ShellCommand};

const POLISH: &str = "zażółć gęślą jaźń";
const FLOOD_LINES: usize = 30_000;
const FLOOD_ROUNDS: usize = 5;

/// A line of 100 characters, so that 30 000 of them are about 3 MB.
fn flood_line(number: usize) -> String {
    format!("flood-{number:06} {:0>87}", 0)
}

/// Writes the flood file under the cargo target directory.
fn flood_file(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let text: String = (0..FLOOD_LINES)
        .map(|number| flood_line(number) + "\r\n")
        .collect();
    assert!(text.len() > 3_000_000);
    std::fs::write(&path, text).expect("the flood file is written");
    path
}

fn flood_shell(command: ShellCommand) -> Shell {
    let mut config = PaneConfig::new(command);
    // Room for one whole round.
    config.scrollback = FLOOD_LINES + 1000;
    Shell::start_with(config)
}

/// The rows right above `marker` must be the whole flood.
fn assert_flood_above(shell: &Shell, marker: &str) {
    let rows = shell.all_rows();
    let end = rows
        .iter()
        .rposition(|row| row == marker)
        .expect("the marker is there");
    assert!(end >= FLOOD_LINES, "only {end} rows above {marker}");
    for (number, row) in rows[end - FLOOD_LINES..end].iter().enumerate() {
        assert_eq!(row, &flood_line(number), "before {marker}");
    }
}

fn flood_rounds(shell: &Shell, command: impl Fn(usize) -> String) {
    for round in 0..FLOOD_ROUNDS {
        let marker = format!("done-{round}");
        shell.line(&command(round));
        shell.until_row(&marker);
        assert_flood_above(shell, &marker);
    }
}

fn echo_round_trip(shell: &Shell, prompt: char, echo: &str) {
    shell.until_prompt(prompt);
    shell.line(&format!("{echo} t3kmark-hello"));
    shell.until_row("t3kmark-hello");
}

#[test]
fn cmd_echo_and_polish_text() {
    let shell = Shell::start(cmd());
    echo_round_trip(&shell, '>', "echo");
    shell.line(&format!("echo {POLISH}"));
    shell.until_row(POLISH);
    assert_eq!(shell.pane.state(), PaneState::Running);
}

#[test]
fn powershell_echo_and_polish_text() {
    let shell = Shell::start(powershell());
    echo_round_trip(&shell, '>', "Write-Output");
    shell.line(&format!("Write-Output '{POLISH}'"));
    shell.until_row(POLISH);
}

#[test]
fn wsl_echo_and_polish_text() {
    if !wsl_available() {
        return;
    }
    let shell = Shell::start(wsl());
    echo_round_trip(&shell, '$', "echo");
    shell.line(&format!("echo '{POLISH}'"));
    shell.until_row(POLISH);
}

#[test]
fn cmd_flood_arrives_completely() {
    let file = flood_file("flood-cmd.txt");
    let shell = flood_shell(cmd());
    shell.until_prompt('>');
    flood_rounds(&shell, |round| {
        format!("type \"{}\" & echo done-{round}", file.display())
    });
}

#[test]
fn powershell_flood_arrives_completely() {
    let file = flood_file("flood-powershell.txt");
    let path = file.display().to_string().replace('\'', "''");
    let shell = flood_shell(powershell());
    shell.until_prompt('>');
    flood_rounds(&shell, |round| {
        format!("[Console]::Write([IO.File]::ReadAllText('{path}')); 'done-{round}'")
    });
}

#[test]
fn wsl_flood_arrives_completely() {
    if !wsl_available() {
        return;
    }
    let shell = flood_shell(wsl());
    shell.until_prompt('$');
    flood_rounds(&shell, |round| {
        format!(
            "awk 'BEGIN{{p=sprintf(\"%087d\",0); for(i=0;i<{FLOOD_LINES};i++) \
             printf \"flood-%06d %s\\n\",i,p}}'; echo done-{round}"
        )
    });
}

/// Resizes, then asks the shell until it reports the new size. The request and
/// the input reach the console on different channels, hence the repetition.
fn resize_seen_by(shell: &Shell, question: &str, mut answered: impl FnMut(&[String]) -> bool) {
    shell.pane.resize(PaneSize::new(132, 40));
    let start = Instant::now();
    loop {
        shell.line(question);
        if shell.wait(Duration::from_secs(3), &mut |shell| {
            answered(&shell.screen())
        }) {
            break;
        }
        assert!(
            start.elapsed() < TIMEOUT,
            "the shell never saw the new size:\n{}",
            shell.screen().join("\n")
        );
    }
    let size = shell
        .pane
        .read_term(|term| (term.columns(), term.screen_lines()));
    assert_eq!(size, Some((132, 40)));
}

#[test]
fn cmd_sees_the_new_size() {
    let shell = Shell::start(cmd());
    shell.until_prompt('>');
    // The labels of `mode con` are translated, the numbers are not.
    resize_seen_by(&shell, "cls & mode con", |rows| {
        rows.iter().any(|row| row.ends_with(" 132")) && rows.iter().any(|row| row.ends_with(" 40"))
    });
}

#[test]
fn powershell_sees_the_new_size() {
    let shell = Shell::start(powershell());
    shell.until_prompt('>');
    resize_seen_by(
        &shell,
        "\"size=$($Host.UI.RawUI.WindowSize.Width)x$($Host.UI.RawUI.WindowSize.Height)\"",
        |rows| rows.iter().any(|row| row == "size=132x40"),
    );
}

/// Types three lines, one of them after the launch, and waits for the answers.
fn typed_ahead(shell: &Shell, echo: &str) {
    shell.line(&format!("{echo} t3kmark-one"));
    shell.line(&format!("{echo} t3kmark-two"));
    assert_eq!(shell.pane.state(), PaneState::Starting);
    assert_eq!(shell.pane.child_pid(), None);
    shell.pane.launch();
    shell.line(&format!("{echo} t3kmark-three"));
    let wanted = ["t3kmark-one", "t3kmark-two", "t3kmark-three"];
    shell.until("the answers", |shell| shell.has_row(wanted[2]));
    let rows = shell.all_rows();
    let answers: Vec<&str> = rows
        .iter()
        .map(String::as_str)
        .filter(|row| row.starts_with("t3kmark-"))
        .collect();
    assert_eq!(answers, wanted);
}

#[test]
fn cmd_reads_what_was_typed_before_its_launch() {
    typed_ahead(&Shell::prepare(cmd()), "echo");
}

#[test]
fn powershell_reads_what_was_typed_before_its_launch() {
    typed_ahead(&Shell::prepare(powershell()), "Write-Output");
}

#[test]
fn a_shell_launched_later_starts_with_the_latest_size() {
    let shell = Shell::prepare(cmd());
    shell.pane.resize(PaneSize::new(132, 40));
    shell.line("mode con");
    shell.pane.launch();
    // The labels of `mode con` are translated, the numbers are not.
    shell.until("the size", |shell| {
        let rows = shell.screen();
        rows.iter().any(|row| row.ends_with(" 132")) && rows.iter().any(|row| row.ends_with(" 40"))
    });
}

#[test]
fn a_shell_that_does_not_exist_says_so_after_its_launch() {
    let missing = ShellCommand::new(r"C:\t3k-no-such-shell.exe", Vec::<String>::new());
    let shell = Shell::prepare(missing);
    let other = Shell::start(cmd());
    shell.pane.launch();
    match shell.finished() {
        PaneState::Dead(reason) => assert!(reason.contains("does not exist"), "{reason}"),
        state => panic!("not dead: {state:?}"),
    }
    other.until_prompt('>');
    assert_eq!(other.pane.state(), PaneState::Running);
}

#[test]
fn cmd_exit_keeps_the_last_line() {
    let shell = Shell::start(cmd());
    shell.until_prompt('>');
    shell.line("echo t3kmark-last& exit 0");
    assert_eq!(shell.finished(), PaneState::Exited(Some(0)));
    assert!(shell.has_row("t3kmark-last"), "{:?}", shell.screen());
}

#[test]
fn powershell_exit_keeps_the_last_line() {
    let shell = Shell::start(powershell());
    shell.until_prompt('>');
    shell.line("'t3kmark-last'; exit");
    assert_eq!(shell.finished(), PaneState::Exited(Some(0)));
    assert!(shell.has_row("t3kmark-last"), "{:?}", shell.screen());
}

#[test]
fn exit_code_is_reported() {
    let shell = Shell::start(ShellCommand::new(cmd().program, ["/d", "/c", "exit 3"]));
    assert_eq!(shell.finished(), PaneState::Exited(Some(3)));
}

#[test]
fn exit_right_after_a_flood() {
    let file = flood_file("flood-exit.txt");
    let shell = flood_shell(cmd());
    shell.until_prompt('>');
    shell.line(&format!(
        "type \"{}\" & echo done-x& exit 0",
        file.display()
    ));
    assert_eq!(shell.finished(), PaneState::Exited(Some(0)));
    assert_flood_above(&shell, "done-x");
}

fn dead_reason(shell: &Shell) -> String {
    match shell.finished() {
        PaneState::Dead(reason) => reason,
        other => panic!("expected a dead pane, got {other:?}"),
    }
}

#[test]
fn missing_shell_is_a_dead_pane() {
    let program = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("no such shell.exe");
    let shell = Shell::start(ShellCommand::new(program, Vec::<String>::new()));
    assert!(dead_reason(&shell).contains("the file does not exist"));
    assert_eq!(shell.pane.child_pid(), None);
}

#[test]
fn file_that_is_not_a_program_is_a_dead_pane() {
    let program = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("not-a-program.exe");
    std::fs::write(&program, "this is text").expect("file is written");
    let shell = Shell::start(ShellCommand::new(program, Vec::<String>::new()));
    assert!(dead_reason(&shell).starts_with("cannot start"));
}

#[test]
fn bare_program_name_is_refused() {
    let shell = Shell::start(ShellCommand::new("cmd.exe", ["/d"]));
    assert!(dead_reason(&shell).contains("is not a full path"));
}

/// `cmd.exe` would run the `echo` hidden in the argument.
#[test]
fn batch_file_as_the_shell_is_a_dead_pane() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("batch-shell");
    std::fs::create_dir_all(&dir).expect("the directory is made");
    std::fs::write(dir.join("shell.bat"), "@echo ran>ran.txt\r\n").expect("file is written");
    let markers = [dir.join("ran.txt"), dir.join("injected.txt")];
    // Left by an earlier failing run.
    for marker in &markers {
        let _ = std::fs::remove_file(marker);
    }
    // Every one of these is run by Windows as `shell.bat`.
    for name in [
        "shell.bat",
        "SHELL.BAT",
        "shell.bat.",
        "shell.bat  ",
        r"shell.bat\.",
        r"shell.bat\x\..",
    ] {
        let mut program = dir.clone().into_os_string();
        program.push("\\");
        program.push(name);
        let mut config =
            PaneConfig::new(ShellCommand::new(program, ["x&echo,INJECTED>injected.txt"]));
        config.working_directory = Some(dir.clone());
        let shell = Shell::start_with(config);
        let reason = dead_reason(&shell);
        assert!(reason.contains("is a batch file"), "{name:?}: {reason}");
        assert_eq!(shell.pane.child_pid(), None, "{name:?}");
        for marker in &markers {
            assert!(!marker.exists(), "{name:?} ran: {}", marker.display());
        }
    }
}

#[test]
fn missing_working_directory_is_a_dead_pane() {
    let mut config = PaneConfig::new(cmd());
    config.working_directory = Some(PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("nowhere"));
    let shell = Shell::start_with(config);
    assert!(dead_reason(&shell).contains("working directory"));
}

fn until_gone(pid: u32) {
    let start = Instant::now();
    while process_exists(pid) {
        assert!(start.elapsed() < TIMEOUT, "the child {pid} is still alive");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn drop_ends_the_child(shell: Shell) {
    let pid = shell.pane.child_pid().expect("the child is running");
    assert!(process_exists(pid));
    let begun = Instant::now();
    drop(shell);
    assert!(
        begun.elapsed() < Duration::from_secs(5),
        "dropping a pane must not wait"
    );
    until_gone(pid);
}

#[test]
fn dropping_an_idle_pane_ends_the_child() {
    let shell = Shell::start(cmd());
    shell.until_prompt('>');
    drop_ends_the_child(shell);
}

#[test]
fn dropping_a_flooding_pane_ends_the_child() {
    let shell = Shell::start(ShellCommand::new(
        cmd().program,
        ["/d", "/c", "for /l %i in (1,0,2) do @echo t3kmark-flood"],
    ));
    shell.until_row("t3kmark-flood");
    drop_ends_the_child(shell);
}

#[test]
fn cmd_gets_the_extra_environment() {
    let mut config = PaneConfig::new(cmd());
    config.env = vec![
        ("T3K_TEST_VALUE".to_owned(), "extra value".to_owned()),
        // Replaces what the child would inherit.
        ("OS".to_owned(), "replaced".to_owned()),
    ];
    let shell = Shell::start_with(config);
    shell.until_prompt('>');
    shell.line("echo [%T3K_TEST_VALUE%][%OS%]");
    shell.until_row("[extra value][replaced]");
}

const IDENTITY: Identity<'static> = Identity {
    pane: "p12",
    instance: "4321-1dc0ffee",
    pipe: None,
};

/// `command` as the application starts it.
fn integrated(command: &ShellCommand, enabled: bool) -> PaneConfig {
    integrated_from(command, enabled, &|name| std::env::var(name).ok())
}

/// [`integrated`] in an application with the environment `inherited`.
fn integrated_from(
    command: &ShellCommand,
    enabled: bool,
    inherited: &dyn Fn(&str) -> Option<String>,
) -> PaneConfig {
    let launch = integration::launch(command, enabled, &IDENTITY, inherited);
    let mut config = PaneConfig::new(launch.shell);
    config.env = launch.env;
    config
}

/// A new directory under the cargo target directory.
fn test_directory(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::create_dir_all(&path).expect("the directory is made");
    path
}

fn windows_directory(path: &std::path::Path) -> Directory {
    path.to_str()
        .and_then(Directory::from_text)
        .expect("a directory that can be used")
}

/// The latest report and the latest mark of a shell. Signals are taken once,
/// so both have to be kept by whoever takes them.
#[derive(Default)]
struct Seen {
    directory: Option<Reported>,
    /// The same report as the shell sent it.
    report: Option<DirectoryReport>,
    mark: Option<String>,
}

impl Seen {
    fn until(&mut self, shell: &Shell, what: &str, done: impl Fn(&Self) -> bool) {
        let arrived = shell.wait(TIMEOUT, &mut |shell| {
            let signals = shell.pane.take_signals();
            if let Some(report) = signals.directory {
                self.directory = Some(directory::parse(&report, ""));
                self.report = Some(report);
            }
            if let Some(mark) = signals.prompt_mark {
                self.mark = Some(String::from_utf8_lossy(&mark.mark).into_owned());
            }
            done(self)
        });
        assert!(
            arrived,
            "no {what}; the last report was {:?}, the last mark {:?}, screen:\n{}",
            self.directory,
            self.mark,
            shell.screen().join("\n")
        );
    }

    /// Waits until the latest report names `wanted`.
    fn until_in(&mut self, shell: &Shell, wanted: &Directory) {
        let wanted = Reported::Known(wanted.clone());
        self.until(shell, &format!("{wanted:?}"), |seen| {
            seen.directory.as_ref() == Some(&wanted)
        });
    }

    /// Waits until the latest report is `sent` and says that the shell is where
    /// nothing can be used.
    fn until_elsewhere(&mut self, shell: &Shell, sent: &DirectoryReport) {
        self.until(shell, &format!("{sent:?}"), |seen| {
            seen.report.as_ref() == Some(sent) && seen.directory == Some(Reported::Elsewhere)
        });
    }

    /// Waits until the latest mark is `wanted`.
    fn until_mark(&mut self, shell: &Shell, wanted: &str) {
        self.until(shell, &format!("mark {wanted}"), |seen| {
            seen.mark.as_deref() == Some(wanted)
        });
    }
}

/// Types `line` and waits until the shell has shown another prompt: a row of
/// its own that ends with `prompt`.
fn run_line(shell: &Shell, line: &str, prompt: &str) {
    let prompts = |shell: &Shell| {
        let rows = shell.all_rows();
        rows.iter()
            .filter(|row| row.contains(prompt.trim_end()))
            .count()
    };
    let before = prompts(shell);
    shell.line(line);
    shell.until(line, |shell| {
        let rows = shell.screen();
        let last = rows.iter().rev().find(|row| !row.is_empty());
        prompts(shell) > before && last.is_some_and(|row| row.ends_with(prompt.trim_end()))
    });
}

/// A prompt as a profile could set it, which shows what it is told.
const OWN_PROMPT: &str = "function global:prompt{'['+$?+'|'+$global:LASTEXITCODE+'] ready> '}";
/// Keeps what the tests type out of the history file of the user.
const NO_HISTORY: &str = "Set-PSReadLineOption -HistorySaveStyle SaveNothing";

/// Windows PowerShell with [`OWN_PROMPT`], with the hook or without.
fn powershell_with_prompt(hooked: bool, start: &std::path::Path) -> PaneConfig {
    let command = ShellCommand::new(powershell().program, ["-NoLogo", "-NoProfile"]);
    let mut config = integrated(&command, hooked);
    let args = &mut config.shell.args;
    if hooked {
        // The hook as it is, between what stands for the profile and what
        // keeps the history.
        let hook = args.pop().expect("the hook");
        args.push(format!("{OWN_PROMPT};{hook};{NO_HISTORY}"));
    } else {
        let line = format!("{OWN_PROMPT};{NO_HISTORY}");
        args.extend(["-NoExit".to_owned(), "-Command".to_owned(), line]);
    }
    config.working_directory = Some(start.to_owned());
    config
}

/// The same keys for a PowerShell with the hook and one without.
fn powershell_session(shell: &Shell, target: &std::path::Path) -> Vec<String> {
    const PROMPT: &str = "] ready> ";
    shell.until_prompt('>');
    for line in [
        "cmd /c exit 7",
        "\"q=$? c=$LASTEXITCODE\"",
        "cmd /c exit 0",
        "\"q=$? c=$LASTEXITCODE\"",
        "Get-Item t3k-no-such-file",
        "\"q=$? errors=$($Error.Count)\"",
        "'history-' + 'ok'",
        // Up arrow and Enter: the line before, once more.
        "\x1b[A",
        // Tab completes the name of the command.
        "Write-Out\t 'completion-ok'",
    ] {
        run_line(shell, line, PROMPT);
    }
    // A statement that is not complete goes on in the next line.
    shell.line("if ($true) {");
    shell.until("the continuation", |shell| shell.has_row(">>"));
    shell.line("'multi-' + 'line'");
    run_line(shell, "}", PROMPT);
    run_line(shell, "\"ids=$env:T3K_PANE,$env:T3K_INSTANCE\"", PROMPT);
    let path = target.display().to_string().replace('\'', "''");
    run_line(
        shell,
        &format!("Set-Location -LiteralPath '{path}'"),
        PROMPT,
    );
    shell.all_rows()
}

#[test]
fn powershell_with_the_hook_looks_and_answers_as_without_it() {
    let start = test_directory("hook-ps-session");
    let target = test_directory(r"hook-ps-session\project-a zażółć");
    let hooked = Shell::start_with(powershell_with_prompt(true, &start));
    let mut seen = Seen::default();
    seen.until_in(&hooked, &windows_directory(&start));
    // The mark that PSReadLine is waiting for a line.
    seen.until_mark(&hooked, "B");
    let with_hook = powershell_session(&hooked, &target);
    seen.until_in(&hooked, &windows_directory(&target));

    let plain = Shell::start_with(powershell_with_prompt(false, &start));
    let without = powershell_session(&plain, &target);
    assert!(plain.pane.take_signals().directory.is_none());
    assert_eq!(with_hook, without);

    for wanted in [
        "q=False c=7",
        "q=True c=0",
        "completion-ok",
        "multi-line",
        "ids=p12,4321-1dc0ffee",
    ] {
        assert!(with_hook.iter().any(|row| row == wanted), "{with_hook:#?}");
    }
    let answers = with_hook.iter().filter(|row| *row == "history-ok").count();
    assert_eq!(answers, 2, "{with_hook:#?}");

    // Windows allows this control character in a name.
    test_directory("hook-ps-session\\a\u{7f}b");
    let path = start.display().to_string().replace('\'', "''");
    hooked.line(&format!(
        "Set-Location -LiteralPath ('{path}\\a' + [char]127 + 'b')"
    ));
    seen.until_elsewhere(&hooked, &DirectoryReport::Path(Vec::new()));
    hooked.line(&format!("Set-Location -LiteralPath '{path}'"));
    seen.until_in(&hooked, &windows_directory(&start));

    hooked.line("Start-Sleep -Seconds 3; 'slept'");
    seen.until_mark(&hooked, "C");
    hooked.until_row("slept");
    seen.until_mark(&hooked, "B");
}

/// The command line exactly as the application makes it. Nothing is typed, so
/// that the history file of the user stays as it is.
#[test]
fn powershell_reports_with_the_command_line_of_the_application() {
    let start = test_directory(r"hook-ps-start\project-a zażółć");
    let command = ShellCommand::new(powershell().program, ["-NoLogo", "-NoProfile"]);
    let mut config = integrated(&command, true);
    config.working_directory = Some(start.clone());
    let shell = Shell::start_with(config);
    let mut seen = Seen::default();
    seen.until_in(&shell, &windows_directory(&start));
    seen.until_mark(&shell, "B");
    shell.until_prompt('>');
    let rows = shell.screen();
    let shown: Vec<&String> = rows.iter().filter(|row| !row.is_empty()).collect();
    assert_eq!(shown, [&format!("PS {}>", start.display())]);
}

fn cmd_session(shell: &Shell, target: &std::path::Path) -> Vec<String> {
    shell.until_prompt('>');
    for line in [
        "echo t3kmark-hello".to_owned(),
        "echo ids=%T3K_PANE%,%T3K_INSTANCE%".to_owned(),
        "cmd /d /c exit 7".to_owned(),
        "echo code=%errorlevel%".to_owned(),
        format!("cd /d \"{}\"", target.display()),
    ] {
        run_line(shell, &line, ">");
    }
    shell.all_rows()
}

#[test]
fn cmd_reports_where_it_is_and_looks_as_without_the_hook() {
    let start = test_directory("hook-cmd");
    let target = test_directory(r"hook-cmd\project-a zażółć");
    let run = |enabled| {
        let mut config = integrated(&cmd(), enabled);
        config.working_directory = Some(start.clone());
        Shell::start_with(config)
    };
    let hooked = run(true);
    let mut seen = Seen::default();
    seen.until_in(&hooked, &windows_directory(&start));
    seen.until_mark(&hooked, "B");
    let with_hook = cmd_session(&hooked, &target);
    seen.until_in(&hooked, &windows_directory(&target));

    let plain = run(false);
    let without = cmd_session(&plain, &target);
    assert!(plain.pane.take_signals().directory.is_none());
    assert_eq!(with_hook, without);
    for wanted in ["t3kmark-hello", "ids=p12,4321-1dc0ffee", "code=7"] {
        assert!(with_hook.iter().any(|row| row == wanted), "{with_hook:#?}");
    }
}

/// The first mark that follows must not be taken by the `$`.
#[test]
fn cmd_keeps_a_prompt_that_ends_in_a_lone_dollar() {
    const PROMPT: &str = "$P $";
    let start = test_directory("hook-cmd-dollar");
    let inherited = |name: &str| (name == "PROMPT").then(|| PROMPT.to_owned());
    let session = |hooked: bool| {
        let mut config = integrated_from(&cmd(), hooked, &inherited);
        if !hooked {
            config.env.push(("PROMPT".to_owned(), PROMPT.to_owned()));
        }
        config.working_directory = Some(start.clone());
        let shell = Shell::start_with(config);
        shell.until_prompt('r');
        run_line(&shell, "echo t3kmark-hello", "hook-cmd-dollar");
        let rows = shell.all_rows();
        (shell, rows)
    };
    let (hooked, with_hook) = session(true);
    let mut seen = Seen::default();
    seen.until_in(&hooked, &windows_directory(&start));
    seen.until_mark(&hooked, "B");
    let (_plain, without) = session(false);
    assert_eq!(with_hook, without);
    assert!(
        with_hook.iter().any(|row| row == "t3kmark-hello"),
        "{with_hook:#?}"
    );
}

#[test]
fn powershell_without_the_hook_reports_nothing() {
    let command = ShellCommand::new(powershell().program, ["-NoLogo", "-NoProfile"]);
    let config = integrated(&command, false);
    assert_eq!(config.shell, command);
    let shell = Shell::start_with(config);
    shell.until_prompt('>');
    // Nothing is typed: it would go into the history file of the user.
    let signals = shell.pane.take_signals();
    assert_eq!(signals.directory, None);
    assert_eq!(signals.prompt_mark, None);
}

#[test]
fn a_shell_told_to_run_a_command_runs_as_before() {
    let line = "\"ids=$env:T3K_PANE,$env:T3K_INSTANCE\"; exit 3";
    let powershell = ShellCommand::new(
        powershell().program,
        ["-NoLogo", "-NoProfile", "-Command", line],
    );
    let line = "echo ids=%T3K_PANE%,%T3K_INSTANCE%& exit 3";
    let cmd = ShellCommand::new(cmd().program, ["/d", "/c", line]);
    for command in [powershell, cmd] {
        let config = integrated(&command, true);
        assert_eq!(config.shell, command);
        let shell = Shell::start_with(config);
        assert_eq!(shell.finished(), PaneState::Exited(Some(3)));
        assert!(
            shell.has_row("ids=p12,4321-1dc0ffee"),
            "{:?}",
            shell.screen()
        );
        assert_eq!(shell.pane.take_signals().directory, None);
    }
}

/// The bash of the tests, which reads no file of the user, with what the
/// application adds when it starts the default shell of the distribution.
fn hooked_bash(enabled: bool, start: &std::path::Path) -> PaneConfig {
    let asked = ShellCommand::new(wsl().program, ["-d", WSL_DISTRO]);
    let added = integrated(&asked, enabled);
    assert_eq!(added.shell, asked);
    let mut config = PaneConfig::new(wsl());
    config.env = added.env;
    config.working_directory = Some(start.to_owned());
    config
}

/// A directory inside the distribution that is removed again.
struct LinuxDirectory(String);

impl Drop for LinuxDirectory {
    fn drop(&mut self) {
        let removed = run_bounded(
            Command::new(wsl().program)
                .args(["-d", WSL_DISTRO, "--exec", "/bin/rm", "-rf", "--", &self.0]),
        );
        match removed {
            Ok(status) if status.success() => {}
            other => eprintln!("cannot remove {} in {WSL_DISTRO}: {other:?}", self.0),
        }
    }
}

fn bash_session(shell: &Shell, root: &str) -> Vec<String> {
    shell.until_prompt('$');
    for line in [
        "echo t3kmark-hello".to_owned(),
        "echo ids=$T3K_PANE,$T3K_INSTANCE".to_owned(),
        "false".to_owned(),
        "echo code=$?".to_owned(),
        format!("mkdir -p '{root}/project-a zażółć' '{root}/100% %41' $'{root}/a\\nb'"),
        // A name with a newline in it, then back out of it.
        format!("cd $'{root}/a\\nb'"),
        "echo inside".to_owned(),
    ] {
        run_line(shell, &line, "$ ");
    }
    shell.all_rows()
}

#[test]
fn wsl_reports_where_bash_is() {
    if !wsl_available() {
        return;
    }
    let start = test_directory("hook-wsl");
    let linux = |path: String| Directory::Wsl {
        distro: WSL_DISTRO.to_owned(),
        path,
    };
    let start_inside = windows_directory(&start)
        .to_linux(WSL_DISTRO)
        .expect("a drive of Windows");
    let root = LinuxDirectory(format!("/tmp/t3k-test-{}", std::process::id()));
    let root = &root.0;

    let hooked = Shell::start_with(hooked_bash(true, &start));
    let mut seen = Seen::default();
    seen.until_in(&hooked, &linux(start_inside));
    seen.until_mark(&hooked, "A");
    let with_hook = bash_session(&hooked, root);

    let plain = Shell::start_with(hooked_bash(false, &start));
    let without = bash_session(&plain, root);
    let signals = plain.pane.take_signals();
    assert_eq!((signals.directory, signals.prompt_mark), (None, None));
    assert_eq!(with_hook, without);
    for wanted in ["t3kmark-hello", "ids=p12,4321-1dc0ffee", "code=1"] {
        assert!(with_hook.iter().any(|row| row == wanted), "{with_hook:#?}");
    }

    // The session ended in the directory whose name holds a newline.
    seen.until_elsewhere(&hooked, &DirectoryReport::Url(Vec::new()));

    for name in ["project-a zażółć", "100% %41"] {
        hooked.line(&format!("cd '{root}/{name}'"));
        seen.until_in(&hooked, &linux(format!("{root}/{name}")));
    }
    hooked.line("sleep 3; echo slept");
    seen.until_mark(&hooked, "C");
    hooked.until_row("slept");
    seen.until_mark(&hooked, "A");
    hooked.line("cd /");
}

/// What a `.bashrc` adds to `PROMPT_COMMAND` sees the status of the command
/// before, with `set -e` too, and also once the variable is an array.
#[test]
fn wsl_commands_added_after_the_hook_see_the_last_status() {
    if !wsl_available() {
        return;
    }
    let start = test_directory("hook-wsl-status");
    let shell = Shell::start_with(hooked_bash(true, &start));
    let mut seen = Seen::default();
    seen.until_mark(&shell, "A");
    shell.until_prompt('$');
    // Waits for one more answer row, and then for the prompt after it.
    let status = |line: &str, wanted: &str| {
        let answers = |shell: &Shell| {
            let rows = shell.all_rows();
            rows.iter().filter(|row| *row == wanted).count()
        };
        let before = answers(&shell);
        shell.line(line);
        shell.until(wanted, |shell| {
            let rows = shell.screen();
            let last = rows.iter().rev().find(|row| !row.is_empty());
            answers(shell) > before && last.is_some_and(|row| row.ends_with('$'))
        });
    };
    // The added command prints its own row before the next prompt.
    run_line(
        &shell,
        r#"PROMPT_COMMAND="$PROMPT_COMMAND; echo after=\$?""#,
        "$ ",
    );
    status("false", "after=1");
    status("(exit 7)", "after=7");
    status("true", "after=0");
    // A failure that `set -e` lets pass must not end the shell at the prompt.
    status("set -e", "after=0");
    status("false && true", "after=1");
    status("echo alive=$?", "alive=1");
    status("set +e", "after=0");
    run_line(
        &shell,
        r#"PROMPT_COMMAND=("${PROMPT_COMMAND%;*}" 'echo array=$?')"#,
        "$ ",
    );
    status("false", "array=1");
    status("set -e", "array=0");
    status("false && true", "array=1");
    shell.line("cd /");
    seen.until_in(
        &shell,
        &Directory::Wsl {
            distro: WSL_DISTRO.to_owned(),
            path: "/".to_owned(),
        },
    );
    assert_eq!(shell.pane.state(), PaneState::Running);
}
