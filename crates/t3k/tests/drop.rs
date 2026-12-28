//! Files dropped on a pane of a running application: the developer driver gives
//! the drag as the system would. Its window is never activated, no drag of the
//! system is made and nothing of the user's is reached.

use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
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
    let script = "cmd:pane.split:right wait:1500 dragenter:60,5 drop:60,5 wait:2500 snap quit";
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
        report.contains(r#"{"command":"drop:60,5","result":"taken"}"#),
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

/// Regression: a drop that came before the zone that copies did typed the
/// paths at the shell, and the Enter meant for the question about them ran
/// them, which opened a file on the desktop.
#[test]
fn the_driver_sends_no_enter_after_a_drop_that_typed_paths() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("drop-never-run");
    fs::create_dir_all(&folder).expect("a folder");
    // The folder is there, so that the driver takes the path for one that opens
    // something. The file is not: should the Enter be sent all the same, the
    // shell finds nothing to run.
    let missing = folder.join("no-such-file.t3k");
    // No zone copies in the pane of a shell with arguments of its own, so the
    // paths are typed.
    let script = "wait:2500 dragenter:120,5 drop:120,5 wait:2500 Enter wait:500 quit";
    let child = Command::new(EXE)
        .args(["dev", "workspace", "--shell", &cmd_exe()])
        .args(["--arg", "/d", "--arg", "/k", "--arg", "prompt $G"])
        .args(["--cells", "160x30", "--keys", script, "--run-ms", "30000"])
        .arg("--drop-file")
        .arg(&missing)
        .current_dir(&folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("starting the driver");
    let mut driver = Own(child);
    let mut stderr = driver.0.stderr.take().expect("a pipe");
    let reader = std::thread::spawn(move || {
        let mut said = String::new();
        stderr.read_to_string(&mut said).expect("what it said");
        said
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = driver.0.try_wait().expect("waiting for the driver") {
            break status;
        }
        assert!(started.elapsed() < LIMIT, "the driver did not end");
        std::thread::sleep(Duration::from_millis(50));
    };
    let said = reader.join().expect("the reader");
    assert!(!status.success(), "{status}: {said}");
    assert!(said.contains("a line end was not sent"), "{said}");
}

fn cmd_exe() -> String {
    let system = std::env::var("SystemRoot").expect("SystemRoot");
    format!(r"{system}\System32\cmd.exe")
}

/// A folder of one test with a stand-in for `ssh`: a copy of the command
/// prompt under that name, which opens no connection. It is run by its path
/// from there, so that no search finds the real one.
fn with_stand_in(test: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("drop-{test}"));
    fs::create_dir_all(&folder).expect("a folder");
    fs::copy(cmd_exe(), folder.join("ssh.exe")).expect("the stand-in");
    folder
}

/// Types the start of the stand-in, whose prompt is `far>`, at the shell of the
/// pane.
const START_SSH: &str = r"text:.\\ssh.exe\s/d\s/k\sprompt\sfar$G\r wait:2000";

/// Runs the driver with a command prompt that stands in `folder` and prompts
/// with `>`, and returns its report.
fn drive(folder: &Path, cells: &str, files: &[&str], script: &str) -> String {
    drive_with(folder, cells, files, script, &[])
}

/// [`drive`] with further arguments for the driver.
fn drive_with(
    folder: &Path,
    cells: &str,
    files: &[&str],
    script: &str,
    extra: &[&OsStr],
) -> String {
    let mut command = Command::new(EXE);
    command
        .args(["dev", "workspace", "--shell", &cmd_exe()])
        .args(["--arg", "/d", "--arg", "/k", "--arg", "prompt $G"]);
    for file in files {
        command.args(["--drop-file", file]);
    }
    let child = command
        .args(["--cells", cells, "--keys", script, "--run-ms", "90000"])
        .args(extra)
        .current_dir(folder)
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
        assert!(started.elapsed() < LIMIT * 3, "the driver did not end");
        std::thread::sleep(Duration::from_millis(50));
    };
    let report = reader.join().expect("the reader");
    assert!(status.success(), "{status}: {report}");
    assert!(report.contains(r#""took_focus":false"#), "{report}");
    assert!(report.contains(r#""ready_in_time":true"#), "{report}");
    report
}

/// The snapshots the script took, in order, and the one of its end.
fn snaps(report: &str) -> Vec<&str> {
    report.split(r#"{"layout":"#).skip(1).collect()
}

/// `text` as it is written in a report.
fn in_json(text: &str) -> String {
    text.replace('\\', r"\\").replace('"', "\\\"")
}

/// The last line of the only pane of a snapshot.
fn last_line(snap: &str) -> &str {
    lines_of(snap, "p1").last().copied().unwrap_or_default()
}

/// What the pane shows over its text.
fn overlay(snap: &str) -> &str {
    let key = r#""overlay":""#;
    let rest = &snap[snap.find(key).expect("an overlay") + key.len()..];
    &rest[..rest.find(r#"","unseen""#).expect("its end")]
}

const QUESTION: &str = "Shell at the far end? L = Linux, P = PowerShell, C = cmd, Esc = cancel";

// In a folder that does not exist: the driver sends no line end once a drop
// has typed the path of something that could be opened.
const NAMES: [&str; 4] = [
    r"C:\t3k-absent\it's.txt",
    r"C:\t3k-absent\R&D.txt",
    r"C:\t3k-absent\two words.txt",
    r"C:\t3k-absent\100%.txt",
];

#[test]
fn the_shell_at_the_far_end_is_asked_for_once_and_its_form_is_typed() {
    let folder = with_stand_in("far-end");
    // On the half that pastes whatever the look at the pane says.
    let drop = "dragenter:120,5 drop:120,5";
    let hover = "dragenter:5,5 wait:1500 dragover:5,5 snap";
    let script = [
        "wait:2500",
        START_SSH,
        // 0: what the zone says before any answer.
        "cmd:drop.forget_shell",
        hover,
        // 1: asked; 2: an answer that comes too early; 3: the answer.
        drop,
        "untilask snap L snap wait:1500 L wait:2500 snap Esc wait:500",
        // 4: the zone names the answer; 5: typed without a question.
        hover,
        "drop:5,5 wait:2500 snap Esc wait:500",
        // 6 and 7: asked again on demand, for the other two forms.
        "cmd:drop.forget_shell",
        drop,
        "untilask wait:1500 P wait:2500 snap Esc wait:500",
        "cmd:drop.forget_shell",
        drop,
        "untilask wait:1500 S-C wait:2500 snap Esc wait:500",
        // 8 and 9: the session ends, and the answer with it.
        "text:exit\\r wait:2000",
        hover,
        "drop:5,5 wait:2500 snap Esc wait:500",
        // 10 and 11: a new session is asked about, and Esc types nothing and
        // does not reach the program, which would clear its line.
        START_SSH,
        "text:keep",
        drop,
        "untilask snap wait:1000 Esc wait:1500 snap quit",
    ]
    .join(" ");
    let report = drive(&folder, "160x30", &NAMES, &script);
    let taken = snaps(&report);
    assert_eq!(taken.len(), 13, "{report}");

    let posix = r"far>'C:\t3k-absent\it'\''s.txt' 'C:\t3k-absent\R&D.txt' 'C:\t3k-absent\two words.txt' 'C:\t3k-absent\100%.txt'";
    let powershell = r"far>'C:\t3k-absent\it''s.txt' 'C:\t3k-absent\R&D.txt' 'C:\t3k-absent\two words.txt' 'C:\t3k-absent\100%.txt'";
    let cmd = r#""C:\t3k-absent\it's.txt" "C:\t3k-absent\R&D.txt" "C:\t3k-absent\two words.txt" "C:\t3k-absent\100"^%".txt""#;

    assert!(taken[0].contains("asks which shell is at the far end"));
    assert!(taken[0].contains(r#""far_end":null"#));
    for asked in [1, 2] {
        assert_eq!(overlay(taken[asked]), QUESTION, "{asked}");
        assert_eq!(last_line(taken[asked]), QUESTION, "{asked}");
    }
    assert_eq!(last_line(taken[3]), in_json(posix), "{report}");
    assert!(taken[3].contains(r#""far_end":"linux""#));
    assert!(taken[4].contains("for a Linux shell at the far end"));
    assert_eq!(last_line(taken[5]), in_json(posix), "{report}");
    assert_eq!(overlay(taken[5]), "");
    assert_eq!(last_line(taken[6]), in_json(powershell), "{report}");
    assert!(taken[6].contains(r#""far_end":"powershell""#));
    assert_eq!(last_line(taken[7]), in_json(&format!("far>{cmd}")));
    assert!(taken[7].contains(r#""far_end":"cmd""#));
    // At the shell of this machine nothing is asked and nothing remembered.
    assert!(taken[8].contains("Paste path nothing is run"), "{report}");
    assert!(taken[8].contains(r#""far_end":null"#));
    assert_eq!(last_line(taken[9]), in_json(&format!(">{cmd}")), "{report}");
    assert_eq!(overlay(taken[10]), QUESTION);
    assert_eq!(overlay(taken[11]), "", "{report}");
    assert_eq!(last_line(taken[11]), "far>keep", "{report}");

    let done = r#"{"command":"drop.forget_shell","result":"done"}"#;
    let disabled = r#"{"command":"drop.forget_shell","result":"disabled"}"#;
    assert_eq!(report.matches(done).count(), 2, "{report}");
    assert_eq!(report.matches(disabled).count(), 1, "{report}");
}

/// The text of the box of a drag in a snapshot, if there is one.
fn hint(snap: &str) -> Option<&str> {
    let key = r#""hint":{"#;
    let rest = &snap[snap.find(key)? + key.len()..];
    let words = r#""words":""#;
    let rest = &rest[rest.find(words)? + words.len()..];
    Some(&rest[..rest.find('"')?])
}

/// The frames drawn when each snapshot was taken.
fn frames(snap: &str) -> u64 {
    let key = r#","frames":"#;
    let at = snap.rfind(r#","pty_resizes""#).expect("the counts");
    let from = snap[..at].rfind(key).expect("the frames") + key.len();
    snap[from..at].parse().expect("a number")
}

#[test]
fn a_pane_too_small_for_the_reason_shows_it_in_a_box_that_does_not_cost_frames() {
    let folder = with_stand_in("hint");
    let moves: Vec<String> = (0..200)
        .map(|at| format!("dragover:{},{}", 3 + at % 7, 2 + at % 3))
        .collect();
    let moves = moves.join(" ");
    let script = format!(
        "wait:2500 dragenter:3,2 wait:1500 dragover:3,2 snap {moves} wait:500 snap \
         wait:1500 snap dragleave wait:500 snap dragenter:3,9 drop:3,9 wait:2500 snap quit"
    );
    let report = drive(&folder, "18x12", &[r"C:\p\a.txt"], &script);
    let taken = snaps(&report);
    // The folder of a shell that was given arguments of its own is unknown.
    let sentence = "No copying here: the folder of this shell is not known";
    assert_eq!(hint(taken[0]), Some(sentence), "{report}");
    // Moves inside the pane draw nothing, and neither does resting.
    assert_eq!(frames(taken[1]), frames(taken[0]), "{report}");
    assert_eq!(frames(taken[2]), frames(taken[0]), "{report}");
    assert_eq!(hint(taken[3]), None, "{report}");
    assert!(taken[3].contains(r#""drag":null"#), "{report}");
    // The zone that pastes works as ever.
    assert!(last_line(taken[4]).contains("a.txt"), "{report}");
}

#[test]
fn a_program_that_need_not_read_the_keyboard_is_not_asked_about() {
    let folder = with_stand_in("no-question");
    fs::copy(cmd_exe(), folder.join("docker.exe")).expect("the stand-in");
    let script = format!(
        "wait:2500 {} wait:2000 cmd:drop.forget_shell dragenter:120,5 wait:1500 dragover:120,5 \
         snap drop:120,5 wait:2500 snap quit",
        r"text:.\\docker.exe\s/d\s/k\sprompt\sfar$G\r"
    );
    let report = drive(&folder, "160x30", &[r"C:\p\R&D.txt"], &script);
    let taken = snaps(&report);
    assert!(taken[0].contains("Paste path nothing is run"), "{report}");
    let refused = "could run something at the far end";
    assert!(overlay(taken[1]).contains(refused), "{report}");
    assert!(lines_of(taken[1], "p1").contains(&"far>"), "{report}");
    assert!(!report.contains("Shell at the far end"), "{report}");
    let disabled = r#"{"command":"drop.forget_shell","result":"disabled"}"#;
    assert!(report.contains(disabled), "{report}");
}

/// A question about the far end that the pane has shown for long enough to be
/// answered. The files are let go at `cell`, on the half that pastes.
fn asked_and_read(cell: &str, script: &str) -> String {
    format!("wait:2500 {START_SSH} dragenter:{cell} drop:{cell} untilask wait:1500 {script}")
}

#[test]
fn a_question_of_a_minimised_window_is_read_anew() {
    let folder = with_stand_in("minimise");
    let script = asked_and_read(
        "75,2",
        "minimise wait:1500 restore L wait:300 snap wait:1500 L wait:2500 snap quit",
    );
    let report = drive(&folder, "100x20", &[r"C:\p\a.txt"], &script);
    let taken = snaps(&report);
    assert_eq!(overlay(taken[0]), QUESTION, "{report}");
    assert_eq!(overlay(taken[1]), "", "{report}");
    assert_eq!(last_line(taken[1]), r"far>'C:\\p\\a.txt'", "{report}");
}

/// Split into an upper pane with the question and a lower one, whose box of a
/// drag has room above it only: over the question.
const UNDER_THE_BOX: &str = "cmd:pane.split:down wait:2000 cmd:pane.focus:up wait:300";

#[test]
fn a_question_under_the_box_of_a_drag_is_read_anew() {
    let folder = with_stand_in("under-box");
    let script = format!(
        "{UNDER_THE_BOX} {} pane:1 dragenter:2,2 wait:1500 dragover:2,2 snap dragleave L \
         wait:300 snap wait:1500 L wait:2500 snap quit",
        asked_and_read("2,8", "")
    );
    let report = drive(&folder, "20x24", &[r"C:\p\a.txt"], &script);
    let taken = snaps(&report);
    assert!(hint(taken[0]).is_some(), "{report}");
    let asked = overlay(taken[1]);
    assert!(asked.contains("L/P/C"), "{report}");
    assert_eq!(overlay(taken[2]), "", "{report}");
    let typed = lines_of(taken[2], "p1").concat();
    assert!(typed.contains(r"'C:\\p\\a.txt'"), "{report}");
}

/// Under the box of a drag the other pane goes on writing: nothing of that may
/// be drawn over the box, and nothing of the box may stay behind it.
#[test]
fn what_lies_under_the_box_of_a_drag_is_not_drawn_over_it() {
    let folder = with_stand_in("redraw");
    let capture = folder.join("window.png");
    // The lower pane has the focus after the split and takes the text, the
    // drag is over the upper one, whose box lies on the first row of the lower,
    // which gets text by scrolling.
    let script = concat!(
        r"wait:2500 cmd:pane.split:down wait:2000 pane:0 dragenter:2,2 wait:1500 dragover:2,2 ",
        r"snap text:for\s/l\s%i\sin\s(1,1,40)\sdo\s@echo\syyyy%i\r wait:1500 snap ",
        "dragleave wait:800 snap quit",
    );
    let extra = [OsStr::new("--capture"), capture.as_os_str()];
    let report = drive_with(&folder, "20x24", &[r"C:\p\a.txt"], script, &extra);
    let taken = snaps(&report);
    assert!(hint(taken[0]).is_some(), "{report}");
    let first_row = lines_of(taken[1], "p2").first().copied();
    assert!(
        first_row.is_some_and(|row| row.starts_with("yyyy")),
        "{report}"
    );
    for snap in &taken[..3] {
        assert!(snap.contains(r#""drawn_is_current":true"#), "{report}");
    }
    assert_eq!(hint(taken[2]), None, "{report}");
}

#[test]
fn a_close_question_that_comes_under_the_box_waits_to_be_seen() {
    let folder = with_stand_in("close-under-box");
    let settings = folder.join("settings.json");
    fs::write(&settings, r#"{"confirm_close":"alive"}"#).expect("the settings");
    let script = format!(
        "wait:2500 {UNDER_THE_BOX} pane:1 dragenter:2,2 wait:1500 dragover:2,2 cmd:pane.close \
         wait:800 snap Enter wait:800 snap dragleave wait:500 Enter wait:1500 snap quit"
    );
    let extra = [OsStr::new("--settings"), settings.as_os_str()];
    let report = drive_with(&folder, "20x24", &[r"C:\p\a.txt"], &script, &extra);
    let taken = snaps(&report);
    assert!(hint(taken[0]).is_some(), "{report}");
    let panes = |snap: &str| snap.matches(r#","state":"running""#).count();
    assert_eq!((panes(taken[0]), panes(taken[1])), (2, 2), "{report}");
    assert!(overlay(taken[1]).starts_with("Close"), "{report}");
    assert_eq!(panes(taken[2]), 1, "{report}");
}

/// What a pane shows while a drop waits for the look at it. The tests below
/// slow that look down, in a pane that offers no copy once it has answered;
/// nothing is there to be opened under [`NAMES`].
const CHECKING: &str = "Checking what runs here before anything is copied";

/// Regression: a drop that came before the look had answered typed the paths,
/// and the Enter meant for a question about files ran them.
#[test]
fn a_drop_on_the_half_still_being_checked_types_nothing_and_keeps_enter() {
    let folder = with_stand_in("checking");
    let script = concat!(
        r"wait:2500 slowlook:4000 dragenter:5,5 snap drop:5,5 wait:500 text:echo\sran ",
        r"Enter S-Enter C-Enter C-m C-j text:\r wait:500 snap wait:6000 snap ",
        "Enter wait:1500 snap quit",
    );
    let report = drive(&folder, "160x30", &NAMES, script);
    let taken = snaps(&report);
    assert_eq!(taken.len(), 5, "{report}");
    assert!(
        taken[0].contains("Copy checking what runs here… Paste path nothing is run"),
        "{report}"
    );
    assert!(taken[1].contains(r#""drop_waits":true"#), "{report}");
    assert_eq!(overlay(taken[1]), CHECKING, "{report}");
    let refused = "nothing was copied or pasted: the folder of this shell is not known; \
                   drop the files again to paste their paths";
    assert_eq!(overlay(taken[2]), refused, "{report}");
    for snap in &taken[1..3] {
        let lines = lines_of(snap, "p1");
        assert!(lines.contains(&r">echo ran"), "{report}");
        assert!(!lines.contains(&"ran"), "{report}");
        assert!(!lines.concat().contains("t3k-absent"), "{report}");
    }
    // Refused, Enter is the shell's again.
    assert!(lines_of(taken[3], "p1").contains(&"ran"), "{report}");
}

#[test]
fn a_drop_on_the_half_that_pastes_does_not_wait_for_the_look() {
    let folder = with_stand_in("paste-half");
    let script = "wait:2500 slowlook:60000 dragenter:120,5 snap drop:120,5 wait:2500 snap quit";
    let report = drive(&folder, "160x30", &[r"C:\t3k-absent\a.txt"], script);
    let taken = snaps(&report);
    assert!(taken[0].contains("checking what runs here"), "{report}");
    assert!(taken[1].contains(r#""drop_waits":false"#), "{report}");
    assert!(
        last_line(taken[1]).contains(r"t3k-absent\\a.txt"),
        "{report}"
    );
}

#[test]
fn a_look_that_does_not_answer_ends_in_a_message_and_gives_enter_back() {
    let folder = with_stand_in("no-answer");
    let script = concat!(
        r"wait:2500 slowlook:60000 dragenter:5,5 drop:5,5 wait:13000 snap ",
        r"text:echo\sran Enter wait:1500 snap quit",
    );
    let report = drive(&folder, "160x30", &[r"C:\t3k-absent\a.txt"], script);
    let taken = snaps(&report);
    let late = "nothing was copied or pasted: what runs in this pane was not found out in time; \
                drop the files again";
    assert_eq!(overlay(taken[0]), late, "{report}");
    assert!(taken[0].contains(r#""drop_waits":false"#), "{report}");
    assert!(!lines_of(taken[0], "p1").concat().contains("t3k-absent"));
    assert!(lines_of(taken[1], "p1").contains(&"ran"), "{report}");
}
