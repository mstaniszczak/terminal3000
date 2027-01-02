use std::fs::File;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use std::sync::mpsc;

use polling::Events;

use super::*;
use crate::pane::{Pane, PaneConfig, PaneState};

const LIMIT: Duration = Duration::from_secs(20);

fn sh(script: &str) -> ShellCommand {
    ShellCommand::new("/bin/sh", ["-c", script])
}

fn open(shell: &ShellCommand) -> UnixPty {
    open_sized(shell, PaneSize::default())
}

fn open_sized(shell: &ShellCommand, size: PaneSize) -> UnixPty {
    super::open(shell, &StartDirectory::Inherit, &[], size, &|| false).expect("a terminal")
}

/// Reads until `wanted` is there.
fn read_until(pty: &mut UnixPty, wanted: &str) -> String {
    let start = Instant::now();
    let (mut seen, mut buffer) = (Vec::new(), [0; 4096]);
    loop {
        match pty.read(&mut buffer).expect("a read") {
            0 => thread::sleep(Duration::from_millis(2)),
            read => seen.extend_from_slice(&buffer[..read]),
        }
        let text = String::from_utf8_lossy(&seen);
        if text.contains(wanted) {
            return text.into_owned();
        }
        assert!(start.elapsed() < LIMIT, "no {wanted:?} in {text:?}");
    }
}

/// What a command prints, up to its end.
fn output(pty: &mut UnixPty) -> String {
    let start = Instant::now();
    let (mut seen, mut buffer) = (Vec::new(), [0; 4096]);
    loop {
        let ended = pty.child_exit().is_some();
        while let read @ 1.. = pty.read(&mut buffer).expect("a read") {
            seen.extend_from_slice(&buffer[..read]);
        }
        if ended {
            return String::from_utf8(seen).expect("UTF-8");
        }
        assert!(start.elapsed() < LIMIT, "no end");
        thread::sleep(Duration::from_millis(2));
    }
}

fn is_there(pid: &str) -> bool {
    Command::new("/bin/ps")
        .args(["-p", pid])
        .output()
        .expect("ps runs")
        .status
        .success()
}

/// How long the drop takes. The shell must be gone after it.
fn close(pty: UnixPty) -> Duration {
    let pid = pty.child_pid().expect("a process").to_string();
    let start = Instant::now();
    drop(pty);
    let took = start.elapsed();
    assert!(!is_there(&pid), "the shell is still there");
    took
}

#[test]
fn a_shell_ends_with_its_terminal() {
    let mut pty = open(&sh("echo ready; sleep 60; echo late"));
    read_until(&mut pty, "ready");
    let took = close(pty);
    assert!(took < HANGUP_TIME, "{took:?}");
}

#[test]
fn a_shell_that_ignores_the_hangup_is_killed() {
    let mut pty = open(&sh("trap '' HUP; echo ready; while :; do sleep 60; done"));
    read_until(&mut pty, "ready");
    let took = close(pty);
    assert!(
        took >= HANGUP_TIME && took < HANGUP_TIME + KILL_TIME,
        "{took:?}"
    );
}

#[test]
fn what_runs_in_the_foreground_of_a_stubborn_shell_is_killed_too() {
    // `-m` gives the command a group of its own, as at a prompt.
    let mut pty = open(&sh(
        "set -m; trap '' HUP; sh -c 'echo \"pid $$.\"; while :; do sleep 60; done'; echo late",
    ));
    let text = read_until(&mut pty, ".");
    let pid = text
        .trim()
        .trim_start_matches("pid ")
        .trim_end_matches('.')
        .to_owned();
    assert!(is_there(&pid), "{text:?}");
    close(pty);
    // Killed, but not waited for.
    wait_for("end of the command", || !is_there(&pid));
}

#[test]
fn a_stopped_shell_ends_too() {
    let mut pty = open(&sh("echo ready; kill -STOP $$; sleep 60"));
    read_until(&mut pty, "ready");
    thread::sleep(Duration::from_millis(100));
    let took = close(pty);
    assert!(took < HANGUP_TIME, "{took:?}");
}

#[test]
fn unread_output_does_not_hold_the_close_up() {
    for script in ["yes", "trap '' HUP; yes"] {
        let pty = open(&sh(script));
        thread::sleep(Duration::from_millis(200));
        let took = close(pty);
        assert!(took < HANGUP_TIME + KILL_TIME, "{script}: {took:?}");
    }
}

#[test]
fn stopped_output_does_not_hold_the_close_up() {
    for script in ["exec yes", "trap '' HUP; yes"] {
        let mut pty = open(&sh(script));
        read_until(&mut pty, "y");
        // Ctrl+S.
        assert_eq!(pty.write(b"\x13").expect("a write"), 1);
        let mut buffer = [0; 4096];
        wait_for("stop", || {
            thread::sleep(Duration::from_millis(20));
            pty.read(&mut buffer).expect("a read") == 0
        });
        // Elsewhere, so that a close that hangs does not hang the test.
        let (closed, done) = mpsc::channel();
        thread::spawn(move || closed.send(close(pty)));
        let took = done.recv_timeout(LIMIT).expect("it closes");
        assert!(took < HANGUP_TIME + KILL_TIME, "{script}: {took:?}");
    }
}

