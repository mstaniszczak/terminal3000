//! Ctrl+click on a link in a running application, with a real shell: the
//! developer driver moves the mouse. No developer command opens an address; it
//! only says which it would have.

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

/// Runs the driver with a `cmd` pane and returns its report.
fn drive(script: &str) -> String {
    let root = std::env::var("SystemRoot").expect("SystemRoot");
    let child = Command::new(EXE)
        .args(["dev", "workspace", "--shell"])
        .arg(format!(r"{root}\System32\cmd.exe"))
        .args(["--arg", "/d", "--arg", "/k", "--arg", "prompt $G"])
        .args(["--cells", "80x20", "--keys", script, "--run-ms", "90000"])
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

#[test]
fn a_link_is_underlined_with_ctrl_and_a_click_hands_it_on() {
    // The caret keeps the typed line apart from what it prints, which is on
    // the third row of the cleared screen.
    let report = drive(concat!(
        r"wait:3000 text:cls\r wait:1000 text:echo\shttps://exa^mple.com/one\r ",
        "untiltext:https://example.com/one wait:500 ",
        "move:3,2 snap ctrl:down snap ctrl:up snap C-click:3,2 snap click:3,2 snap quit",
    ));
    let snaps: Vec<&str> = report.split(r#"{"layout":"#).skip(1).collect();
    let [resting, held, released, clicked, plain, ..] = snaps[..] else {
        panic!("five snapshots: {report}");
    };
    let none = |snap: &str| {
        assert!(snap.contains(r#""cursor":"arrow""#), "{snap}");
        assert!(snap.contains(r#""link":"""#), "{snap}");
        assert!(snap.contains(r#""underlined":[]"#), "{snap}");
    };
    let on_link = |snap: &str| {
        assert!(snap.contains(r#""cursor":"hand""#), "{snap}");
        assert!(
            snap.contains(r#""link":"https://example.com/one""#),
            "{snap}"
        );
        assert!(snap.contains(r#""underlined":["2:0-22"]"#), "{snap}");
    };
    let opened = r#""opened":["https://example.com/one"]"#;

    none(resting);
    on_link(held);
    none(released);
    assert!(held.contains(r#""opened":[]"#), "{held}");
    on_link(clicked);
    assert!(clicked.contains(opened), "{clicked}");
    // Without Ctrl a click is what it was.
    none(plain);
    assert!(plain.contains(opened), "{plain}");
}
