//! Verification spike for the M1 pane architecture: does `alacritty_terminal`
//! work over ConPTY on this machine, and can we observe the OSC sequences it
//! drops? Run without arguments; every step has a timeout.
//! `input-probe` checks what gets through ConPTY for the keyboard layer.

mod check;
mod input_probe;
mod probe;
mod seqlog;
mod session;
mod tap;
mod win;

use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::check::Case;
use crate::session::Session;
use crate::tap::lock;

/// Hard limit for the whole run.
const WATCHDOG: Duration = Duration::from_secs(300);
const STEP: Duration = Duration::from_secs(10);
const STARTUP: Duration = Duration::from_secs(30);
const QUIET: Duration = Duration::from_millis(1500);

const POWERSHELL: &str = "powershell.exe";
const PLAIN_ARGS: [&str; 2] = ["-NoLogo", "-NoProfile"];
/// Keeps the typed test commands out of the user's PSReadLine history file.
const NO_HISTORY_ARGS: [&str; 5] = [
    "-NoLogo",
    "-NoProfile",
    "-NoExit",
    "-Command",
    "Set-PSReadLineOption -HistorySaveStyle SaveNothing",
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (done, finished) = mpsc::channel::<()>();
    // `input-probe all` starts many programs and takes longer.
    let limit = if args.first().is_some_and(|a| a == "input-probe") {
        input_probe::WATCHDOG
    } else {
        WATCHDOG
    };
    let watchdog = thread::Builder::new()
        .name("watchdog".to_owned())
        .spawn(move || {
            if finished.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout) {
                println!("!! watchdog: the run did not finish in time");
                std::process::exit(2);
            }
        });

    let result = match args.first().map(String::as_str) {
        Some("--dll-probe-child") => probe::child(args.get(1).map(String::as_str)),
        Some("input-probe") => input_probe::run(&args[1..]),
        other => run(other.unwrap_or("Ubuntu-22.04")),
    };

    drop(done);
    if let Ok(handle) = watchdog {
        let _ = handle.join();
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

type Step<'a> = &'a dyn Fn() -> Result<(), String>;

fn run(distro: &str) -> Result<(), String> {
    let mut failures = Vec::new();
    let steps: [(&str, Step); 7] = [
        ("threads, handles, pane lifecycle", &lifecycle),
        ("PowerShell startup bytes", &startup_bytes),
        ("PowerShell", &powershell),
        ("cmd", &cmd),
        ("WSL", &|| wsl(distro)),
        ("WSL output flood", &|| flood(distro)),
        ("conpty.dll search order", &probe::parent),
    ];
    for (name, step) in steps {
        println!("\n=== {name} ===");
        if let Err(err) = step() {
            println!("!! {name} failed: {err}");
            failures.push(name);
        }
    }
    println!(
        "\nconpty.dll loaded in this process: {:?}",
        win::loaded_module("conpty.dll")
    );
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!("failed steps: {failures:?}"))
    }
}

fn counts(label: &str) -> Result<(), String> {
    let names = win::thread_names().map_err(|e| format!("thread snapshot: {e}"))?;
    println!(
        "  {label}: {} threads, {} handles  {names:?}",
        names.len(),
        win::handle_count()
    );
    Ok(())
}

fn lifecycle() -> Result<(), String> {
    let settle = Duration::from_secs(1);
    counts("before any PTY")?;
    for round in 1..=5 {
        let session = Session::spawn("cmd.exe", &["/d"])?;
        session.wait_quiet(Duration::from_millis(500), STEP);
        if round == 1 {
            thread::sleep(settle);
            counts("with one PTY")?;
        }
        session.line("exit");
        if !session.wait(STEP, Session::loop_finished) {
            println!("  ! loop still running after exit");
        }
        let dropped = session.close();
        thread::sleep(settle);
        counts(&format!(
            "after PTY {round} exited and was dropped ({dropped:?})"
        ))?;
    }

    // Closing a pane whose child is still running.
    let session = Session::spawn("cmd.exe", &["/d"])?;
    session.wait_quiet(Duration::from_millis(500), STEP);
    let process = session
        .child_pid
        .and_then(win::open_process)
        .ok_or("cannot open the child process")?;
    let dropped = session.close();
    println!(
        "  drop with a running child took {dropped:?}; child gone within 3 s: {}",
        win::exits_within(&process, 3000)
    );
    thread::sleep(settle);
    counts("after that drop")
}