#[test]
fn the_end_of_a_shell_is_told_with_its_code() {
    let mut pty = open(&sh("exit 7"));
    let start = Instant::now();
    let code = loop {
        if let Some(code) = pty.child_exit() {
            break code;
        }
        assert!(start.elapsed() < LIMIT, "no end");
        thread::sleep(Duration::from_millis(2));
    };
    assert_eq!(code, Some(7));
    assert!(pty.reaped);
    // Neither does a resize now do any harm.
    pty.resize(PaneSize::default().window_size());
}

#[test]
fn the_shell_sees_its_size_and_every_new_one() {
    let mut pty = open(&sh(
        "trap 'stty size; echo changed' WINCH; stty size; echo first; while :; do sleep 0.05; done",
    ));
    assert!(read_until(&mut pty, "first").contains("24 80"));
    pty.resize(PaneSize::new(100, 40).window_size());
    assert!(read_until(&mut pty, "changed").contains("40 100"));
}

#[test]
fn a_resize_that_fails_is_an_error_and_no_more() {
    let no_terminal = File::open("/dev/null").expect("it opens");
    assert!(set_size(&no_terminal, PaneSize::default().window_size()).is_err());
}

#[test]
fn a_size_of_too_many_pixels_starts_and_resizes() {
    let size = PaneSize {
        cell_width: 400,
        cell_height: 800,
        ..PaneSize::new(1000, 1000)
    };
    let shell = sh("stty size; sleep 60");
    let mut pty = open_sized(&shell, size);
    read_until(&mut pty, "1000 1000");
    pty.resize(size.window_size());
}

#[test]
fn a_folder_that_cannot_be_entered_is_an_error() {
    let root = std::env::temp_dir().join(format!("t3k-folder-{}", std::process::id()));
    let closed = root.join("closed");
    fs::create_dir_all(&closed).expect("a folder");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o600)).expect("no way in");
    let start = |directory: &Path| {
        let env = HashMap::new();
        spawn(&sh("pwd -P"), Some(directory), env, PaneSize::default())
    };
    assert!(start(&root.join("gone")).is_err());
    assert!(start(Path::new("/bin/sh")).is_err());
    assert!(start(&closed).is_err());

    let (pty, shell_end) = start(&root).expect("a terminal");
    let mut pty = UnixPty {
        pty,
        _shell_end: shell_end,
        notice: None,
        reaped: false,
    };
    let real = root.canonicalize().expect("it is there");
    assert_eq!(output(&mut pty).trim_end(), real.to_str().expect("UTF-8"));
    fs::remove_dir_all(&root).expect("removed");
}

#[test]
fn a_program_that_cannot_run_is_told_apart() {
    for (program, problem) in [
        ("/bin", "not a file"),
        ("/etc/hosts", "may be run"),
        ("/bin/t3k-no-such-shell", "does not exist"),
    ] {
        let err = check_program(Path::new(program)).expect_err(program);
        assert!(err.contains(problem), "{program}: {err}");
    }
}

#[test]
fn arguments_arrive_as_they_are() {
    let shell = ShellCommand::new(
        "/usr/bin/printf",
        ["[%s]", "a b", "\"q\" \\", "$HOME", "zażółć", ""],
    );
    assert_eq!(
        output(&mut open(&shell)),
        "[a b][\"q\" \\][$HOME][zażółć][]"
    );
    assert!(
        spawn(
            &ShellCommand::new("/bin/echo", ["a\0b"]),
            None,
            HashMap::new(),
            PaneSize::default()
        )
        .is_err()
    );
}

#[test]
fn a_program_learns_of_the_terminal_and_its_characters() {
    let completed = |given: &[(&str, &str)], own: &[(&str, &str)]| {
        let mut env = given
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        complete(&mut env, |name| {
            own.iter()
                .find(|(own, _)| *own == name)
                .map(|(_, value)| (*value).to_owned())
        });
        env
    };
    let env = completed(&[], &[("TERM", "dumb")]);
    assert_eq!(env["TERM"], "xterm-256color");
    assert_eq!(env["COLORTERM"], "truecolor");
    assert_eq!(env["LANG"], FALLBACK_LOCALE);
    assert_eq!(completed(&[], &[("LANG", "")])["LANG"], FALLBACK_LOCALE);

    for name in ["LC_ALL", "LC_CTYPE", "LANG"] {
        let env = completed(&[], &[(name, "pl_PL.UTF-8")]);
        assert!(!env.contains_key("LANG"), "{name}");
    }
    let env = completed(&[("LANG", "pl_PL.UTF-8"), ("TERM", "vt100")], &[]);
    assert_eq!(env["LANG"], "pl_PL.UTF-8");
    assert_eq!(env["TERM"], "vt100");
}

