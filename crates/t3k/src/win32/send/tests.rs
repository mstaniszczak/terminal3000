//! The thread of a send against a real pane, with the program of
//! `dev far-end` as the far side: the test program runs it in the pane, as
//! [`far_end_program`], so that it is never older than the sending side. Every
//! file is under `target/`; there is no network and no WSL. The tests of
//! [`real_shell`] are ignored by default and need a far shell.
//!
//! The replies come in OSC strings, as the receiver sends them without a
//! terminal multiplexer; one test has the text framing.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::sync_channel;
use std::sync::{Mutex, PoisonError};

use t3k_core::alacritty_terminal::grid::Dimensions;
use t3k_core::alacritty_terminal::index::{Column, Line};
use t3k_core::transfer::Phase;
use t3k_core::{INPUT_QUEUE_CAP, PaneConfig, PaneSize, PaneState, ShellCommand};

use super::*;

/// Generous: the machine runs many other things.
const PATIENCE: Duration = Duration::from_secs(120);
/// What [`far_end_program`] is told by.
const MODEL_FOLDER: &str = "T3K_TEST_MODEL_FOLDER";
const MODEL_REPORT: &str = "T3K_TEST_MODEL_REPORT";
/// Further arguments, separated by spaces.
const MODEL_MORE: &str = "T3K_TEST_MODEL_MORE";
/// Several chunks of data.
const SOME: usize = 100_000;
/// Far more than is sent before a test has done what it does midway.
const LARGE: usize = 4_000_000;

/// Not a test of its own: the far side, when a pane of a test runs it.
#[test]
fn far_end_program() {
    let (Some(folder), Some(report)) = (
        std::env::var_os(MODEL_FOLDER),
        std::env::var_os(MODEL_REPORT),
    ) else {
        return;
    };
    let mut args: Vec<OsString> = vec!["--folder".into(), folder, "--report".into(), report];
    if let Ok(more) = std::env::var(MODEL_MORE) {
        args.extend(more.split(' ').map(OsString::from));
    }
    let args = crate::dev::parse_far_end(args.into_iter()).expect("the arguments");
    crate::dev::run_far_end(args).expect("the far end");
}