fn startup_bytes() -> Result<(), String> {
    let session = Session::spawn(POWERSHELL, &PLAIN_ARGS)?;
    session.wait(STARTUP, |s| {
        s.grid_lines().iter().any(|l| l.starts_with("PS "))
    });
    session.wait_quiet(QUIET, STEP);
    {
        let tap = lock(&session.tap);
        let head = &tap.raw[..tap.raw.len().min(500)];
        println!("  total {} bytes; first {}:", tap.raw.len(), head.len());
        println!("  {}", head.escape_ascii());
    }
    print_events(&session, 0, None);
    // Nothing is typed, so nothing reaches the history; dropping ends the child.
    session.close();
    Ok(())
}

fn cases() -> Vec<Case> {
    let case = |id, payload: &str, st| Case {
        id,
        payload: payload.to_owned(),
        st,
    };
    vec![
        case("01", "7;file://host/some/path", false),
        case("02", "9;plain text notification", false),
        case("03", r"9;9;C:\some\path", false),
        case("04", "9;4;1;50", false),
        case("05", "133;A", false),
        case("06", "133;B", false),
        case("07", "133;C", false),
        case("08", "133;D;0", false),
        case("09", "777;notify;title;body", false),
        case("10", "7;file://host/some/path", true),
        case("11", "133;A", true),
        case("12", r"9;9;C:\zażółć\gęślą", false),
        case("13", &format!("9;{}", "x".repeat(8000)), false),
    ]
}

/// Type one call per case. `long` is the shell expression for case 13.
fn run_cases(session: &Session, long: &str) {
    let cases = cases();
    for case in &cases {
        let function = if case.st { "t3ks" } else { "t3kb" };
        if case.id == "13" {
            session.line(&format!("{function} '{}' {long}", case.id));
        } else {
            session.line(&format!("{function} '{}' '{}'", case.id, case.payload));
        }
        let (_, after) = case.markers();
        if !session.wait_text(STEP, &after) {
            println!("  ! case {}: end marker never arrived", case.id);
        }
    }
    // Let anything delayed arrive before judging order.
    thread::sleep(Duration::from_secs(1));

    let tap = lock(&session.tap);
    println!("  id | sequence | reached | identical | raw bytes exact | order kept");
    for case in &cases {
        let v = case.judge(&tap.transcript, &tap.raw);
        let shown: String = case.payload.chars().take(40).collect();
        let terminator = if case.st { "ST" } else { "BEL" };
        println!(
            "  {} | {shown} ({terminator}) | {} | {} | {} | {}",
            case.id, v.reached, v.identical, v.raw_exact, v.ordered
        );
        if let Some(got) = v.got {
            println!("       got instead: {got}");
        }
    }
    // What surrounds the first sequence in the raw stream, as evidence.
    if let Some(at) = tap.raw.windows(7).position(|w| w == b"<<B01>>") {
        let end = tap.raw.len().min(at + 80);
        println!("  raw around case 01: {}", tap.raw[at..end].escape_ascii());
    }
}

fn print_oscs_containing(session: &Session, needle: &str) {
    let tap = lock(&session.tap);
    for osc in &tap.transcript.oscs {
        let joined = osc.joined();
        if joined.windows(needle.len()).any(|w| w == needle.as_bytes()) {
            println!("      tap got: {}", joined.escape_ascii());
        }
    }
}

