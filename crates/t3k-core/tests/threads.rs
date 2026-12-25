//! Closed panes leave no thread behind.
//!
//! A test of its own, so that no other test starts threads in this process.

#![forbid(unsafe_code)]

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use t3k_core::PaneState;

const CYCLES: usize = 6;

/// Threads and handles of this process, counted by Windows.
fn resources() -> (usize, usize) {
    let root = std::env::var_os("SystemRoot").expect("SystemRoot is set on Windows");
    let program = PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let output = Command::new(program)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!(
            "$p = Get-Process -Id {}; \"$($p.Threads.Count) $($p.HandleCount)\"",
            std::process::id()
        ))
        .output()
        .expect("powershell runs");
    let text = String::from_utf8_lossy(&output.stdout);
    let mut numbers = text
        .split_whitespace()
        .map(|n| n.parse().expect("a number"));
    let threads = numbers.next().expect("a thread count");
    let handles = numbers.next().expect("a handle count");
    (threads, handles)
}

/// One pane of each way of ending: dropped while idle, dropped while flooding,
/// and ended by its own child.
fn cycle() {
    let idle = Shell::start(cmd());
    idle.until_prompt('>');

    let flooding = Shell::start(cmd());
    flooding.until_prompt('>');
    flooding.line("for /l %i in (1,0,2) do @echo t3kmark-flood");
    flooding.until_row("t3kmark-flood");

    let exiting = Shell::start(cmd());
    exiting.until_prompt('>');
    exiting.line("exit 0");
    assert_eq!(exiting.finished(), PaneState::Exited(Some(0)));

    let children = [&idle, &flooding].map(|shell| shell.pane.child_pid().expect("running"));
    drop(idle);
    drop(flooding);
    let start = Instant::now();
    for pid in children {
        while process_exists(pid) {
            assert!(start.elapsed() < TIMEOUT, "the child {pid} is still alive");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[test]
fn closed_panes_leave_no_thread() {
    // The system thread pool and other one-time threads start here.
    cycle();
    std::thread::sleep(Duration::from_secs(1));
    let (before, handles_before) = resources();

    // The measurement has to see the threads of live panes to mean anything.
    let open = [Shell::start(cmd()), Shell::start(cmd())];
    for shell in &open {
        shell.until_prompt('>');
    }
    let (with_panes, _) = resources();
    assert!(
        with_panes >= before + 4,
        "two panes added only {before} -> {with_panes} threads"
    );
    drop(open);

    for _ in 0..CYCLES {
        cycle();
    }
    // A leak of one thread per pane would add 18. The margin covers threads
    // that the system pool starts and keeps for a while.
    let limit = before + 4;
    let start = Instant::now();
    let (mut after, mut handles_after) = resources();
    while after > limit && start.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_secs(1));
        (after, handles_after) = resources();
    }
    println!(
        "threads: {before} after warm-up, {with_panes} with 2 panes, {after} after {CYCLES} more \
         cycles; handles: {handles_before} -> {handles_after} over {} closed panes",
        2 + 3 * CYCLES
    );
    assert!(after <= limit, "{before} threads grew to {after}");
}
