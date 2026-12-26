//! Panes running the shells installed on this machine.

#![forbid(unsafe_code)]

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use common::*;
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
