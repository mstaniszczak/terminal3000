//! Files dropped on a pane of a running application: the developer driver gives
//! the drag as the system would. Its window is never activated, no drag of the
//! system is made and nothing of the user's is reached.

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
/// Generous: the first start of a shell on a busy machine takes seconds.
const LIMIT: Duration = Duration::from_secs(40);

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

/// The lines of the pane `id` in the snapshot of `report`, as written there,
/// without the empty ones at the end.
fn lines_of<'a>(report: &'a str, id: &str) -> Vec<&'a str> {
    let start = format!(r#"{{"id":"{id}","changes""#);
    let pane = &report[report.find(&start).expect("the pane in the snapshot")..];
    let key = r#""lines":[""#;
    let lines = &pane[pane.find(key).expect("its lines") + key.len()..];
    let lines = &lines[..lines.find(r#""]"#).expect("their end")];
    let mut lines: Vec<&str> = lines.split(r#"",""#).map(str::trim_end).collect();
    while lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

#[test]
fn a_dropped_path_is_typed_into_the_pane_under_the_pointer_and_not_run() {
    let system = std::env::var("SystemRoot").expect("SystemRoot");
    let cmd = format!(r"{system}\System32\cmd.exe");
    // The new pane, on the right, has the focus; the files are let go over the
    // left one. The file need not exist: its path is only typed.
    let script = "cmd:pane.split:right wait:1500 dragenter:5,5 drop:5,5 wait:2500 snap quit";
    let child = Command::new(EXE)
        .args(["dev", "workspace", "--shell", &cmd])
        // A short prompt, so that the line does not wrap.
        .args(["--arg", "/d", "--arg", "/k", "--arg", "prompt $G"])
        .args(["--cells", "160x30", "--keys", script, "--run-ms", "30000"])
        .args(["--drop-file", r"C:\project-a\dropped file.txt"])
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
    let started = Instant::now();
    let status = loop {
        if let Some(status) = driver.0.try_wait().expect("waiting for the driver") {
            break status;
        }
        assert!(started.elapsed() < LIMIT, "the driver did not end");
        std::thread::sleep(Duration::from_millis(50));
    };
    let report = reader.join().expect("the reader");
    assert!(status.success(), "{status}: {report}");

    assert!(
        report.contains(r#"{"command":"drop:5,5","result":"taken"}"#),
        "{report}"
    );
    assert!(report.contains(r#""took_focus":false"#), "{report}");
    assert!(report.contains(r#""drop_waits":false"#), "{report}");
    // The last line of the pane: had Enter been sent, more would follow it.
    let dropped = r#">\"C:\\project-a\\dropped file.txt\""#;
    let left = lines_of(&report, "p1");
    assert_eq!(left.last(), Some(&dropped), "{left:?}");
    let right = lines_of(&report, "p2");
    assert_eq!(right.last(), Some(&">"), "{right:?}");
}
