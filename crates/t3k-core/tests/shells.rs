//! Panes running the shells installed on this machine.

#![forbid(unsafe_code)]

mod common;

use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use common::*;
use t3k_core::directory::{self, Directory, DirectoryReport, Reported};
use t3k_core::foreground::{Remoteness, wsl_at_prompt, wsl_probe, wsl_remote};
use t3k_core::integration::{self, Identity};
use t3k_core::quote::{Target, paste_paths};
use t3k_core::{PaneConfig, PaneSize, PaneState, ShellCommand, StartDirectory};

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

/// A program that takes Ctrl+C as a key, so that it sees the byte itself, does
/// not read for a while and then takes keys until that one, as many at a time as
/// there are. Not a program that is ended by the signal: a test may be run by a
/// process that has Ctrl+C ignored, which its children inherit.
fn slow_reader() -> ShellCommand {
    let keys = "
using System;
using System.Runtime.InteropServices;
public static class Keys {
    [StructLayout(LayoutKind.Explicit, Size = 20)]
    public struct Record {
        [FieldOffset(0)] public ushort Type;
        [FieldOffset(4)] public int Down;
        [FieldOffset(14)] public char Ch;
    }
    [DllImport(\"kernel32.dll\")]
    static extern IntPtr GetStdHandle(int which);
    [DllImport(\"kernel32.dll\", EntryPoint = \"ReadConsoleInputW\")]
    static extern bool Read(IntPtr input, [Out] Record[] records, int length, out int read);
    public static long UntilInterrupt() {
        var input = GetStdHandle(-10);
        var records = new Record[4096];
        long keys = 0;
        int read;
        while (Read(input, records, records.Length, out read))
            for (int i = 0; i < read; i++) {
                if (records[i].Type != 1 || records[i].Down == 0) continue;
                if (records[i].Ch == 3) return keys;
                keys++;
            }
        return -1;
    }
}";
    let script = format!(
        "$ErrorActionPreference = 'Stop'; Add-Type -TypeDefinition '{keys}'; \
         [Console]::TreatControlCAsInput = $true; 'READY'; \
         Start-Sleep -Milliseconds 1500; \"INTERRUPT after $([Keys]::UntilInterrupt())\""
    );
    let mut command = powershell();
    command.args = ["-NoLogo", "-NoProfile", "-Command", &script]
        .map(str::to_owned)
        .to_vec();
    command
}

/// Ctrl+C must not wait behind the rest of a large paste.
#[test]
fn ctrl_c_gets_past_a_large_paste_to_a_slow_reader() {
    // Three bytes to a key, so that what the terminal has taken already is read
    // sooner.
    let paste = "\u{20ac}".repeat(5_000_000).into_bytes();
    let keys = paste.len() / 3;
    let shell = Shell::start(slow_reader());
    shell.until_row("READY");
    let pasted = Instant::now();
    shell.pane.write_paste(paste).expect("paste");
    // Long enough for a part of it to be on its way.
    std::thread::sleep(Duration::from_millis(100));
    shell.pane.write_input(b"\x03").expect("input");

    let mut report = None;
    let mut read = None;
    shell.until("the report and the interrupt", |shell| {
        report = report.take().or_else(|| shell.pane.take_signals().error);
        read = read.or_else(|| {
            shell
                .screen()
                .iter()
                .find_map(|row| row.strip_prefix("INTERRUPT after ")?.parse::<usize>().ok())
        });
        report.is_some() && read.is_some()
    });
    let (report, read) = (report.expect("a report"), read.expect("a count"));
    println!(
        "{report}; {read} keys before it, after {:?}",
        pasted.elapsed()
    );
    assert!(report.starts_with("paste interrupted: "), "{report}");
    assert!(report.ends_with(" of 14.3 MB were sent"), "{report}");
    assert!(read < keys / 2, "{read} of {keys}");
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
        config.start_directory = StartDirectory::required(dir.clone());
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
    config.start_directory =
        StartDirectory::required(PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("nowhere"));
    let shell = Shell::start_with(config);
    let reason = dead_reason(&shell);
    assert!(reason.contains("nowhere does not exist"), "{reason}");
    assert_eq!(shell.pane.child_pid(), None);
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
    token: "",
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
    integrated_as(command, enabled, &IDENTITY, inherited)
}

/// [`integrated_from`] for the pane `identity`.
fn integrated_as(
    command: &ShellCommand,
    enabled: bool,
    identity: &Identity<'_>,
    inherited: &dyn Fn(&str) -> Option<String>,
) -> PaneConfig {
    let folder = || Some(zsh_folder());
    let launch = integration::launch(command, enabled, identity, inherited, &folder);
    let mut config = PaneConfig::new(launch.shell);
    config.env = launch.env;
    config
}

/// The folder that the application names to zsh, with a space and a Polish
/// letter in its path. Written once, so that tests do not change the file
/// under one another.
fn zsh_folder() -> String {
    static FOLDER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let folder = test_directory("zsh hook ż");
            std::fs::write(
                folder.join(integration::ZSH_STARTUP_FILE),
                integration::ZSH_STARTUP,
            )
            .expect("the start-up file is written");
            folder.display().to_string()
        })
        .clone()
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

/// The PowerShell `program` with [`OWN_PROMPT`], with the hook or without.
fn powershell_with_prompt(
    program: &std::path::Path,
    hooked: bool,
    start: &std::path::Path,
) -> PaneConfig {
    let command = ShellCommand::new(program, ["-NoLogo", "-NoProfile"]);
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
    config.start_directory = StartDirectory::required(start);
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
    looks_and_answers_as_without_the_hook(&powershell().program, "hook-ps-session");
}

#[test]
fn pwsh_with_the_hook_looks_and_answers_as_without_it() {
    if let Some(program) = pwsh_program() {
        looks_and_answers_as_without_the_hook(&program, "hook-pwsh-session");
    }
}

fn looks_and_answers_as_without_the_hook(program: &std::path::Path, name: &str) {
    let start = test_directory(name);
    let target = test_directory(&format!(r"{name}\project-a zażółć"));
    let hooked = Shell::start_with(powershell_with_prompt(program, true, &start));
    let mut seen = Seen::default();
    seen.until_in(&hooked, &windows_directory(&start));
    // The mark that PSReadLine is waiting for a line.
    seen.until_mark(&hooked, "B");
    let with_hook = powershell_session(&hooked, &target);
    seen.until_in(&hooked, &windows_directory(&target));

    let plain = Shell::start_with(powershell_with_prompt(program, false, &start));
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
    test_directory(&format!("{name}\\a\u{7f}b"));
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
    reports_with_the_command_line_of_the_application(&powershell().program, "hook-ps-start");
}

#[test]
fn pwsh_reports_with_the_command_line_of_the_application() {
    if let Some(program) = pwsh_program() {
        reports_with_the_command_line_of_the_application(&program, "hook-pwsh-start");
    }
}

fn reports_with_the_command_line_of_the_application(program: &std::path::Path, name: &str) {
    let start = test_directory(&format!(r"{name}\project-a zażółć"));
    let command = ShellCommand::new(program, ["-NoLogo", "-NoProfile"]);
    let mut config = integrated(&command, true);
    config.start_directory = StartDirectory::required(start.clone());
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
        config.start_directory = StartDirectory::required(start.clone());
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
        config.start_directory = StartDirectory::required(start.clone());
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
    config.start_directory = StartDirectory::required(start);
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
        "echo zdot=${ZDOTDIR-unset},${T3K_ZDOTDIR-unset}".to_owned(),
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
    for wanted in [
        "t3kmark-hello",
        "ids=p12,4321-1dc0ffee",
        "zdot=unset,unset",
        "code=1",
    ] {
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

/// A name with a space and Polish letters.
const FOLDER: &str = "project-a zażółć";

fn windows_powershell(line: &str) -> ShellCommand {
    let program = powershell().program;
    ShellCommand::new(program, ["-NoLogo", "-NoProfile", "-Command", line])
}

/// A directory under the cargo target directory that is removed again. Made
/// before the shells that start in it, so that they are gone first.
struct Removed(PathBuf);

impl Removed {
    fn new(name: &str) -> Self {
        Self(test_directory(name))
    }
}

impl Drop for Removed {
    fn drop(&mut self) {
        if let Err(err) = std::fs::remove_dir_all(&self.0) {
            eprintln!("cannot remove {}: {err}", self.0.display());
        }
    }
}

/// A shell that prints the directory it starts in and ends.
fn powershell_pwd() -> ShellCommand {
    windows_powershell("(Get-Location).ProviderPath")
}

fn cmd_pwd() -> ShellCommand {
    ShellCommand::new(cmd().program, ["/d", "/c", "cd"])
}

/// `wsl.exe` with the distribution named or not.
fn wsl_pwd(named: bool) -> ShellCommand {
    let mut args = vec!["--exec", "/bin/pwd"];
    if named {
        args.splice(0..0, ["-d", WSL_DISTRO]);
    }
    ShellCommand::new(wsl().program, args)
}

/// Runs `command` to its end. Returns what it showed, the lines joined as they
/// were before wrapping, and the notice of the pane.
fn output_in(command: ShellCommand, start: StartDirectory) -> (String, Option<String>) {
    let mut config = PaneConfig::new(command);
    config.start_directory = start;
    let shell = Shell::start_with(config);
    assert_eq!(
        shell.finished(),
        PaneState::Exited(Some(0)),
        "{:?}",
        shell.screen()
    );
    let shown = shell.all_rows().concat();
    let signals = shell.pane.take_signals();
    assert_eq!(signals.error, None);
    (shown, signals.notice)
}

fn assert_starts_in(command: ShellCommand, start: StartDirectory, wanted: &str) {
    let (shown, notice) = output_in(command, start.clone());
    assert!(shown.ends_with(wanted), "{start:?}: {shown:?}");
    assert_eq!(notice, None, "{start:?}");
}

/// The shell runs in the directory of the tests and says `problem`.
fn assert_falls_back(command: ShellCommand, directory: Directory, wanted: &str, problem: &str) {
    let (shown, notice) = output_in(command, StartDirectory::Preferred(directory));
    assert!(shown.ends_with(wanted), "{problem}: {shown:?}");
    assert_eq!(
        notice,
        Some(format!("{problem}; started in the default folder"))
    );
}

fn assert_not_started(command: ShellCommand, directory: Directory, problem: &str) {
    let program = command.program.clone();
    let mut config = PaneConfig::new(command);
    config.start_directory = StartDirectory::Required(directory);
    let shell = Shell::start_with(config);
    assert_eq!(
        dead_reason(&shell),
        format!("cannot start {}: {problem}", program.display())
    );
    assert_eq!(shell.pane.child_pid(), None);
}

fn tests_directory() -> String {
    let current = std::env::current_dir().expect("a current directory");
    current.display().to_string()
}

/// `path` on a drive as `wsl.exe` shows it.
fn mounted(path: &str) -> String {
    Directory::Windows(PathBuf::from(path))
        .to_linux(WSL_DISTRO)
        .expect("a drive of Windows")
}

fn inside(path: String) -> Directory {
    Directory::Wsl {
        distro: WSL_DISTRO.to_owned(),
        path,
    }
}

/// A new directory in the distribution, with `names` and a link to the first of
/// them inside, removed when it is dropped.
fn linux_directory(name: &str, names: &[&str]) -> LinuxDirectory {
    let root = LinuxDirectory(format!("/tmp/t3k-{name}-{}", std::process::id()));
    let script = "root=$1; shift; mkdir -p \"$root\" && cd \"$root\" && mkdir -p -- \"$@\" \
                  && ln -s -- \"$1\" link && touch file";
    let status = run_bounded(
        Command::new(wsl().program)
            .args(["-d", WSL_DISTRO, "--exec", "/bin/sh", "-c", script, "sh"])
            .arg(&root.0)
            .args(names),
    );
    assert!(
        status.as_ref().is_ok_and(|status| status.success()),
        "{status:?}"
    );
    root
}

#[test]
fn powershell_and_cmd_start_in_the_folder_asked_for() {
    let root = Removed::new("start-windows");
    let start = test_directory(&format!(r"start-windows\{FOLDER}"));
    assert!(start.starts_with(&root.0));
    let shown = start.display().to_string();
    for command in [powershell_pwd(), cmd_pwd()] {
        assert_starts_in(command.clone(), StartDirectory::required(&start), &shown);
        let preferred = StartDirectory::Preferred(windows_directory(&start));
        assert_starts_in(command, preferred, &shown);
    }
}

#[test]
fn wsl_starts_in_a_windows_folder() {
    if !wsl_available() {
        return;
    }
    let root = Removed::new("start-wsl");
    let start = test_directory(&format!(r"start-wsl\{FOLDER} 100% %41"));
    assert!(start.starts_with(&root.0));
    let wanted = mounted(&start.display().to_string());
    for named in [true, false] {
        assert_starts_in(wsl_pwd(named), StartDirectory::required(&start), &wanted);
    }
    // A separator at the end is left off.
    let mut ended = start.into_os_string();
    ended.push("\\");
    assert_starts_in(wsl_pwd(true), StartDirectory::required(ended), &wanted);
}

#[test]
fn a_missing_folder_is_left_out_or_stops_the_start() {
    let root = Removed::new("start-missing");
    let missing = root.0.join("nowhere");
    let directory = windows_directory(&missing);
    let problem = format!("the folder {} does not exist", missing.display());
    for command in [powershell_pwd(), cmd_pwd()] {
        assert_falls_back(
            command.clone(),
            directory.clone(),
            &tests_directory(),
            &problem,
        );
        assert_not_started(command, directory.clone(), &problem);
    }

    let file = root.0.join("file");
    std::fs::write(&file, "text").expect("file is written");
    let problem = format!("{} is not a folder", file.display());
    assert_not_started(cmd_pwd(), windows_directory(&file), &problem);

    if wsl_available() {
        // `wsl.exe` itself would end with an error.
        let problem = format!("the folder {} does not exist", missing.display());
        let wanted = mounted(&tests_directory());
        assert_falls_back(wsl_pwd(true), directory.clone(), &wanted, &problem);
        assert_not_started(wsl_pwd(true), directory, &problem);
    }
}

#[test]
fn the_folder_is_looked_for_at_the_launch() {
    let root = Removed::new("start-later");
    let start = root.0.join("made later");
    // Left by an earlier run.
    let _ = std::fs::remove_dir(&start);
    let mut config = PaneConfig::new(cmd_pwd());
    config.start_directory = StartDirectory::required(&start);
    let shell = Shell::prepare_with(config);
    assert_eq!(shell.pane.state(), PaneState::Starting);
    std::fs::create_dir(&start).expect("the directory is made");
    shell.pane.launch();
    assert_eq!(shell.finished(), PaneState::Exited(Some(0)));
    let shown = shell.all_rows().concat();
    assert!(shown.ends_with(&start.display().to_string()), "{shown:?}");
}

/// The limit of Windows for a process and for `wsl.exe --cd`: the longest
/// folder is started in, and one unit more is refused before anything starts.
#[test]
fn the_longest_folder_a_shell_starts_in() {
    let root = Removed::new("start-deep");
    let base = root.0.join("x".repeat(100));
    let folder = |units: usize| {
        let used = base.display().to_string().encode_utf16().count() + 1;
        let rest = units.checked_sub(used).expect("a short target directory");
        let path = base.join("y".repeat(rest));
        std::fs::create_dir_all(&path).expect("the directory is made");
        path
    };
    let longest = folder(258);
    let over = folder(259);
    let shown = longest.display().to_string();
    for command in [powershell_pwd(), cmd_pwd()] {
        assert_starts_in(command, StartDirectory::required(&longest), &shown);
    }
    let problem = format!(
        "the folder {} has a path that is too long to start in",
        over.display()
    );
    let directory = windows_directory(&over);
    for command in [powershell_pwd(), cmd_pwd()] {
        assert_falls_back(
            command.clone(),
            directory.clone(),
            &tests_directory(),
            &problem,
        );
        assert_not_started(command, directory.clone(), &problem);
    }
    if wsl_available() {
        let wanted = mounted(&shown);
        assert_starts_in(wsl_pwd(true), StartDirectory::required(&longest), &wanted);
        let wanted = mounted(&tests_directory());
        assert_falls_back(wsl_pwd(true), directory.clone(), &wanted, &problem);
        assert_not_started(wsl_pwd(true), directory, &problem);
    }
}

/// cmd would say that it does not support the path and go on elsewhere.
#[test]
fn cmd_is_not_started_for_a_network_folder() {
    // Refused without being looked at; the server does not exist.
    let network = Directory::Windows(PathBuf::from(r"\\t3k-no-such-server\share"));
    let problem = "Command Prompt cannot start in a network folder";
    assert_not_started(cmd_pwd(), network.clone(), problem);
    assert_falls_back(cmd_pwd(), network, &tests_directory(), problem);
}

/// Names with white space beyond ASCII, which `wsl.exe` must take whole.
const SPACED: [&str; 6] = [
    "a\u{a0}-e\u{a0}x",
    "a\u{3000}-e\u{3000}x",
    "a\u{2003}-e\u{2003}x",
    "a\u{1680}-e\u{1680}x",
    "a\u{2028}-e\u{2028}x",
    "end\u{3000}",
];

#[test]
fn wsl_takes_white_space_beyond_ascii_whole() {
    if !wsl_available() {
        return;
    }
    let root = linux_directory("start-spaced", &SPACED);
    let windows = Removed::new("start-spaced");
    let list = ShellCommand::new(wsl().program, ["-d", WSL_DISTRO, "--exec", "/bin/ls"]);
    for (number, name) in SPACED.iter().enumerate() {
        // Listed by the shell, since not every name can be read off the screen.
        let mark = format!("mark-{number}");
        let folder = windows.0.join(name);
        std::fs::create_dir_all(&folder).expect("the directory is made");
        std::fs::write(folder.join(&mark), "").expect("file is written");
        assert_starts_in(list.clone(), StartDirectory::required(&folder), &mark);

        let linux = format!("{}/{name}", root.0);
        let touched = run_bounded(
            Command::new(wsl().program)
                .args(["-d", WSL_DISTRO, "--exec", "/bin/touch", "--"])
                .arg(format!("{linux}/{mark}")),
        );
        assert!(
            touched.as_ref().is_ok_and(|status| status.success()),
            "{touched:?}"
        );
        let start = StartDirectory::Required(inside(linux));
        assert_starts_in(list.clone(), start, &mark);
    }
}

#[test]
fn shells_and_folders_inside_wsl() {
    if !wsl_available() {
        return;
    }
    let names = [FOLDER, "100% %41 %TEMP%", "a'b $HOME;(x)&"];
    let root = linux_directory("start", &names);
    for name in names {
        let path = format!("{}/{name}", root.0);
        for named in [true, false] {
            let start = StartDirectory::Required(inside(path.clone()));
            assert_starts_in(wsl_pwd(named), start, &path);
        }
    }

    // Windows cannot follow a Linux link, `wsl.exe` can.
    let link = inside(format!("{}/link", root.0));
    let wanted = format!("{}/{FOLDER}", root.0);
    let resolving = ShellCommand::new(wsl().program, ["--exec", "/bin/pwd", "-P"]);
    assert_starts_in(resolving, StartDirectory::Required(link), &wanted);

    let network = format!(
        r"\\wsl.localhost\{WSL_DISTRO}{}\{FOLDER}",
        root.0.replace('/', "\\")
    );
    let start = StartDirectory::Required(inside(format!("{}/{FOLDER}", root.0)));
    assert_starts_in(powershell_pwd(), start, &network);

    let problem = "Command Prompt cannot start in a folder inside WSL";
    let there = inside(format!("{}/{FOLDER}", root.0));
    assert_falls_back(cmd_pwd(), there.clone(), &tests_directory(), problem);
    assert_not_started(cmd_pwd(), there, problem);

    for (path, problem) in [
        ("gone", "does not exist"),
        ("gone/deeper", "does not exist"),
        ("file", "is not a folder"),
    ] {
        let there = inside(format!("{}/{path}", root.0));
        let shown = there.display();
        let problem = if problem == "does not exist" {
            format!("the folder {shown} {problem}")
        } else {
            format!("{shown} {problem}")
        };
        let wanted = mounted(&tests_directory());
        assert_falls_back(wsl_pwd(true), there.clone(), &wanted, &problem);
        assert_not_started(wsl_pwd(true), there, &problem);
    }
}

/// A folder written as inside WSL reaches the distribution that `wsl.exe`
/// starts, in place of the directory of the command.
#[test]
fn wsl_starts_in_a_folder_written_as_inside_wsl() {
    if !wsl_available() {
        return;
    }
    let name = "a b\u{3000}c 100% 'x'";
    let root = linux_directory("start-linux", &[name]);
    let path = format!("{}/{name}", root.0);
    // The default distribution, and one named with another directory.
    let listing = |args: &[&str]| ShellCommand::new(wsl().program, args.iter().copied());
    let named = listing(&["-d", WSL_DISTRO, "--cd", "/usr", "--exec", "/bin/pwd"]);
    assert_starts_in(named, StartDirectory::Linux(path.clone()), &path);
    assert_starts_in(wsl_pwd(true), StartDirectory::Linux("/".to_owned()), "/");
    let at_home = ["-d", WSL_DISTRO, "--exec", "/bin/sh", "-c"];
    let mut args = at_home.to_vec();
    args.push("test \"$PWD\" = \"$HOME\" && echo at-home");
    assert_starts_in(
        listing(&args),
        StartDirectory::Linux("~".to_owned()),
        "at-home",
    );

    // A folder that is only followed is not asked for: `wsl.exe` says itself
    // that it is not there, and the shell is in `/`.
    let gone = StartDirectory::PreferredLinux(format!("{}/gone", root.0));
    let (shown, notice) = output_in(wsl_pwd(true), gone);
    assert!(shown.ends_with('/'), "{shown:?}");
    assert!(shown.contains("/gone"), "{shown:?}");
    assert_eq!(notice, None);
}

/// A required folder written as inside WSL that is there is asked for by
/// whatever name it has, and the shell starts in it.
#[test]
fn a_required_folder_inside_wsl_is_found_by_any_name() {
    if !wsl_available() {
        return;
    }
    let names = [
        "project a's",
        "$HOME;(x)&|<>^",
        "-n",
        "100% %TEMP% *",
        "zażółć\u{a0}\u{3000}ü",
    ];
    let root = linux_directory("required", &names);
    for name in names {
        let path = format!("{}/{name}", root.0);
        assert_starts_in(wsl_pwd(true), StartDirectory::Linux(path.clone()), &path);
    }
    // A link to a folder is one, and so is the same with a `/` at its end.
    let link = format!("{}/link", root.0);
    let wanted = format!("{}/{}", root.0, names[0]);
    let resolving = ShellCommand::new(wsl().program, ["--exec", "/bin/pwd", "-P"]);
    assert_starts_in(
        resolving.clone(),
        StartDirectory::Linux(link.clone()),
        &wanted,
    );
    assert_starts_in(
        resolving,
        StartDirectory::Linux(format!("{link}/")),
        &wanted,
    );
}

/// A required folder written as inside WSL that cannot be started in stops the
/// start, and what was typed for the shell reaches none.
#[test]
fn a_missing_folder_inside_wsl_stops_the_start() {
    if !wsl_available() {
        return;
    }
    let root = linux_directory("refused", &["there"]);
    // A folder nobody but root may enter, and a link that leads nowhere.
    let script = "mkdir -m 000 \"$1/locked\" && ln -s -- gone \"$1/dangling\"";
    let made = run_bounded(
        Command::new(wsl().program)
            .args(["-d", WSL_DISTRO, "--exec", "/bin/sh", "-c", script, "sh"])
            .arg(&root.0),
    );
    assert!(
        made.as_ref().is_ok_and(|status| status.success()),
        "{made:?}"
    );
    let is_root = run_bounded(
        Command::new(wsl().program)
            .args(["-d", WSL_DISTRO, "--exec", "test", "-x"])
            .arg(format!("{}/locked", root.0)),
    )
    .is_ok_and(|status| status.success());

    let reading = || ShellCommand::new(wsl().program, ["-d", WSL_DISTRO, "--exec", "/bin/sh"]);
    let refused = |command: ShellCommand, folder: &str| {
        let mut config = PaneConfig::new(command);
        config.start_directory = StartDirectory::Linux(folder.to_owned());
        let shell = Shell::prepare_with(config);
        shell
            .pane
            .write_input(b"echo ran-anyway\r")
            .expect("the line is queued");
        shell.pane.launch();
        let reason = dead_reason(&shell);
        assert_eq!(shell.pane.child_pid(), None, "{folder}");
        assert!(
            !shell.all_rows().concat().contains("ran-anyway"),
            "{folder}: {:?}",
            shell.screen()
        );
        let program = wsl().program;
        let prefix = format!("cannot start {}: ", program.display());
        reason
            .strip_prefix(&prefix)
            .unwrap_or_else(|| panic!("{reason}"))
            .to_owned()
    };
    let path = |name: &str| format!("{}/{name}", root.0);
    let unreached =
        |folder: &str| format!("the folder {folder} does not exist or cannot be reached");
    for name in ["gone", "gone/deeper", "file/deeper", "dangling", "th*"] {
        let folder = path(name);
        assert_eq!(refused(reading(), &folder), unreached(&folder));
    }
    let file = path("file");
    assert_eq!(refused(reading(), &file), format!("{file} is not a folder"));
    if !is_root {
        let locked = path("locked");
        assert_eq!(
            refused(reading(), &locked),
            format!("the folder {locked} cannot be entered")
        );
        // `test` cannot tell what is behind a folder it may not search.
        for folder in [path("locked/inside"), "/root/project-a".to_owned()] {
            assert_eq!(refused(reading(), &folder), unreached(&folder));
        }
    }

    // Who cannot be asked is not taken to have the folder.
    let there = path("there");
    for args in [
        ["-d", "t3k-no-such-distribution"],
        ["-u", "t3k-no-such-user"],
    ] {
        let problem = refused(ShellCommand::new(wsl().program, args), &there);
        let prefix = format!("the folder {there} cannot be checked: ");
        assert!(problem.len() > prefix.len(), "{problem}");
        assert!(problem.starts_with(&prefix), "{problem}");
        eprintln!("{args:?}: {problem}");
    }
}

/// A required folder given as one of a distribution by name is asked for there
/// too, where Windows cannot tell that `wsl.exe` will enter it.
#[test]
fn a_folder_of_a_distribution_that_windows_cannot_judge_stops_the_start() {
    if !wsl_available() {
        return;
    }
    let root = linux_directory("judged", &["there"]);
    // A link that leads nowhere, and a folder of the default user alone.
    let script = "ln -s -- gone \"$1/dangling\" && mkdir -m 700 \"$1/private\"";
    let made = run_bounded(
        Command::new(wsl().program)
            .args(["-d", WSL_DISTRO, "--exec", "/bin/sh", "-c", script, "sh"])
            .arg(&root.0),
    );
    assert!(
        made.as_ref().is_ok_and(|status| status.success()),
        "{made:?}"
    );

    let refused = |args: &[&str], name: &str, problem: &str| {
        let command = ShellCommand::new(wsl().program, args.iter().copied());
        let directory = inside(format!("{}/{name}", root.0));
        let shown = directory.display();
        let mut config = PaneConfig::new(command);
        config.start_directory = StartDirectory::Required(directory);
        let shell = Shell::prepare_with(config);
        shell
            .pane
            .write_input(b"echo ran-anyway\r")
            .expect("the line is queued");
        shell.pane.launch();
        assert_eq!(
            dead_reason(&shell),
            format!(
                "cannot start {}: the folder {shown} {problem}",
                wsl().program.display()
            )
        );
        assert_eq!(shell.pane.child_pid(), None, "{name}");
        assert!(!shell.all_rows().concat().contains("ran-anyway"), "{name}");
    };
    refused(
        &["--exec", "/bin/sh"],
        "dangling",
        "does not exist or cannot be reached",
    );
    refused(
        &["-u", "nobody", "--exec", "/bin/sh"],
        "private",
        "cannot be entered",
    );
    // Preferred, it is left to `wsl.exe` as before.
    let dangling = StartDirectory::PreferredLinux(format!("{}/dangling", root.0));
    let (shown, notice) = output_in(wsl_pwd(true), dangling);
    assert!(shown.ends_with('/'), "{shown:?}");
    assert_eq!(notice, None);
    let followed = StartDirectory::Preferred(inside(format!("{}/dangling", root.0)));
    let (shown, _) = output_in(wsl_pwd(true), followed);
    assert!(shown.ends_with('/'), "{shown:?}");
}

/// The hook of the integration works in a shell that `--cd` and `-d` took to
/// its directory.
#[test]
fn wsl_reports_the_folder_it_was_started_in() {
    if !wsl_available() {
        return;
    }
    let root = linux_directory("start-hook", &[FOLDER]);
    let path = format!("{}/{FOLDER}", root.0);
    // Replaced below; no directory of Windows is used.
    let mut config = hooked_bash(true, std::path::Path::new(env!("CARGO_TARGET_TMPDIR")));
    // Without the distribution, so that it has to be added.
    config.shell.args.drain(..2);
    config.start_directory = StartDirectory::Required(inside(path.clone()));
    let shell = Shell::start_with(config);
    let mut seen = Seen::default();
    seen.until_in(&shell, &inside(path));
    seen.until_mark(&shell, "A");
    assert_eq!(shell.pane.take_signals().notice, None);
}

/// Folders with what a command line or a report could take for something else.
const HARD_FOLDERS: &[&str] = &[
    "with space",
    "100%",
    "%TEMP%",
    "it's",
    "\u{2018}q\u{2019}",
    "a[1]",
    "$(x)",
    "a`b",
    "a;b",
    "zażółć",
    "\u{201c}$(x)\u{201d}",
    "R&D",
    "-dash",
];

/// Goes to `path` by typing the form that a dropped path is given.
fn set_location(shell: &Shell, path: &std::path::Path) {
    let quoted =
        paste_paths(&[path.to_owned()], &Target::PowerShell).expect("the path can be pasted");
    shell.line(&format!("Set-Location -LiteralPath {quoted}"));
}

fn reports_every_folder(program: &std::path::Path, name: &str) {
    let start = test_directory(name);
    let shell = Shell::start_with(powershell_with_prompt(program, true, &start));
    let mut seen = Seen::default();
    seen.until_in(&shell, &windows_directory(&start));
    for folder in HARD_FOLDERS {
        let folder = test_directory(&format!(r"{name}\{folder}"));
        set_location(&shell, &folder);
        seen.until_in(&shell, &windows_directory(&folder));
    }
    let drive = std::path::PathBuf::from(r"C:\");
    set_location(&shell, &drive);
    seen.until_in(&shell, &windows_directory(&drive));

    // In a provider that has no folders the last folder stands.
    for provider in [r"HKLM:\", "Env:", "Variable:"] {
        shell.line(&format!("Set-Location {provider}"));
        shell.line(&format!("'at-' + 'provider' + ' {provider}'"));
        shell.until_row(&format!("at-provider {provider}"));
        seen.until_mark(&shell, "B");
        assert_eq!(
            seen.directory,
            Some(Reported::Known(windows_directory(&drive))),
            "{provider}"
        );
    }

    // A network folder is not one that is followed. A path of a server is read
    // by the provider of the current location, so it is left first.
    set_location(&shell, &start);
    seen.until_in(&shell, &windows_directory(&start));
    if std::fs::metadata(r"\\localhost\C$").is_ok() {
        shell.line(r"Set-Location '\\localhost\C$'");
        seen.until(&shell, "a network folder", |seen| {
            seen.directory == Some(Reported::Elsewhere)
        });
        set_location(&shell, &start);
        seen.until_in(&shell, &windows_directory(&start));
    } else {
        eprintln!("SKIPPED: the administrative share of this computer cannot be opened");
    }

    // A prompt that is set later takes the place of the one that reports.
    shell.line("function global:prompt { 'later> ' }");
    shell.until("the later prompt", |shell| shell.has_row("later>"));
}

#[test]
fn powershell_reports_every_folder() {
    reports_every_folder(&powershell().program, "folders-ps");
}

#[test]
fn pwsh_reports_every_folder() {
    if let Some(program) = pwsh_program() {
        reports_every_folder(&program, "folders-pwsh");
    }
}

/// The reports do not go through what PowerShell 7 strips when colours are off.
#[test]
fn pwsh_reports_with_colours_off() {
    let Some(program) = pwsh_program() else {
        return;
    };
    let start = test_directory("colours-off-pwsh");
    let command = ShellCommand::new(program, ["-NoLogo", "-NoProfile"]);
    let mut config = integrated(&command, true);
    config.env.push(("NO_COLOR".to_owned(), "1".to_owned()));
    config.start_directory = StartDirectory::required(start.clone());
    let shell = Shell::start_with(config);
    let mut seen = Seen::default();
    seen.until_in(&shell, &windows_directory(&start));
    seen.until_mark(&shell, "B");
}

/// The variables of the pane, its working folder and its size have to reach the
/// program behind the app execution alias of a packaged `pwsh` too.
#[test]
fn pwsh_starts_where_it_is_told_with_the_variables_of_the_pane() {
    let Some(program) = pwsh_program() else {
        return;
    };
    let root = Removed::new("start-pwsh");
    let start = test_directory(&format!(r"start-pwsh\{FOLDER}"));
    let other = test_directory(r"start-pwsh\other");
    assert!(start.starts_with(&root.0));
    let line = "(Get-Location).ProviderPath; $env:T3K_PANE; [Console]::WindowWidth";
    let wanted = format!("{}p12120", start.display());
    let other = other.to_str().expect("Unicode");
    // A folder of its own in the arguments gives way to the one asked for.
    for extra in [&[][..], &["-WorkingDirectory", other], &["-wd", other]] {
        let mut args = vec!["-NoLogo", "-NoProfile"];
        args.extend(extra);
        args.extend(["-Command", line]);
        let command = ShellCommand::new(&program, args);
        let mut config = integrated(&command, true);
        config.start_directory = StartDirectory::required(start.clone());
        let shell = Shell::start_with(config);
        assert_eq!(shell.finished(), PaneState::Exited(Some(0)), "{extra:?}");
        assert_eq!(shell.all_rows().concat(), wanted, "{extra:?}");
    }
    // Without a folder of the pane the one in the arguments is used.
    let command = ShellCommand::new(&program, ["-NoProfile", "-wd", other, "-Command", line]);
    let shell = Shell::start_with(integrated(&command, true));
    assert_eq!(shell.finished(), PaneState::Exited(Some(0)));
    assert!(shell.all_rows().concat().starts_with(other));

    assert_not_started(
        ShellCommand::new(&program, ["-NoLogo"]),
        windows_directory(&start.join("nowhere")),
        &format!(
            "the folder {} does not exist",
            start.join("nowhere").display()
        ),
    );
}

/// The process of the pane is `pwsh` itself, with no launcher before it, and a
/// program that it starts is its child.
#[test]
fn pwsh_is_the_program_of_its_pane() {
    let Some(command) = pwsh() else {
        return;
    };
    let shell = Shell::start(command);
    shell.until_prompt('>');
    let pane = shell.pane.child_pid().expect("the shell runs");
    shell.line("'self=' + $PID");
    shell.until_row(&format!("self={pane}"));
    shell.line("'name=' + (Get-Process -Id $PID).ProcessName");
    shell.until_row("name=pwsh");
    // A program that ends by itself after some seconds and shows nothing.
    shell.line(
        "$c = Start-Process cmd -ArgumentList '/d','/c','ping -n 20 127.0.0.1 >nul' -PassThru -NoNewWindow; \
         'parent=' + (Get-CimInstance Win32_Process -Filter \"ProcessId=$($c.Id)\").ParentProcessId",
    );
    shell.until_row(&format!("parent={pane}"));
}

/// Whether the distribution starts and has zsh. Prints why a test is skipped if
/// not.
fn zsh_available() -> bool {
    if !wsl_available() {
        return false;
    }
    let mut probe = Command::new(wsl().program);
    let found = run_bounded(probe.args(["-d", WSL_DISTRO, "--exec", "zsh", "-f", "-c", "exit"]));
    match found {
        Ok(status) if status.success() => true,
        other => {
            eprintln!("SKIPPED: zsh is unavailable in {WSL_DISTRO}: {other:?}");
            false
        }
    }
}

/// Runs `script` with `sh` in the distribution, with `args` and `input`, for
/// 60 s at most, and returns the little it prints.
fn in_linux(script: &str, args: &[&str], input: &str) -> String {
    let mut child = Command::new(wsl().program)
        .args(["-d", WSL_DISTRO, "--exec", "/bin/sh", "-c", script, "sh"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("wsl.exe starts");
    let mut stdin = child.stdin.take().expect("an input");
    stdin.write_all(input.as_bytes()).expect("written");
    drop(stdin);
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().expect("waited for") {
            assert!(status.success(), "{script} {args:?}: {status}");
            break;
        }
        if start.elapsed() > Duration::from_secs(60) {
            // Our own process, nothing else.
            let _ = child.kill();
            let _ = child.wait();
            panic!("{script} {args:?} did not answer in 60 s");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut printed = String::new();
    let mut stdout = child.stdout.take().expect("an output");
    stdout.read_to_string(&mut printed).expect("read");
    printed
}

/// A home of its own for zsh, in a folder made by `mktemp` and removed again,
/// so that nothing of the user is read or written.
struct ZshHome(LinuxDirectory);

impl ZshHome {
    fn new(files: &[(&str, &str)]) -> Self {
        let made = in_linux("mktemp -d /tmp/t3k-zsh-XXXXXXXXXX", &[], "");
        let path = made.trim_end_matches('\n');
        // Only what may be removed again is taken.
        let random = path.strip_prefix("/tmp/t3k-zsh-").unwrap_or_default();
        assert!(
            random.len() == 10 && random.bytes().all(|b| b.is_ascii_alphanumeric()),
            "{made:?}"
        );
        let home = Self(LinuxDirectory(path.to_owned()));
        for (name, content) in files {
            let file = format!("{path}/{name}");
            in_linux(
                "mkdir -p \"${1%/*}\" && cat > \"$1\"",
                &[file.as_str()],
                content,
            );
        }
        home
    }

    fn path(&self) -> &str {
        &self.0.0
    }

    /// zsh with this home and `switches`, with what the application adds when
    /// it starts `asked`.
    fn zsh(
        &self,
        asked: &[&str],
        switches: &[&str],
        enabled: bool,
        identity: &Identity<'_>,
    ) -> PaneConfig {
        let asked = ShellCommand::new(wsl().program, asked.iter().copied());
        let inherited = |name: &str| std::env::var(name).ok();
        let added = integrated_as(&asked, enabled, identity, &inherited);
        assert_eq!(added.shell, asked);
        let home = format!("HOME={}", self.path());
        let mut args = vec!["-d", WSL_DISTRO, "--exec", "/usr/bin/env", &home, "zsh"];
        args.extend(switches);
        let mut config = PaneConfig::new(ShellCommand::new(wsl().program, args));
        config.env = added.env;
        config
    }

    fn inside(&self, name: &str) -> Directory {
        inside(format!("{}/{name}", self.path()))
    }
}

/// What a pane that is told to run zsh is started with.
const ASKS_ZSH: [&str; 4] = ["-d", WSL_DISTRO, "-e", "zsh"];
/// The default shell of a distribution, which may be a zsh that logs in.
const ASKS_DEFAULT: [&str; 2] = ["-d", WSL_DISTRO];

/// The last report once nothing more arrives, for a shell at its prompt.
fn settled(shell: &Shell, seen: &mut Seen) -> Option<Reported> {
    std::thread::sleep(Duration::from_millis(700));
    seen.until(shell, "anything", |_| true);
    seen.directory.clone()
}

/// A prompt that shows the status, a hook of the user, and one that reports the
/// folder as a framework does, with the name of the computer.
const ZSHRC: &str = r#"PROMPT='[%?] ready> '
autoload -Uz add-zsh-hook
framework() { print -n "\e]7;file://$HOST$PWD\a" }
add-zsh-hook precmd framework
late() { print -r -- "late=$? $pipestatus" }
false
"#;

fn zsh_session(shell: &Shell) -> Vec<String> {
    const PROMPT: &str = "] ready> ";
    shell.until("the first prompt", |shell| {
        shell.screen().iter().any(|row| row.ends_with("ready>"))
    });
    for line in [
        "echo t3kmark-hello".to_owned(),
        "echo ids=$T3K_PANE,$T3K_INSTANCE".to_owned(),
        "echo zdot=${ZDOTDIR-unset},${T3K_ZDOTDIR-unset}".to_owned(),
        // From here a hook of the user runs after those of the terminal.
        "add-zsh-hook precmd late".to_owned(),
        "false".to_owned(),
        "(exit 7)".to_owned(),
        "false | true".to_owned(),
        "add-zsh-hook -d precmd late".to_owned(),
        // Named through `$HOME`, so that both shells show the same.
        "mkdir -p $HOME/'project-a zażółć' $HOME/'100% %41' $HOME/'a'\\''b $HOME;(x)&' \
         $HOME/$'a\\nb'"
            .to_owned(),
        "cd $HOME/$'a\\nb'".to_owned(),
        "echo inside".to_owned(),
    ] {
        run_line(shell, &line, PROMPT);
    }
    shell.all_rows()
}

#[test]
fn wsl_reports_where_zsh_is() {
    if !zsh_available() {
        return;
    }
    let start = test_directory("hook-zsh");
    let start_inside = windows_directory(&start)
        .to_linux(WSL_DISTRO)
        .expect("a drive of Windows");
    let run = |home: &ZshHome, enabled| {
        let mut config = home.zsh(&ASKS_ZSH, &["-i"], enabled, &IDENTITY);
        config.start_directory = StartDirectory::required(&start);
        Shell::start_with(config)
    };
    // A home for each, so that both shells find the same there.
    let homes = [(); 2].map(|()| ZshHome::new(&[(".zshrc", ZSHRC)]));
    let [home, other] = &homes;

    let hooked = run(home, true);
    let mut seen = Seen::default();
    let first = inside(start_inside);
    seen.until_in(&hooked, &first);
    seen.until_mark(&hooked, "A");
    // At the first prompt too the hook comes after that of the framework.
    assert_eq!(settled(&hooked, &mut seen), Some(Reported::Known(first)));

    let with_hook = zsh_session(&hooked);
    let plain = run(other, false);
    let without = zsh_session(&plain);
    assert_eq!(plain.pane.take_signals().prompt_mark, None);
    assert_eq!(with_hook, without);
    for wanted in [
        "t3kmark-hello",
        "ids=p12,4321-1dc0ffee",
        "zdot=unset,unset",
        "late=1 1",
        "late=7 7",
        "late=0 1 0",
        "[1] ready> echo t3kmark-hello",
        "inside",
    ] {
        assert!(with_hook.iter().any(|row| row == wanted), "{with_hook:#?}");
    }

    // The session ended in the directory whose name holds a newline.
    seen.until_elsewhere(&hooked, &DirectoryReport::Url(Vec::new()));

    for (typed, name) in [
        ("project-a zażółć", "project-a zażółć"),
        ("100% %41", "100% %41"),
        ("a'\\''b $HOME;(x)&", "a'b $HOME;(x)&"),
    ] {
        hooked.line(&format!("cd '{}/{typed}'", home.path()));
        seen.until_in(&hooked, &home.inside(name));
        assert_eq!(
            settled(&hooked, &mut seen),
            Some(Reported::Known(home.inside(name)))
        );
    }
    hooked.line("sleep 3; echo slept");
    seen.until_mark(&hooked, "C");
    hooked.until_row("slept");
    seen.until_mark(&hooked, "A");
    hooked.line("cd /");
    seen.until_in(&hooked, &inside("/".to_owned()));
}

/// With what the default shell of a distribution gets, a zsh that logs in reads
/// every start-up file of the user from where the user has them.
#[test]
fn wsl_zsh_that_logs_in_reads_the_files_of_the_user() {
    if !zsh_available() {
        return;
    }
    let home = ZshHome::new(&[
        (".zshenv", "ZDOTDIR=$HOME/dot\nread_env=env\n"),
        (".zshrc", "print not-to-be-read\n"),
        ("dot/.zprofile", "read_profile=profile\n"),
        ("dot/.zshrc", "read_rc=rc\nPROMPT='ready> '\n"),
        ("dot/.zlogin", "read_login=login\n"),
    ]);
    let mut config = home.zsh(&ASKS_DEFAULT, &["-l"], true, &IDENTITY);
    let start = test_directory("hook-zsh-login");
    config.start_directory = StartDirectory::required(&start);
    let shell = Shell::start_with(config);
    let mut seen = Seen::default();
    seen.until_mark(&shell, "A");
    shell.until("the prompt", |shell| shell.has_row("ready>"));
    run_line(
        &shell,
        "echo read=$read_env,$read_profile,$read_rc,$read_login",
        "ready> ",
    );
    run_line(&shell, "echo dot=$ZDOTDIR,${T3K_ZDOTDIR-unset}", "ready> ");
    let rows = shell.all_rows();
    for wanted in [
        "read=env,profile,rc,login".to_owned(),
        format!("dot={}/dot,unset", home.path()),
    ] {
        assert!(rows.contains(&wanted), "{wanted}: {rows:#?}");
    }
    assert!(!rows.iter().any(|row| row == "not-to-be-read"), "{rows:#?}");
    shell.line("cd $HOME/dot");
    seen.until_in(&shell, &home.inside("dot"));
}

/// A `.bashrc` that goes on to zsh does so before bash gives `ZDOTDIR` back.
#[test]
fn wsl_zsh_started_by_bashrc_reports() {
    if !zsh_available() {
        return;
    }
    let home = ZshHome::new(&[
        (".bashrc", "exec zsh -i\n"),
        (".zshrc", "PROMPT='ready> '\n"),
    ]);
    let mut config = home.zsh(&ASKS_DEFAULT, &[], true, &IDENTITY);
    // bash in place of zsh, with the same home.
    let last = config.shell.args.last_mut().expect("the shell");
    *last = "bash".to_owned();
    let start = test_directory("hook-zsh-bashrc");
    config.start_directory = StartDirectory::required(&start);
    let shell = Shell::start_with(config);
    shell.until("the prompt of zsh", |shell| shell.has_row("ready>"));
    let mut seen = Seen::default();
    shell.line("cd $HOME");
    seen.until_in(&shell, &inside(home.path().to_owned()));
}

/// `wsl.exe -- zsh` goes through the login shell. A zsh there runs `-c` with
/// the command line, and the zsh that this starts is the one of the pane.
#[test]
fn wsl_zsh_carried_by_a_login_shell_of_zsh_reports() {
    if !zsh_available() {
        return;
    }
    const ASKS: [&str; 4] = ["-d", WSL_DISTRO, "--", "zsh"];
    const ASK: &str = "echo dot=${ZDOTDIR-unset},${T3K_ZDOTDIR-unset} \
                       read=${read_env-none},${read_rc-none}";
    const HOME_RC: (&str, &str) = (".zshrc", "PROMPT='ready> '\nread_rc=home\n");
    const DOT_RC: (&str, &str) = ("dot/.zshrc", "PROMPT='ready> '\nread_rc=dot\n");
    // The line that is carried, the files of the user, what the zsh of the pane
    // then says with `~` for its home, and whether it reports.
    type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], &'a str, bool);
    let cases: [Case<'_>; 5] = [
        ("zsh -i", &[HOME_RC], "dot=unset,unset read=none,home", true),
        // An option of the user that splits what is not quoted: the folder of
        // the terminal has a space in its path.
        (
            "zsh -i",
            &[(".zshenv", "setopt sh_word_split\nread_env=env\n"), HOME_RC],
            "dot=unset,unset read=env,home",
            true,
        ),
        (
            "/usr/bin/zsh -i -l",
            &[HOME_RC],
            "dot=unset,unset read=none,home",
            true,
        ),
        // A folder that the file of the user names for that shell alone: the
        // next one reads the same file and names it again.
        (
            "zsh -i",
            &[(".zshenv", "ZDOTDIR=$HOME/dot\nread_env=env\n"), DOT_RC],
            "dot=~/dot,unset read=env,dot",
            true,
        ),
        // One that is handed on wins: zsh reads there, as without the terminal.
        (
            "zsh -i",
            &[
                (".zshenv", "export ZDOTDIR=$HOME/dot\nread_env=env\n"),
                ("dot/.zshenv", "read_env=dot\n"),
                DOT_RC,
            ],
            "dot=~/dot,unset read=dot,dot",
            false,
        ),
    ];
    let start = test_directory("hook-zsh-carried");
    for (line, files, says, reports) in cases {
        let home = ZshHome::new(files);
        let mut config = home.zsh(&ASKS, &["-c", line], true, &IDENTITY);
        config.start_directory = StartDirectory::required(&start);
        let shell = Shell::start_with(config);
        shell.until("the prompt", |shell| shell.has_row("ready>"));
        run_line(&shell, ASK, "ready> ");
        let says = says.replace('~', home.path());
        let rows = shell.all_rows();
        assert!(rows.contains(&says), "{line} {says}: {rows:#?}");
        shell.line("cd $HOME");
        let mut seen = Seen::default();
        if reports {
            seen.until_in(&shell, &inside(home.path().to_owned()));
        } else {
            assert_eq!(settled(&shell, &mut seen), None, "{line}");
            assert_eq!(seen.mark, None, "{line}");
        }
    }
    // Any other zsh that is told what to run has nothing of the terminal.
    let home = ZshHome::new(&[]);
    let script = "echo script=${ZDOTDIR-unset},${T3K_ZDOTDIR-unset}; sleep 30";
    let mut config = home.zsh(&ASKS, &["-c", script], true, &IDENTITY);
    config.start_directory = StartDirectory::required(&start);
    let shell = Shell::start_with(config);
    shell.until_row("script=unset,unset");
}

/// Options of the user that change how zsh reads its own code, and an output
/// that the user sends elsewhere, take nothing from the reports.
#[test]
fn wsl_zsh_reports_with_the_options_and_outputs_of_the_user() {
    if !zsh_available() {
        return;
    }
    const RC: &str = r#"PROMPT='ready> '
autoload -Uz add-zsh-hook
one() { print one-ran }
two() { print two-ran }
add-zsh-hook precmd one
add-zsh-hook precmd two
setopt ksh_arrays sh_word_split
"#;
    let home = ZshHome::new(&[(".zshrc", RC), ("with space %41/kept", "")]);
    let mut config = home.zsh(&ASKS_ZSH, &["-i"], true, &IDENTITY);
    let start = test_directory("hook-zsh-options");
    config.start_directory = StartDirectory::required(&start);
    let shell = Shell::start_with(config);
    let mut seen = Seen::default();
    seen.until_mark(&shell, "A");
    shell.until("the prompt", |shell| shell.has_row("ready>"));
    run_line(&shell, "cd $HOME/'with space %41'", "ready> ");
    seen.until_in(&shell, &home.inside("with space %41"));
    // Both hooks of the user ran at the first prompt and at this one.
    let rows = shell.all_rows();
    for hook in ["one-ran", "two-ran"] {
        let ran = rows.iter().filter(|row| *row == hook).count();
        assert_eq!(ran, 2, "{hook}: {rows:#?}");
    }
    shell.line("exec >/dev/null");
    shell.line("cd $HOME");
    seen.until_in(&shell, &inside(home.path().to_owned()));
    shell.line("sleep 3");
    seen.until_mark(&shell, "C");
    seen.until_mark(&shell, "A");
}

/// A user without start-up files is offered the setup of zsh as before.
#[test]
fn wsl_zsh_offers_its_setup_to_a_new_user_with_the_hook_and_without() {
    if !zsh_available() {
        return;
    }
    for enabled in [false, true] {
        let home = ZshHome::new(&[]);
        let mut config = home.zsh(&ASKS_ZSH, &["-i"], enabled, &IDENTITY);
        let start = test_directory("hook-zsh-new");
        config.start_directory = StartDirectory::required(&start);
        let shell = Shell::start_with(config);
        // What it says it is, and the question, which goes to the error output.
        for part in ["zsh-newuser-install", "Type one of the keys in parentheses"] {
            shell.until("the setup", |shell| {
                shell.all_rows().iter().any(|row| row.contains(part))
            });
        }
        // Quits without writing anything.
        shell.pane.write_input(b"q").expect("input is accepted");
        let mut seen = Seen::default();
        shell.line("cd $HOME && echo at-home");
        shell.until_row("at-home");
        if enabled {
            seen.until_in(&shell, &inside(home.path().to_owned()));
        }
        shell.line("test -e $HOME/.zshrc || echo nothing-written");
        shell.until_row("nothing-written");
    }
}

/// A pane too small for the setup of zsh, which then says nothing, goes on to
/// its prompt.
#[test]
fn wsl_zsh_new_user_in_a_narrow_pane_gets_a_prompt() {
    if !zsh_available() {
        return;
    }
    for enabled in [false, true] {
        let home = ZshHome::new(&[]);
        let mut config = home.zsh(&ASKS_ZSH, &["-i"], enabled, &IDENTITY);
        let start = test_directory("hook-zsh-narrow");
        config.start_directory = StartDirectory::required(&start);
        let shell = Shell::prepare_with(config);
        shell.pane.resize(PaneSize::new(60, 20));
        shell.pane.launch();
        shell.until_prompt('%');
        if enabled {
            Seen::default().until_mark(&shell, "A");
        }
        // It was the narrow pane that zsh found.
        shell.line("echo columns=$COLUMNS");
        shell.until_row("columns=60");
    }
}

/// The setup of zsh says on its error output what is wrong with a typed value.
#[test]
fn wsl_zsh_setup_says_what_is_wrong_with_the_hook_and_without() {
    if !zsh_available() {
        return;
    }
    for enabled in [false, true] {
        let home = ZshHome::new(&[]);
        let mut config = home.zsh(&ASKS_ZSH, &["-i"], enabled, &IDENTITY);
        let start = test_directory("hook-zsh-setup-error");
        config.start_directory = StartDirectory::required(&start);
        let shell = Shell::start_with(config);
        let rows = |part: &str| {
            shell.until(part, |shell| {
                shell.screen().iter().any(|row| row.contains(part))
            });
        };
        // On to the menu, to the settings of the history, to the first of them,
        // where a second word is typed after the value.
        for (asked, typed) in [
            ("(1)  Continue to the main menu.", "1"),
            ("(1)  Configure settings for history", "1"),
            ("# (1) ", "1"),
            ("Edit a value.", " two\r"),
        ] {
            rows(asked);
            shell
                .pane
                .write_input(typed.as_bytes())
                .expect("input is accepted");
        }
        rows("value isn't a single word");
    }
}

/// What the copy of dropped files asks a distribution finds zsh at its prompt,
/// and a program it runs in front of it.
#[test]
fn wsl_zsh_is_known_to_be_at_its_prompt() {
    if !zsh_available() {
        return;
    }
    // No other pane of the tests has this pair.
    let instance = format!("{:x}-25", std::process::id());
    let identity = Identity {
        pane: "p25",
        instance: &instance,
        pipe: None,
        token: "",
    };
    let home = ZshHome::new(&[(".zshrc", "PROMPT='ready> '\n")]);
    let mut config = home.zsh(&ASKS_ZSH, &["-i"], true, &identity);
    let start = test_directory("hook-zsh-probe");
    config.start_directory = StartDirectory::required(&start);
    let shell = Shell::start_with(config);
    let mut seen = Seen::default();
    seen.until_mark(&shell, "A");
    shell.until("the prompt", |shell| shell.has_row("ready>"));
    let probe = wsl_probe(WSL_DISTRO, identity.pane, identity.instance).expect("a command");
    let ask = || {
        let script = probe.args[5].as_str();
        in_linux(script, &[identity.pane, identity.instance], "")
    };
    let answer = ask();
    assert!(wsl_at_prompt(&answer), "{answer:?}");
    assert_eq!(wsl_remote(&answer), Remoteness::Local, "{answer:?}");
    shell.line("sleep 30");
    seen.until_mark(&shell, "C");
    let asked = Instant::now();
    loop {
        let answer = ask();
        if !wsl_at_prompt(&answer) && answer.contains("fg sleep") {
            break;
        }
        assert!(asked.elapsed() < Duration::from_secs(20), "{answer:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}
