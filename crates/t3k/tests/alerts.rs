//! The alerts of Claude Code in a running application, with real shells: the
//! developer driver gives the events of the hooks and the keys. Its window is
//! never activated and nothing of the user's is reached.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
/// Generous: the first start of a shell on a busy machine takes seconds.
const LIMIT: Duration = Duration::from_secs(120);

const PROMPT: &str = r#"{"hook_event_name":"UserPromptSubmit"}"#;
const ASK: &str = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion"}"#;
const ANSWERED: &str = r#"{"hook_event_name":"PostToolUse","tool_name":"AskUserQuestion"}"#;
const PERMISSION: &str = r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash"}"#;
const DONE: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"All\sis\sdone."}"#;
const MARKED: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"[CZEKAM]"}"#;
const OWN_MARKER: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"[HOLD]"}"#;
const BACKGROUND: &str =
    r#"{"hook_event_name":"Stop","last_assistant_message":"Started.","background_tasks":[{}]}"#;
const FAILURE: &str = r#"{"hook_event_name":"StopFailure"}"#;
const INTERRUPT: &str = r#"{"hook_event_name":"Interrupt"}"#;
const END: &str = r#"{"hook_event_name":"SessionEnd"}"#;
const NOTICE: &str =
    r#"{"hook_event_name":"Notification","notification_type":"permission_prompt"}"#;
const INPUT: &str = r#"{"hook_event_name":"Notification","notification_type":"agent_needs_input"}"#;
/// A prompt that says that it begins, as shell integration does: a script waits
/// for it instead of sleeping while a shell starts.
const MARKING_PROMPT: &str = r"prompt $e]133;A$e\$G";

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

/// How a run differs from the usual one.
#[derive(Default)]
struct Run<'a> {
    /// The text of a settings file.
    settings: Option<(&'a str, &'a str)>,
    /// Where the picture of the window at the end goes.
    capture: Option<PathBuf>,
    /// The file that the drops of the script bring.
    drop_file: Option<&'a Path>,
}

/// Runs the driver with `cmd` panes and returns its report.
fn drive_with(run: &Run<'_>, steps: &[String]) -> String {
    let root = std::env::var("SystemRoot").expect("SystemRoot");
    let work = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let mut command = Command::new(EXE);
    command
        .args(["dev", "workspace", "--shell"])
        .arg(format!(r"{root}\System32\cmd.exe"))
        .args(["--arg", "/d", "--arg", "/k", "--arg", MARKING_PROMPT])
        .args(["--cells", "160x30", "--keys", &steps.join(" ")])
        .args(["--run-ms", "90000"]);
    if let Some((name, text)) = run.settings {
        let path = work.join(format!("alerts-{name}.json"));
        std::fs::write(&path, text).expect("the settings file");
        command.arg("--settings").arg(path);
    }
    if let Some(path) = &run.capture {
        command.arg("--capture").arg(path);
    }
    if let Some(path) = run.drop_file {
        command.arg("--drop-file").arg(path);
    }
    let child = command
        .current_dir(work)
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
    let total = value(&report, "steps_total");
    assert_eq!(value(&report, "steps_run"), total, "{report}");
    report
}

fn drive(steps: &[String]) -> String {
    drive_with(&Run::default(), steps)
}

fn step(token: &str) -> String {
    token.to_owned()
}

/// An event for a pane, named as the token does.
fn alert(pane: &str, input: &str) -> String {
    format!("alert:{pane}:{input}")
}

/// The text of the first member `key` of the report text `json` that is a
/// number, a flag or a plain string, without quotes.
fn value<'a>(json: &'a str, key: &str) -> &'a str {
    let name = format!(r#""{key}":"#);
    let at = json.find(&name).unwrap_or_else(|| panic!("{key}: {json}"));
    let rest = &json[at + name.len()..];
    match rest.strip_prefix('"') {
        Some(text) => text.split('"').next().unwrap_or(text),
        None => rest.split([',', '}', ']']).next().unwrap_or(rest),
    }
}

