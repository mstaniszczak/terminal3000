//! A pane closed right after its start leaves neither its shell nor the console
//! host behind.
//!
//! A test of its own, so that every console host this process has started
//! belongs to it.

#![forbid(unsafe_code)]

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::{TIMEOUT, cmd, powershell, system32};
use t3k_core::{Pane, PaneConfig, PaneSize};

/// Pauses between the start of the shell and the close. A shell connects to its
/// console some hundred milliseconds after it starts, on a loaded machine
/// later, so most of these close before that.
const PAUSES_MS: [u64; 5] = [0, 20, 50, 100, 1000];

/// The ids of the console hosts this process has started and of the processes
/// of `shells`, as far as they are still there. Only children of this process
/// count: an id that the system has given to another process meanwhile is not
/// one of them.
fn left(shells: &[u32]) -> Vec<u32> {
    // The host of Windows, or the one that replaces it beside the program.
    let mut own = String::from("Name='conhost.exe' OR Name='OpenConsole.exe'");
    for pid in shells {
        own.push_str(&format!(" OR ProcessId={pid}"));
    }
    let filter = format!("ParentProcessId={} AND ({own})", std::process::id());
    let script = format!(
        "Get-CimInstance Win32_Process -ErrorAction Stop -Filter \"{filter}\" \
         | ForEach-Object ProcessId"
    );
    let output = Command::new(system32(r"WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .expect("powershell runs");
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .map(|id| id.parse().expect("a process id"))
        .collect()
}

#[test]
fn a_pane_closed_early_leaves_no_process() {
    // A console host of the test itself, if it has one, is not of a pane.
    let before = left(&[]);
    let left = |shells: &[u32]| -> Vec<u32> {
        let mut ids = left(shells);
        ids.retain(|id| !before.contains(id));
        ids
    };
    let mut panes = Vec::new();
    let mut shells = Vec::new();
    for command in [cmd(), powershell()] {
        for (index, pause) in PAUSES_MS.into_iter().enumerate() {
            let pane = Pane::prepare(PaneConfig::new(command.clone()), || true);
            pane.launch();
            let asked = Instant::now();
            let shell = loop {
                if let Some(pid) = pane.child_pid() {
                    break pid;
                }
                assert!(asked.elapsed() < TIMEOUT, "{:?}", pane.state());
                std::thread::sleep(Duration::from_millis(1));
            };
            // As when the window is laid out again under a new pane.
            if index % 2 == 1 {
                pane.resize(PaneSize {
                    columns: 100,
                    rows: 30,
                    ..PaneSize::default()
                });
            }
            std::thread::sleep(Duration::from_millis(pause));
            pane.request_shutdown();
            shells.push(shell);
            panes.push(pane);
        }
    }
    for pane in &panes {
        assert!(pane.wait_closed(TIMEOUT), "{:?}", pane.state());
    }

    // The processes end a moment after their terminal is closed.
    let closed = Instant::now();
    let mut remaining = left(&shells);
    while !remaining.is_empty() && closed.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(500));
        remaining = left(&shells);
    }
    // A failing run does not leave them on the machine either. Ending a shell
    // ends its console host.
    for pid in remaining.iter().filter(|pid| shells.contains(pid)) {
        let _ = Command::new(system32("taskkill.exe"))
            .args(["/F", "/PID", &pid.to_string()])
            .output();
    }
    assert!(
        remaining.is_empty(),
        "still there: {remaining:?}; the shells were {shells:?}"
    );
}
