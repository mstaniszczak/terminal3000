//! The control commands against a running application: the developer driver
//! serves a pipe of its own, the program as a client asks on it. Its windows are
//! never activated and nothing of the user's is reached.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
/// Generous: the first start of a shell on a busy machine takes seconds.
const LIMIT: Duration = Duration::from_secs(20);
/// The requests the running application answers in the test below; the driver
/// goes on to the user's split after the last one.
const REQUESTS: usize = 16;

fn pipe_name(tag: &str) -> String {
    format!(r"\\.\pipe\t3k-test-{}-{tag}", std::process::id())
}

/// The program as a client of `pipe`, typed in the pane `from`, a pane and the
/// stamp of its instance, or outside of any.
fn client(pipe: &str, args: &[&str], from: Option<(&str, &str)>) -> Output {
    let mut command = Command::new(EXE);
    command
        .args(args)
        .env("T3K_PIPE", pipe)
        .env_remove("T3K_PANE")
        .env_remove("T3K_INSTANCE")
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .stdin(Stdio::null());
    if let Some((pane, instance)) = from {
        command.env("T3K_PANE", pane).env("T3K_INSTANCE", instance);
    }
    command.output().expect("running the client")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The exit code and the line on standard output. While nothing serves the name
/// nothing is sent to it, so it is asked again, for [`LIMIT`] at most.
fn asked_from(pipe: &str, args: &[&str], from: Option<(&str, &str)>) -> (i32, String) {
    let started = Instant::now();
    let output = loop {
        let output = client(pipe, args, from);
        if output.status.code() != Some(3) || started.elapsed() > LIMIT {
            break output;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let code = output.status.code().expect("an exit code");
    println!(
        "t3k {args:?} -> {code}\n  out: {}\n  err: {}",
        text(&output.stdout).trim_end(),
        text(&output.stderr).trim_end()
    );
    (code, text(&output.stdout))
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

#[test]
fn a_command_without_a_running_instance_says_so() {
    let pipe = pipe_name("absent");
    let output = client(&pipe, &["focus", "--pane", "p1"], None);
    assert_eq!(output.status.code(), Some(3), "{}", text(&output.stderr));
    assert!(output.stdout.is_empty());
    assert!(text(&output.stderr).contains("is not running"));
}

#[test]
fn a_bad_pipe_name_is_a_usage_error() {
    let output = client("project-a", &["split"], None);
    assert_eq!(output.status.code(), Some(2), "{}", text(&output.stderr));
}

/// The part of `report` about the pane `id` in a snapshot.
fn pane_of<'a>(report: &'a str, id: &str) -> &'a str {
    let start = format!(r#"{{"id":"{id}","changes""#);
    let at = report.find(&start).expect("the pane in the snapshot");
    let rest = &report[at + start.len()..];
    &rest[..rest.find(r#"{"id":""#).unwrap_or(rest.len())]
}

#[test]
fn the_commands_act_on_a_running_instance() {
    let pipe = pipe_name("acts");
    let system = std::env::var("SystemRoot").expect("SystemRoot");
    let cmd = format!(r"{system}\System32\cmd.exe");
    let script = format!("served:{REQUESTS} cmd:pane.split:right wait:300 quit");
    let child = Command::new(EXE)
        .args(["dev", "workspace", "--pipe", &pipe, "--shell", &cmd])
        .args(["--keys", &script, "--run-ms", "30000"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("starting the driver");
    let mut driver = Own(child);
    let mut stdout = driver.0.stdout.take().expect("a pipe");
    let reader = std::thread::spawn(move || {
        let mut report = String::new();
        stdout.read_to_string(&mut report).expect("the report");
        report
    });

    let mut requests = 0;
    let mut ask = |args: &[&str], from: Option<(&str, &str)>, code: i32, reply: &[&str]| {
        requests += 1;
        let answer = asked_from(&pipe, args, from);
        assert_eq!(answer.0, code, "{args:?}: {}", answer.1);
        assert_eq!(answer.1.lines().count(), 1, "{args:?}");
        for part in reply {
            assert!(answer.1.contains(part), "{args:?}: {part}: {}", answer.1);
        }
    };
    // Written by the shell of the new pane, in the folder of the client.
    let stamp_name = format!("stamp-{}.txt", std::process::id());
    let stamp_file = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&stamp_name);
    let _ = std::fs::remove_file(&stamp_file);
    let run = format!("echo ok-%OS%& >{stamp_name} echo %T3K_INSTANCE%");
    ask(
        &["split", "--size", "30", "--name", "tests", "--run", &run],
        None,
        0,
        &[r#""pane":"p2""#],
    );
    let started = Instant::now();
    let instance = loop {
        match std::fs::read_to_string(&stamp_file) {
            Ok(text) if text.ends_with('\n') => break text.trim().to_owned(),
            _ => assert!(started.elapsed() < LIMIT, "the line was not run"),
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = std::fs::remove_file(&stamp_file);

    let first = [r#""tab":"t1","pane":"p1""#];
    ask(&["focus", "--pane", "p1"], None, 0, &first);
    // Neither becomes the shown tab: one asks for it, one comes from a pane
    // that does not have the focus. `focus --window` answers what is shown.
    ask(&["new-tab", "--no-focus"], None, 0, &[r#""pane":"p3""#]);
    ask(&["focus", "--window", "w1"], None, 0, &first);
    let background = Some(("p2", instance.as_str()));
    ask(&["new-tab"], background, 0, &[r#""pane":"p4""#]);
    ask(&["focus", "--window", "w1"], None, 0, &first);

    ask(
        &["new-window", "--name", "apart", "--no-focus"],
        None,
        0,
        &[r#""window":"w2""#, r#""pane":"p5""#],
    );
    // The window used last is still the first, also after the second was
    // brought to the front by a request.
    ask(&["new-tab", "--no-focus"], None, 0, &[r#""window":"w1""#]);
    ask(&["focus", "--window", "w2"], None, 0, &[r#""pane":"p5""#]);
    ask(&["new-tab", "--no-focus"], None, 0, &[r#""window":"w1""#]);

    ask(&["focus", "--pane", "p99"], None, 1, &["no_such_pane"]);
    ask(
        &["split", "--shell", "project-a"],
        None,
        1,
        &["unknown_shell"],
    );

    // A program instead of a shell, in a tab that is shown: the caller is not
    // known.
    ask(
        &["new-tab", "--", &cmd, "/c", "pause"],
        None,
        0,
        &[r#""pane":"p8""#],
    );
    ask(&["focus", "--window", "w1"], None, 0, &[r#""pane":"p8""#]);
    // A split of it starts the shell, and so does the user's below.
    ask(&["split"], None, 0, &[r#""pane":"p9""#]);
    ask(&["focus", "--pane", "p8"], None, 0, &[r#""pane":"p8""#]);
    assert_eq!(requests, REQUESTS);

    let started = Instant::now();
    let status = loop {
        if let Some(status) = driver.0.try_wait().expect("waiting for the driver") {
            break status;
        }
        assert!(started.elapsed() < LIMIT, "the driver did not end");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status}");
    let report = reader.join().expect("the reader");
    assert!(report.contains(r#""took_focus":false"#), "{report}");
    assert!(
        report.contains(r#""steps_total":4,"steps_run":4"#),
        "{report}"
    );
    let last = &report[report.find(r#""final":"#).expect("a final snapshot")..];

    // Typed as `%OS%`, so this is what the shell printed.
    let split = pane_of(last, "p2");
    let lines = &split[split.find(r#""lines":"#).expect("lines")..];
    assert!(lines.contains("ok-Windows_NT"), "{split}");

    assert!(pane_of(last, "p8").contains(r#""instead_of_shell":true"#));
    for shell in ["p9", "p10"] {
        let pane = pane_of(last, shell);
        assert!(pane.contains(r#""instead_of_shell":false"#), "{pane}");
        assert!(pane.contains(r#""args":[]"#), "{pane}");
    }

    // Raised once, by `focus --window w2`, and not by `new-window --no-focus`.
    let second = &last[last.find(r#""id":"w2","focus""#).expect("the window")..];
    let second = &second[..second.find('}').unwrap_or(second.len())];
    assert!(second.contains(r#""raise_requests":1"#), "{second}");
    assert!(report.contains(r#""name":"apart""#), "{report}");
}
