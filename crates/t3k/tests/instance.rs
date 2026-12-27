//! One program per user: bare starts that find one, and commands that start
//! one. Every program here is the developer driver on a pipe of its own: its
//! windows are never activated, it ends by its script or its time limit, and
//! nothing of the user's is reached.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
/// Generous: twenty windows and their shells on a busy machine, which can take
/// some seconds each.
const LIMIT: Duration = Duration::from_secs(200);
/// The time limit of every program started here. One that ends by it while
/// starts still wait for it would turn them into programs of their own.
const RUN_MS: &str = "180000";

fn pipe_name(tag: &str) -> String {
    format!(r"\\.\pipe\t3k-one-{}-{tag}", std::process::id())
}

fn cmd() -> String {
    let system = std::env::var("SystemRoot").expect("SystemRoot");
    format!(r"{system}\System32\cmd.exe")
}

/// A folder of one test under the build output, removed with the value.
struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let name = format!("one-{}-{tag}", std::process::id());
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::create_dir_all(&path).expect("a folder");
        Self(path)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // The folder holds what this test wrote and nothing else.
        let _ = std::fs::remove_dir_all(&self.0);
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
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(status.success(), "{status}");
    }
}

/// A bare start under `pipe` from `folder`, which plays `script` if it becomes
/// the program.
fn bare(pipe: &str, script: &str, report: &Path, folder: &Path) -> Own {
    let child = Command::new(EXE)
        .args(["dev", "workspace", "--instance", "bare", "--pipe", pipe])
        .args(["--shell", &cmd(), "--cells", "200x12", "--run-ms", RUN_MS])
        .args(["--keys", script, "--report"])
        .arg(report)
        .current_dir(folder)
        .env_remove("T3K_PANE")
        .env_remove("T3K_INSTANCE")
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

/// How many windows were open at the end, none of which took the focus.
fn windows_of(report: &str) -> usize {
    assert!(report.contains(r#""took_focus":false"#), "{report}");
    let last = &report[report.find(r#""final":"#).expect("a final snapshot")..];
    last.matches(r#""raise_requests":"#).count()
}

/// Waits until something serves `pipe`: `focus` on a window nobody has is
/// refused then, and changes nothing.
fn until_served(pipe: &str) {
    let started = Instant::now();
    while command(pipe, &["focus", "--window", "w99"], None, None)
        .status
        .code()
        == Some(3)
    {
        assert!(started.elapsed() < LIMIT, "nothing serves");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// An elevated process ignores the variable that puts the developer driver in
/// the place of the program: a test that lets a command start one would open
/// the real one, activated and for good.
fn assert_not_elevated() {
    let system = std::env::var("SystemRoot").expect("SystemRoot");
    let groups = Command::new(format!(r"{system}\System32\whoami.exe"))
        .arg("/groups")
        .output()
        .expect("running whoami");
    // The mandatory level of elevated processes.
    assert!(
        !text(&groups.stdout).contains("S-1-16-12288"),
        "run these tests from a shell that is not elevated"
    );
}

/// A command on `pipe` with its output captured. A program it starts is the
/// driver with `driver`, one argument on each line.
fn command(pipe: &str, args: &[&str], driver: Option<&str>, folder: Option<&Path>) -> Output {
    let mut command = Command::new(EXE);
    command
        .args(args)
        .env("T3K_PIPE", pipe)
        .env_remove("T3K_PANE")
        .env_remove("T3K_INSTANCE")
        .current_dir(folder.unwrap_or(Path::new(env!("CARGO_TARGET_TMPDIR"))))
        .stdin(Stdio::null());
    if driver.is_some() {
        assert_not_elevated();
    }
    match driver {
        Some(lines) => command.env("T3K_DEV_INSTANCE", lines),
        // Never the program of the user, also if a test goes wrong.
        None => command.env("T3K_DEV_INSTANCE", "--run-ms\n1"),
    };
    command.output().expect("running the command")
}

fn driver(script: &str, report: &Path) -> String {
    let (shell, report) = (cmd(), report.display());
    format!("--shell\n{shell}\n--run-ms\n{RUN_MS}\n--report\n{report}\n--keys\n{script}")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn twenty_starts_at_once_are_one_program_with_twenty_windows() {
    let pipe = pipe_name("twenty");
    let scratch = Scratch::new("twenty");
    let reports: Vec<PathBuf> = (0..20)
        .map(|n| scratch.file(&format!("{n}.json")))
        .collect();
    let mut starters: Vec<Own> = reports
        .iter()
        .map(|report| bare(&pipe, "served:19 wait:200 quit", report, &scratch.0))
        .collect();
    starters.iter_mut().for_each(Own::succeeds);
    let reports: Vec<String> = reports.iter().map(|path| read_report(path)).collect();
    let sent = |report: &&String| report.as_str() == r#"{"role":"sent"}"#;
    assert_eq!(reports.iter().filter(sent).count(), 19);
    let program = reports.iter().find(|report| !sent(report)).expect("one");
    assert_eq!(windows_of(program), 20);
}

#[test]
fn a_second_start_opens_its_window_in_its_own_folder() {
    let pipe = pipe_name("folder");
    let scratch = Scratch::new("folder");
    let folder = scratch.file("project-a");
    std::fs::create_dir_all(&folder).expect("a folder");
    let report = scratch.file("first.json");
    let mut first = bare(&pipe, "served:2 wait:3000 quit", &report, &scratch.0);
    until_served(&pipe);
    let second = scratch.file("second.json");
    bare(&pipe, "quit", &second, &folder).succeeds();
    assert_eq!(read_report(&second), r#"{"role":"sent"}"#);
    first.succeeds();
    let report = read_report(&report);
    assert_eq!(windows_of(&report), 2);
    // The prompt of the shell in the new window.
    assert!(report.contains(r"project-a>"), "{report}");
}

/// However a start finds the program before it, it ends in exactly one window:
/// its own or one of a program that takes it.
#[test]
fn a_start_beside_a_closing_program_gets_exactly_one_window() {
    let pipe = pipe_name("closing");
    let scratch = Scratch::new("closing");
    let mut reports = vec![scratch.file("first.json")];
    let mut first = bare(&pipe, "wait:400 quit", &reports[0], &scratch.0);
    until_served(&pipe);
    let mut programs = Vec::new();
    let mut start = |number: usize| {
        let report = scratch.file(&format!("{number}.json"));
        let program = bare(&pipe, "wait:300 quit", &report, &scratch.0);
        reports.push(report);
        program
    };
    // Some find it serving, some closing, some gone.
    for number in 0..8 {
        std::thread::sleep(Duration::from_millis(150));
        programs.push(start(number));
    }
    first.succeeds();
    // This one is sure to come after it.
    programs.push(start(8));
    programs.iter_mut().for_each(Own::succeeds);
    let reports: Vec<String> = reports.iter().map(|path| read_report(path)).collect();
    let own: Vec<&String> = reports
        .iter()
        .filter(|report| report.as_str() != r#"{"role":"sent"}"#)
        .collect();
    // The first, and at least one that took its place.
    assert!(own.len() >= 2, "{}", own.len());
    let windows: usize = own.iter().map(|report| windows_of(report)).sum();
    assert_eq!(windows, reports.len());
}

/// Runs a command that starts the program, and returns its output. The command
/// must be done while the program still runs, which it would not be if the
/// program held on to the captured output.
fn starting(pipe: &str, args: &[&str], report: &Path) -> (i32, String) {
    let lines = driver("served:2 quit", report);
    let output = command(pipe, args, Some(&lines), None);
    assert!(!report.exists(), "the command waited for the program");
    let code = output.status.code().expect("an exit code");
    assert_eq!(code, 0, "{}", text(&output.stderr));
    (code, text(&output.stdout))
}

/// Sends the second request, which ends the program. It is refused, so that it
/// raises and changes nothing.
fn end(pipe: &str, report: &Path) -> String {
    let output = command(pipe, &["focus", "--window", "w99"], None, None);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    read_report(report)
}

#[test]
fn new_window_and_new_tab_start_the_program_with_just_what_they_ask_for() {
    let scratch = Scratch::new("start");
    for (tag, verb) in [("window", "new-window"), ("tab", "new-tab")] {
        let pipe = pipe_name(tag);
        let report = scratch.file(&format!("{tag}.json"));
        let (_, answer) = starting(&pipe, &[verb, "--name", "tests"], &report);
        assert_eq!(answer.lines().count(), 1, "{answer}");
        assert!(
            answer.contains(r#""window":"w1","tab":"t1","pane":"p1""#),
            "{answer}"
        );
        let report = end(&pipe, &report);
        assert_eq!(windows_of(&report), 1);
        assert!(report.contains(r#""panes":1,"#), "{report}");
        assert!(report.contains(r#""name":"tests""#), "{report}");
        // Asked to the front, and not shown behind what is typed in.
        let shown = r#""raise_requests":1,"background_shows":0"#;
        assert!(report.contains(shown), "{report}");
    }
}

#[test]
fn a_program_started_without_focus_shows_its_window_behind() {
    let pipe = pipe_name("behind");
    let scratch = Scratch::new("behind");
    let report = scratch.file("behind.json");
    starting(&pipe, &["new-window", "--no-focus"], &report);
    let report = end(&pipe, &report);
    assert_eq!(windows_of(&report), 1);
    let shown = r#""raise_requests":0,"background_shows":1"#;
    assert!(report.contains(shown), "{report}");
}

#[test]
fn open_starts_the_program_with_the_windows_of_the_layout() {
    let pipe = pipe_name("open");
    let scratch = Scratch::new("open");
    let layout = scratch.file("project-a.json");
    let text = r#"{"version":1,"windows":[{"tabs":[{"root":{"name":"a"}}]},
        {"tabs":[{"root":{"name":"b"}}]}]}"#;
    std::fs::write(&layout, text).expect("the layout");
    let report = scratch.file("open.json");
    let path = layout.to_str().expect("a path");
    let (_, answer) = starting(&pipe, &["open", "--layout", path], &report);
    assert!(answer.contains(r#""w2""#), "{answer}");
    let report = end(&pipe, &report);
    assert_eq!(windows_of(&report), 2);
    assert!(report.contains(r#""panes":2,"#), "{report}");
}

#[test]
fn a_refused_layout_leaves_no_program_behind() {
    let pipe = pipe_name("refused");
    let scratch = Scratch::new("refused");
    let layout = scratch.file("project-a.json");
    let text_of = r#"{"version":1,"windows":[{"tabs":[{"root":{"shell":"project-a"}}]}]}"#;
    std::fs::write(&layout, text_of).expect("the layout");
    let report = scratch.file("refused.json");
    let path = layout.to_str().expect("a path");
    let lines = driver("served:1 quit", &report);
    let output = command(&pipe, &["open", "--layout", path], Some(&lines), None);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains(r#""ok":false"#));
    // The command waits for the program it started to end.
    let written = std::fs::read_to_string(&report).expect("the program has ended");
    assert_eq!(written, r#"{"role":"refused"}"#);
    let after = command(&pipe, &["focus", "--window", "w1"], None, None);
    assert_eq!(after.status.code(), Some(3));
}

#[test]
fn split_starts_nothing() {
    let pipe = pipe_name("split");
    let scratch = Scratch::new("split");
    let report = scratch.file("split.json");
    let lines = driver("quit", &report);
    let output = command(&pipe, &["split"], Some(&lines), None);
    assert_eq!(output.status.code(), Some(3), "{}", text(&output.stderr));
    std::thread::sleep(Duration::from_millis(500));
    assert!(!report.exists());
}