/// A folder of one test with `here` to send from and `there` to send to,
/// removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("the workspace")
            .join("target")
            .join("send-tests")
            .join(format!("{name}-{}", std::process::id()));
        static TAKEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
        {
            let mut taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
            assert!(
                !taken.iter().any(|one| one == name),
                "two tests share {name}"
            );
            taken.push(name.to_owned());
        }
        // Left by an earlier run.
        let _ = fs::remove_dir_all(&folder);
        for part in ["here", "there"] {
            fs::create_dir_all(folder.join(part)).expect("a test folder");
        }
        Self(folder)
    }

    fn here(&self, name: &str) -> PathBuf {
        self.0.join("here").join(name)
    }

    fn there(&self, name: &str) -> PathBuf {
        self.0.join("there").join(name)
    }

    /// A file to send.
    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.here(name);
        fs::write(&path, data).expect("a file to send");
        path
    }

    fn arrived(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.there(name)).ok()
    }

    /// A junction, which unlike a symbolic link takes no privilege.
    fn link(&self, name: &str) -> PathBuf {
        let link = self.here(name);
        let target = self.0.join("there");
        // The quotes keep a path with a space in one piece.
        let status = Command::new("cmd")
            .raw_arg(format!(
                "/c mklink /J \"{}\" \"{}\"",
                link.display(),
                target.display()
            ))
            .output()
            .expect("cmd runs");
        assert!(status.status.success(), "{status:?}");
        link
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Bytes that are all different enough for a change of order to show.
fn bytes(length: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_u32;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

/// The far end in a pane without a window.
struct Far {
    pane: Pane,
    scratch: Scratch,
}

impl Far {
    /// Returns once the prompt is there, from which on the console is raw.
    fn start(name: &str, more: &[&str]) -> Self {
        let scratch = Scratch::new(name);
        let program = std::env::current_exe().expect("the test program");
        let program = program.to_str().expect("a path in Unicode");
        let arguments = [
            "--exact",
            "win32::send::tests::far_end_program",
            "--nocapture",
        ];
        let command = ShellCommand::new(program, arguments.map(str::to_owned));
        let mut config = PaneConfig::new(command);
        config.size = PaneSize::new(120, 30);
        let path = |part: &str| {
            let path = scratch.0.join(part);
            path.to_str().expect("a path in Unicode").to_owned()
        };
        config.env = vec![
            (MODEL_FOLDER.to_owned(), path("there")),
            (MODEL_REPORT.to_owned(), path("report.json")),
        ];
        if !more.is_empty() {
            config.env.push((MODEL_MORE.to_owned(), more.join(" ")));
        }
        let pane = Pane::prepare(config, || true);
        pane.launch();
        let far = Self { pane, scratch };
        let start = Instant::now();
        while !far.screen().contains("far$") {
            assert!(
                start.elapsed() < PATIENCE,
                "no prompt; state {:?}, screen:\n{}",
                far.pane.state(),
                far.screen()
            );
            thread::sleep(Duration::from_millis(10));
        }
        far
    }

    fn screen(&self) -> String {
        self.pane.take_dirty();
        self.pane
            .read_term(|term| {
                let grid = term.grid();
                let rows = (0..=grid.bottommost_line().0).map(|line| {
                    let cells = (0..grid.columns()).map(|column| &grid[Line(line)][Column(column)]);
                    let row: String = cells.map(|cell| cell.c).collect();
                    row.trim_end().to_owned()
                });
                rows.collect::<Vec<_>>().join("\n")
            })
            .expect("the terminal is readable")
    }

    fn report(&self) -> String {
        fs::read_to_string(self.scratch.0.join("report.json")).expect("the report of the far end")
    }

    /// The lines that reached the shell at the far end.
    fn ran_at_shell(&self) -> Vec<String> {
        let report = self.report();
        let (_, list) = report.split_once("\"ran_at_shell\":[").expect("the list");
        let mut lines = Vec::new();
        let mut chars = list.chars();
        loop {
            match chars.next() {
                Some(',') => {}
                Some('"') => {
                    let mut line = String::new();
                    loop {
                        match chars.next() {
                            Some('\\') => line.extend(chars.next()),
                            Some('"') | None => break,
                            Some(c) => line.push(c),
                        }
                    }
                    lines.push(line);
                }
                _ => return lines,
            }
        }
    }

    #[track_caller]
    fn assert_no_harm(&self) {
        let report = self.report();
        assert!(report.contains("\"echo\":true"), "{report}");
        assert!(report.contains("\"shell_interrupts\":0"), "{report}");
    }

    /// Starts a send as the application would: the session is there as long
    /// as the far end does not say that it ended.
    fn send(&self, files: Vec<PathBuf>, limits: Limits) -> Run {
        let report = self.scratch.0.join("report.json");
        self.send_if(files, limits, move || {
            !fs::read_to_string(&report).is_ok_and(|report| report.contains("\"died\":true"))
        })
    }

    fn send_if(
        &self,
        files: Vec<PathBuf>,
        limits: Limits,
        still_there: impl Fn() -> bool + Send + 'static,
    ) -> Run {
        let items = plan(&files, &limits).unwrap_or_else(|refusal| panic!("refused: {refusal}"));
        self.send_items(items, limits, still_there)
    }

    fn send_items(
        &self,
        items: Vec<Item>,
        limits: Limits,
        still_there: impl Fn() -> bool + Send + 'static,
    ) -> Run {
        // One wake that is waiting stands for all.
        let (wake, woken) = sync_channel(1);
        let sending = start(
            &self.pane,
            items,
            Start {
                limits,
                still_there: Box::new(still_there),
                wake: Box::new(move || {
                    let _ = wake.try_send(());
                }),
            },
        )
        .unwrap_or_else(|error| panic!("not started: {error}"));
        Run { sending, woken }
    }

    /// Whether the keyboard reaches the program again. It types a space.
    fn takes_input(&self) -> bool {
        self.pane.write_input(b" ").is_ok()
    }
}

impl Drop for Far {
    fn drop(&mut self) {
        // Ends a receiver that was left waiting, and then the program.
        let asked = self.pane.write_input(&[0x03, 0x04]).is_ok();
        if !asked || !self.pane.wait_finished(Duration::from_secs(10)) {
            self.pane.request_shutdown();
        }
        // Before the folder of the program goes.
        self.pane.wait_closed(Duration::from_secs(10));
    }
}

/// What a failed wait shows.
trait Screens {
    fn screen(&self) -> String;

    /// How long one wait for a send may take.
    fn patience(&self) -> Duration {
        PATIENCE
    }
}

impl Screens for Far {
    fn screen(&self) -> String {
        Far::screen(self)
    }
}

struct Run {
    sending: Sending,
    woken: Receiver<()>,
}

impl Run {
    /// Waits until the status is as wanted.
    #[track_caller]
    fn until(&self, far: &impl Screens, what: &str, wanted: impl Fn(&Status) -> bool) -> Status {
        let start = Instant::now();
        loop {
            let status = self.sending.status();
            if wanted(&status) {
                return status;
            }
            assert!(
                status.report.is_none() && start.elapsed() < far.patience(),
                "not {what}: {status:?}\n{}",
                far.screen()
            );
            // The limit is for what changes without a wake.
            let _ = self.woken.recv_timeout(Duration::from_millis(10));
        }
    }

    /// Waits for the end of the send and of its thread.
    #[track_caller]
    fn end(&mut self, far: &impl Screens) -> Report {
        let status = self.until(far, "finished", |status| status.phase == Phase::Finished);
        assert!(self.sending.wait(far.patience()), "the thread did not end");
        assert_eq!(self.sending.question(), None);
        Report::clone(&status.report.expect("a report"))
    }
}

#[track_caller]
fn assert_all_arrived(report: &Report, new: u64, replaced: u64) {
    assert_eq!(
        (report.copied, report.overwritten),
        (new, replaced),
        "{report:?}"
    );
    assert!(report.failed.is_empty() && report.refused.is_none());
    assert!(report.cut_short.is_none() && !report.cancelled && !report.unconfirmed_end);
}

/// The folder of the far end, as it says it.
#[track_caller]
fn assert_folder(folder: Option<String>) {
    assert_eq!(folder.as_deref(), Some("/home/me/there"));
}

/// For a far end that is to stall. With all the tests running, the reply to a
/// chunk has been seen to take 6 s, so the stall is told later than that, and
/// `cancelled` is waited for longer than by default.
fn short_stall() -> Limits {
    Limits {
        stall: Duration::from_secs(15),
        close_wait: Duration::from_secs(30),
        ..Limits::default()
    }
}

#[test]
fn files_arrive_new_replaced_and_empty() {
    let far = Far::start("files", &[]);
    let big = bytes(SOME);
    let files = vec![
        far.scratch.file("new.bin", &big),
        far.scratch.file("existing.txt", b"the new text"),
        far.scratch.file("empty", b""),
    ];
    fs::write(far.scratch.there("existing.txt"), b"old").expect("written");
    let mut run = far.send(files, Limits::default());
    // From the start on the keyboard does not reach the pane.
    assert_eq!(far.pane.write_input(b"x"), Err(InputError::Wired));
    assert_eq!(far.pane.write_paste(b"x".to_vec()), Err(InputError::Wired));
    let status = run.until(&far, "asking", |status| status.phase == Phase::Asking);
    assert_eq!(run.sending.question(), Some(Question::Overwrite));
    assert_eq!(*status.existing, [PathBuf::from("existing.txt")]);
    assert_eq!((status.files, status.bytes), (3, SOME as u64 + 12));
    assert_folder(run.sending.folder());
    assert_eq!(far.pane.write_input(&[0x03]), Err(InputError::Wired));
    run.sending.answer(true);
    assert_eq!(run.sending.question(), None);
    let report = run.end(&far);
    assert_all_arrived(&report, 2, 1);
    assert_eq!(far.scratch.arrived("new.bin"), Some(big));
    assert_eq!(
        far.scratch.arrived("existing.txt"),
        Some(b"the new text".to_vec())
    );
    assert_eq!(far.scratch.arrived("empty"), Some(Vec::new()));
    assert!(far.ran_at_shell().is_empty(), "{}", far.report());
    far.assert_no_harm();
    assert!(far.takes_input());
}

#[test]
fn the_far_end_stays_usable_and_ends_at_its_prompt() {
    let far = Far::start("after", &[]);
    let file = far.scratch.file("a.txt", b"text");
    let mut run = far.send(vec![file], Limits::default());
    assert_all_arrived(&run.end(&far), 1, 0);
    far.pane.write_input(&[0x04]).expect("input is accepted");
    assert!(far.pane.wait_finished(PATIENCE), "{}", far.screen());
    assert_eq!(far.pane.state(), PaneState::Exited(Some(0)));
}

#[test]
fn a_large_send_is_asked_about() {
    let far = Far::start("large", &[]);
    let file = far.scratch.file("a.txt", b"more than ten bytes");
    let limits = Limits {
        warn_bytes: 10,
        ..Limits::default()
    };
    for yes in [false, true] {
        let mut run = far.send(vec![file.clone()], limits.clone());
        run.until(&far, "asking", |status| status.phase == Phase::Asking);
        let question = run.sending.question();
        let Some(Question::Large { bytes, folder }) = question else {
            panic!("not the question: {question:?}");
        };
        assert_eq!(bytes, 19);
        assert_folder(folder);
        run.sending.answer(yes);
        let report = run.end(&far);
        if yes {
            assert_all_arrived(&report, 1, 0);
        } else {
            assert!(report.cancelled, "{report:?}");
            assert_eq!((report.copied, report.cancelled_files), (0, 1));
            assert_eq!(far.scratch.arrived("a.txt"), None);
        }
        far.assert_no_harm();
    }
}

#[test]
fn one_question_follows_the_other() {
    let far = Far::start("questions", &[]);
    let file = far.scratch.file("a.txt", b"the new text");
    fs::write(far.scratch.there("a.txt"), b"old").expect("written");
    let limits = Limits {
        warn_bytes: 1,
        ..Limits::default()
    };
    let mut run = far.send(vec![file], limits);
    run.until(&far, "asking", |status| status.phase == Phase::Asking);
    assert!(matches!(
        run.sending.question(),
        Some(Question::Large { .. })
    ));
    run.sending.answer(true);
    run.until(&far, "asking again", |status| status.phase == Phase::Asking);
    assert_eq!(run.sending.question(), Some(Question::Overwrite));
    run.sending.answer(true);
    assert_all_arrived(&run.end(&far), 0, 1);
    assert_eq!(far.scratch.arrived("a.txt"), Some(b"the new text".to_vec()));
}

#[test]
fn a_question_that_is_not_answered_ends_the_send() {
    let far = Far::start("timeout", &[]);
    let file = far.scratch.file("a.txt", b"new");
    fs::write(far.scratch.there("a.txt"), b"old").expect("written");
    let limits = Limits {
        answer_wait: Duration::from_secs(2),
        ..Limits::default()
    };
    let mut run = far.send(vec![file], limits);
    run.until(&far, "asking", |status| status.phase == Phase::Asking);
    let report = run.end(&far);
    assert_eq!(
        report.refused,
        Some(Refusal::Far(Fault::Unanswered)),
        "{report:?}"
    );
    assert_eq!(far.scratch.arrived("a.txt"), Some(b"old".to_vec()));
    far.assert_no_harm();
    assert!(far.takes_input());
}

/// Sends a megabyte and prints how long it took.
fn a_megabyte(name: &str, more: &[&str]) {
    let far = Far::start(name, more);
    let data = bytes(1024 * 1024);
    let file = far.scratch.file("big.bin", &data);
    let start = Instant::now();
    let mut run = far.send(vec![file], Limits::default());
    let report = run.end(&far);
    let taken = start.elapsed();
    assert_folder(run.sending.folder());
    assert_all_arrived(&report, 1, 0);
    assert_eq!(far.scratch.arrived("big.bin"), Some(data));
    eprintln!(
        "1 MB through a pane, {name}: {:.2} s, {:.0} KB/s",
        taken.as_secs_f64(),
        1024.0 / taken.as_secs_f64()
    );
}

#[test]
fn a_megabyte_arrives() {
    a_megabyte("osc", &[]);
}

#[test]
#[ignore = "a measurement"]
fn a_megabyte_arrives_with_the_text_framing() {
    a_megabyte("text", &["--text"]);
}

/// The framing a receiver takes under a terminal multiplexer.
#[test]
fn files_arrive_with_the_text_framing() {
    let far = Far::start("text-framing", &["--text"]);
    let data = bytes(SOME);
    let files = vec![
        far.scratch.file("new.bin", &data),
        far.scratch.file("empty", b""),
    ];
    let mut run = far.send(files, Limits::default());
    let report = run.end(&far);
    assert_folder(run.sending.folder());
    assert_all_arrived(&report, 2, 0);
    assert_eq!(far.scratch.arrived("new.bin"), Some(data));
    assert_eq!(far.scratch.arrived("empty"), Some(Vec::new()));
    far.assert_no_harm();
    assert!(far.screen().contains("@@T3K:"), "{}", far.screen());
}

#[test]
fn a_damaged_file_does_not_stop_the_others() {
    let far = Far::start("damaged", &["--fault", "damaged:a.txt"]);
    let files = vec![
        far.scratch.file("a.txt", b"one"),
        far.scratch.file("b.txt", b"two"),
    ];
    let mut run = far.send(files.clone(), Limits::default());
    let report = run.end(&far);
    assert_eq!(report.copied, 1, "{report:?}");
    let failed = (
        files[0].clone(),
        "it arrived damaged and was removed".to_owned(),
    );
    assert_eq!(report.failed, [failed]);
    assert_eq!(far.scratch.arrived("a.txt"), None);
    assert_eq!(far.scratch.arrived("b.txt"), Some(b"two".to_vec()));
}

#[test]
fn without_an_answer_only_the_start_is_typed() {
    let far = Far::start("silent", &["--fault", "silent"]);
    let file = far.scratch.file("a.txt", b"text");
    let limits = Limits {
        boot_wait: Duration::from_secs(3),
        ..Limits::default()
    };
    let mut run = far.send(vec![file], limits);
    let report = run.end(&far);
    assert_eq!(
        report.refused,
        Some(Refusal::Far(Fault::NoAnswer)),
        "{report:?}"
    );
    assert!(far.takes_input());
    // A line after the start would have ended the script that was started,
    // which gives the echo back.
    let state = far.report();
    assert!(state.contains("\"ended\":false,\"echo\":false"), "{state}");
    assert!(state.contains("\"shell_interrupts\":0"), "{state}");
    assert!(far.ran_at_shell().is_empty(), "{state}");
    // As the report says to the user: Enter brings the echo back.
    far.pane.write_input(b"\r").expect("input is accepted");
    let began = Instant::now();
    while !far.report().contains("\"echo\":true") {
        assert!(began.elapsed() < PATIENCE, "{}", far.report());
        thread::sleep(Duration::from_millis(10));
    }
    far.assert_no_harm();
}

#[test]
fn a_far_end_that_stalls_is_given_up() {
    let far = Far::start("stall", &["--fault", "stall:2"]);
    let file = far.scratch.file("new.bin", &bytes(SOME));
    let mut run = far.send(vec![file], short_stall());
    let report = run.end(&far);
    assert_eq!(
        report.refused,
        Some(Refusal::Far(Fault::Silent)),
        "{report:?}"
    );
    assert_eq!(far.scratch.arrived("new.bin"), None);
    far.assert_no_harm();
    assert!(far.takes_input());
}

#[test]
fn nothing_but_comments_reaches_the_shell_of_a_session_that_ended() {
    let far = Far::start("dies", &["--fault", "dies:2"]);
    let file = far.scratch.file("new.bin", &bytes(SOME));
    let mut run = far.send(vec![file], short_stall());
    let report = run.end(&far);
    assert_eq!(
        report.refused,
        Some(Refusal::Far(Fault::SessionEnded)),
        "{report:?}"
    );
    assert!(far.report().contains("\"died\":true"), "{}", far.report());
    let ran = far.ran_at_shell();
    assert!(ran.iter().all(|line| line.starts_with('#')), "{ran:?}");
    far.assert_no_harm();
    assert_eq!(far.scratch.arrived("new.bin"), None);
}

#[test]
fn nothing_is_typed_into_a_session_that_is_gone_already() {
    let far = Far::start("gone", &[]);
    let file = far.scratch.file("a.txt", b"text");
    let mut run = far.send_if(vec![file], Limits::default(), || false);
    let report = run.end(&far);
    assert_eq!(
        report.refused,
        Some(Refusal::Far(Fault::SessionEnded)),
        "{report:?}"
    );
    // The start line would have turned the echo off.
    far.assert_no_harm();
    assert!(far.ran_at_shell().is_empty(), "{}", far.report());
    assert!(far.takes_input());
}

/// The session may end between the look before a line and the Ctrl+C itself.
#[test]
fn the_session_is_looked_at_again_before_ctrl_c() {
    let far = Far::start("interrupt", &["--fault", "stall:2"]);
    let file = far.scratch.file("new.bin", &bytes(SOME));
    // The start, the receiver line, the name, the file, three chunks, the look
    // before the Ctrl+C of the stall: there for these eight, gone at the next.
    let looks = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&looks);
    let mut run = far.send_if(vec![file], short_stall(), move || {
        counted.fetch_add(1, Ordering::SeqCst) < 8
    });
    let report = run.end(&far);
    assert_eq!(looks.load(Ordering::SeqCst), 9);
    assert_eq!(
        report.refused,
        Some(Refusal::Far(Fault::SessionEnded)),
        "{report:?}"
    );
    // The receiver was not interrupted and still waits.
    let state = far.report();
    assert!(state.contains("\"ended\":false,\"echo\":false"), "{state}");
}

#[test]
fn a_cancel_midway_keeps_no_file() {
    let far = Far::start("cancel", &[]);
    let file = far.scratch.file("large.bin", &bytes(LARGE));
    let mut run = far.send(vec![file], Limits::default());
    run.until(&far, "under way", |status| status.bytes_done > 0);
    let asked = Instant::now();
    run.sending.cancel();
    assert!(run.sending.status().cancelling);
    let report = run.end(&far);
    eprintln!("cancelled in {} ms", asked.elapsed().as_millis());
    assert!(report.cancelled, "{report:?}");
    assert_eq!((report.copied, report.cancelled_files), (0, 1));
    assert_eq!(far.scratch.arrived("large.bin"), None);
    assert!(far.ran_at_shell().is_empty(), "{}", far.report());
    far.assert_no_harm();
    assert!(far.takes_input());
}

#[test]
fn a_cancel_ends_the_question() {
    let far = Far::start("unanswered", &[]);
    let file = far.scratch.file("a.txt", b"new");
    fs::write(far.scratch.there("a.txt"), b"old").expect("written");
    let mut run = far.send(vec![file], Limits::default());
    run.until(&far, "asking", |status| status.phase == Phase::Asking);
    run.sending.cancel();
    assert_eq!(run.sending.question(), None);
    assert_ne!(run.sending.status().phase, Phase::Asking);
    // Too late, and ignored.
    run.sending.answer(true);
    let report = run.end(&far);
    assert!(report.cancelled, "{report:?}");
    assert_eq!(far.scratch.arrived("a.txt"), Some(b"old".to_vec()));
    far.assert_no_harm();
}

#[test]
fn an_abandoned_send_ends_at_once_and_says_what_arrived() {
    let far = Far::start("abandon", &[]);
    let files = vec![
        far.scratch.file("a.txt", b"small"),
        far.scratch.file("large.bin", &bytes(LARGE)),
    ];
    let mut run = far.send(files, Limits::default());
    run.until(&far, "under way", |status| status.bytes_done > 5);
    run.sending.abandon();
    assert!(
        run.sending.wait(Duration::from_secs(3)),
        "the thread did not end"
    );
    assert!(far.takes_input());
    let report = run.end(&far);
    assert!(report.cancelled && report.unconfirmed_end, "{report:?}");
    assert_eq!(
        (report.copied, report.cancelled_files),
        (1, 1),
        "{report:?}"
    );
    assert!(report.failed.is_empty(), "{report:?}");
    assert_eq!(far.scratch.arrived("large.bin"), None);
}

/// Where a cancel waits for a reply that may not come.
#[test]
fn an_abandoned_send_does_not_wait_for_the_first_reply() {
    let far = Far::start("abandon-silent", &["--fault", "silent"]);
    let file = far.scratch.file("a.txt", b"text");
    let limits = Limits {
        boot_wait: PATIENCE,
        ..Limits::default()
    };
    let mut run = far.send(vec![file], limits);
    let began = Instant::now();
    while !far.report().contains("\"echo\":false") {
        assert!(began.elapsed() < PATIENCE, "{}", far.report());
        thread::sleep(Duration::from_millis(10));
    }
    run.sending.abandon();
    assert!(
        run.sending.wait(Duration::from_secs(3)),
        "the thread did not end"
    );
    let report = run.end(&far);
    assert!(report.cancelled && report.unconfirmed_end, "{report:?}");
}

#[test]
fn closing_the_pane_ends_the_thread() {
    let far = Far::start("closed", &[]);
    let file = far.scratch.file("large.bin", &bytes(LARGE));
    let mut run = far.send(vec![file], Limits::default());
    run.until(&far, "under way", |status| status.bytes_done > 0);
    far.pane.request_shutdown();
    let report = run.end(&far);
    assert!(
        report.refused == Some(Refusal::Far(Fault::PaneClosed))
            || report.cut_short == Some(Fault::PaneClosed),
        "{report:?}"
    );
}

#[test]
fn a_dropped_send_releases_the_pane() {
    let far = Far::start("dropped", &[]);
    let file = far.scratch.file("large.bin", &bytes(LARGE));
    let run = far.send(vec![file], Limits::default());
    run.until(&far, "under way", |status| status.bytes_done > 0);
    drop(run);
    let start = Instant::now();
    while !far.takes_input() {
        assert!(start.elapsed() < PATIENCE, "{}", far.screen());
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(far.scratch.arrived("large.bin"), None);
    far.assert_no_harm();
}

/// A panic on the thread must not leave the send "running" and the pane
/// without its keyboard, and what had arrived by then is still counted.
#[test]
fn a_panic_on_the_thread_is_reported_and_releases_the_pane() {
    let far = Far::start("panic", &[]);
    let files = vec![
        far.scratch.file("a.txt", b"one"),
        far.scratch.file("b.txt", b"two"),
    ];
    let first = far.scratch.there("a.txt");
    let mut run = far.send_if(files, Limits::default(), move || {
        assert!(!first.exists(), "a test of the panic");
        true
    });
    let report = run.end(&far);
    assert_eq!(report.cut_short, Some(Fault::Internal), "{report:?}");
    assert_eq!(report.copied, 1, "{report:?}");
    assert!(report.failed.is_empty() && report.refused.is_none());
    assert!(far.takes_input());
}

#[test]
fn a_file_that_became_a_link_after_the_plan_is_not_followed() {
    let far = Far::start("became-link", &[]);
    let path = far.scratch.file("a", b"text");
    let items = plan(std::slice::from_ref(&path), &Limits::default()).expect("a file");
    fs::remove_file(&path).expect("removed");
    assert_eq!(far.scratch.link("a"), path);
    let mut run = far.send_items(items, Limits::default(), || true);
    let report = run.end(&far);
    let why = "it could not be read: it is no longer a plain file".to_owned();
    assert_eq!(report.failed, [(path.clone(), why)], "{report:?}");
    assert_eq!(far.scratch.arrived("a"), None);
    // The junction, not what it leads to.
    fs::remove_dir(&path).expect("removed");
}

#[test]
fn what_is_not_started() {
    let far = Far::start("not-started", &[]);
    let file = far.scratch.file("a.txt", b"text");
    let items = plan(std::slice::from_ref(&file), &Limits::default()).expect("a file");
    let attempt = |items: Vec<Item>| {
        start(
            &far.pane,
            items,
            Start {
                limits: Limits::default(),
                still_there: Box::new(|| true),
                wake: Box::new(|| {}),
            },
        )
        .err()
    };
    assert_eq!(
        attempt(Vec::new()),
        Some(NotStarted::Refused(Refusal::NothingToCopy))
    );
    assert!(far.takes_input());

    // One send at a time in a pane; this one waits for an answer.
    let far = Far::start("not-started-twice", &[]);
    fs::write(far.scratch.there("a.txt"), b"old").expect("written");
    let run = far.send(vec![file.clone()], Limits::default());
    let again = start(
        &far.pane,
        items,
        Start {
            limits: Limits::default(),
            still_there: Box::new(|| true),
            wake: Box::new(|| {}),
        },
    )
    .err();
    assert_eq!(again, Some(NotStarted::Wire(WireError::AlreadyOpen)));
    run.until(&far, "asking", |status| status.phase == Phase::Asking);
}

#[test]
fn what_cannot_be_planned() {
    let scratch = Scratch::new("plan");
    let limits = Limits::default();
    let refused = |files: &[PathBuf], limits: &Limits| plan(files, limits).expect_err("refused");

    let empty = scratch.file("empty", b"");
    let found = plan(std::slice::from_ref(&empty), &limits).expect("a file");
    assert_eq!((found[0].name.as_str(), found[0].len), ("empty", 0));
    assert_eq!(found[0].source, empty);

    assert_eq!(refused(&[], &limits), Refusal::NothingToCopy);
    let relative = PathBuf::from("a.txt");
    assert_eq!(
        refused(std::slice::from_ref(&relative), &limits),
        Refusal::NotFullPath(relative)
    );
    let two = Limits {
        max_files: 2,
        ..Limits::default()
    };
    // Refused before the files are looked at: these are not there.
    assert_eq!(
        refused(&vec![scratch.here("none"); 3], &two),
        Refusal::Far(Fault::TooManyFiles(2))
    );

    let missing = scratch.here("missing");
    assert_eq!(
        refused(&[empty.clone(), missing.clone()], &limits),
        Refusal::SourceGone(missing)
    );
    let folder = scratch.here("folder");
    fs::create_dir(&folder).expect("a folder");
    assert_eq!(
        refused(std::slice::from_ref(&folder), &limits),
        Refusal::Far(Fault::Folder(folder.clone()))
    );
    let link = scratch.link("link");
    assert_eq!(
        refused(std::slice::from_ref(&link), &limits),
        Refusal::LinkAsSource(link.clone())
    );
    fs::remove_dir(&link).expect("removed");

    // A character that does not show is spelled out.
    let hidden = scratch.file("a\u{200b}b", b"x");
    let refusal = refused(&[hidden], &limits);
    assert!(matches!(refusal, Refusal::Name(_)), "{refusal:?}");
    let text = refusal.to_string();
    assert!(
        text.contains("\\u{200b}") && !text.contains('\u{200b}'),
        "{text}"
    );

    let first = scratch.file("a.txt", b"1234");
    let second = folder.join("a.txt");
    fs::write(&second, b"5678").expect("written");
    assert_eq!(
        refused(&[first.clone(), second.clone()], &limits),
        Refusal::SameName(second)
    );
    let other = folder.join("A.TXT");
    fs::write(folder.join("A.TXT"), b"5678").expect("written");
    assert_eq!(
        refused(&[first.clone(), other], &limits),
        Refusal::Far(Fault::CaseClash("a.txt".to_owned(), "A.TXT".to_owned()))
    );
    let small = Limits {
        refuse_bytes: 3,
        ..Limits::default()
    };
    assert_eq!(refused(&[first], &small), Refusal::Far(Fault::TooLarge(3)));
}

#[test]
fn what_the_wire_tells_is_handed_on_or_counts_as_lost() {
    let set = |signals: &Signals| {
        (
            signals.lost.load(Ordering::SeqCst),
            signals.closed.load(Ordering::SeqCst),
        )
    };
    let signals = Arc::new(Signals::default());
    let (to_thread, inbox) = mpsc::sync_channel(1);
    let mut heard = hearing(to_thread, Arc::clone(&signals));
    heard(Heard::Reply(Reply::Boot));
    assert_eq!(set(&signals), (false, false));
    // The channel is full.
    heard(Heard::Reply(Reply::Ready));
    assert_eq!(set(&signals), (true, false));
    heard(Heard::Closed);
    assert_eq!(set(&signals), (true, true));
    assert!(matches!(inbox.try_recv(), Ok(Message::Reply(Reply::Boot))));
    assert!(inbox.try_recv().is_err());

    let signals = Arc::new(Signals::default());
    let (to_thread, inbox) = mpsc::sync_channel(1);
    hearing(to_thread, Arc::clone(&signals))(Heard::Overrun);
    assert_eq!(set(&signals), (true, false));
    assert!(matches!(inbox.try_recv(), Ok(Message::Nudge)));
}

/// A line longer than the queue of a pane is never taken.
#[test]
fn a_full_queue_is_tried_again_while_the_line_may_still_be_typed() {
    let far = Far::start("full", &[]);
    let file = far.scratch.file("a.txt", b"text");
    let items = plan(&[file], &Limits::default()).expect("a file");
    let line = vec![b'#'; INPUT_QUEUE_CAP + 1];
    let looks = Arc::new(AtomicUsize::new(0));
    // Keeps what `type_bytes` is not to use.
    let (_to_thread, inbox) = mpsc::sync_channel(1);
    let wire = far
        .pane
        .open_wire(ReplyScanner::new(Nonce([0; 6])), Box::new(|_| {}))
        .expect("a wire");
    let mut driver = Driver {
        wire,
        files: Vec::new(),
        still_there: Box::new(|| true),
        inbox,
        signals: Arc::new(Signals::default()),
        source: None,
        buffer: Vec::new(),
        told: Told::default(),
    };
    let sender = || {
        Sender::new(
            items.clone(),
            Nonce([0; 6]),
            Limits::default(),
            Instant::now(),
        )
    };
    let counting = |there: bool| -> Box<dyn Fn() -> bool + Send> {
        let looks = Arc::clone(&looks);
        Box::new(move || {
            looks.fetch_add(1, Ordering::SeqCst);
            there
        })
    };
    let tried = |driver: &mut Driver, sender: &mut Sender| {
        looks.store(0, Ordering::SeqCst);
        driver.signals.lost.store(false, Ordering::SeqCst);
        driver.type_bytes(&line, sender);
        (
            looks.load(Ordering::SeqCst),
            driver.signals.lost.load(Ordering::SeqCst),
        )
    };

    // A cancel does not give up: what ends a cancelled send has to get through.
    driver.still_there = counting(true);
    driver.signals.cancel.store(true, Ordering::SeqCst);
    let pauses = WRITE_TRIES as usize - 1;
    assert_eq!(tried(&mut driver, &mut sender()), (pauses, true));

    // The session ends during a pause: the engine is told, and no more is tried.
    driver.still_there = counting(false);
    let mut told = sender();
    assert_eq!(tried(&mut driver, &mut told), (1, false));
    let report = std::iter::from_fn(|| told.next_action()).find_map(|action| match action {
        Action::Event(Event::Finished(report)) => Some(report),
        _ => None,
    });
    let ended = Some(Refusal::Far(Fault::SessionEnded));
    assert_eq!(report.expect("finished").refused, ended);

    driver.still_there = counting(true);
    driver.signals.abandon.store(true, Ordering::SeqCst);
    assert_eq!(tried(&mut driver, &mut sender()), (0, true));
}

#[test]
fn a_failure_before_anything_is_typed_refuses_the_send() {
    let board = Arc::new(Mutex::new(Board::default()));
    let teller = Teller {
        board: Arc::clone(&board),
        wake: Box::new(|| {}),
        confirmed: Report::default(),
        typed: false,
        told: false,
    };
    // As the unwinding of a panic drops it.
    drop(teller);
    let status = lock(&board).feed.status().clone();
    assert_eq!(status.phase, Phase::Finished);
    let report = status.report.expect("a report");
    assert_eq!(report.refused, Some(Refusal::Far(Fault::Internal)));
    assert!(report.failed.is_empty() && report.cut_short.is_none());
}

#[test]
fn a_file_is_hashed_and_then_read_from_its_start() {
    let scratch = Scratch::new("source");
    let data = bytes(3 * HASH_BLOCK + 7);
    let path = scratch.file("a", &data);
    let mut buffer = Vec::new();
    let mut source = Source::open(&path).expect("opened");
    let Ok(Hashed::Whole { len, digest }) = source.hash(&mut buffer, || false) else {
        panic!("not hashed");
    };
    let mut sha = Sha256::new();
    sha.update(&data);
    assert_eq!((len, digest), (data.len() as u64, sha.finish()));
    let mut read = Vec::new();
    loop {
        let count = source.read(1000, &mut buffer).expect("read");
        let count = count.expect("unchanged");
        if count == 0 {
            break;
        }
        read.extend_from_slice(&buffer[..count]);
    }
    assert_eq!(read, data);
}

#[test]
fn a_cancel_is_seen_between_two_blocks() {
    let scratch = Scratch::new("stopped");
    let path = scratch.file("a", &bytes(3 * HASH_BLOCK));
    let mut source = Source::open(&path).expect("opened");
    let blocks = std::cell::Cell::new(0);
    let hashed = source.hash(&mut Vec::new(), || {
        blocks.set(blocks.get() + 1);
        blocks.get() > 1
    });
    assert!(matches!(hashed, Ok(Hashed::Stopped)));
    assert_eq!(blocks.get(), 2);
}

#[test]
fn a_file_that_changes_is_told() {
    let scratch = Scratch::new("changed");
    let writer = |path: &Path| OpenOptions::new().append(true).open(path).expect("opened");
    let mut buffer = Vec::new();

    // Longer and shorter before the digest is made.
    for longer in [true, false] {
        let path = scratch.file("a", b"some text");
        let mut source = Source::open(&path).expect("opened");
        if longer {
            writer(&path).write_all(b"more").expect("written");
        } else {
            fs::write(&path, b"so").expect("written");
        }
        let hashed = source.hash(&mut buffer, || false);
        assert!(matches!(hashed, Ok(Hashed::Changed)), "{longer}");
    }

    // After it: another length, or only another time.
    for only_time in [false, true] {
        let path = scratch.file("b", b"some text");
        let mut source = Source::open(&path).expect("opened");
        let hashed = source.hash(&mut buffer, || false);
        assert!(matches!(hashed, Ok(Hashed::Whole { .. })));
        assert_eq!(source.read(4, &mut buffer).expect("read"), Some(4));
        if only_time {
            let earlier = SystemTime::now() - Duration::from_secs(3600);
            writer(&path).set_modified(earlier).expect("set");
        } else {
            writer(&path).write_all(b"more").expect("written");
        }
        assert_eq!(source.read(4, &mut buffer).expect("read"), None);
    }

    assert!(Source::open(&scratch.0).is_err(), "a folder");
}

#[test]
fn what_a_refused_write_means() {
    let full = InputError::QueueFull { len: 1, queued: 2 };
    assert_eq!(unwritten(&InputError::Closed), Unwritten::PaneClosed);
    assert_eq!(unwritten(&full), Unwritten::TryAgain);
    // The bytes are queued: another try would type them twice.
    let wake = InputError::Wake("x".to_owned());
    assert_eq!(unwritten(&wake), Unwritten::GiveUp);
}

/// The same thread against a real shell with the real receiver script.
///
/// ```text
/// cargo test -p t3k --bin t3k win32::send::tests::real_shell -- \
///     --ignored --nocapture --test-threads=1
/// ```
///
/// - `T3K_TEST_FAR_SHELL`: the program that opens the far shell in a pane and
///   its arguments, each on a line of its own.
///   It has to reach a prompt by itself: what a test types first would
///   otherwise go into a question about a password or a host key.
/// - `T3K_TEST_FAR_FOLDER`: a folder there, as a path from the root there, in
///   which a test makes a folder of its own and removes it again.
/// - `T3K_TEST_FAR_SEEN_AS`, optional: the path under which that folder is seen
///   from here. Without it the files are compared by their digests, which are
///   read from the screen.
mod real_shell {
    use super::*;

    const SHELL: &str = "T3K_TEST_FAR_SHELL";
    const FOLDER: &str = "T3K_TEST_FAR_FOLDER";
    const SEEN_AS: &str = "T3K_TEST_FAR_SEEN_AS";

    /// A far shell in a pane, in a folder of the test's own.
    struct Shell {
        pane: Pane,
        /// The folder there.
        folder: String,
        /// The same as it is seen from here, if it is.
        seen: Option<PathBuf>,
        scratch: Scratch,
        /// Numbers what is typed, to tell it on the screen.
        typed: AtomicUsize,
    }

    /// A word of a shell.
    fn quoted(word: &str) -> String {
        format!("'{}'", word.replace('\'', r"'\''"))
    }

    /// Times for a real link.
    fn generous() -> Limits {
        Limits {
            boot_wait: Duration::from_secs(30),
            hello_wait: Duration::from_secs(30),
            reply_wait: Duration::from_secs(60),
            stall: Duration::from_secs(60),
            close_wait: Duration::from_secs(30),
            ..Limits::default()
        }
    }

    impl Screens for Shell {
        /// A real link may be slow.
        fn patience(&self) -> Duration {
            Duration::from_secs(600)
        }

        /// With what has scrolled away.
        fn screen(&self) -> String {
            self.pane.take_dirty();
            self.pane
                .read_term(|term| {
                    let grid = term.grid();
                    let lines = grid.topmost_line().0..=grid.bottommost_line().0;
                    let rows = lines.map(|line| {
                        let columns = 0..grid.columns();
                        let cells = columns.map(|column| &grid[Line(line)][Column(column)]);
                        let row: String = cells.map(|cell| cell.c).collect();
                        row.trim_end().to_owned()
                    });
                    let rows = rows.collect::<Vec<_>>().join("\n");
                    rows.trim_end().to_owned()
                })
                .expect("the terminal is readable")
        }
    }

    /// The full path of a program, which a pane wants: as given, or as found
    /// in the system directory or on the path.
    fn found(program: &str) -> PathBuf {
        let program = PathBuf::from(program);
        if program.is_absolute() {
            return program;
        }
        let file = match program.extension() {
            Some(_) => program,
            None => program.with_extension("exe"),
        };
        let system = crate::win32::system_directory().ok();
        let path = std::env::var_os("PATH").unwrap_or_default();
        system
            .into_iter()
            .chain(std::env::split_paths(&path))
            .map(|folder| folder.join(&file))
            .find(|candidate| candidate.is_file())
            .unwrap_or_else(|| panic!("{} is not found", file.display()))
    }

    impl Shell {
        /// `None`, and says so, where no far shell is named.
        fn open(name: &str) -> Option<Self> {
            let Ok(shell) = std::env::var(SHELL) else {
                eprintln!("skipped: {SHELL} is not set");
                return None;
            };
            let base = std::env::var(FOLDER).expect("T3K_TEST_FAR_FOLDER beside the shell");
            // A folder that is not named from the root would be made in one
            // place and removed in another.
            assert!(base.starts_with('/'), "{FOLDER} is no path from the root");
            let mut words = shell.lines().map(str::trim).filter(|word| !word.is_empty());
            let program = found(words.next().expect("a program"));
            let program = program.to_str().expect("a path in Unicode");
            let command = ShellCommand::new(program, words.map(str::to_owned));
            let mut config = PaneConfig::new(command);
            config.size = PaneSize::new(200, 50);
            let stamp = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .expect("a time")
                .as_millis();
            let own = format!("t3k-{name}-{}-{stamp}", std::process::id());
            let base = base.trim_end_matches('/');
            let pane = Pane::prepare(config, || true);
            pane.launch();
            let shell = Self {
                pane,
                folder: format!("{base}/{own}"),
                seen: std::env::var_os(SEEN_AS).map(|seen| Path::new(&seen).join(&own)),
                scratch: Scratch::new(name),
                typed: AtomicUsize::new(0),
            };
            // Nothing is typed before the first prompt.
            shell.quiet(Duration::from_secs(3));
            // What a test types stays out of the history of the user.
            shell.type_line(" unset HISTFILE");
            shell.quiet(Duration::from_secs(1));
            let folder = quoted(&shell.folder);
            shell.run(&format!("mkdir -p {folder} && cd {folder}"));
            assert_eq!(shell.run("pwd"), std::slice::from_ref(&shell.folder));
            Some(shell)
        }

        fn type_line(&self, line: &str) {
            let line = format!("{line}\r");
            self.pane
                .write_input(line.as_bytes())
                .unwrap_or_else(|e| panic!("not typed: {e}\n{}", self.screen()));
        }

        /// Waits until something is on the screen and has not changed for
        /// `time`.
        #[track_caller]
        fn quiet(&self, time: Duration) {
            let began = Instant::now();
            let (mut seen, mut since) = (String::new(), Instant::now());
            loop {
                let screen = self.screen();
                if screen != seen {
                    (seen, since) = (screen, Instant::now());
                } else if since.elapsed() >= time && !seen.trim().is_empty() {
                    return;
                }
                assert!(
                    began.elapsed() < PATIENCE
                        && !matches!(self.pane.state(), PaneState::Dead(_) | PaneState::Exited(_)),
                    "not quiet: {:?}\n{seen}",
                    self.pane.state()
                );
                thread::sleep(Duration::from_millis(20));
            }
        }

        #[track_caller]
        fn wait(&self, what: &str, wanted: impl Fn(&[&str]) -> bool) -> String {
            let began = Instant::now();
            loop {
                let screen = self.screen();
                if wanted(&screen.lines().collect::<Vec<_>>()) {
                    return screen;
                }
                assert!(
                    began.elapsed() < Duration::from_secs(60),
                    "not {what}: {:?}\n{screen}",
                    self.pane.state()
                );
                thread::sleep(Duration::from_millis(20));
            }
        }

        /// Runs `command` at the prompt and returns what it printed.
        #[track_caller]
        fn run(&self, command: &str) -> Vec<String> {
            // A send can be done just before the far shell is at its prompt
            // again, and after a cancel just before it shows what is typed.
            self.quiet(Duration::from_millis(500));
            let number = self.typed.fetch_add(1, Ordering::SeqCst);
            let (from, till) = (format!("t3k-from-{number}"), format!("t3k-till-{number}"));
            // The typed line does not hold the two words as they are printed.
            self.type_line(&format!(
                "printf 't3k-%s-%d\\n' from {number}; {command}; \
                 printf 't3k-%s-%d\\n' till {number}"
            ));
            let screen = self.wait(command, |lines| lines.contains(&till.as_str()));
            let lines = screen.lines().skip_while(|&line| line != from).skip(1);
            lines
                .take_while(|&line| line != till)
                .map(str::to_owned)
                .collect()
        }

        /// What is typed shows, and the shell runs it.
        #[track_caller]
        fn assert_echo(&self, step: &str) {
            self.quiet(Duration::from_millis(500));
            let word = format!(
                "t3k-echo-check-{}",
                self.typed.fetch_add(1, Ordering::SeqCst)
            );
            let line = format!("echo {word}");
            self.type_line(&line);
            self.wait(&format!("{step}: the echo back"), |lines| {
                lines.iter().any(|shown| shown.ends_with(&line)) && lines.contains(&word.as_str())
            });
        }

        /// No file of the receiver is left.
        #[track_caller]
        fn assert_no_leftovers(&self, step: &str) -> Vec<String> {
            let names = self.run("ls -a1");
            assert!(
                !names.iter().any(|name| name.starts_with(".t3k-")),
                "{step}: {names:?}"
            );
            names
        }

        /// The files there hold these bytes.
        #[track_caller]
        fn assert_holds(&self, step: &str, files: &[(&str, &[u8])]) {
            if let Some(seen) = &self.seen {
                for &(name, data) in files {
                    let there = fs::read(seen.join(name));
                    let there = there.unwrap_or_else(|e| panic!("{step}: {name}: {e}"));
                    assert!(there == data, "{step}: {name} differs");
                }
                return;
            }
            let lines = self.run("sha256sum -- * 2>/dev/null || shasum -a 256 -- *");
            for &(name, data) in files {
                let mut sha = Sha256::new();
                sha.update(data);
                let digest: String = sha.finish().iter().map(|b| format!("{b:02x}")).collect();
                let wanted = format!("{digest}  {name}");
                assert!(lines.contains(&wanted), "{step}: {name}: {lines:?}");
            }
        }

        /// Starts a send of files of these names and contents.
        #[track_caller]
        fn send(&self, files: &[(&str, &[u8])], limits: Limits) -> Run {
            let paths: Vec<PathBuf> = files
                .iter()
                .map(|&(name, data)| self.scratch.file(name, data))
                .collect();
            let items = plan(&paths, &limits).expect("files that can be sent");
            let (wake, woken) = sync_channel(1);
            let began = Instant::now();
            loop {
                let wake = wake.clone();
                let started = start(
                    &self.pane,
                    items.clone(),
                    Start {
                        limits: limits.clone(),
                        still_there: Box::new(|| true),
                        wake: Box::new(move || {
                            let _ = wake.try_send(());
                        }),
                    },
                );
                match started {
                    Ok(sending) => return Run { sending, woken },
                    // What was just typed has not been written yet.
                    Err(NotStarted::Wire(WireError::InputWaiting))
                        if began.elapsed() < Duration::from_secs(5) =>
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("not started: {error}"),
                }
            }
        }

        /// Waits for the end of a send, which has to know the folder there.
        #[track_caller]
        fn end(&self, step: &str, run: &mut Run) -> Report {
            let report = run.end(self);
            let folder = run.sending.folder();
            assert_eq!(
                folder.as_deref(),
                Some(self.folder.as_str()),
                "{step}: the folder; {report:?}\n{}",
                self.screen()
            );
            report
        }
    }

    impl Drop for Shell {
        fn drop(&mut self) {
            if self.pane.state() != PaneState::Running {
                eprintln!("may be left at the far end: {}", self.folder);
                return;
            }
            // A send that was still running has been dropped before this, and
            // releases the pane by itself. Ctrl+C ends what may still run.
            let began = Instant::now();
            while self.pane.write_input(&[0x03]).is_err()
                && self.pane.state() == PaneState::Running
                && began.elapsed() < Duration::from_secs(60)
            {
                thread::sleep(Duration::from_millis(20));
            }
            thread::sleep(Duration::from_secs(1));
            let remove = format!(
                " cd / && rm -rf -- {} && echo t3k-clean\"\"ed\r",
                quoted(&self.folder)
            );
            let _ = self.pane.write_input(remove.as_bytes());
            let began = Instant::now();
            while !self.screen().lines().any(|line| line == "t3k-cleaned") {
                if began.elapsed() > Duration::from_secs(20) {
                    eprintln!("may be left at the far end: {}", self.folder);
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            let _ = self.pane.write_input(b" exit\r");
            if !self.pane.wait_finished(Duration::from_secs(10)) {
                self.pane.request_shutdown();
            }
            self.pane.wait_closed(Duration::from_secs(10));
        }
    }

    #[test]
    #[ignore = "needs a far shell named in T3K_TEST_FAR_SHELL"]
    fn files_arrive_new_replaced_empty_and_oddly_named() {
        let Some(shell) = Shell::open("real-files") else {
            return;
        };
        shell.run("printf old > existing.txt");
        let big = bytes(SOME);
        let odd = "za\u{17c}\u{f3}\u{142}\u{107} 'g\u{119}\u{15b}l\u{105}' $HOME.txt";
        let files: [(&str, &[u8]); 4] = [
            ("new.bin", &big),
            ("existing.txt", b"the new text"),
            ("empty", b""),
            (odd, b"odd\r\nname\n"),
        ];
        let mut run = shell.send(&files, generous());
        run.until(&shell, "asking", |status| status.phase == Phase::Asking);
        assert_eq!(run.sending.question(), Some(Question::Overwrite));
        assert_eq!(
            *run.sending.status().existing,
            [PathBuf::from("existing.txt")]
        );
        run.sending.answer(true);
        let report = shell.end("send", &mut run);
        assert_all_arrived(&report, 3, 1);
        shell.assert_echo("after the send");
        shell.assert_no_leftovers("after the send");
        shell.assert_holds("after the send", &files);
    }

    #[test]
    #[ignore = "needs a far shell named in T3K_TEST_FAR_SHELL"]
    fn a_megabyte_arrives() {
        let Some(shell) = Shell::open("real-megabyte") else {
            return;
        };
        let data = bytes(1024 * 1024);
        let files: [(&str, &[u8]); 1] = [("big.bin", &data)];
        let began = Instant::now();
        let mut run = shell.send(&files, generous());
        let report = shell.end("send", &mut run);
        let taken = began.elapsed().as_secs_f64();
        assert_all_arrived(&report, 1, 0);
        eprintln!(
            "1 MB to the far shell: {taken:.2} s, {:.0} bytes per second",
            data.len() as f64 / taken
        );
        shell.assert_echo("after the send");
        shell.assert_no_leftovers("after the send");
        shell.assert_holds("after the send", &files);
    }

    #[test]
    #[ignore = "needs a far shell named in T3K_TEST_FAR_SHELL"]
    fn a_cancel_midway_keeps_no_file_and_gives_the_shell_back() {
        let Some(shell) = Shell::open("real-cancel") else {
            return;
        };
        let data = bytes(2 * 1024 * 1024);
        let mut run = shell.send(&[("large.bin", &data)], generous());
        run.until(&shell, "under way", |status| status.bytes_done > 0);
        run.sending.cancel();
        let report = shell.end("cancel", &mut run);
        assert!(report.cancelled, "{report:?}\n{}", shell.screen());
        assert_eq!((report.copied, report.cancelled_files), (0, 1));
        assert!(report.failed.is_empty() && !report.unconfirmed_end);
        shell.assert_echo("after the cancel");
        let names = shell.assert_no_leftovers("after the cancel");
        assert!(!names.iter().any(|name| name == "large.bin"), "{names:?}");

        // The shell takes a further send.
        let files: [(&str, &[u8]); 1] = [("after.txt", b"after the cancel\n")];
        let mut run = shell.send(&files, generous());
        let report = shell.end("a further send", &mut run);
        assert_all_arrived(&report, 1, 0);
        shell.assert_echo("after the further send");
        shell.assert_holds("after the further send", &files);
    }

    #[test]
    #[ignore = "needs a far shell named in T3K_TEST_FAR_SHELL"]
    fn a_send_to_a_busy_shell_arrives_once_it_is_free() {
        let Some(shell) = Shell::open("real-busy") else {
            return;
        };
        let files: [(&str, &[u8]); 1] = [("a.txt", b"text\n")];
        shell.type_line("sleep 4");
        let mut run = shell.send(&files, generous());
        let report = run.end(&shell);
        // The wait for the start is far longer than the shell is busy.
        assert_all_arrived(&report, 1, 0);
        shell.assert_holds("after the send", &files);
        shell.assert_echo("after the send");
        shell.assert_no_leftovers("after the send");
        // Nothing that was typed was taken for a command.
        let screen = shell.screen();
        assert!(!screen.contains("not found"), "{screen}");
    }

    /// The start line runs only after the send has given up: what the report
    /// says then, to press Enter, has to be enough.
    #[test]
    #[ignore = "needs a far shell named in T3K_TEST_FAR_SHELL"]
    fn a_start_that_runs_late_is_ended_by_enter() {
        let Some(shell) = Shell::open("real-late") else {
            return;
        };
        let limits = Limits {
            boot_wait: Duration::from_secs(2),
            ..generous()
        };
        shell.type_line("sleep 6");
        let mut run = shell.send(&[("a.txt", b"text\n")], limits);
        let report = run.end(&shell);
        assert_eq!(
            report.refused,
            Some(Refusal::Far(Fault::NoAnswer)),
            "{report:?}\n{}",
            shell.screen()
        );
        // Until the sleep is over and the start line has run.
        thread::sleep(Duration::from_secs(6));
        shell.quiet(Duration::from_secs(1));
        shell.type_line("");
        shell.assert_echo("after Enter");
        let names = shell.assert_no_leftovers("after Enter");
        assert!(!names.iter().any(|name| name == "a.txt"), "{names:?}");
        let screen = shell.screen();
        assert!(!screen.contains("not found"), "{screen}");
    }
}