#[test]
fn polish_letters_can_be_typed_without_a_locale_of_the_system() {
    // As a program started from the desktop sees it.
    let mut env = HashMap::new();
    complete(&mut env, |_| None);
    for name in ["LC_ALL", "LC_CTYPE"] {
        env.insert(name.to_owned(), String::new());
    }
    for (program, arg) in [("/bin/bash", "--norc"), ("/bin/zsh", "-f")] {
        env.insert("PS1".to_owned(), "ready> ".to_owned());
        let (pty, shell_end) = spawn(
            &ShellCommand::new(program, [arg]),
            None,
            env.clone(),
            PaneSize::default(),
        )
        .expect("a terminal");
        let mut pty = UnixPty {
            pty,
            _shell_end: shell_end,
            notice: None,
            reaped: false,
        };
        read_until(&mut pty, "ready> ");
        let line = "x=zażółć; echo \"<$x:${#x}>\"\r";
        assert_eq!(pty.write(line.as_bytes()).expect("a write"), line.len());
        read_until(&mut pty, "<zażółć:6>");
    }
}

/// How often the pane would wake in half a second, reading what is there.
fn wakes(pty: &mut UnixPty) -> usize {
    let poller = Arc::new(Poller::new().expect("a poller"));
    pty.register(&poller).expect("registered");
    let (mut events, mut buffer) = (Events::new(), [0; 4096]);
    let (start, mut wakes) = (Instant::now(), 0);
    while start.elapsed() < Duration::from_millis(500) {
        events.clear();
        let timeout = Some(Duration::from_millis(100));
        if poller.wait(&mut events, timeout).expect("a wait") > 0 {
            wakes += 1;
        }
        while pty.read(&mut buffer).expect("a read") > 0 {}
        assert_eq!(pty.child_exit(), None);
    }
    pty.deregister(&poller).expect("deregistered");
    wakes
}

#[test]
fn an_idle_pane_sleeps() {
    for script in [
        "echo ready; sleep 60",
        "echo ready; exec <&- >&- 2>&-; sleep 60",
    ] {
        let mut pty = open(&sh(script));
        read_until(&mut pty, "ready");
        // Other tests end processes meanwhile, and each end wakes every pane.
        let woken = wakes(&mut pty);
        assert!(woken < 200, "{script}: {woken}");
    }
}

fn pane(shell: ShellCommand) -> Pane {
    let pane = Pane::prepare(PaneConfig::new(shell), || true);
    pane.launch();
    pane
}

fn screen(pane: &Pane) -> String {
    pane.read_term(|term| {
        term.grid()
            .display_iter()
            .map(|cell| cell.c)
            .collect::<String>()
    })
    .expect("the terminal is readable")
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < LIMIT, "no {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_large_input_arrives_whole() {
    let pane = pane(sh(
        "stty raw -echo; echo ready; head -c 1000000 | wc -c; echo done; sleep 60",
    ));
    wait_for("start", || screen(&pane).contains("ready"));
    pane.write_input(&vec![b'x'; 1_000_000]).expect("accepted");
    wait_for("count", || screen(&pane).contains("1000000"));
}

#[test]
fn many_panes_run_at_once() {
    raise_file_limit().expect("raised");
    let panes: Vec<_> = (0..64)
        .map(|n| pane(sh(&format!("echo pane-{n}.; read x; exit 3"))))
        .collect();
    for (n, pane) in panes.iter().enumerate() {
        wait_for("start", || screen(pane).contains(&format!("pane-{n}.")));
    }
    for pane in &panes {
        pane.write_input(b"\r").expect("accepted");
    }
    for pane in &panes {
        assert!(pane.wait_finished(LIMIT), "{:?}", pane.state());
        assert_eq!(pane.state(), PaneState::Exited(Some(3)));
    }
}

#[test]
fn a_shell_of_one_pane_has_nothing_of_another_open() {
    // All at once, as the panes of a layout start.
    let shells: Vec<_> = (0..24)
        .map(|_| {
            thread::spawn(|| {
                output(&mut open(&sh(
                    "for f in /dev/fd/*; do echo \"${f##*/}\"; done",
                )))
            })
        })
        .collect();
    for shell in shells {
        let text = shell.join().expect("it ran");
        // The fourth is the folder that is being listed.
        let beyond = text
            .split_whitespace()
            .filter(|fd| fd.parse::<u32>().is_ok_and(|fd| fd > 3));
        assert_eq!(beyond.count(), 0, "{text:?}");
    }
}

#[test]
fn the_login_shell_can_be_started() {
    let shell = login_shell();
    assert_eq!(check_program(&shell.program), Ok(()));
    assert_eq!(shell.args, ["-l"]);
}
