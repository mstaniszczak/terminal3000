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
    /// The size of the window in cells, other than the usual one.
    cells: Option<&'a str>,
    /// The pipe on which the run takes commands, if it is to take any.
    pipe: Option<&'a str>,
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
        .args(["--cells", run.cells.unwrap_or("160x30")])
        .args(["--keys", &steps.join(" ")])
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
    if let Some(pipe) = run.pipe {
        command.args(["--instance", "bare", "--pipe", pipe]);
    }
    let child = command
        // A command typed in a pane never starts a program, and if it did,
        // not the user's.
        .env("T3K_DEV_INSTANCE", "--run-ms\n1")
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
    // On the half that pastes whatever the look at the pane says.
    steps.extend(["dragenter:120,5", "drop:120,5"].map(step));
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

/// The focused pane of window `id` as the alerts of a snapshot say it.
fn focused<'a>(alerts: &'a str, id: &str) -> &'a str {
    value(
        &alerts[alerts.find(r#""focus":{"#).expect("the focus")..],
        id,
    )
}

/// The member `key` of window `id` in the snapshot `snap` of the report.
fn of_window(report: &str, snap: usize, id: &str, key: &str) -> String {
    let snap = snapshots(report)[snap];
    // The last such list: the layout has one of its own before it.
    let windows = &snap[snap.rfind(r#""windows":["#).expect("the windows")..];
    let start = format!(r#"{{"id":"{id}","#);
    let window = &windows[windows.find(&start).expect("the window")..];
    value(window, key).to_owned()
}

/// The focused pane of the first window in each snapshot.
fn focus_in_turn(report: &str) -> Vec<&str> {
    let snaps = snaps(report).into_iter();
    snaps.map(|alerts| focused(alerts, "w1")).collect()
}

fn run_steps(steps: &mut Vec<String>, tokens: &[&str]) {
    steps.extend(tokens.iter().map(|&token| step(token)));
}

#[test]
fn entering_a_tab_focuses_the_pane_that_has_waited_longest() {
    let mut steps = Vec::new();
    // p1, p2 and p3 in the first tab with p3 focused, p4 in the second.
    run_steps(
        &mut steps,
        &[
            "untilprompt",
            "cmd:pane.split:right",
            "untilprompt",
            "cmd:pane.split:down",
            "untilprompt",
            "cmd:tab.new",
            "untilprompt",
            "focus:in",
        ],
    );
    // p2 first; the pause gives the two different times.
    steps.extend([alert("p2", ASK), step("wait:20"), alert("p1", ASK)]);
    steps.push(step("snap"));
    // Entering goes to p2, which has waited longer.
    run_steps(&mut steps, &["cmd:tab.previous", "snap"]);
    // With p2 dismissed, to p1; by each way of switching.
    run_steps(&mut steps, &["cmd:pane.dismiss-alert", "cmd:tab.next"]);
    run_steps(&mut steps, &["tabclick:1", "snap"]);
    // With none waiting, to the one focused last.
    steps.push(alert("p1", ANSWERED));
    run_steps(&mut steps, &["cmd:tab.go:2", "cmd:tab.go:1", "snap"]);
    // An event and the window coming to the front move nothing.
    steps.extend([step("focus:out"), alert("p3", ASK), step("snap")]);
    run_steps(&mut steps, &["focus:in", "snap"]);
    // A shortcut of a pane goes to that pane though another one waits.
    run_steps(&mut steps, &["cmd:pane.assign-jump:1", "cmd:tab.next"]);
    steps.extend([alert("p2", ASK), alert("p3", ANSWERED)]);
    run_steps(&mut steps, &["cmd:pane.jump:1", "snap"]);
    // Closing the tab in front enters the one that comes forward.
    run_steps(&mut steps, &["cmd:tab.next", "snap"]);
    steps.extend([alert("p2", ANSWERED), alert("p3", ASK)]);
    run_steps(&mut steps, &["cmd:tab.close", "snap", "quit"]);
    let report = drive(&steps);
    assert_eq!(
        focus_in_turn(&report),
        // The last one is the state the run ended in.
        ["p4", "p2", "p1", "p1", "p1", "p1", "p1", "p4", "p3", "p3"],
        "{report}"
    );
}

#[test]
fn a_tab_that_comes_forward_without_the_user_going_there_keeps_its_focus() {
    let pipe = format!(r"\\.\pipe\t3k-alerts-{}-forward", std::process::id());
    // As the text of a step: typed as it is written here.
    let exe = EXE.replace('\\', r"\\").replace(' ', r"\s");
    let mut steps = Vec::new();
    // p1 and p2 in the first tab with p2 focused, p3 in the second.
    run_steps(
        &mut steps,
        &[
            "untilprompt",
            "cmd:pane.split:right",
            "untilprompt",
            "cmd:tab.new",
            "untilprompt",
            "focus:in",
        ],
    );
    steps.push(alert("p1", ASK));
    // A command goes to the tab: a script may have sent it.
    steps.push(step(&format!(r#"text:"{exe}"\sfocus\s--tab\st1\r"#)));
    run_steps(&mut steps, &["served:1", "snap"]);
    // The program of the only pane of the tab in front ends, and the pane
    // closes by itself: it has run long enough for that.
    run_steps(&mut steps, &["cmd:tab.next", "wait:3500"]);
    run_steps(&mut steps, &[r"text:exit\r", "wait:3000", "snap"]);
    // The user closes the only pane of the tab in front: that is going to the
    // tab that comes forward.
    run_steps(&mut steps, &["cmd:tab.new", "untilprompt", "snap"]);
    run_steps(&mut steps, &["cmd:pane.close", "snap", "quit"]);
    let run = Run {
        settings: Some((
            "forward",
            r#"{"close_on_exit":"success","confirm_close":"never"}"#,
        )),
        pipe: Some(&pipe),
        ..Run::default()
    };
    let report = drive_with(&run, &steps);
    let tabs_shown = |snap: usize| tabs(snaps(&report)[snap]).len();
    assert_eq!(
        [tabs_shown(0), tabs_shown(1), tabs_shown(2)],
        [2, 1, 2],
        "{report}"
    );
    assert_eq!(
        focus_in_turn(&report),
        // The last one is the state the run ended in.
        ["p2", "p2", "p4", "p1", "p1"],
        "{report}"
    );
}

#[test]
fn a_pane_that_fails_after_it_waited_asks_for_the_window_again() {
    let mut steps = vec![step("untilprompt")];
    steps.extend([alert("0", ASK), step("snap")]);
    // The user comes, does not answer and leaves.
    run_steps(&mut steps, &["focus:in", "snap", "focus:out", "snap"]);
    steps.extend([alert("0", FAILURE), step("snap"), step("quit")]);
    let report = drive(&steps);
    let seen: Vec<(String, bool)> = (0..4)
        .map(|snap| {
            let count = of_window(&report, snap, "w1", "flash_requests");
            let on = of_window(&report, snap, "w1", "flashing") == "true";
            (count, on)
        })
        .collect();
    let wanted = [(1, true), (1, false), (1, false), (2, true)];
    let wanted: Vec<(String, bool)> = wanted
        .into_iter()
        .map(|(count, on): (u32, bool)| (count.to_string(), on))
        .collect();
    assert_eq!(seen, wanted, "{report}");
}

#[test]
fn the_next_waiting_pane_is_visited_in_order_across_tabs_and_windows() {
    let mut steps = Vec::new();
    // p1 and p2 in two tabs of the first window, p3 in a second window.
    run_steps(
        &mut steps,
        &[
            "untilprompt",
            "cmd:tab.new",
            "untilprompt",
            "cmd:window.new",
            "win:2",
            "untilprompt",
            "win:1",
            "focus:in",
            "cmd:pane.next-waiting",
            "snap",
        ],
    );
    steps.extend([alert("p3", ASK), step("wait:20"), alert("p1", FAILURE)]);
    steps.push(step("snap"));
    // From p2, which does not wait, to the one that has waited longest.
    run_steps(&mut steps, &["cmd:pane.next-waiting", "snap"]);
    // The driver activates no window: it is told where the user is now.
    run_steps(&mut steps, &["focus:out", "win:2", "focus:in"]);
    run_steps(&mut steps, &["cmd:pane.next-waiting", "snap"]);
    run_steps(&mut steps, &["focus:out", "win:1", "focus:in"]);
    run_steps(&mut steps, &["cmd:pane.next-waiting", "snap", "quit"]);
    let report = drive(&steps);
    let snaps = snaps(&report);
    let raised = |snap, id| -> u32 {
        let count = of_window(&report, snap, id, "raise_requests");
        count.parse().expect("a count")
    };
    // With none waiting it does nothing.
    assert_eq!(focused(snaps[0], "w1"), "p2");
    assert_eq!(raised(0, "w2"), raised(1, "w2"));
    assert_eq!(focused(snaps[2], "w2"), "p3", "{report}");
    assert_eq!(raised(2, "w2"), raised(1, "w2") + 1, "{report}");
    // The failed pane counts; its tab is switched to and its window raised.
    assert_eq!(focused(snaps[3], "w1"), "p1", "{report}");
    assert_eq!(raised(3, "w1"), raised(2, "w1") + 1, "{report}");
    // And round again: the question of p3 stands, p1 has been seen to fail.
    assert_eq!(focused(snaps[4], "w2"), "p3", "{report}");
    assert_eq!(raised(4, "w2"), raised(3, "w2") + 1, "{report}");
    // The tab jumped to blinks until its window has the focus, from then on
    // the pane is looked at.
    assert_eq!(tabs(snaps[3])[0], ("failed", true), "{report}");
    assert_eq!(tabs(snaps[4])[0], ("failed", false), "{report}");
}

#[test]
fn a_dismissed_wait_is_gone_and_later_events_apply() {
    let mut steps = two_tabs();
    steps.extend([alert("p2", ASK), step("snap")]);
    steps.extend([step("cmd:pane.dismiss-alert"), step("snap")]);
    steps.extend([alert("p2", ASK), step("snap"), step("quit")]);
    let report = drive(&steps);
    let snaps = snaps(&report);
    assert_eq!(status(snaps[0], "p2"), "waiting/question");
    assert_eq!(status(snaps[1], "p2"), "idle");
    assert_eq!(status(snaps[2], "p2"), "waiting/question");
}

#[test]
fn a_notification_of_a_program_is_a_wait_that_a_prompt_leaves() {
    // Each new prompt prints what stands before its mark and after it.
    let before = r"text:prompt\s$e]9;done$e\\$e]133;A$e\\$G\r";
    let after = r"text:prompt\s$e]133;A$e\\$e]777;notify;t;b$e\\$G\r";
    let others = r"text:prompt\s$e]9;4;1;50$e\\$e]9;9;C:\\$e\\$e]777;precmd$e\\$e]133;A$e\\$G\r";
    let mut steps = vec![step("untilprompt")];
    run_steps(
        &mut steps,
        &[before, "untilnotice", "untilprompt:2", "snap"],
    );
    // Looking at the pane ends it.
    run_steps(&mut steps, &["focus:in", "snap", "focus:out"]);
    run_steps(
        &mut steps,
        &[after, "untilnotice:2", "untilprompt:3", "snap"],
    );
    // Typing ends it; progress and directory are no notifications.
    run_steps(&mut steps, &[others, "untilprompt:4", "snap"]);
    // A pane that hooks report from takes no notice.
    steps.push(alert("0", PROMPT));
    run_steps(
        &mut steps,
        &[
            r"text:prompt\s$e]9;done$e\\$G\r",
            "untilnotice:3",
            "snap",
            "quit",
        ],
    );
    let report = drive(&steps);
    let snaps = snaps(&report);
    assert_eq!(status(snaps[0], "p1"), "waiting/signal", "{report}");
    assert_eq!(status(snaps[1], "p1"), "empty", "{report}");
    assert_eq!(status(snaps[2], "p1"), "waiting/signal", "{report}");
    assert_eq!(status(snaps[3], "p1"), "empty", "{report}");
    assert_eq!(status(snaps[4], "p1"), "working", "{report}");
}

#[test]
fn the_taskbar_button_of_a_window_that_is_not_in_front_flashes_once() {
    let flash = |run: &Run<'_>| {
        let mut steps = vec![step("untilprompt"), step("cmd:pane.split:right")];
        steps.push(step("untilprompt"));
        steps.extend([alert("0", DONE), step("snap")]);
        steps.extend([alert("0", ASK), alert("1", PERMISSION), step("snap")]);
        steps.extend([alert("0", ANSWERED), step("snap")]);
        steps.extend([alert("1", ANSWERED), step("snap")]);
        steps.extend([alert("0", ASK), step("focus:in"), step("snap")]);
        // In front: nothing flashes.
        steps.extend([alert("0", ANSWERED), alert("0", ASK)]);
        steps.extend([step("snap"), step("quit")]);
        let report = drive_with(run, &steps);
        (0..6)
            .map(|snap| {
                let count = of_window(&report, snap, "w1", "flash_requests");
                let on = of_window(&report, snap, "w1", "flashing") == "true";
                (count, on)
            })
            .collect::<Vec<_>>()
    };
    let seen: Vec<(String, bool)> = [0, 1, 1, 1, 2, 2]
        .into_iter()
        .zip([false, true, true, false, false, false])
        .map(|(count, on): (u32, bool)| (count.to_string(), on))
        .collect();
    assert_eq!(flash(&Run::default()), seen);
    let off = Run {
        settings: Some(("noflash", r#"{"alerts":{"flash_taskbar":false}}"#)),
        ..Run::default()
    };
    assert!(flash(&off).iter().all(|(count, on)| count == "0" && !on));
}

#[test]
fn a_scroll_arrow_says_that_a_tab_out_of_view_waits() {
    let mut steps = vec![step("untilprompt")];
    for _ in 0..5 {
        run_steps(&mut steps, &["cmd:tab.new", "untilprompt"]);
    }
    // The bar is scrolled to the last tab: the first one is out of view.
    steps.extend([step("snap"), alert("p1", ASK), step("snap")]);
    steps.extend([alert("p1", ANSWERED), step("snap"), step("quit")]);
    let narrow = Run {
        cells: Some("40x10"),
        ..Run::default()
    };
    let report = drive_with(&narrow, &steps);
    let marked: Vec<bool> = (0..3)
        .map(|snap| words(&report, snap).0.contains("‹!"))
        .collect();
    assert_eq!(marked, [false, true, false], "{report}");
}
