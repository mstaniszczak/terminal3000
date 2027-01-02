//! `hook`: what a hook of Claude Code runs. It reads the input of the hook on
//! standard input and tells the terminal of its pane what happened.
//!
//! It must never have a say in what Claude Code does: whatever happens it
//! prints nothing, ends with status 0 and does not take long. It starts no
//! program, shows no window, writes no log and loads no settings. Outside a
//! pane, where `T3K_PANE` or `T3K_TOKEN` is not set, it only reads its input to
//! the end, so that whoever writes it does not find the pipe closed.
//!
//! Threads: one does the work; the first waits for it [`TOTAL`] at most and
//! then ends the process, whatever the other one is stuck in.

use std::io::{IsTerminal, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use t3k_core::alerts::{Envelope, reduce};
use t3k_core::integration::{INSTANCE_VARIABLE, PANE_VARIABLE, PIPE_VARIABLE, TOKEN_VARIABLE};

use crate::platform;
use crate::platform::pipe::client;
use crate::platform::types::Limits;

/// The argument that runs it: what the installed hooks of Claude Code call.
pub const COMMAND: &str = t3k_core::claude_settings::HOOK_SUBCOMMAND;

/// The longest the work is waited for, however long standard input stays open
/// or the program does not answer.
const TOTAL: Duration = Duration::from_secs(5);
/// The most that is read of standard input. An input holds what a tool was
/// given, which can be a whole file; one that is longer is no event.
const MAX_INPUT: u64 = 8 << 20;
/// How long the pipe is given: for a free instance, counted anew while others
/// get theirs, and for each of writing the event and hearing of it.
const LIMITS: Limits = Limits {
    connect: Duration::from_secs(1),
    quiet: Duration::from_secs(1),
};

/// Runs the hook. Nothing is printed and the status is always success.
pub fn run() -> ExitCode {
    // First: the events of hooks that run side by side are put in the order of
    // their starts.
    let started = SystemTime::now();
    // Nothing that is written from here on goes anywhere, a panic included.
    platform::console::mute_output();
    std::panic::set_hook(Box::new(|_| {}));
    // Before anything that could load a DLL; without it nothing is done.
    if platform::restrict_dll_search().is_ok() {
        let (done, finished) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("t3k-hook".to_owned())
            .spawn(move || {
                // A panic ends the work, not the process with another status.
                let _ = catch_unwind(AssertUnwindSafe(|| deliver(started)));
                // The receiver waits, or the process is ending.
                let _ = done.send(());
            });
        // Without a thread nothing could bound the work, so none is done.
        if worker.is_ok() {
            // The work is done or its time is up.
            let _ = finished.recv_timeout(TOTAL);
            // Not an exit, which waits for a thread that is loading a library
            // and takes as long as unloading does: nothing is left to flush.
            platform::process::end_at_once();
        }
    }
    ExitCode::SUCCESS
}

/// The value of `name`, if there is one that is text and not empty.
fn variable(name: &str) -> Option<String> {
    let value = std::env::var_os(name)?.into_string().ok()?;
    (!value.is_empty()).then_some(value)
}

/// All of `input`, if it is text of at most `limit` bytes.
fn read_input(input: impl Read, limit: u64) -> Option<String> {
    let mut bytes = Vec::new();
    input.take(limit + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > limit {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Sends the event of the input, if it is one and there is where to send it,
/// and reads what is left of the input. Every failure is silent.
fn deliver(started: SystemTime) -> Option<()> {
    let sent = send(started);
    // Outside a pane and past the limit the input was not read to its end. Who
    // writes it must not find the pipe closed. Keys are not waited for.
    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        let _ = std::io::copy(&mut stdin.lock(), &mut std::io::sink());
    }
    sent
}

fn send(started: SystemTime) -> Option<()> {
    let pane = variable(PANE_VARIABLE)?;
    let token = variable(TOKEN_VARIABLE)?;
    let input = read_input(std::io::stdin().lock(), MAX_INPUT)?;
    let event = reduce(&input)?;
    // A pane of a program that takes no requests has no pipe: the event is not
    // for the program that may serve the default name.
    let pipe = variable(PIPE_VARIABLE)?;
    let instance = variable(INSTANCE_VARIABLE)?;
    let at = started.duration_since(UNIX_EPOCH).ok()?.as_millis();
    let line = Envelope {
        pane: &pane,
        token: &token,
        instance: &instance,
        at: u64::try_from(at).ok()?,
        event: &event,
    }
    .to_line()?;
    client::send_event(&pipe, &line, LIMITS).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_read_whole_up_to_its_limit() {
        assert_eq!(read_input(&b"abc"[..], 3).as_deref(), Some("abc"));
        assert_eq!(read_input(&b""[..], 3).as_deref(), Some(""));
        assert_eq!(read_input(&b"abcd"[..], 3), None);
        assert_eq!(read_input(&b"a\xff"[..], 3), None);
        // Endless input ends at the limit.
        assert_eq!(read_input(std::io::repeat(b'x'), 1000), None);
    }
}