/// One write mixing text, OSC 133 and other OSCs: print the order it arrived in.
fn burst(session: &Session, command: &str) {
    session.line(command);
    if !session.wait_text(STEP, "<<AZZ>>") {
        println!("  ! burst: end marker never arrived");
    }
    thread::sleep(Duration::from_secs(1));
    let tap = lock(&session.tap);
    let text = tap.transcript.text.as_str();
    let Some(begin) = text.find("<<BZZ>>") else {
        return;
    };
    let from = text[..begin]
        .rfind("<<A")
        .map_or(begin, |a| a + "<<A00>>".len());
    let to = text[begin..]
        .find("<<AZZ>>")
        .map_or(text.len(), |a| begin + a + "<<AZZ>>".len());
    let mut order = String::new();
    let mut at = from;
    for osc in &tap.transcript.oscs {
        if osc.text_pos >= from && osc.text_pos <= to {
            order.push_str(text.get(at..osc.text_pos).unwrap_or_default());
            order.push_str(&format!("{{OSC {}}}", osc.joined().escape_ascii()));
            at = osc.text_pos;
        }
    }
    order.push_str(text.get(at..to).unwrap_or_default());
    println!(
        "  burst written as: B {{7;one}} t1 {{133;A}} t2 {{9;two}} t3 {{133;B}} t4 {{777;three}} A"
    );
    println!("  burst arrived as: {order}");
}

fn expect(session: &Session, label: &str, ok: bool) {
    println!("  {label}: {ok}");
    if !ok {
        let lines = session.grid_lines();
        let used: Vec<&String> = lines.iter().filter(|l| !l.is_empty()).collect();
        for line in &used[used.len().saturating_sub(6)..] {
            println!("      | {line}");
        }
    }
}

fn check_grid(session: &Session, label: &str, command: &str, expected: &str) {
    session.line(command);
    let ok = session.wait(STEP, |s| s.grid_has_line(expected));
    expect(session, label, ok);
}

fn check_text(session: &Session, label: &str, command: &str, expected: &str) {
    session.line(command);
    let ok = session.wait_text(STEP, expected);
    expect(session, label, ok);
}

fn print_events(session: &Session, from: usize, origin: Option<Instant>) {
    let log = lock(&session.listener.log);
    let origin = origin.or_else(|| log.entries.first().map(|e| e.0));
    let shown: Vec<String> = log
        .entries
        .iter()
        .skip(from)
        .map(|(at, name, count)| {
            let ms = origin.map_or(0, |o| at.saturating_duration_since(o).as_millis());
            format!("+{ms}ms {name} x{count}")
        })
        .collect();
    println!("  events: {shown:?}");
}

/// Send the exit command and report what arrives, and whether output printed
/// right before the exit made it into the grid.
fn finish(session: Session, name: &str, command: &str, last_line: &str) {
    let (from, wakeups) = {
        let log = lock(&session.listener.log);
        let wakeups: u32 = log
            .entries
            .iter()
            .filter(|e| e.1 == "Wakeup")
            .map(|e| e.2)
            .sum();
        (log.entries.len(), wakeups)
    };
    println!("  Wakeup events before exit: {wakeups}");
    print_events_of_kind(&session, "PtyWrite");
    let start = Instant::now();
    session.line(command);
    let nudges = nudge_until(&session, Session::loop_finished);
    println!(
        "  exit: loop thread finished: {} after {} ms, input nudges needed: {nudges}",
        session.loop_finished(),
        start.elapsed().as_millis()
    );
    thread::sleep(Duration::from_millis(500));
    print_events(&session, from, Some(start));
    let ok = session.grid_has_line(last_line);
    expect(
        &session,
        &format!("last line before exit ({last_line}) in grid"),
        ok,
    );
    {
        let tap = lock(&session.tap);
        println!(
            "  raw log: {} bytes, truncated: {}",
            tap.raw.len(),
            tap.raw_truncated
        );
        let mut codes: Vec<String> = tap
            .transcript
            .oscs
            .iter()
            .filter_map(|o| o.params.first())
            .map(|p| p.escape_ascii().to_string())
            .collect();
        codes.sort();
        println!("  OSC codes seen by the tap, with repeats: {codes:?}");
    }
    session.dump_raw(name);
    let dropped = session.close();
    println!("  drop took {dropped:?}");
}

/// Wait for `done`. Whenever the output stops growing for two seconds before
/// that, type one space, which makes the event loop re-register the pipes.
/// Returns how many times that was needed.
fn nudge_until(session: &Session, done: impl Fn(&Session) -> bool) -> u32 {
    let mut nudges = 0;
    let mut len = session.raw_len();
    let mut changed = Instant::now();
    session.wait(Duration::from_secs(45), |s| {
        if done(s) {
            return true;
        }
        let now = s.raw_len();
        if now != len {
            len = now;
            changed = Instant::now();
        } else if changed.elapsed() >= Duration::from_secs(2) {
            println!("      output stalled at {now} raw bytes, typing a space");
            s.send(" ");
            nudges += 1;
            changed = Instant::now();
        }
        false
    });
    nudges
}

