//! `t3k hook`, from the environment of a pane to the application: the developer
//! driver runs panes whose shells run the hook, on pipes of its own. Its
//! windows are never activated, nothing of the user's is reached, and nothing
//! here runs Claude Code: the inputs of its hooks are written by the tests.
//!
//! The hook inside WSL needs a distribution and runs only when asked:
//!
//! ```text
//! T3K_TEST_WSL_DISTRO=<name> cargo test -p t3k --test hook -- --ignored wsl
//! ```
//!
//! The times of the hook are measured with a release build:
//!
//! ```text
//! cargo test --release -p t3k --test hook -- --ignored measure --nocapture
//! ```

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
/// Generous: the first start of a shell on a busy machine takes seconds.
const LIMIT: Duration = Duration::from_secs(150);
/// The time limit of every program started here.
const RUN_MS: &str = "140000";
/// What a command starts if it starts a program at all: never that of the user,
/// but the developer driver, which ends at once.
const UNWANTED: &str = "--run-ms\n1";
/// A hook that ends within this has neither been refused a busy pipe nor been
/// given up for being silent: both take longer. One that takes longer, on a
/// loaded machine, may have left its event behind, as it is meant to rather
/// than wait.
const SURE: Duration = Duration::from_secs(1);
/// What a pane is told, none of which a test may take from who runs it.
const PANE_VARIABLES: [&str; 4] = ["T3K_PANE", "T3K_TOKEN", "T3K_INSTANCE", "T3K_PIPE"];

/// A question of a session, and the end of its turn.
const PROMPT: &str = r#"{"hook_event_name":"UserPromptSubmit","session_id":"first","prompt":"x"}"#;
const STOP: &str =
    r#"{"hook_event_name":"Stop","session_id":"last","last_assistant_message":"Zrobione."}"#;

fn pipe_name(tag: &str) -> String {
    format!(r"\\.\pipe\t3k-hook-{}-{tag}", std::process::id())
}

fn system32(program: &str) -> String {
    let root = std::env::var("SystemRoot").expect("SystemRoot");
    format!(r"{root}\System32\{program}")
}

