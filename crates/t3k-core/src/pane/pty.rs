//! The narrow interface the pane loop needs from a pseudoterminal, and its
//! ConPTY implementation.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{
    self, ChildEvent, EventedPty, EventedReadWrite, Options, PTY_CHILD_EVENT_TOKEN, Shell,
};
use polling::{Event, PollMode, Poller};

use crate::cmdline::ShellCommand;
use crate::size::PaneSize;

/// A pseudoterminal driven by the pane thread. Nothing here blocks.
pub(super) trait PtyIo {
    /// Wakes `poller` when there is something to read or write, or the child
    /// has ended.
    fn register(&mut self, poller: &Arc<Poller>) -> io::Result<()>;
    fn deregister(&mut self, poller: &Arc<Poller>) -> io::Result<()>;
    /// Returns 0 when nothing is there now; a wakeup is then arranged. A
    /// non-zero result arranges none, so the caller has to read again.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    /// Returns 0 when nothing can be taken now; a wakeup is then arranged.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize>;
    /// May panic: ConPTY failures are assertions inside the crate.
    fn resize(&mut self, size: WindowSize);
    /// `Some` once, when the child has ended, with its exit code if known.
    fn child_exit(&mut self) -> Option<Option<i32>>;
    fn child_pid(&self) -> Option<u32>;
}

/// Starts `shell` on a new ConPTY. Call on the pane thread only: it starts a
/// process and may panic.
pub(super) fn open_conpty(
    shell: &ShellCommand,
    working_directory: Option<&Path>,
    env: &[(String, String)],
    size: PaneSize,
) -> Result<ConPty, String> {
    let shown = shell.program.display();
    let (program, args) = shell.quoted().map_err(|err| err.to_string())?;
    let env = environment(env)?;
    // Checked here because a failed `CreateProcessW` inside `tty::new` leaks
    // the pseudoconsole it has already created.
    if !shell.program.is_file() {
        return Err(format!("cannot start {shown}: the file does not exist"));
    }
    if let Some(dir) = working_directory
        && !dir.is_dir()
    {
        return Err(format!(
            "cannot start {shown}: the working directory {} does not exist",
            dir.display()
        ));
    }
    let options = Options {
        shell: Some(Shell::new(program, args)),
        working_directory: working_directory.map(Path::to_owned),
        // Only read by the crate's event loop, which is not used.
        drain_on_exit: false,
        env,
        // Quoted above.
        escape_args: false,
    };
    tty::new(&options, size.window_size(), 0)
        .map(ConPty)
        .map_err(|err| format!("cannot start {shown}: {err}"))
}

/// The extra variables of the child. The crate writes them into the
/// environment block as they are, so a NUL or a `=` in a name would turn one
/// variable into another.
fn environment(env: &[(String, String)]) -> Result<HashMap<String, String>, String> {
    for (name, value) in env {
        if name.is_empty() || name.contains(['=', '\0']) || value.contains('\0') {
            return Err(format!(
                "cannot set the environment variable {name:?}: the name or the value is invalid"
            ));
        }
    }
    Ok(env.iter().cloned().collect())
}

pub(super) struct ConPty(tty::Pty);

impl PtyIo for ConPty {
    #[allow(unsafe_code)] // `EventedReadWrite::register` is an unsafe fn.
    fn register(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        // SAFETY: the contract is that the registered sources outlive their
        // registration. On Windows `tty::Pty` registers no raw handle with the
        // poller: its pipes and its child watcher only keep a clone of the
        // `Arc<Poller>` and post completion packets to it. All of them are
        // owned by `self.0`, so none can post after it is dropped.
        unsafe {
            self.0
                .register(poller, Event::all(PTY_CHILD_EVENT_TOKEN), PollMode::Level)
        }
    }

    fn deregister(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        self.0.deregister(poller)
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.reader().read(buf)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.writer().write(bytes)
    }

    fn resize(&mut self, size: WindowSize) {
        self.0.on_resize(size);
    }

    fn child_exit(&mut self) -> Option<Option<i32>> {
        self.0
            .next_child_event()
            .map(|ChildEvent::Exited(status)| status.and_then(|s| s.code()))
    }

    fn child_pid(&self) -> Option<u32> {
        self.0.child_watcher().pid().map(std::num::NonZeroU32::get)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn environment_names_and_values_are_checked() {
        let pair = |name: &str, value: &str| vec![(name.to_owned(), value.to_owned())];
        let good = environment(&pair("TERM_PROGRAM", "a=b c")).expect("valid");
        assert_eq!(good.get("TERM_PROGRAM").map(String::as_str), Some("a=b c"));
        for (name, value) in [("", "x"), ("A=B", "x"), ("A\0", "x"), ("A", "x\0B=C")] {
            assert!(
                environment(&pair(name, value)).is_err(),
                "{name:?} {value:?}"
            );
        }
    }
}