/// A fast producer that keeps running: does all of its output arrive without
/// any further input, with the crate's loop as is and with the workaround?
fn flood(distro: &str) -> Result<(), String> {
    println!("  control: unwrapped tty::Pty, no tap");
    for round in 1..=3 {
        let (arrived, nudges) = session::unwrapped_flood(
            "wsl.exe",
            &["-d", distro],
            &[
                " set +o history; unset HISTFILE",
                "seq -f 'flood %g' 1 200000; echo '<<FL''OOD>>'",
            ],
            "<<FLOOD>>",
        )?;
        println!("    round {round}: all output arrived: {arrived}, nudges: {nudges}");
    }
    for rearm in [false, true] {
        println!("  workaround: {rearm}");
        for round in 1..=3 {
            let session = Session::spawn_with("wsl.exe", &["-d", distro], rearm)?;
            session.wait_quiet(QUIET, STARTUP);
            session.line(" set +o history; unset HISTFILE");
            session.wait_quiet(Duration::from_millis(500), STEP);
            let start = Instant::now();
            // The marker is split so that the echo of the command is not it.
            session.line("seq -f 'flood %g' 1 200000; echo '<<FL''OOD>>'");
            let done = |s: &Session| s.grid_has_line("<<FLOOD>>");
            let nudges = nudge_until(&session, done);
            println!(
                "    round {round}: all output arrived: {}, {} ms, {} raw bytes, nudges: {nudges}",
                done(&session),
                start.elapsed().as_millis(),
                session.raw_len()
            );
            session.line("exit");
            nudge_until(&session, Session::loop_finished);
            session.close();
        }
    }
    // Output followed at once by exit, with the workaround on.
    println!("  `seq 1 100000; exit` with the workaround:");
    let session = Session::spawn_with("wsl.exe", &["-d", distro], true)?;
    session.wait_quiet(QUIET, STARTUP);
    session.line(" set +o history; unset HISTFILE");
    session.wait_quiet(Duration::from_millis(500), STEP);
    finish(
        session,
        "wsl-exit-rearm",
        "seq -f 'drain %g' 1 100000; exit",
        "drain 100000",
    );
    Ok(())
}

fn print_events_of_kind(session: &Session, prefix: &str) {
    let log = lock(&session.listener.log);
    let found: Vec<&String> = log
        .entries
        .iter()
        .map(|e| &e.1)
        .filter(|n| n.starts_with(prefix))
        .collect();
    println!("  {prefix} events: {found:?}");
}

fn powershell() -> Result<(), String> {
    let session = Session::spawn(POWERSHELL, &NO_HISTORY_ARGS)?;
    session.wait(STARTUP, |s| {
        s.grid_lines().iter().any(|l| l.starts_with("PS "))
    });
    session.wait_quiet(QUIET, STEP);

    check_grid(&session, "echo in grid", "echo hello-t3k", "hello-t3k");
    check_grid(
        &session,
        "Polish text in grid",
        "echo 'zażółć gęślą jaźń'",
        "zażółć gęślą jaźń",
    );
    check_text(
        &session,
        "child received 6 characters",
        "[Console]::Write(\"<<LEN=\" + 'zażółć'.Length + \">>`n\")",
        "<<LEN=6>>",
    );

    session.line(
        "function t3k($id,$p,$t){$Host.UI.Write(\"<<B$id>>\" + [char]27 + ']' + $p + $t + \"<<A$id>>`n\")}",
    );
    session.line("function t3kb($id,$p){t3k $id $p ([string][char]7)}");
    session.line("function t3ks($id,$p){t3k $id $p ([string][char]27 + '\\')}");
    run_cases(&session, "('9;' + ('x' * 8000))");
    check_text(
        &session,
        "[Console]::Write with Polish text",
        "[Console]::Write(\"$([char]27)]9;9;via-console-zażółć$([char]7)<<CW${null}>>`n\")",
        "<<CW>>",
    );
    print_oscs_containing(&session, "via-console");
    session.line("$z='ZZ';$e=[char]27;$b=[char]7");
    burst(
        &session,
        "$Host.UI.Write(\"<<B$z>>$e]7;one$b t1 $e]133;A$b t2 $e]9;two$b t3 $e]133;B$b t4 $e]777;three$b<<A$z>>`n\")",
    );

    let size = |tag: &str| {
        format!(
            "[Console]::Write(\"<<{tag}=$($Host.UI.RawUI.WindowSize.Width)x$($Host.UI.RawUI.WindowSize.Height)>>`n\")"
        )
    };
    check_text(
        &session,
        "size before resize 100x30",
        &size("S1"),
        "<<S1=100x30>>",
    );
    session.resize(132, 40);
    thread::sleep(Duration::from_millis(500));
    check_text(
        &session,
        "size after resize 132x40",
        &size("S2"),
        "<<S2=132x40>>",
    );

    finish(
        session,
        "powershell",
        "1..3000 | ForEach-Object { \"drain $_\" }; exit",
        "drain 3000",
    );
    Ok(())
}

