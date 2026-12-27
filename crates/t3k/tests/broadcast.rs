//! Typing into all panes of a tab of a running application, with real shells:
//! the developer driver gives the keys. Its window is never activated and
//! nothing of the user's is reached.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
/// Generous: the first start of a shell on a busy machine takes seconds.
const LIMIT: Duration = Duration::from_secs(120);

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

/// Runs the driver with `cmd` panes and returns its report.
fn drive(script: &str) -> String {
    let root = std::env::var("SystemRoot").expect("SystemRoot");
    let child = Command::new(EXE)
        .args(["dev", "workspace", "--shell"])
        .arg(format!(r"{root}\System32\cmd.exe"))
        .args(["--arg", "/d", "--arg", "/k", "--arg", "prompt $G"])
        .args(["--cells", "160x30", "--keys", script, "--run-ms", "90000"])
        .current_dir(Path::new(env!("CARGO_TARGET_TMPDIR")))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("starting the driver");
    let mut process = Own(child);
    let mut stdout = process.0.stdout.take().expect("a pipe");
    let report = std::thread::spawn(move || {
        let mut report = String::new();
        stdout.read_to_string(&mut report).expect("the report");
        report
    });
    let started = Instant::now();
    while process.0.try_wait().expect("waiting").is_none() {
        assert!(started.elapsed() < LIMIT, "the driver did not end");
        std::thread::sleep(Duration::from_millis(50));
    }
    let report = report.join().expect("the reader");
    let status = process.0.wait().expect("the status of the driver");
    assert!(status.success(), "{status}: {report}");
    assert!(report.contains(r#""took_focus":false"#), "{report}");
    report
}

/// Whether the pane `id` shows `line` as a line of its own in a snapshot.
fn shows(snap: &str, id: &str, line: &str) -> bool {
    let start = format!(r#"{{"id":"{id}","changes""#);
    let pane = &snap[snap.find(&start).expect("the pane in the snapshot")..];
    let key = r#""lines":[""#;
    let lines = &pane[pane.find(key).expect("its lines") + key.len()..];
    let lines = &lines[..lines.find(r#""]"#).expect("their end")];
    lines.split(r#"",""#).any(|found| found.trim_end() == line)
}

#[test]
fn what_is_typed_goes_to_both_panes_until_it_is_turned_off() {
    // The carets keep the typed line apart from what it prints.
    let report = drive(concat!(
        "wait:3000 cmd:pane.split:right wait:3000 cmd:tab.broadcast ",
        r"text:echo\sbo^th\r wait:2000 snap ",
        r"cmd:tab.broadcast text:echo\son^e\r wait:2000 snap quit",
    ));
    let snaps: Vec<&str> = report.split(r#"{"layout":"#).skip(1).collect();
    let [on, off, ..] = snaps[..] else {
        panic!("two snapshots: {report}");
    };

    assert!(on.contains(r#""broadcast":true"#), "{on}");
    assert!(shows(on, "p1", "both") && shows(on, "p2", "both"), "{on}");
    // The tab and the header of each pane say so.
    assert_eq!(on.matches("[ALL]").count(), 3, "{on}");

    assert!(off.contains(r#""broadcast":false"#), "{off}");
    assert!(!off.contains("[ALL]"), "{off}");
    // The second pane has the focus, after the split.
    assert!(!shows(off, "p1", "one") && shows(off, "p2", "one"), "{off}");
}
