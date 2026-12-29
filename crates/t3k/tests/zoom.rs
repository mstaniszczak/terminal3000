//! Zooming the text in a running application, with real shells: the developer
//! driver gives the commands, the keys and the wheel. Its windows are never
//! activated and nothing of the user's is reached.

use std::io::Read;
use std::path::PathBuf;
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

/// A directory with the settings file of this run, removed with it.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `script` in two windows of two tabs, each of two panes side by side.
/// The shells start in the directory of the settings file, `zoom.json`.
fn drive(script: &str) -> String {
    let name = format!("zoom-{}", std::process::id());
    let scratch = Scratch(PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name));
    std::fs::create_dir_all(&scratch.0).expect("a directory");
    let settings = scratch.0.join("zoom.json");
    std::fs::write(&settings, r#"{"font_size": 11}"#).expect("the settings file");
    let root = std::env::var("SystemRoot").expect("SystemRoot");
    let child = Command::new(EXE)
        .args(["dev", "workspace", "--windows", "2", "--tabs", "2"])
        .args(["--grid", "2x1", "--cells", "40x12", "--shell"])
        .arg(format!(r"{root}\System32\cmd.exe"))
        .args(["--arg", "/d", "--arg", "/k", "--arg", "prompt $G"])
        .arg("--settings")
        .arg(&settings)
        .args(["--keys", script, "--run-ms", "90000"])
        .current_dir(&scratch.0)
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

/// The number at the start of `text`.
fn leading(text: &str) -> u32 {
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().expect("a number")
}

/// What a snapshot says of the size of the text and of the grids.
#[derive(Debug, PartialEq)]
struct Sizes {
    /// Width and height of a cell, the same in both windows.
    cell: (u32, u32),
    /// Name, columns and rows of the panes that are seen.
    shown: Vec<(u32, (u32, u32))>,
    /// Those of the panes in the other tabs.
    hidden: Vec<(u32, (u32, u32))>,
}

impl Sizes {
    fn of(snap: &str) -> Self {
        let values = |key: &str| {
            let key = format!(r#""{key}":"#);
            snap.split(&key).skip(1).map(leading).collect::<Vec<_>>()
        };
        let widths = values("cell_width");
        let heights = values("cell_height");
        assert_eq!((widths.len(), heights.len()), (2, 2), "two windows: {snap}");
        assert_eq!((widths[0], heights[0]), (widths[1], heights[1]), "{snap}");

        let (mut shown, mut hidden) = (Vec::new(), Vec::new());
        let mut parts = snap.split(r#""cells":{"cols":"#);
        let mut before = parts.next().expect("a part");
        for part in parts {
            let name = before.rsplit(r#"{"id":"p"#).next().expect("its pane");
            let rows = part.split_once(r#""rows":"#).expect("rows").1;
            let grid = (leading(part), leading(rows));
            let seen = rows.trim_start_matches(|c: char| c.is_ascii_digit());
            if seen.starts_with(r#"},"visible":true"#) {
                shown.push((leading(name), grid));
            } else {
                hidden.push((leading(name), grid));
            }
            before = part;
        }
        assert_eq!((shown.len(), hidden.len()), (4, 4), "{snap}");
        Self {
            cell: (widths[0], heights[0]),
            shown,
            hidden,
        }
    }

    fn grids(&self) -> Vec<(u32, u32)> {
        self.shown.iter().map(|&(_, grid)| grid).collect()
    }
}

/// Whether the text of `large` is larger than that of `small` and every pane
/// that is seen has fewer columns and rows for it.
fn larger(large: &Sizes, small: &Sizes) -> bool {
    let fewer = large.grids().into_iter().zip(small.grids());
    large.cell.0 >= small.cell.0
        && large.cell.1 > small.cell.1
        && fewer
            .into_iter()
            .all(|(few, many)| few.0 < many.0 && few.1 < many.1)
}

#[test]
fn zooming_changes_the_grid_of_every_pane_and_a_reset_brings_it_back() {
    let report = drive(concat!(
        "untiltext:> wait:1000 snap ",
        "cmd:zoom.in cmd:zoom.in wait:800 snap ",
        "cmd:zoom.out wait:800 snap ",
        "cmd:zoom.reset wait:800 snap ",
        "C-= C-NumpadAdd wait:800 snap ",
        "C-0 C-wheel:2@3,3 wait:800 snap ",
        "C-NumpadSubtract wait:800 snap ",
        "C-Numpad0 wait:800 snap ",
        "cmd:zoom.in cmd:zoom.in wait:800 tab:2 wait:800 snap ",
        // The caret keeps the typed line apart from what it prints.
        r#"text:echo\s{"font_size":14}>zoom.json&echo\swrit^ten\r untiltext:written "#,
        "cmd:settings.reload wait:1500 snap ",
        "cmd:zoom.reset wait:800 snap ",
        "cmd:zoom.in cmd:zoom.in wait:800 snap quit",
    ));
    let from = report.find(r#""snaps":["#).expect("snapshots");
    let to = report.find(r#""final":"#).expect("the last state");
    let snaps: Vec<Sizes> = report[from..to]
        .split(r#"{"layout":"#)
        .skip(1)
        .map(Sizes::of)
        .collect();
    let [
        start,
        two,
        one,
        reset,
        keys,
        wheel,
        minus,
        keypad,
        other_tab,
        reloaded,
        setting,
        again,
    ] = &snaps[..]
    else {
        panic!("twelve snapshots: {report}");
    };

    // The panes that are seen, in both windows, follow; the others wait.
    assert!(larger(two, start), "{two:?} {start:?}");
    assert_eq!(two.hidden, start.hidden);
    assert!(
        one.cell.1 > start.cell.1 && one.cell.1 < two.cell.1,
        "{one:?}"
    );
    assert_eq!(reset, start);
    assert_eq!(keys, two);
    assert_eq!(wheel, two);
    assert_eq!(minus, one);
    assert_eq!(keypad, start);

    // A tab gets the size when it is shown.
    let names: Vec<u32> = other_tab.shown.iter().map(|&(name, _)| name).collect();
    assert_eq!(names, [3, 4, 5, 6], "{other_tab:?}");
    assert_eq!(other_tab.grids(), two.grids());

    // Another size in the settings keeps the two points of zoom on top of it,
    // and a reset goes to it.
    assert!(larger(setting, start), "{setting:?} {start:?}");
    assert!(larger(reloaded, setting), "{reloaded:?} {setting:?}");
    assert_eq!(again, reloaded);
}
