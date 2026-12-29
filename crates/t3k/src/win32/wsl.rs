//! Running `wsl.exe` to ask a distribution something: without a console window,
//! with a limit, and with what it printed as the answer.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

/// The process creation flag that keeps a console program without a window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Most bytes kept of what was printed.
const OUTPUT_CAP: u64 = 64 * 1024;
/// How often the process is looked at.
const STEP: Duration = Duration::from_millis(10);

/// Ends and collects a child that did not end by itself.
struct Ended(Child);

impl Drop for Ended {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            // It may have ended meanwhile, and nothing is left to do then.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// Runs `command`, writes `input` to it and returns what it printed, if it
/// ended with success within `limit`. For a thread that may wait.
pub fn output(command: Command, input: &str, limit: Duration) -> Result<String, String> {
    answer(command, input, limit).and_then(|ended| ended)
}

/// As [`output`], but tells apart a run that brought no answer, because it
/// could not be started or did not finish in time, from one that ended and so
/// said that it failed: the outer error and the inner one.
pub fn answer(
    mut command: Command,
    input: &str,
    limit: Duration,
) -> Result<Result<String, String>, String> {
    let failed = |e: std::io::Error| format!("wsl.exe could not be run: {e}");
    let deadline = Instant::now() + limit;
    let child = command
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(failed)?;
    let mut child = Ended(child);
    if let Some(mut stdin) = child.0.stdin.take() {
        // A process that does not read says so by how it ends.
        let _ = stdin.write_all(input.as_bytes());
    }
    let stdout = child.0.stdout.take();
    let stdout = stdout.ok_or("wsl.exe could not be run: it has no output")?;
    // Read on a thread of its own, so that the limit holds for a process that
    // does not end. The thread ends with the pipe.
    let (send, printed) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name("wsl-output".to_owned())
        .spawn(move || {
            let mut kept = Vec::new();
            // What could not be read is missing from the answer, which the
            // readers of it take as no answer.
            let _ = stdout.take(OUTPUT_CAP).read_to_end(&mut kept);
            // Nobody listens any more after the limit.
            let _ = send.send(kept);
        })
        .map_err(failed)?;
    let status = loop {
        if let Some(status) = child.0.try_wait().map_err(failed)? {
            break status;
        }
        if Instant::now() >= deadline {
            return Err("wsl.exe did not answer in time".to_owned());
        }
        thread::sleep(STEP);
    };
    if !status.success() {
        return Ok(Err(format!("wsl.exe ended with {status}")));
    }
    let left = deadline.saturating_duration_since(Instant::now());
    let printed = printed
        .recv_timeout(left)
        .map_err(|_| "wsl.exe did not finish its answer in time".to_owned())?;
    Ok(String::from_utf8(printed).map_err(|_| "wsl.exe answered with no text".to_owned()))
}