/// A folder of one test under the build output, removed with the value.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let name = format!("hook-{}-{tag}", std::process::id());
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::create_dir_all(&path).expect("a folder");
        Self(path)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.file(name);
        std::fs::write(&path, text).expect("a file");
        path
    }

    /// Waits until the file `name` is there, and reads it.
    fn awaited(&self, name: &str) -> String {
        let started = Instant::now();
        loop {
            match std::fs::read_to_string(self.file(name)) {
                Ok(text) if text.ends_with('\n') => return text,
                _ => assert!(started.elapsed() < LIMIT, "no {name}"),
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // A shell that is just ending may still hold a file of it.
        for _ in 0..50 {
            if std::fs::remove_dir_all(&self.0).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A process started here, killed if the test ends before it does.
struct Own(Child);

impl Drop for Own {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            // Nothing is left to do about a failure.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

impl Own {
    fn succeeds(&mut self) {
        let started = Instant::now();
        let status = loop {
            if let Some(status) = self.0.try_wait().expect("waiting") {
                break status;
            }
            assert!(started.elapsed() < LIMIT, "a program did not end");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(status.success(), "{status}");
    }
}

/// The developer driver serving `pipe`, whose panes run `program`.
fn driver(pipe: &str, program: &[&str], keys: &str, report: &Path) -> Own {
    let mut command = Command::new(EXE);
    command
        .args(["dev", "workspace", "--instance", "bare", "--pipe", pipe])
        .args(["--cells", "100x20", "--run-ms", RUN_MS, "--keys", keys])
        .arg("--report")
        .arg(report)
        .args(["--shell", program[0]]);
    for argument in &program[1..] {
        command.args(["--arg", argument]);
    }
    for name in PANE_VARIABLES {
        command.env_remove(name);
    }
    // A list inherited from a pane would name the variables for every shell.
    command.env_remove("WSLENV");
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .expect("starting the driver");
    Own(child)
}

/// The report, once it is complete.
fn read_report(path: &Path) -> String {
    let started = Instant::now();
    loop {
        match std::fs::read_to_string(path) {
            Ok(text) if text.ends_with('}') => return text,
            _ => assert!(started.elapsed() < LIMIT, "no report"),
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The count `name` of `events`.
fn count(events: &str, name: &str) -> u64 {
    let start = format!(r#""{name}":"#);
    let rest = &events[events.find(&start).expect("the count") + start.len()..];
    let digits = rest.split(|c: char| !c.is_ascii_digit()).next();
    digits.expect("a number").parse().expect("a number")
}

/// The events of the last snapshot of `report`.
fn events_of(report: &str) -> &str {
    assert!(report.contains(r#""took_focus":false"#), "{report}");
    let last = &report[report.find(r#""final":"#).expect("a final snapshot")..];
    let events = &last[last.find(r#""events":{"#).expect("the events")..];
    &events[..events.find(r#"}]}"#).map_or(events.len(), |end| end + 3)]
}

fn assert_counts(events: &str, counts: [u64; 6]) {
    let names = [
        "delivered",
        "unknown_pane",
        "wrong_token",
        "wrong_instance",
        "unreadable",
        "overflowed",
    ];
    for (name, count) in names.iter().zip(counts) {
        let expected = format!(r#""{name}":{count},"#);
        assert!(events.contains(&expected), "{expected} in {events}");
    }
}

/// A command for the program on `pipe`, from outside of any pane.
fn command(pipe: &str, args: &[&str]) -> Output {
    let mut command = Command::new(EXE);
    command
        .args(args)
        .stdin(Stdio::null())
        .env("T3K_DEV_INSTANCE", UNWANTED);
    for name in PANE_VARIABLES {
        command.env_remove(name);
    }
    command.env("T3K_PIPE", pipe);
    command.output().expect("running the command")
}

/// Whether nothing serves `pipe`: a command that changes nothing says so.
fn not_served(pipe: &str) -> bool {
    command(pipe, &["focus", "--window", "w99"]).status.code() == Some(3)
}

fn until_served(pipe: &str) {
    let started = Instant::now();
    while not_served(pipe) {
        assert!(started.elapsed() < LIMIT, "nothing serves");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Counts as one request of a script's `served:N`; it is refused and changes
/// nothing.
fn request(pipe: &str) {
    let output = command(pipe, &["focus", "--window", "w99"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
}

/// `t3k hook` with `environment` as that of its pane and nothing else of one.
fn hook(environment: &[(&str, &str)]) -> Command {
    let mut command = Command::new(EXE);
    command.arg("hook");
    for name in PANE_VARIABLES {
        command.env_remove(name);
    }
    command
        .envs(environment.iter().copied())
        // A hook never starts a program; if it did, not the user's.
        .env("T3K_DEV_INSTANCE", UNWANTED)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Starts it with `input`.
fn spawn_hook(environment: &[(&str, &str)], input: &[u8]) -> Child {
    let mut child = hook(environment).spawn().expect("starting the hook");
    let mut stdin = child.stdin.take().expect("a pipe");
    let _ = stdin.write_all(input);
    child
}

/// Waits for a hook, which must have succeeded without a word.
fn silent(child: Child) {
    let output = child.wait_with_output().expect("the hook");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn outside_a_pane_the_hook_reads_its_input_and_does_nothing() {
    let pipe = pipe_name("outside");
    // More than a pipe takes: writing it would fail if nobody read it.
    let large = vec![b' '; 4 << 20];
    for environment in [
        &[][..],
        &[("T3K_PIPE", pipe.as_str())],
        &[("T3K_PANE", "p1"), ("T3K_PIPE", &pipe)],
        &[("T3K_TOKEN", "00"), ("T3K_PIPE", &pipe)],
        &[("T3K_PANE", ""), ("T3K_TOKEN", "00"), ("T3K_PIPE", &pipe)],
        &[("T3K_PANE", "p1"), ("T3K_TOKEN", ""), ("T3K_PIPE", &pipe)],
    ] {
        let mut child = hook(environment).spawn().expect("starting the hook");
        let mut stdin = child.stdin.take().expect("a pipe");
        assert!(stdin.write_all(&large).is_ok(), "{environment:?}");
        drop(stdin);
        silent(child);
    }
}

#[test]
fn the_hook_is_silent_without_a_program_whatever_it_is_given() {
    let pipe = pipe_name("absent");
    let pane = |pipe| {
        [
            ("T3K_PANE", "p1"),
            ("T3K_TOKEN", "00"),
            ("T3K_INSTANCE", "1-a"),
            ("T3K_PIPE", pipe),
        ]
    };
    let nested = "[".repeat(1 << 20);
    let huge = format!(
        r#"{{"hook_event_name":"Stop","tool_input":"{}"}}"#,
        "x".repeat(9 << 20)
    );
    for input in [
        STOP.as_bytes(),
        b"",
        b"not json",
        b"{\"hook_event_name\":",
        b"\xff\xfe",
        nested.as_bytes(),
        huge.as_bytes(),
    ] {
        silent(spawn_hook(&pane(&pipe), input));
    }
    // A pipe name that is none, and no pipe at all.
    silent(spawn_hook(&pane("project-a"), STOP.as_bytes()));
    silent(spawn_hook(&pane(""), STOP.as_bytes()));
    // Arguments that nothing asks for change nothing.
    let mut extra = hook(&pane(&pipe));
    extra.args(["--bogus", "--help"]);
    silent(extra.spawn().expect("starting the hook"));
    // And none of them started anything.
    std::thread::sleep(Duration::from_millis(300));
    assert!(not_served(&pipe));
}

#[test]
fn an_input_that_never_ends_does_not_hold_the_hook() {
    let pipe = pipe_name("endless");
    let environment = [("T3K_PANE", "p1"), ("T3K_TOKEN", "00"), ("T3K_PIPE", &pipe)];
    let mut child = hook(&environment).spawn().expect("starting the hook");
    // Kept open until the hook has ended on its own.
    let mut stdin = child.stdin.take().expect("a pipe");
    stdin.write_all(b"{").expect("written");
    let started = Instant::now();
    while child.try_wait().expect("waiting").is_none() {
        if started.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            panic!("the hook did not end");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // It gave the input its time.
    assert!(started.elapsed() >= Duration::from_secs(4));
    drop(stdin);
    silent(child);
}

/// Held by the tests that count events: a hook that waits a second for its turn
/// among those of another test gives up, and a count would be short.
static COUNTING: Mutex<()> = Mutex::new(());

#[test]
fn the_events_of_a_pane_reach_the_program_that_runs_it() {
    let _counting = COUNTING.lock().unwrap_or_else(PoisonError::into_inner);
    let scratch = Scratch::new("events");
    let (pipe, other) = (pipe_name("events"), pipe_name("other"));
    scratch.write("prompt.json", PROMPT);
    scratch.write("stop.json", STOP);
    // What the shell of pane p1 does: the hook with what it was told, then with
    // one part of it wrong at a time.
    let batch = scratch.write(
        "events.cmd",
        &format!(
            r#"@echo off
echo started
cd /d "{folder}"
call :send prompt.json 1
set "KEEP=%T3K_TOKEN%"
set T3K_TOKEN=00000000000000000000000000000000
call :send prompt.json 2
set "T3K_TOKEN=%KEEP%"
set "KEEP=%T3K_PANE%"
set T3K_PANE=p999
call :send prompt.json 3
set T3K_PANE=
call :send prompt.json 4
set "T3K_PANE=%KEEP%"
set "KEEP=%T3K_INSTANCE%"
set T3K_INSTANCE=1-1
call :send prompt.json 5
set "T3K_INSTANCE=%KEEP%"
set "KEEP=%T3K_PIPE%"
set "T3K_PIPE={other}"
call :send prompt.json 6
set "T3K_PIPE=%KEEP%"
call :send stop.json 7
>done.txt echo done
goto :eof
:send
"{EXE}" hook < %1 > out%2.txt 2>&1
>>codes.txt echo %2=%errorlevel%
goto :eof
"#,
            folder = scratch.0.display(),
        )
        .replace('\n', "\r\n"),
    );
    let cmd = system32("cmd.exe");

    let report = scratch.file("other.json");
    // The first request is the one that finds it serving.
    let mut second = driver(&other, &[&cmd], "served:2 quit", &report);
    until_served(&other);

    let first_report = scratch.file("first.json");
    let batch = batch.to_str().expect("a path");
    let mut first = driver(
        &pipe,
        &[&cmd, "/d", "/k", batch],
        "events:2 served:1 quit",
        &first_report,
    );
    scratch.awaited("done.txt");
    let codes: Vec<String> = scratch
        .awaited("codes.txt")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(codes, ["1=0", "2=0", "3=0", "4=0", "5=0", "6=0", "7=0"]);
    for number in 1..=7 {
        let out = std::fs::read(scratch.file(&format!("out{number}.txt"))).expect("output");
        assert!(
            out.is_empty(),
            "{number}: {}",
            String::from_utf8_lossy(&out)
        );
    }
    request(&pipe);
    first.succeeds();
    // An event is taken before a request that came after it.
    request(&other);
    second.succeeds();

    let report_of_first = read_report(&first_report);
    let events = events_of(&report_of_first);
    // The fourth, without a pane, was never sent.
    assert_counts(events, [2, 1, 1, 1, 0, 0]);
    let recent = &events[events.find(r#""recent":["#).expect("the events")..];
    assert_eq!(
        recent.matches(r#"{"pane":"p1","at":"#).count(),
        2,
        "{recent}"
    );
    let (prompt, stop) = (recent.find("first"), recent.find("Zrobione."));
    assert!(prompt.is_some() && prompt < stop, "{recent}");

    let report_of_second = read_report(&report);
    assert_counts(events_of(&report_of_second), [0, 0, 0, 1, 0, 0]);
}

/// The environment of pane p1 of the program on `pipe`, which its shell writes
/// into a file of the test. Later panes write nothing.
fn pane_environment(scratch: &Scratch) -> PathBuf {
    scratch.write(
        "environment.cmd",
        &format!(
            r#"@echo off
echo started
cd /d "{folder}"
if exist environment.txt goto :eof
set T3K_ > environment.tmp
ren environment.tmp environment.txt
"#,
            folder = scratch.0.display(),
        )
        .replace('\n', "\r\n"),
    )
}

fn parsed_environment(scratch: &Scratch) -> Vec<(String, String)> {
    let text = scratch.awaited("environment.txt");
    let variables: Vec<(String, String)> = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(name, _)| PANE_VARIABLES.contains(name))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    assert_eq!(
        variables.len(),
        PANE_VARIABLES.len(),
        "{:?}",
        variables.len()
    );
    variables
}

#[test]
fn many_events_at_once_all_arrive_among_a_burst_of_starts() {
    let _counting = COUNTING.lock().unwrap_or_else(PoisonError::into_inner);
    const EVENTS: usize = 200;
    const STARTS: usize = 10;
    let scratch = Scratch::new("burst");
    let pipe = pipe_name("burst");
    let batch = pane_environment(&scratch);
    let report = scratch.file("program.json");
    let cmd = system32("cmd.exe");
    let batch = batch.to_str().expect("a path");
    // The last request is sent when every hook and start has ended: the events
    // that arrived are taken before it.
    let keys = format!("served:{} quit", STARTS + 1);
    let mut program = driver(&pipe, &[&cmd, "/d", "/k", batch], &keys, &report);
    let environment = parsed_environment(&scratch);
    let environment: Vec<(&str, &str)> = environment
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();

    let started = Instant::now();
    let mut hooks = Vec::with_capacity(EVENTS);
    let mut starts = Vec::with_capacity(STARTS);
    for number in 0..EVENTS {
        let mut child = spawn_hook(&environment, STOP.as_bytes());
        let spawned = Instant::now();
        hooks.push(std::thread::spawn(move || {
            child.wait().expect("the hook");
            let took = spawned.elapsed();
            silent(child);
            took
        }));
        if number % (EVENTS / STARTS) == 0 {
            let report = scratch.file(&format!("start{number}.json"));
            starts.push((driver(&pipe, &[&cmd], "quit", &report), report));
        }
    }
    let mut times: Vec<Duration> = hooks
        .into_iter()
        .map(|hook| hook.join().expect("the waiter"))
        .collect();
    times.sort();
    let slow = times.iter().filter(|&&took| took >= SURE).count() as u64;
    let taken = started.elapsed();
    println!(
        "{EVENTS} hooks and {STARTS} starts: {taken:?}, {slow} slow hooks, \
         hook times {:?} / {:?} / {:?}",
        times[0],
        times[EVENTS / 2],
        times[EVENTS - 1]
    );
    assert!(taken < LIMIT / 2, "{taken:?}");
    for (mut start, report) in starts {
        start.succeeds();
        assert_eq!(read_report(&report), r#"{"role":"sent"}"#);
    }
    request(&pipe);
    program.succeeds();
    let report = read_report(&report);
    let events = events_of(&report);
    let delivered = count(events, "delivered");
    println!("delivered {delivered}");
    assert!(
        delivered + slow >= EVENTS as u64,
        "{delivered} of {EVENTS}, {slow} slow"
    );
    assert_counts(events, [delivered, 0, 0, 0, 0, 0]);
    assert!(delivered <= EVENTS as u64, "{events}");
    // However loaded the machine, losing is the exception.
    assert!(delivered >= (EVENTS / 2) as u64, "{delivered} of {EVENTS}");
    let last = &report[report.find(r#""final":"#).expect("a final snapshot")..];
    assert_eq!(last.matches(r#""raise_requests":"#).count(), STARTS + 1);
}

/// What `wsl.exe` prints for `args` in `distro`.
fn in_distribution(distro: &str, args: &[&str]) -> String {
    let output = Command::new(system32("wsl.exe"))
        .args(["-d", distro, "-e"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("running wsl.exe");
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stdout)
        .expect("text")
        .trim()
        .to_owned()
}

/// The hook as WSL starts it, through interop, from a shell of a pane: what it
/// says of the pane is what the shell has, also where that is not what
/// `wsl.exe` was started with.
#[test]
#[ignore = "needs a WSL distribution named in T3K_TEST_WSL_DISTRO"]
fn the_hook_started_in_wsl_reports_the_pane_of_its_shell() {
    hook_in_wsl("wsl", false);
}

/// The same where the pane runs another shell and `wsl.exe` is started in it
/// by hand.
#[test]
#[ignore = "needs a WSL distribution named in T3K_TEST_WSL_DISTRO"]
fn the_hook_in_a_wsl_started_from_another_shell_reports_the_pane_too() {
    hook_in_wsl("wsl-by-hand", true);
}

/// Runs the hook in the distribution, in a pane of `wsl.exe` or, with
/// `through_cmd`, in a pane of `cmd.exe` that starts `wsl.exe`.
fn hook_in_wsl(tag: &str, through_cmd: bool) {
    let distro = std::env::var("T3K_TEST_WSL_DISTRO").expect("T3K_TEST_WSL_DISTRO");
    let scratch = Scratch::new(tag);
    let pipe = pipe_name(tag);
    scratch.write("prompt.json", PROMPT);
    scratch.write("stop.json", STOP);
    let linux = |path: &str| in_distribution(&distro, &["wslpath", "-a", path]);
    let script = scratch.write(
        "events.sh",
        &format!(
            r#"echo started
cd '{folder}' || exit 1
exe='{exe}'
"$exe" hook < prompt.json > out1.txt 2>&1
echo "1=$?" >> codes.txt
T3K_TOKEN=00000000000000000000000000000000 "$exe" hook < prompt.json > out2.txt 2>&1
echo "2=$?" >> codes.txt
T3K_PANE=p999 "$exe" hook < prompt.json > out3.txt 2>&1
echo "3=$?" >> codes.txt
env -u T3K_PANE "$exe" hook < prompt.json > out4.txt 2>&1
echo "4=$?" >> codes.txt
"$exe" hook < stop.json > out5.txt 2>&1
echo "5=$?" >> codes.txt
echo done > done.txt
sleep 60
"#,
            folder = linux(scratch.0.to_str().expect("a path")),
            exe = linux(EXE),
        ),
    );
    let report = scratch.file("program.json");
    let wsl = system32("wsl.exe");
    let script = linux(script.to_str().expect("a path"));
    let cmd = system32("cmd.exe");
    let mut program = vec![wsl.as_str(), "-d", &distro, "-e", "sh", &script];
    if through_cmd {
        program.splice(0..0, [cmd.as_str(), "/d", "/c"]);
    }
    let mut first = driver(&pipe, &program, "events:2 served:1 quit", &report);
    scratch.awaited("done.txt");
    let codes: Vec<String> = scratch
        .awaited("codes.txt")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(codes, ["1=0", "2=0", "3=0", "4=0", "5=0"]);
    for number in 1..=5 {
        let out = std::fs::read(scratch.file(&format!("out{number}.txt"))).expect("output");
        assert!(
            out.is_empty(),
            "{number}: {}",
            String::from_utf8_lossy(&out)
        );
    }
    request(&pipe);
    first.succeeds();
    let report = read_report(&report);
    let events = events_of(&report);
    assert_counts(events, [2, 1, 1, 0, 0, 0]);
    assert_eq!(
        events.matches(r#"{"pane":"p1","at":"#).count(),
        2,
        "{events}"
    );
}

/// Median and worst of the times of `run`, in milliseconds.
fn timed(what: &str, mut run: impl FnMut()) {
    const RUNS: usize = 100;
    let mut times: Vec<f64> = (0..RUNS)
        .map(|_| {
            let started = Instant::now();
            run();
            started.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!(
        "{what}: median {:.2} ms, p95 {:.2} ms, worst {:.2} ms ({RUNS} runs)",
        times[RUNS / 2],
        times[RUNS * 95 / 100],
        times[RUNS - 1]
    );
}

#[test]
#[ignore = "a measurement; run it in a release build with --nocapture"]
fn measure_the_hook() {
    let scratch = Scratch::new("measure");
    let pipe = pipe_name("measure");
    let batch = pane_environment(&scratch);
    let report = scratch.file("program.json");
    let cmd = system32("cmd.exe");
    let batch = batch.to_str().expect("a path");
    let mut program = driver(&pipe, &[&cmd, "/d", "/k", batch], "served:1 quit", &report);
    let environment = parsed_environment(&scratch);
    let environment: Vec<(&str, &str)> = environment
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let absent = pipe_name("measure-absent");
    let mut nobody = environment.clone();
    nobody.retain(|(name, _)| *name != "T3K_PIPE");
    nobody.push(("T3K_PIPE", &absent));
    // A stop whose input is large: the message is read and cut to its tail.
    let large = format!(
        r#"{{"hook_event_name":"Stop","last_assistant_message":"{}"}}"#,
        "word ".repeat(40_000)
    );
    println!("large input: {} bytes", large.len());

    for _ in 0..2 {
        timed("t3k --version", || {
            let output = Command::new(EXE)
                .arg("--version")
                .stdin(Stdio::piped())
                .output()
                .expect("running");
            assert!(output.status.success());
        });
        timed("hook, small input, program serving", || {
            silent(spawn_hook(&environment, STOP.as_bytes()));
        });
        timed("hook, 200 KB stop, program serving", || {
            silent(spawn_hook(&environment, large.as_bytes()));
        });
        timed("hook, small input, no program", || {
            silent(spawn_hook(&nobody, STOP.as_bytes()));
        });
        timed("hook, 200 KB stop, no program", || {
            silent(spawn_hook(&nobody, large.as_bytes()));
        });
        timed("hook outside a pane", || {
            silent(spawn_hook(&[], b""));
        });
    }
    request(&pipe);
    program.succeeds();
    assert_counts(events_of(&read_report(&report)), [400, 0, 0, 0, 0, 0]);
}
