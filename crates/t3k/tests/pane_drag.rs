//! A pane dragged by its header from one window into another, in a running
//! application: the developer driver gives the mouse messages. Its windows are
//! never activated, the real mouse is not moved and nothing of the user's is
//! reached.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
/// Generous: the first start of a shell on a busy machine takes seconds.
const LIMIT: Duration = Duration::from_secs(90);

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

/// A settings file under which every pane has a header to drag it by.
fn settings() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("pane-drag-settings.json");
    // Written aside and renamed: the tests run at once.
    let aside = path.with_extension(format!("{:?}", std::thread::current().id()));
    std::fs::write(&aside, r#"{ "pane_header": "always" }"#).expect("the settings file");
    if std::fs::rename(&aside, &path).is_err() {
        assert!(path.exists(), "the settings file");
    }
    path
}

/// Runs `script` in two windows of one pane each, `p1` in `w1` and `p2` in
/// `w2`, of `cells` cells, with `cmd.exe` in them.
fn run(cells: &str, script: &str) -> String {
    let system = std::env::var("SystemRoot").expect("SystemRoot");
    let cmd = format!(r"{system}\System32\cmd.exe");
    let child = Command::new(EXE)
        .args(["dev", "workspace", "--windows", "2", "--shell", &cmd])
        // A short prompt, so that lines do not wrap.
        .args(["--arg", "/d", "--arg", "/k", "--arg", "prompt $G"])
        .args(["--cells", cells, "--keys", script, "--run-ms", "60000"])
        .arg("--settings")
        .arg(settings())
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
    assert!(report.contains(r#""took_focus":false"#), "{report}");
    assert!(
        report.contains(r#""all_panes_running":true"#),
        "a shell is gone: {report}"
    );
    report
}

/// The snapshots of a report, in order.
fn snaps(report: &str) -> Vec<&str> {
    let from = report.find(r#""snaps":["#).expect("snapshots");
    let to = report.find(r#""final":"#).expect("the last state");
    let mut starts: Vec<usize> = report[from..to]
        .match_indices(r#"{"layout":"#)
        .map(|(at, _)| from + at)
        .collect();
    starts.push(to);
    starts
        .windows(2)
        .map(|pair| &report[pair[0]..pair[1]])
        .collect()
}

/// The names of the windows a snapshot has, in order.
fn windows(snap: &str) -> Vec<&str> {
    snap.split(r#"{"id":"w"#)
        .skip(1)
        .filter(|rest| {
            rest.split_once('"')
                .is_some_and(|(_, after)| after.starts_with(r#","active_tab""#))
        })
        .map(|rest| rest.split_once('"').expect("a name").0)
        .collect()
}

/// What a snapshot says of the state of the window `name`.
fn state<'a>(snap: &'a str, name: &str) -> &'a str {
    let start = format!(r#"{{"id":"{name}","focus":"#);
    let from = &snap[snap.find(&start).expect("the window")..];
    let cursor = from.find(r#""cursor":""#).expect("its pointer") + r#""cursor":""#.len();
    let end = cursor + from[cursor..].find('}').expect("its end");
    &from[..=end]
}

/// The number that follows `key` in `text`.
fn number(text: &str, key: &str) -> u64 {
    let from = text.find(&format!(r#""{key}":"#)).expect("the key") + key.len() + 3;
    let digits: String = text[from..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().expect("a number")
}

/// The frames each of `w1` and `w2` has shown.
fn frames(snap: &str) -> [u64; 2] {
    ["w1", "w2"].map(|name| number(state(snap, name), "frames"))
}

/// The layout of the window `name`: its part of the snapshot.
fn layout<'a>(snap: &'a str, name: &str) -> &'a str {
    let start = format!(r#"{{"id":"{name}","active_tab":"#);
    let from = &snap[snap.find(&start).expect("the window")..];
    let next = from[start.len()..]
        .find(r#","active_tab":"#)
        .map(|at| at + start.len());
    let end = from.find(r#"]},"windows":"#);
    &from[..[next, end].into_iter().flatten().min().expect("an end")]
}

/// The trees of the tabs of the window `name`, in the order of its bar.
fn trees<'a>(snap: &'a str, name: &str) -> Vec<&'a str> {
    layout(snap, name)
        .split(r#""tree":"#)
        .skip(1)
        .map(|rest| &rest[..rest.find(r#","panes":"#).expect("its panes")])
        .collect()
}

/// Two panes side by side.
fn row(split: &str, left: &str, right: &str) -> String {
    format!(
        r#"{{"split":"{split}","axis":"row","children":[{{"weight":1,"pane":"{left}"}},{{"weight":1,"pane":"{right}"}}]}}"#
    )
}

fn alone(pane: &str) -> String {
    format!(r#"{{"pane":"{pane}"}}"#)
}

fn has_outline(snap: &str, name: &str) -> bool {
    !state(snap, name).contains(r#""drop_aim":null"#)
}

fn has_pointer(snap: &str, name: &str, shape: &str) -> bool {
    state(snap, name).contains(&format!(r#""cursor":"{shape}""#))
}

/// Left, top, width and height of the rectangle `key` of what `text` says.
fn rect(text: &str, key: &str) -> [u64; 4] {
    let start = format!(r#""{key}":{{"#);
    let from = &text[text.find(&start).expect("the rectangle")..];
    ["x", "y", "width", "height"].map(|side| number(from, side))
}

/// The outline that covers all of the pane `pane` of the window `name`, header
/// and cells, whatever the scaling of the display makes of them.
fn whole_of(snap: &str, name: &str, pane: &str) -> String {
    let layout = layout(snap, name);
    let start = format!(r#"{{"id":"{pane}","name""#);
    let of_pane = &layout[layout.find(&start).expect("the pane")..];
    let [x, y, width, header] = rect(of_pane, "header");
    let [.., body] = rect(of_pane, "body");
    let height = header + body;
    format!(r#""drop_aim":{{"x":{x},"y":{y},"width":{width},"height":{height}}}"#)
}

/// Everything a pane has on screen as one line, which wrapping does not split.
fn text_of(snap: &str, pane: &str) -> String {
    let start = format!(r#"{{"id":"{pane}","changes""#);
    let from = &snap[snap.find(&start).expect("the pane")..];
    let key = r#""lines":["#;
    let lines = &from[from.find(key).expect("its lines") + key.len()..];
    let end = lines.find("]}").expect("their end");
    lines[..end].replace(r#"",""#, "").replace('"', "")
}

#[test]
fn a_header_dragged_into_another_window_moves_its_pane_and_shell_there() {
    let report = run(
        "60x16",
        concat!(
            r"text:echo\smarker-one\r wait:800 cmd:pane.split:right wait:1500 ",
            // The header of p1, taken onto the left of the pane of w2.
            "press:2,-1 move:2,8@w2 wait:400 snap ",
            "move:3,9@w2 move:5,7@w2 move:1,8@w2 move:2,8@w2 wait:400 snap ",
            "move:57,8@w2 wait:400 snap ",
            "move:2,8@w2 wait:400 release:2,8@w2 wait:800 snap ",
            r"win:2 text:echo\smarker-two\r wait:1500 snap quit",
        ),
    );
    let snaps = snaps(&report);
    let [over, still, right, moved, typed] = snaps[..] else {
        panic!("five snapshots: {report}");
    };

    // The outline is in the window under the pointer, not in the one that
    // holds the mouse, which shows that a drop would move.
    assert!(has_outline(over, "w2"), "{over}");
    assert!(!has_outline(over, "w1"), "{over}");
    assert!(has_pointer(over, "w1", "move"), "{over}");
    assert!(
        state(over, "w2").contains(r#""drop_aim":{"x":0,"#),
        "{over}"
    );
    // Moves within one half of one pane draw nothing.
    assert_eq!(frames(still), frames(over), "{still}");
    // The other half is another outline: one frame where it is shown.
    let [w1, w2] = frames(still);
    assert_eq!(frames(right), [w1, w2 + 1], "{right}");

    assert_eq!(windows(moved), ["1", "2"], "{moved}");
    assert_eq!(trees(moved, "w1"), [alone("p3")], "{moved}");
    assert_eq!(trees(moved, "w2"), [row("s1", "p1", "p2")], "{moved}");
    let there = state(moved, "w2");
    assert!(there.contains(r#""focus":"p1""#), "{there}");
    assert_eq!(number(there, "raise_requests"), 1, "{there}");
    assert_eq!(number(state(moved, "w1"), "raise_requests"), 0, "{moved}");
    assert!(!has_outline(moved, "w1") && !has_outline(moved, "w2"));
    assert!(has_pointer(moved, "w1", "arrow"), "{moved}");

    // The same shell, with what it had printed.
    let text = text_of(typed, "p1");
    assert!(
        text.contains("marker-one") && text.contains("marker-two"),
        "{text}"
    );
    assert!(!text_of(typed, "p2").contains("marker"), "{typed}");
}

#[test]
fn the_only_pane_of_a_window_leaves_it_and_no_place_drops_nothing() {
    let report = run(
        "60x16",
        concat!(
            r"text:echo\smarker-one\r wait:800 ",
            // Nothing of the program under the pointer.
            "press:2,-1 move:2,8@w2 move:2,8@none wait:400 snap release:2,8@none wait:500 snap ",
            "press:2,-1 move:2,8@w2 release:2,8@w2 wait:800 snap ",
            r"text:echo\smarker-two\r wait:1500 snap quit",
        ),
    );
    let snaps = snaps(&report);
    let [nowhere, let_go, moved, typed] = snaps[..] else {
        panic!("four snapshots: {report}");
    };
    assert!(!has_outline(nowhere, "w1") && !has_outline(nowhere, "w2"));
    assert!(has_pointer(nowhere, "w1", "no"), "{nowhere}");
    for snap in [nowhere, let_go] {
        assert_eq!(trees(snap, "w1"), [alone("p1")], "{snap}");
        assert_eq!(trees(snap, "w2"), [alone("p2")], "{snap}");
    }
    assert!(has_pointer(let_go, "w1", "arrow"), "{let_go}");

    assert_eq!(windows(moved), ["2"], "{moved}");
    assert_eq!(trees(moved, "w2"), [row("s1", "p1", "p2")], "{moved}");
    assert!(state(moved, "w2").contains(r#""focus":"p1""#), "{moved}");
    let text = text_of(typed, "p1");
    assert!(
        text.contains("marker-one") && text.contains("marker-two"),
        "{text}"
    );
}

#[test]
fn esc_and_a_loss_of_the_focus_cancel_a_drag() {
    let report = run(
        "60x16",
        concat!(
            "cmd:pane.split:right wait:1500 ",
            // A line that is typed and not run: Esc would clear it in cmd.
            r"text:echo\skept wait:500 ",
            // Inside one window: from the header of p3 onto p1.
            "pane:1 press:2,-1 pane:0 move:2,8 wait:400 snap Esc wait:400 snap ",
            "move:2,9 release:2,8 wait:500 snap ",
            // Over the other window.
            "pane:1 press:2,-1 move:2,8@w2 wait:400 snap Esc wait:400 snap ",
            "release:2,8@w2 wait:500 snap ",
            "press:2,-1 move:2,8@w2 wait:400 focus:out wait:400 snap ",
            "release:2,8@w2 wait:500 ",
            // Only now is the line run.
            "Enter wait:1500 snap ",
            // Held but not dragged: Esc is for the program, and clears this.
            r"text:echo\sgone wait:500 press:2,-1 Esc release:2,-1 wait:500 ",
            "Enter wait:1500 snap quit",
        ),
    );
    let snaps = snaps(&report);
    let [
        inside,
        escaped,
        after,
        across,
        escaped_across,
        after_across,
        left,
        end,
        pressed,
    ] = snaps[..]
    else {
        panic!("nine snapshots: {report}");
    };
    let before = [row("s1", "p1", "p3")];
    let untouched = |snap: &str| {
        assert_eq!(trees(snap, "w1"), before, "{snap}");
        assert_eq!(trees(snap, "w2"), [alone("p2")], "{snap}");
    };
    assert!(has_outline(inside, "w1"), "{inside}");
    assert!(has_pointer(inside, "w1", "move"), "{inside}");
    assert!(has_outline(across, "w2"), "{across}");
    for cancelled in [escaped, after, escaped_across, after_across, left, end] {
        assert!(!has_outline(cancelled, "w1"), "{cancelled}");
        assert!(!has_outline(cancelled, "w2"), "{cancelled}");
        assert!(has_pointer(cancelled, "w1", "arrow"), "{cancelled}");
        untouched(cancelled);
    }
    // The Esc did not reach the program: its line was still there to run.
    let text = text_of(end, "p3");
    assert_eq!(text.matches("kept").count(), 2, "{text}");
    // That of the press did: there was no line left.
    untouched(pressed);
    let text = text_of(pressed, "p3");
    assert!(!text.contains("gone"), "{text}");
}

#[test]
fn a_pane_too_small_for_one_more_shows_no_outline_and_takes_nothing() {
    let report = run(
        "24x8",
        concat!(
            "win:2 cmd:pane.split:right wait:1500 win:1 ",
            // The left of a pane of w2, which cannot be halved.
            "press:2,-1 move:1,4@w2.1 wait:400 snap release:1,4@w2.1 wait:500 snap quit",
        ),
    );
    let snaps = snaps(&report);
    let [over, let_go] = snaps[..] else {
        panic!("two snapshots: {report}");
    };
    assert!(
        !has_outline(over, "w1") && !has_outline(over, "w2"),
        "{over}"
    );
    assert!(has_pointer(over, "w1", "no"), "{over}");
    for snap in [over, let_go] {
        assert_eq!(trees(snap, "w1"), [alone("p1")], "{snap}");
        assert_eq!(trees(snap, "w2"), [row("s1", "p2", "p3")], "{snap}");
    }
    // Nothing is said about it either.
    assert!(!let_go.contains("no room"), "{let_go}");
}

#[test]
fn the_tab_bar_of_another_window_takes_a_pane_into_a_tab() {
    let report = run(
        "60x16",
        concat!(
            "cmd:pane.split:right wait:1500 ",
            // Onto the empty part of the bar of w2: a new tab.
            "press:2,-1 move:50,-2@w2 wait:400 snap release:50,-2@w2 wait:800 snap ",
            // And the other pane onto the first tab there.
            "press:2,-1 move:1,-2@w2 wait:400 snap release:1,-2@w2 wait:800 snap quit",
        ),
    );
    let snaps = snaps(&report);
    let [over_bar, in_new_tab, over_tab, in_tab] = snaps[..] else {
        panic!("four snapshots: {report}");
    };
    // The whole bar is outlined.
    assert!(
        state(over_bar, "w2").contains(r#""drop_aim":{"x":0,"y":0,"#),
        "{over_bar}"
    );
    assert_eq!(windows(in_new_tab), ["1", "2"], "{in_new_tab}");
    assert_eq!(trees(in_new_tab, "w1"), [alone("p3")], "{in_new_tab}");
    assert_eq!(
        trees(in_new_tab, "w2"),
        [alone("p2"), alone("p1")],
        "{in_new_tab}"
    );
    assert!(state(in_new_tab, "w2").contains(r#""focus":"p1""#));
    assert_eq!(number(state(in_new_tab, "w2"), "raise_requests"), 1);

    assert!(has_outline(over_tab, "w2"), "{over_tab}");
    assert_eq!(windows(in_tab), ["2"], "{in_tab}");
    assert_eq!(
        trees(in_tab, "w2"),
        [row("s1", "p2", "p3"), alone("p1")],
        "{in_tab}"
    );
    assert!(state(in_tab, "w2").contains(r#""focus":"p3""#), "{in_tab}");
}

#[test]
fn the_middle_of_a_pane_of_another_window_swaps_the_two() {
    let report = run(
        "60x16",
        concat!(
            r"text:echo\smarker-one\r win:2 text:echo\smarker-two\r win:1 wait:800 ",
            "press:2,-1 move:30,8@w2 wait:400 snap release:30,8@w2 wait:800 snap quit",
        ),
    );
    let snaps = snaps(&report);
    let [over, swapped] = snaps[..] else {
        panic!("two snapshots: {report}");
    };
    // The whole pane under the pointer.
    let whole = whole_of(over, "w2", "p2");
    assert!(state(over, "w2").contains(&whole), "{whole}: {over}");
    assert_eq!(windows(swapped), ["1", "2"], "{swapped}");
    assert_eq!(trees(swapped, "w1"), [alone("p2")], "{swapped}");
    assert_eq!(trees(swapped, "w2"), [alone("p1")], "{swapped}");
    assert!(
        state(swapped, "w2").contains(r#""focus":"p1""#),
        "{swapped}"
    );
    assert_eq!(number(state(swapped, "w2"), "raise_requests"), 1);
    // Each pane took its shell with it.
    assert!(text_of(swapped, "p1").contains("marker-one"), "{swapped}");
    assert!(text_of(swapped, "p2").contains("marker-two"), "{swapped}");
}

#[test]
fn a_change_of_the_other_window_takes_the_outline_and_the_drop_with_it() {
    let report = run(
        "60x16",
        concat!(
            "press:2,-1 move:2,8@w2 wait:400 snap ",
            // A command there, with the header still held here.
            "win:2 cmd:pane.split:right wait:1500 win:1 snap ",
            "release:2,8@w2 wait:800 snap quit",
        ),
    );
    let snaps = snaps(&report);
    let [over, changed, let_go] = snaps[..] else {
        panic!("three snapshots: {report}");
    };
    assert!(has_outline(over, "w2"), "{over}");
    assert!(has_pointer(over, "w1", "move"), "{over}");
    assert!(!has_outline(changed, "w2"), "{changed}");
    assert!(has_pointer(changed, "w1", "no"), "{changed}");
    for snap in [changed, let_go] {
        assert_eq!(trees(snap, "w1"), [alone("p1")], "{snap}");
        assert_eq!(trees(snap, "w2"), [row("s1", "p2", "p3")], "{snap}");
    }
    assert!(has_pointer(let_go, "w1", "arrow"), "{let_go}");
}

#[test]
fn a_zoomed_pane_of_another_window_is_outlined_whole() {
    let report = run(
        "60x16",
        concat!(
            "win:2 cmd:pane.split:right wait:1500 cmd:pane.zoom wait:500 win:1 ",
            // Near the left edge, which is beside the pane.
            "press:2,-1 move:1,8@w2 wait:400 snap release:1,8@w2 wait:800 snap quit",
        ),
    );
    let snaps = snaps(&report);
    let [over, dropped] = snaps[..] else {
        panic!("two snapshots: {report}");
    };
    let whole = whole_of(over, "w2", "p3");
    assert!(state(over, "w2").contains(&whole), "{whole}: {over}");
    assert!(
        layout(dropped, "w2").contains(r#""zoomed":null"#),
        "{dropped}"
    );
    let tree = trees(dropped, "w2")[0];
    let places = ["p2", "p1", "p3"].map(|pane| tree.find(&format!(r#""pane":"{pane}""#)));
    assert!(
        places.iter().all(Option::is_some) && places.is_sorted(),
        "{tree}"
    );
}

#[test]
fn a_release_with_one_window_left_asks_what_is_on_top() {
    let report = run(
        "60x16",
        concat!(
            // The window has a shell, so closing it is confirmed with Enter.
            "win:2 winclose wait:300 Enter wait:800 win:1 cmd:pane.split:right wait:1500 ",
            // The moves ask nothing; at the release no window of the program
            // is under the pointer, though the place is one of this window.
            "pane:1 press:2,-1 pane:0 move:2,8@none wait:400 snap ",
            "release:2,8@none wait:500 snap quit",
        ),
    );
    let snaps = snaps(&report);
    let [over, let_go] = snaps[..] else {
        panic!("two snapshots: {report}");
    };
    assert_eq!(windows(over), ["1"], "{over}");
    assert!(has_outline(over, "w1"), "{over}");
    assert!(!has_outline(let_go, "w1"), "{let_go}");
    assert_eq!(trees(let_go, "w1"), trees(over, "w1"), "{let_go}");
    assert!(has_pointer(let_go, "w1", "arrow"), "{let_go}");
}
