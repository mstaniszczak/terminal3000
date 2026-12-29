//! Files sent through a pane of a running application to a stand-in for the
//! far end of a session: a copy of the program under the name `ssh.exe`, which
//! the environment makes the model of that far end. The developer driver gives
//! the drag as the system would. No network and no WSL are used, the window is
//! never activated and nothing of the user's is reached.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
const VARIABLE: &str = "T3K_DEV_FAR_END";
const LIMIT: Duration = Duration::from_secs(150);
/// A cell of the left half of a pane, where the zone that sends is.
const ZONE: &str = "5,5";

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

/// The folders of one test: `from` holds what is dropped, `near` is where the
/// shell of the pane stands and holds the stand-in, `app` is the folder at the
/// far end. All of it is removed at the end.
struct Place {
    root: PathBuf,
    from: PathBuf,
    near: PathBuf,
    app: PathBuf,
}

impl Place {
    fn new(test: &str) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("send-{test}"));
        // What an earlier run of this test left.
        if root.exists() {
            fs::remove_dir_all(&root).expect("removing the folder of an earlier run");
        }
        let (from, near, app) = (root.join("from"), root.join("near"), root.join("app"));
        for folder in [&from, &near, &app] {
            fs::create_dir_all(folder).expect("a folder");
        }
        fs::copy(EXE, near.join("ssh.exe")).expect("the stand-in");
        Self {
            root,
            from,
            near,
            app,
        }
    }

    fn source(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.from.join(name);
        fs::write(&path, bytes).expect("a source file");
        path
    }

    fn report(&self) -> PathBuf {
        self.root.join("far.json")
    }

    /// What the far end last said of itself.
    fn far(&self) -> String {
        fs::read_to_string(self.report()).expect("the report of the far end")
    }

    fn arrived(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.app.join(name)).ok()
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // A process that is just ending may still hold the stand-in.
        for _ in 0..50 {
            if fs::remove_dir_all(&self.root).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

/// Runs the driver with `cmd.exe` in the pane and returns its report.
fn drive(place: &Place, cells: &str, faults: &[&str], files: &[&Path], script: &str) -> String {
    let root = std::env::var("SystemRoot").expect("SystemRoot");
    let mut far = vec![
        "--folder".to_owned(),
        place.app.display().to_string(),
        "--report".to_owned(),
        place.report().display().to_string(),
    ];
    for fault in faults {
        if fault.starts_with("--") {
            far.push((*fault).to_owned());
        } else {
            far.extend(["--fault".to_owned(), (*fault).to_owned()]);
        }
    }
    // Were it missing, the shell of the pane would find the real program.
    let stand_in = place.near.join("ssh.exe");
    assert!(stand_in.is_file(), "{}", stand_in.display());
    let settings = place.root.join("settings.json");
    // A shortcut that moves the pane, for a test that presses it.
    let keys = r#""shortcuts":{"pane.move:new-window":["Ctrl+Shift+M"]}"#;
    let text = format!(r#"{{"confirm_close":"alive",{keys}}}"#);
    fs::write(&settings, text).expect("the settings");
    let mut command = Command::new(EXE);
    command
        .args(["dev", "workspace", "--shell"])
        .arg(format!(r"{root}\System32\cmd.exe"))
        .args(["--arg", "/d", "--settings"])
        .arg(settings);
    for file in files {
        command.arg("--drop-file").arg(file);
    }
    let child = command
        .args(["--cells", cells, "--keys", script, "--run-ms", "120000"])
        .current_dir(&place.near)
        .env(VARIABLE, far.join("\n"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("starting the driver");
    let mut process = Own(child);
    let mut stdout = process.0.stdout.take().expect("a pipe");
    let reader = std::thread::spawn(move || {
        let mut report = String::new();
        stdout.read_to_string(&mut report).expect("the report");
        report
    });
    let started = Instant::now();
    while process.0.try_wait().expect("waiting").is_none() {
        assert!(started.elapsed() < LIMIT, "the driver did not end");
        std::thread::sleep(Duration::from_millis(50));
    }
    let report = reader.join().expect("the reader");
    let status = process.0.wait().expect("the status of the driver");
    assert!(status.success(), "{status}: {report}");
    assert!(report.contains(r#""took_focus":false"#), "{report}");
    report
}

/// Starts the stand-in from the shell of the pane, once the prompt of
/// `cmd.exe` is there, and waits for that of the stand-in. The host is one that
/// cannot resolve.
const ENTER_SSH: &str = r"untiltext:near> text:.\\ssh.exe\sweb1.invalid Enter untiltext:far$";

/// A cell of the right half of a pane, where the zone that pastes is.
const PASTE: &str = "120,5";

/// Starts the stand-in, drops the files on the zone that sends and waits for
/// the question, long enough for an Enter to count.
fn drop_and_ask() -> String {
    format!("{ENTER_SSH} dragenter:{ZONE} untilsend snap drop:{ZONE} untilask wait:1500 snap")
}

/// A file that takes long to send.
fn large(len: usize) -> Vec<u8> {
    (0..=255).cycle().take(len).collect()
}

#[test]
fn files_are_sent_after_a_yes_and_the_zone_only_shows_over_a_session() {
    let place = Place::new("happy");
    let bytes = large(20_000);
    let first = place.source("first.bin", &bytes);
    let second = place.source("second file.txt", b"two");
    // Before the stand-in runs there is no zone that sends.
    let script = format!(
        "untiltext:near> dragenter:{ZONE} wait:2000 dragover:{ZONE} snap dragleave \
         {} Enter untilsent wait:1500 snap quit",
        drop_and_ask()
    );
    let report = drive(&place, "160x30", &[], &[&first, &second], &script);
    assert_eq!(report.matches(r#""sends":false"#).count(), 1, "{report}");
    assert!(report.contains(r#""sends":true"#), "{report}");
    assert!(report.contains("Send files here"), "{report}");
    assert!(report.contains("through ssh; asks first"), "{report}");
    let question = r#"to the shell at \"far$\"? Enter = send, Esc = cancel"#;
    assert!(
        report.contains("Send 2 files (19 KB) through ssh"),
        "{report}"
    );
    assert!(report.contains(question), "{report}");
    assert_eq!(place.arrived("first.bin"), Some(bytes), "{report}");
    assert_eq!(place.arrived("second file.txt"), Some(b"two".to_vec()));
    let told = "Sent to app through ssh: copied 2, overwritten 0, skipped 0, failed 0";
    assert!(report.contains(told), "{report}");
    let far = place.far();
    assert!(far.contains(r#""ran_at_shell":[]"#), "{far}");
    assert!(far.contains(r#""echo":true"#), "{far}");
}

#[test]
fn a_no_types_nothing() {
    let place = Place::new("no");
    let file = place.source("a.txt", b"a");
    let script = format!("{} Esc wait:1500 snap quit", drop_and_ask());
    let report = drive(&place, "160x30", &[], &[&file], &script);
    assert!(
        report.contains(r#""overlay":"nothing was sent""#),
        "{report}"
    );
    assert_eq!(place.arrived("a.txt"), None);
    let far = place.far();
    assert!(far.contains(r#""ran_at_shell":[]"#), "{far}");
}

#[test]
fn keys_and_pastes_stay_out_of_a_send_and_ctrl_c_cancels_it() {
    let place = Place::new("cancel");
    let small = place.source("small.txt", b"small");
    let big = place.source("big.bin", &large(3_000_000));
    let script = format!(
        "{} Enter untilsending:20000 text:xyz x Enter Esc C-S-v wait:500 snap \
         C-c untilsent wait:1500 snap quit",
        drop_and_ask()
    );
    let report = drive(&place, "160x30", &[], &[&small, &big], &script);
    assert!(report.contains("Sending "), "{report}");
    assert!(report.contains("Ctrl+C = cancel"), "{report}");
    let pasted = "nothing was pasted: files are being sent through this pane";
    assert!(report.contains(pasted), "{report}");
    let told = "Send to app cancelled: copied 1, overwritten 0, skipped 0, failed 0, not sent 1";
    assert!(report.contains(told), "{report}");
    assert_eq!(place.arrived("small.txt"), Some(b"small".to_vec()));
    assert_eq!(place.arrived("big.bin"), None);
    let far = place.far();
    assert!(far.contains(r#""ran_at_shell":[]"#), "{far}");
    assert!(far.contains(r#""echo":true"#), "{far}");
}

#[test]
fn a_file_in_the_way_is_replaced_only_after_a_second_yes() {
    let place = Place::new("overwrite");
    let file = place.source("there.txt", b"new");
    fs::write(place.app.join("there.txt"), "old").expect("the file in the way");
    let script = format!(
        "{} Enter wait:300 untilask wait:1500 snap Enter untilsent wait:1000 snap quit",
        drop_and_ask()
    );
    let report = drive(&place, "160x30", &[], &[&file], &script);
    let question = "Overwrite 1 of 1 file in app? Enter = overwrite, Esc = cancel";
    assert!(report.contains(question), "{report}");
    assert!(report.contains("copied 0, overwritten 1"), "{report}");
    assert_eq!(place.arrived("there.txt"), Some(b"new".to_vec()));
}

#[test]
fn a_far_end_that_does_not_answer_gets_one_line() {
    let place = Place::new("silent");
    let file = place.source("a.txt", b"a");
    let script = format!(
        "sendwait:2000 {} Enter untilsent wait:1000 snap quit",
        drop_and_ask()
    );
    let report = drive(&place, "160x30", &["silent"], &[&file], &script);
    assert!(
        report.contains("nothing was sent: no answer came"),
        "{report}"
    );
    assert_eq!(place.arrived("a.txt"), None);
}

#[test]
fn a_session_that_ends_leaves_only_comments_to_the_shell() {
    let place = Place::new("dies");
    let file = place.source("a.bin", &large(100_000));
    let script = format!("{} Enter untilsent wait:2000 snap quit", drop_and_ask());
    let faults = ["dies:2", "--leaves-when-dead"];
    let report = drive(&place, "160x30", &faults, &[&file], &script);
    assert!(
        report.contains("nothing was sent: the session ended"),
        "{report}"
    );
    let far = place.far();
    assert!(far.contains(r#""died":true"#), "{far}");
    assert!(far.contains(r#""shell_interrupts":0"#), "{far}");
    // What was typed after the stand-in ended reached `cmd.exe`: all of it is
    // comment to a shell of the far side, and no Ctrl+C is among it.
    assert!(!report.contains("^C"), "{report}");
    let last = report.rsplit(r#""lines":["#).next().expect("the pane");
    let lines = last.split(r#"]"#).next().expect("its end");
    let typed = lines.split(r#"near>"#).skip(2);
    for line in typed.map(|rest| rest.split('"').next().unwrap_or_default()) {
        assert!(
            line.is_empty() || line.starts_with('#'),
            "{line:?}: {report}"
        );
    }
}

#[test]
fn folders_are_refused_and_a_narrow_pane_says_why() {
    let place = Place::new("refused");
    let photos = place.from.join("photos");
    fs::create_dir_all(&photos).expect("a folder");
    let script = format!("{ENTER_SSH} dragenter:{ZONE} untilsend drop:{ZONE} wait:3000 snap quit");
    let report = drive(&place, "160x30", &[], &[&photos], &script);
    let told =
        r#"nothing was sent: \"photos\" is a folder; folders are copied only to a local shell"#;
    assert!(report.contains(told), "{report}");
    let far = place.far();
    assert!(far.contains(r#""ran_at_shell":[]"#), "{far}");

    let narrow = Place::new("narrow");
    let file = narrow.source("a.txt", b"a");
    let script = format!("{ENTER_SSH} dragenter:{ZONE} wait:3000 dragover:{ZONE} snap quit");
    let report = drive(&narrow, "40x30", &[], &[&file], &script);
    assert!(report.contains(r#""sends":false"#), "{report}");
    assert!(
        report.contains("the pane is too narrow to send through"),
        "{report}"
    );
}

#[test]
fn typing_to_all_panes_skips_the_one_that_sends_and_closing_it_asks() {
    let place = Place::new("broadcast");
    let file = place.source("big.bin", &large(3_000_000));
    // The second pane takes the focus, and the stand-in runs in the first.
    let script = format!(
        "untiltext:near> cmd:pane.split:right untiltext:near> cmd:pane.focus:left {} Enter \
         untilsending:10000 cmd:pane.focus:right cmd:tab.broadcast text:rem\\sshared wait:1000 snap \
         cmd:tab.broadcast cmd:pane.focus:left cmd:pane.close wait:1000 snap Esc wait:500 \
         C-c untilsent wait:1000 snap quit",
        drop_and_ask()
    );
    let report = drive(&place, "200x30", &[], &[&file], &script);
    assert!(report.contains("rem shared"), "{report}");
    assert!(report.contains("Files are being sent"), "{report}");
    assert!(
        report.contains("nothing was sent: the send was cancelled"),
        "{report}"
    );
    let far = place.far();
    assert!(far.contains(r#""ran_at_shell":[]"#), "{far}");
    assert!(far.contains(r#""echo":true"#), "{far}");
}

#[test]
fn much_to_send_is_asked_about_and_c_copies_a_command_instead() {
    let place = Place::new("large");
    let file = place.source("big.bin", &large(6_000_000));
    let script = format!(
        "{} Enter wait:300 untilask wait:1500 snap C untilsent wait:1000 snap quit",
        drop_and_ask()
    );
    let report = drive(&place, "160x30", &[], &[&file], &script);
    let question = "5.7 MB through the terminal would take about ";
    assert!(report.contains(question), "{report}");
    assert!(report.contains("C = copy an scp command"), "{report}");
    let told = "nothing was sent; copied to the clipboard: scp ";
    assert!(report.contains(told), "{report}");
    assert!(report.contains(r#""copied":"scp "#), "{report}");
    assert_eq!(place.arrived("big.bin"), None);
}

#[test]
fn a_yes_to_closing_a_pane_that_sends_cancels_the_send_and_closes_it() {
    let place = Place::new("close");
    let file = place.source("big.bin", &large(3_000_000));
    let script = format!(
        "untiltext:near> cmd:pane.split:right untiltext:near> cmd:pane.focus:left {} Enter \
         untilsending:10000 cmd:pane.close wait:1500 Enter wait:2000 snap quit",
        drop_and_ask()
    );
    let report = drive(&place, "200x30", &[], &[&file], &script);
    let end = report.split(r#""final":"#).nth(1).expect("the end");
    assert!(!end.contains(r#"{"id":"p1","changes""#), "{report}");
    assert!(end.contains(r#"{"id":"p2","changes""#), "{report}");
    assert_eq!(place.arrived("big.bin"), None);
}

#[test]
fn a_key_after_the_yes_ends_the_send_and_what_follows_it_is_not_taken() {
    let place = Place::new("looking");
    let file = place.source("a.txt", b"a");
    // The second look is slow, so that the keys come before it has answered.
    let script = format!(
        "{} slowlook:3000 Enter snap z text:yy Enter wait:300 snap wait:1200 w wait:500 snap quit",
        drop_and_ask()
    );
    let report = drive(&place, "160x30", &[], &[&file], &script);
    assert!(
        report.contains("Checking the files and what runs here"),
        "{report}"
    );
    assert!(
        report.contains(r#""overlay":"nothing was sent""#),
        "{report}"
    );
    // Only what was typed a second later reached the far shell.
    assert!(report.contains("far$ w"), "{report}");
    assert!(!report.contains("far$ z"), "{report}");
    assert!(!report.contains("far$ y"), "{report}");
    assert_eq!(place.arrived("a.txt"), None);
    let far = place.far();
    assert!(far.contains(r#""ran_at_shell":[]"#), "{far}");
    assert!(far.contains(r#""files":[]"#), "{far}");
}

#[test]
fn a_focus_report_is_no_input_and_untilsent_holds_through_the_second_look() {
    let place = Place::new("focus");
    let file = place.source("a.txt", b"a");
    let script = format!(
        "{} slowlook:3000 Enter focus:out focus:in snap untilsent snap quit",
        drop_and_ask()
    );
    let report = drive(&place, "160x30", &[], &[&file], &script);
    // The reports were made while the pane was looked at.
    assert!(
        report.contains("Checking the files and what runs here"),
        "{report}"
    );
    let told = "Sent to app through ssh: copied 1, overwritten 0, skipped 0, failed 0";
    assert!(report.contains(told), "{report}");
    assert_eq!(place.arrived("a.txt"), Some(b"a".to_vec()));
}

#[test]
fn a_closing_question_dismissed_before_the_start_ends_the_send() {
    let place = Place::new("keep");
    let file = place.source("a.txt", b"a");
    let script = format!(
        "{} slowlook:3000 Enter cmd:pane.close snap Esc untilsent wait:500 snap quit",
        drop_and_ask()
    );
    let report = drive(&place, "160x30", &[], &[&file], &script);
    assert!(report.contains("Close this pane?"), "{report}");
    assert!(
        report.contains(r#""overlay":"nothing was sent""#),
        "{report}"
    );
    assert_eq!(place.arrived("a.txt"), None);
    let far = place.far();
    assert!(far.contains(r#""files":[]"#), "{far}");
}

/// Regression: only a key that answered the question ended the send with it.
#[test]
fn a_question_taken_away_by_a_click_or_the_focus_ends_the_send_too() {
    for (name, away) in [("focus", "focus:out"), ("click", "click:60,10")] {
        let place = Place::new(&format!("keep-{name}"));
        let file = place.source("a.txt", b"a");
        let script = format!(
            "{} slowlook:3000 Enter cmd:pane.close snap {away} untilsent wait:500 snap quit",
            drop_and_ask()
        );
        let report = drive(&place, "160x30", &[], &[&file], &script);
        assert!(report.contains("Close this pane?"), "{name}: {report}");
        assert!(
            report.contains(r#""overlay":"nothing was sent""#),
            "{name}: {report}"
        );
        assert_eq!(place.arrived("a.txt"), None, "{name}");
        let far = place.far();
        assert!(far.contains(r#""files":[]"#), "{name}: {far}");
    }
}

/// Regression: the send was ended in the window the question had stood in, and
/// the pane that had left it kept the line that says it is being checked.
#[test]
fn a_shortcut_that_moves_the_pane_off_the_question_ends_the_send_where_it_is() {
    let place = Place::new("keep-moved");
    let file = place.source("a.txt", b"a");
    let script = format!(
        "cmd:tab.new wait:500 {} slowlook:3000 Enter cmd:pane.close snap C-S-m wait:300 snap untilsent wait:500 quit",
        drop_and_ask()
    );
    let report = drive(&place, "160x30", &[], &[&file], &script);
    let (_, moved) = report
        .rsplit_once("Close this pane?")
        .expect("the question");
    // The pane did leave for a window of its own.
    assert!(moved.contains(r#""id":"w2""#), "{report}");
    assert!(!moved.contains("Checking the files"), "{report}");
    assert_eq!(place.arrived("a.txt"), None);
}

#[test]
fn the_question_says_where_the_files_go_in_narrower_panes() {
    for cells in ["80x30", "42x30"] {
        let place = Place::new(&format!("width-{cells}"));
        let file = place.source("a.txt", b"a");
        let script = format!("{} Esc wait:500 quit", drop_and_ask());
        let report = drive(&place, cells, &[], &[&file], &script);
        assert!(report.contains(r#"\"far$\"? Enter"#), "{cells}: {report}");
    }
}

#[test]
fn a_pane_that_sends_says_why_over_its_zones_and_after_a_drop_on_one() {
    let place = Place::new("drop-busy");
    let file = place.source("big.bin", &large(3_000_000));
    let script = format!(
        "{} Enter untilsending:20000 dragenter:{ZONE} snap drop:{ZONE} wait:300 snap \
         dragenter:{PASTE} drop:{PASTE} wait:300 snap C-c untilsent wait:500 quit",
        drop_and_ask()
    );
    let report = drive(&place, "160x30", &[], &[&file], &script);
    let why = "files are being sent through this pane";
    let zones = format!("Send files here {why} Paste path {why}");
    assert!(report.contains(&zones), "{report}");
    for told in ["nothing was sent", "nothing was pasted"] {
        let told = format!(r#""overlay":"{told}: {why}""#);
        assert!(report.contains(&told), "{report}");
    }
    let far = place.far();
    assert!(far.contains(r#""ran_at_shell":[]"#), "{far}");
}

#[test]
fn a_drop_between_the_yes_and_the_start_ends_the_send_and_says_so() {
    let place = Place::new("drop-looking");
    let file = place.source("a.txt", b"a");
    let script = format!(
        "{} slowlook:3000 Enter dragenter:{PASTE} snap drop:{PASTE} untilsent wait:500 snap quit",
        drop_and_ask()
    );
    let report = drive(&place, "160x30", &[], &[&file], &script);
    let zones = "Paste path files are about to be sent through this pane";
    assert!(report.contains(zones), "{report}");
    let told = "nothing was pasted: files were about to be sent through this pane, \
                and nothing was sent";
    assert!(report.contains(told), "{report}");
    assert_eq!(place.arrived("a.txt"), None);
    let far = place.far();
    assert!(far.contains(r#""files":[]"#), "{far}");
}

#[test]
fn the_end_of_the_program_during_a_send_leaves_no_stand_in() {
    // Once with the window closed first, once with the send still running.
    for (name, end) in [
        (
            "close-window",
            "winclose wait:1500 snap Enter wait:1000 quit",
        ),
        ("quit", "snap quit"),
    ] {
        let place = Place::new(name);
        let file = place.source("big.bin", &large(3_000_000));
        let script = format!("{} Enter untilsending:20000 {end}", drop_and_ask());
        let started = Instant::now();
        let report = drive(&place, "160x30", &[], &[&file], &script);
        assert!(started.elapsed() < Duration::from_secs(40), "{report}");
        let asked = report.contains("Files are being sent");
        assert_eq!(asked, name == "close-window", "{report}");
        // A program that still runs cannot be removed.
        let stand_in = place.near.join("ssh.exe");
        let gone = (0..50).any(|_| {
            fs::remove_file(&stand_in).is_ok() || {
                std::thread::sleep(Duration::from_millis(100));
                false
            }
        });
        assert!(gone, "{name}: the stand-in still runs");
        assert_eq!(place.arrived("big.bin"), None);
    }
}