/// The snapshots of a report.
fn snapshots(report: &str) -> Vec<&str> {
    report.split(r#"{"layout":"#).skip(1).collect()
}

/// The alerts of each snapshot.
fn snaps(report: &str) -> Vec<&str> {
    snapshots(report)
        .into_iter()
        .map(|snap| {
            let at = snap.find(r#""alerts":{"#).expect("the alerts");
            let alerts = &snap[at..];
            let panes = alerts.find(r#""panes":["#).expect("its panes");
            let end = alerts[panes..].find("]}").expect("their end");
            &alerts[..panes + end + 2]
        })
        .collect()
}

/// `status` or `status/why` of the pane `id`.
fn status(alerts: &str, id: &str) -> String {
    let start = format!(r#"{{"id":"{id}","status":"#);
    let pane = &alerts[alerts.find(&start).expect("the pane")..];
    let status = value(pane, "status");
    match value(pane, "why") {
        "null" => status.to_owned(),
        why => format!("{status}/{why}"),
    }
}

/// The mark of each tab and whether it blinks.
fn tabs(alerts: &str) -> Vec<(&str, bool)> {
    alerts
        .split(r#"{"tab":"#)
        .skip(1)
        .map(|tab| (value(tab, "mark"), value(tab, "blinks") == "true"))
        .collect()
}

/// The layout part of a snapshot, and what the headers of the shown panes say.
fn words(report: &str, snap: usize) -> (&str, Vec<&str>) {
    let layout = snapshots(report)[snap];
    let layout = &layout[..layout.find(r#""alerts":{"#).expect("the alerts")];
    let headers = layout
        .split(r#""header_text":""#)
        .skip(1)
        .filter_map(|text| text.split('"').next())
        .collect();
    (layout, headers)
}

/// Two tabs, the second one shown, with the window the active one: pane `p1`
/// is hidden, `p2` is looked at.
fn two_tabs() -> Vec<String> {
    ["untilprompt", "cmd:tab.new", "untilprompt", "focus:in"]
        .map(step)
        .to_vec()
}

#[test]
fn every_event_gives_its_look_to_a_tab_that_is_not_shown() {
    let cases = [
        (PROMPT, "working", "none"),
        (ASK, "waiting/question", "waiting"),
        (ANSWERED, "working", "none"),
        (PERMISSION, "waiting/permission", "waiting"),
        (MARKED, "waiting/marker", "waiting"),
        (BACKGROUND, "background", "none"),
        (FAILURE, "failed", "failed"),
        (DONE, "done", "done"),
        (INTERRUPT, "idle", "none"),
        (NOTICE, "waiting/permission", "waiting"),
        (END, "empty", "none"),
        (INPUT, "waiting/input", "waiting"),
    ];
    let mut steps = two_tabs();
    for (input, ..) in cases {
        steps.extend([alert("p1", input), step("snap")]);
    }
    steps.push(step("quit"));
    let report = drive(&steps);
    for ((input, expected, mark), alerts) in cases.into_iter().zip(snaps(&report)) {
        assert_eq!(status(alerts, "p1"), expected, "{input}");
        let blinks = matches!(mark, "waiting" | "failed");
        assert_eq!(tabs(alerts), [(mark, blinks), ("none", false)], "{input}");
        assert_eq!(value(alerts, "timer") == "true", blinks, "{input}");
    }
}

#[test]
fn the_focused_pane_is_marked_without_blinking_and_typing_answers_a_permission() {
    let mut steps = vec![step("untilprompt"), step("cmd:pane.split:right")];
    steps.extend(["untilprompt", "focus:in"].map(step));
    // Both panes of the one tab; the second has the focus.
    steps.extend([alert("0", ASK), alert("1", PERMISSION), step("snap")]);
    // A key answers the permission, not the question of the other pane.
    steps.extend(["text:x", "wait:300", "snap"].map(step));
    steps.extend(["cmd:pane.focus:left", "wait:300", "text:y"].map(step));
    steps.extend(["wait:300", "snap"].map(step));
    // Out of the window: the question of the focused pane makes its tab blink.
    steps.extend(["focus:out", "wait:300", "snap", "quit"].map(step));
    let report = drive(&steps);
    let snaps = snaps(&report);
    assert_eq!(status(snaps[0], "p1"), "waiting/question");
    assert_eq!(status(snaps[0], "p2"), "waiting/permission");
    assert_eq!(tabs(snaps[0]), [("waiting", true)]);
    let (_, headers) = words(&report, 0);
    assert!(
        headers.iter().all(|header| header.ends_with(" !")),
        "{headers:?}"
    );

    assert_eq!(status(snaps[1], "p2"), "working");
    assert_eq!(status(snaps[1], "p1"), "waiting/question");
    assert_eq!(tabs(snaps[1]), [("waiting", true)]);
    let (_, headers) = words(&report, 1);
    assert!(
        headers[0].ends_with(" !") && !headers[1].ends_with(" !"),
        "{headers:?}"
    );

    // Focused, typed into: still a question, still marked, not blinking.
    assert_eq!(status(snaps[2], "p1"), "waiting/question");
    assert_eq!(tabs(snaps[2]), [("waiting", false)]);
    assert_eq!(value(snaps[2], "timer"), "false");
    assert_eq!(tabs(snaps[3]), [("waiting", true)]);
}

#[test]
fn a_dot_goes_when_the_pane_is_looked_at_and_state_follows_its_pane() {
    let mut steps = two_tabs();
    steps.extend([alert("p1", DONE), step("snap"), step("tab:1")]);
    steps.extend(["wait:300", "snap", "tab:2", "wait:300"].map(step));
    // A pane that waits, moved to the other tab, and then closed.
    steps.extend([alert("p1", ASK), step("tab:1"), step("wait:300")]);
    steps.extend(["cmd:pane.move:next-tab", "wait:500", "focus:out"].map(step));
    steps.extend(["wait:300", "snap", "cmd:pane.close", "wait:300"].map(step));
    steps.extend(["text:y", "wait:1500", "snap", "quit"].map(step));
    let report = drive(&steps);
    let snaps = snaps(&report);
    assert_eq!(tabs(snaps[0]), [("done", false), ("none", false)]);
    let (bar, _) = words(&report, 0);
    assert!(bar.contains('◦'), "{bar}");
    assert_eq!(status(snaps[1], "p1"), "idle");
    assert_eq!(tabs(snaps[1]), [("none", false), ("none", false)]);

    assert_eq!(status(snaps[2], "p1"), "waiting/question");
    assert_eq!(tabs(snaps[2]), [("waiting", true)], "{report}");
    assert_eq!(tabs(snaps[3]), [("none", false)], "{report}");
    assert_eq!(value(snaps[3], "timer"), "false");
}

#[test]
fn old_events_and_garbage_change_nothing() {
    let mut steps = two_tabs();
    steps.extend([alert("p1", ASK), step("alert:p1@-5000:") + PROMPT]);
    let garbage = r#"garbage|{}|{"hook_event_name":"Nothing"}"#;
    steps.push(alert("p1*30", garbage));
    steps.push(alert("p1", "[1,2]"));
    // Panes that are not there.
    steps.extend([alert("p99", ASK), alert("p0", ASK), alert("7", ASK)]);
    steps.extend(["snap", "quit"].map(step));
    let report = drive(&steps);
    assert_eq!(status(snaps(&report)[0], "p1"), "waiting/question");
}

#[test]
fn the_end_of_the_program_and_a_new_prompt_clear_the_state() {
    let mut steps = two_tabs();
    steps.extend([alert("p1", ASK), alert("p2", FAILURE), step("snap")]);
    // A new prompt in the shown pane, then the end of its shell.
    steps.extend(["text:echo\\sx\\r", "untilprompt:2", "snap"].map(step));
    steps.extend(["tab:1", "text:exit\\s3\\r", "untilexit"].map(step));
    steps.extend([alert("p1", ASK), step("snap"), step("quit")]);
    let report = drive(&steps);
    let snaps = snaps(&report);
    assert_eq!(status(snaps[0], "p2"), "failed");
    assert_eq!(status(snaps[1], "p2"), "empty");
    assert_eq!(status(snaps[1], "p1"), "waiting/question");
    // The pane stays, to show how the shell ended; no event reaches it.
    assert_eq!(status(snaps[2], "p1"), "empty", "{report}");
    assert_eq!(value(snaps[2], "timer"), "false");
}

#[test]
fn a_blink_writes_the_tab_bar_and_nothing_else() {
    let mut steps = two_tabs();
    steps.extend(["snap", "wait:1500", "snap"].map(step));
    steps.extend([alert("p1", ASK), step("ticks:4"), step("snap")]);
    steps.extend([alert("p1", PROMPT), step("wait:1000"), step("snap")]);
    steps.extend(["wait:1500", "snap", "quit"].map(step));
    let report = drive(&steps);
    let changes = |snap: usize| -> Vec<&str> {
        let panes = snapshots(&report)[snap];
        panes
            .split(r#","changes":"#)
            .skip(1)
            .filter_map(|pane| pane.split(',').next())
            .collect()
    };
    let snaps = snaps(&report);
    // Nothing to blink: no deadline, no tick.
    for alerts in &snaps[..2] {
        let clock = (value(alerts, "timer"), value(alerts, "ticks"));
        assert_eq!(clock, ("false", "0"), "{report}");
    }
    let ticked = &report[report.find(r#""ticked":["#).expect("the ticks")..];
    let count = |key| value(ticked, key).parse::<u64>().expect("a count");
    assert!(count("ticks") >= 4, "{report}");
    assert_eq!(count("bar_presents"), count("ticks"), "{report}");
    assert_eq!(value(ticked, "whole_presents"), "0", "{report}");
    assert_eq!(value(ticked, "part_presents"), "0", "{report}");
    assert_eq!(changes(1), changes(2), "{report}");
    assert_eq!(value(snaps[2], "timer"), "true");
    // Stopped, and it stays so.
    assert_eq!(value(snaps[3], "timer"), "false");
    assert_eq!(value(snaps[3], "ticks"), value(snaps[4], "ticks"));
    assert_eq!(
        value(snaps[3], "bar_presents"),
        value(snaps[4], "bar_presents")
    );
}

#[test]
fn a_burst_of_events_is_drawn_at_most_once_per_refresh() {
    // Without blinking, so that no frame comes from anything else.
    let run = Run {
        settings: Some(("burst", r#"{"alerts": {"blink": false}}"#)),
        ..Run::default()
    };
    let mut steps = two_tabs();
    // 501 events in turn, so that the last one is a permission again.
    steps.extend([step("snap"), format!("alert:p1*501:{PERMISSION}|{PROMPT}")]);
    steps.extend(["wait:500", "snap", "quit"].map(step));
    let report = drive_with(&run, &steps);
    let snaps = snaps(&report);
    let shown = |alerts: &str| {
        ["whole_presents", "bar_presents", "part_presents"]
            .map(|key| value(alerts, key).parse::<u64>().expect("a count"))
            .iter()
            .sum::<u64>()
    };
    assert_eq!(status(snaps[1], "p1"), "waiting/permission");
    let presents = shown(snaps[1]) - shown(snaps[0]);
    assert!((1..=2).contains(&presents), "{presents}: {report}");
}

#[test]
fn without_blinking_a_tab_is_bold_and_coloured_and_no_clock_runs() {
    let run = Run {
        settings: Some((
            "steady",
            r#"{"alerts": {"blink": false, "wait_marker": "[HOLD]"}}"#,
        )),
        ..Run::default()
    };
    let mut steps = two_tabs();
    // The marker of the settings counts, the usual one does not.
    steps.extend([alert("p1", MARKED), step("snap"), alert("p1", OWN_MARKER)]);
    steps.extend(["wait:1500", "snap", "quit"].map(step));
    let report = drive_with(&run, &steps);
    let snaps = snaps(&report);
    assert_eq!(status(snaps[0], "p1"), "done");
    assert_eq!(status(snaps[1], "p1"), "waiting/marker");
    assert_eq!(tabs(snaps[1]), [("waiting", false), ("none", false)]);
    assert_eq!(value(snaps[1], "bold"), "true");
    let clock = (value(snaps[1], "timer"), value(snaps[1], "ticks"));
    assert_eq!(clock, ("false", "0"));
}

/// Pictures of the looks, for a person to judge: `target/alerts-look`.
#[test]
#[ignore = "saves pictures for a person to look at; run it with --ignored"]
fn pictures_of_the_looks_are_saved() {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .expect("the target directory")
        .join("alerts-look");
    std::fs::create_dir_all(&target).expect("the directory");
    for (name, ticks) in [("bar-lit", 1), ("bar-dimmed", 2)] {
        let capture = target.join(format!("{name}.png"));
        let mut steps = vec![step("untilprompt")];
        // Three hidden tabs, and a shown one with two panes.
        for _ in 0..3 {
            steps.extend(["cmd:tab.new", "untilprompt"].map(step));
        }
        steps.extend(["cmd:pane.split:right", "untilprompt", "focus:in"].map(step));
        steps.extend([alert("p1", ASK), alert("p2", FAILURE), alert("p3", DONE)]);
        steps.extend([
            alert("0", PERMISSION),
            format!("ticks:{ticks}"),
            step("quit"),
        ]);
        let run = Run {
            capture: Some(capture.clone()),
            ..Run::default()
        };
        drive_with(&run, &steps);
        assert!(capture.exists(), "{}", capture.display());
    }
}

#[test]
fn a_minimised_window_does_not_tick_and_goes_on_once_restored() {
    let mut steps = two_tabs();
    steps.extend([alert("p1", ASK), step("ticks:1"), step("minimise")]);
    // That nothing happens takes a while to see.
    steps.extend(["wait:300", "snap", "wait:1500", "snap"].map(step));
    steps.extend(["restore", "ticks:2", "snap", "quit"].map(step));
    let report = drive(&steps);
    let snaps = snaps(&report);
    for alerts in &snaps[..2] {
        assert_eq!(value(alerts, "timer"), "false", "{report}");
    }
    let ticks = |snap: usize| value(snaps[snap], "ticks").parse::<u64>().expect("a count");
    assert_eq!(ticks(0), ticks(1), "{report}");
    assert!(ticks(2) >= ticks(1) + 3, "{report}");
    assert_eq!(value(snaps[2], "timer"), "true");
}

#[test]
fn typing_into_all_panes_answers_the_permission_of_each() {
    let mut steps = vec![step("untilprompt"), step("cmd:pane.split:right")];
    steps.extend(["untilprompt", "focus:in", "cmd:tab.broadcast"].map(step));
    steps.extend([alert("0", PERMISSION), alert("1", PERMISSION), step("snap")]);
    steps.extend(["text:x", "wait:300", "snap", "quit"].map(step));
    let report = drive(&steps);
    let snaps = snaps(&report);
    for pane in ["p1", "p2"] {
        assert_eq!(status(snaps[0], pane), "waiting/permission", "{report}");
        assert_eq!(status(snaps[1], pane), "working", "{report}");
    }
}

#[test]
fn dropped_paths_count_as_typing() {
    let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join("alerts-dropped.txt");
    std::fs::write(&file, "").expect("the file to drop");
    let run = Run {
        drop_file: Some(&file),
        ..Run::default()
    };
    // No line end after the drop: the paths stay where they were typed.
    let mut steps = vec![step("untilprompt"), alert("0", PERMISSION), step("snap")];
    steps.extend(["dragenter:5,5", "drop:5,5"].map(step));
    // The pane is looked at on another thread before the paths are typed.
    steps.extend(["wait:4000", "snap", "quit"].map(step));
    let report = drive_with(&run, &steps);
    let snaps = snaps(&report);
    assert_eq!(status(snaps[0], "p1"), "waiting/permission", "{report}");
    assert_eq!(status(snaps[1], "p1"), "working", "{report}");
    assert!(
        snapshots(&report)[1].contains("alerts-dropped.txt"),
        "{report}"
    );
}

#[test]
fn waiting_for_a_tick_fails_the_run_while_nothing_blinks() {
    let root = std::env::var("SystemRoot").expect("SystemRoot");
    let child = Command::new(EXE)
        .args(["dev", "workspace", "--shell"])
        .arg(format!(r"{root}\System32\cmd.exe"))
        .args(["--arg", "/d", "--keys", "ticks:1 quit", "--run-ms", "90000"])
        .current_dir(Path::new(env!("CARGO_TARGET_TMPDIR")))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("starting the driver");
    let mut process = Own(child);
    let started = Instant::now();
    let status = loop {
        if let Some(status) = process.0.try_wait().expect("waiting") {
            break status;
        }
        assert!(started.elapsed() < LIMIT, "the driver did not end");
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut said = String::new();
    let mut stderr = process.0.stderr.take().expect("a pipe");
    stderr.read_to_string(&mut said).expect("its message");
    assert!(!status.success(), "{status}: {said}");
    assert!(said.contains("ticks: nothing blinks"), "{said}");
}
