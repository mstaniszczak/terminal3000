//! Runs every idle configuration in turn, each in a fresh process, and watches
//! from outside whether its windows stay uncovered for the whole run. Watching
//! from this process costs the measured one nothing: no message is sent to it.

use std::collections::BTreeSet;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetCursorPos, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
};
use windows::core::HSTRING;

use crate::json::Json;
use crate::output::Output;
use crate::window::{self, MEASURE_CLASS};

const POLL: Duration = Duration::from_millis(500);

/// Windows, devices, menu bar.
const CONFIGS: [(u32, u32, bool); 4] = [(1, 1, false), (2, 1, false), (2, 2, false), (1, 1, true)];

fn windows_of(process: u32) -> Vec<HWND> {
    let class = HSTRING::from(MEASURE_CLASS);
    let mut found = Vec::new();
    let mut after = None;
    // The limit only guards against a list that changes under the walk.
    for _ in 0..256 {
        // SAFETY: the class name lives for the call.
        let Ok(hwnd) = (unsafe { FindWindowExW(None, after, &class, None) }) else {
            break;
        };
        after = Some(hwnd);
        let mut owner = 0;
        // SAFETY: a live out pointer.
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
        if owner == process {
            found.push(hwnd);
        }
    }
    found
}

fn under_cursor(hwnd: HWND) -> bool {
    let mut at = POINT::default();
    let mut rect = Default::default();
    // SAFETY: live out pointers; neither call moves the cursor.
    let read = unsafe { GetCursorPos(&mut at).is_ok() && GetWindowRect(hwnd, &mut rect).is_ok() };
    read && at.x >= rect.left && at.x < rect.right && at.y >= rect.top && at.y < rect.bottom
}

#[derive(Default)]
struct Watch {
    polls: u32,
    covered: u32,
    hidden: u32,
    foreground: u32,
    cursor_over: u32,
    covers: BTreeSet<String>,
}

impl Watch {
    fn poll(&mut self, process: u32, expected: u32) {
        let own = windows_of(process);
        // Before the windows exist and while they go there is nothing to see.
        if own.len() != expected as usize {
            return;
        }
        // SAFETY: a getter without arguments.
        let foreground = unsafe { GetForegroundWindow() };
        let (mut covered, mut hidden) = (false, false);
        for hwnd in &own {
            match window::covering(*hwnd, &own) {
                Some(covers) => {
                    covered |= !covers.is_empty();
                    self.covers.extend(covers);
                }
                None => hidden = true,
            }
        }
        self.polls += 1;
        self.covered += u32::from(covered);
        self.hidden += u32::from(hidden);
        self.foreground += u32::from(own.contains(&foreground));
        self.cursor_over += u32::from(own.iter().any(|h| under_cursor(*h)));
    }
}

pub fn run(rounds: u32, ms: u32, client: (u32, u32), out: &mut Output) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| format!("finding the executable: {e}"))?;
    let began = Instant::now();
    for round in 1..=rounds {
        for device in ["hardware", "warp"] {
            for (windows, devices, menu) in CONFIGS {
                let mut command = Command::new(&program);
                command
                    .args(["idle", "--device", device])
                    .args(["--windows", &windows.to_string()])
                    .args(["--devices", &devices.to_string()])
                    .args(["--ms", &ms.to_string()])
                    .args(["--client", &format!("{}x{}", client.0, client.1)])
                    .stdout(Stdio::piped());
                if menu {
                    command.arg("--menu");
                }
                let started_at = began.elapsed();
                let mut child = command
                    .spawn()
                    .map_err(|e| format!("starting a run: {e}"))?;
                let mut watch = Watch::default();
                let limit = Instant::now() + Duration::from_millis(u64::from(ms) + 60_000);
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) if Instant::now() < limit => {
                            watch.poll(child.id(), windows);
                            std::thread::sleep(POLL);
                        }
                        // Our own child, so it may be ended.
                        _ => {
                            let _ = child.kill();
                            break;
                        }
                    }
                }
                // One result line fits the pipe buffer, so waiting first is safe.
                let output = child
                    .wait_with_output()
                    .map_err(|e| format!("reading a run: {e}"))?;
                if !output.status.success() {
                    return Err(format!("a run failed with {}", output.status));
                }
                for line in String::from_utf8_lossy(&output.stdout).lines() {
                    out.line(line)?;
                }
                let mut json = Json::kind("watch");
                json.raw("round", round)
                    .text("device", device)
                    .raw("windows", windows)
                    .raw("devices", devices)
                    .raw("menu", menu)
                    .raw("started_s", started_at.as_secs())
                    .raw("polls", watch.polls)
                    .raw("covered_polls", watch.covered)
                    .raw("hidden_polls", watch.hidden)
                    .raw("foreground_polls", watch.foreground)
                    .raw("cursor_over_polls", watch.cursor_over)
                    .list("covering_classes", watch.covers.iter().map(String::as_str));
                out.line(&json.finish())?;
            }
        }
    }
    Ok(())
}