fn cmd() -> Result<(), String> {
    // `/d` skips the AutoRun commands from the registry, so nothing of the
    // owner's own setup runs inside the spike.
    let session = Session::spawn("cmd.exe", &["/d"])?;
    session.wait_quiet(QUIET, STARTUP);
    check_grid(&session, "echo in grid", "echo hello-t3k", "hello-t3k");
    check_grid(
        &session,
        "Polish text in grid",
        "echo zażółć gęślą jaźń",
        "zażółć gęślą jaźń",
    );
    session.resize(132, 40);
    thread::sleep(Duration::from_millis(500));
    session.line("cls");
    session.line("mode con");
    session.wait_quiet(QUIET, STEP);
    println!("  `mode con` after resize to 132x40:");
    for line in session.grid_lines().iter().rev().take(12).rev() {
        if line.contains(':') {
            println!("      | {line}");
        }
    }
    finish(
        session,
        "cmd",
        "(for /L %i in (1,1,3000) do @echo drain %i) & exit",
        "drain 3000",
    );
    Ok(())
}

fn wsl(distro: &str) -> Result<(), String> {
    let session = Session::spawn("wsl.exe", &["-d", distro])?;
    session.wait_quiet(QUIET, STARTUP);
    // First command: keep the test lines out of the user's bash history.
    session.line(" set +o history; unset HISTFILE");
    check_grid(&session, "echo in grid", "echo hello-t3k", "hello-t3k");
    check_grid(
        &session,
        "Polish text in grid",
        "echo zażółć gęślą jaźń",
        "zażółć gęślą jaźń",
    );
    check_text(
        &session,
        "child received 10 bytes",
        "printf '<<LEN=%s>>\\n' \"$(printf '%s' 'zażółć' | wc -c)\"",
        "<<LEN=10>>",
    );

    session.line(
        "t3kb(){ printf '<<B%s>>\\033]%s\\007<<A%s>>\\n' \"$1\" \"$2\" \"$1\"; }; t3ks(){ printf '<<B%s>>\\033]%s\\033\\\\<<A%s>>\\n' \"$1\" \"$2\" \"$1\"; }",
    );
    run_cases(&session, "\"9;$(printf 'x%.0s' {1..8000})\"");
    session.line("z=ZZ");
    burst(
        &session,
        "printf \"<<B$z>>\\033]7;one\\007 t1 \\033]133;A\\007 t2 \\033]9;two\\007 t3 \\033]133;B\\007 t4 \\033]777;three\\007<<A$z>>\\n\"",
    );

    let size = |tag: &str| format!("printf '<<{tag}=%s>>\\n' \"$(stty size)\"");
    check_text(
        &session,
        "size before resize 30 100",
        &size("S1"),
        "<<S1=30 100>>",
    );
    session.resize(132, 40);
    thread::sleep(Duration::from_millis(500));
    check_text(
        &session,
        "size after resize 40 132",
        &size("S2"),
        "<<S2=40 132>>",
    );

    finish(
        session,
        "wsl",
        "seq -f 'drain %g' 1 100000; exit",
        "drain 100000",
    );
    Ok(())
}
