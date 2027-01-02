//! The ConPTY implementation of [`PtyIo`].

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{
    self, ChildEvent, EventedPty, EventedReadWrite, Options, PTY_CHILD_EVENT_TOKEN, Shell,
};
use polling::{Event, PollMode, Poller};
use windows_sys::Win32::System::Threading::TerminateProcess;

use super::{PtyIo, environment, spawn_unless_closed};
use crate::cmdline::ShellCommand;
use crate::pane::folder;
use crate::size::PaneSize;
use crate::start::StartDirectory;

/// Starts `shell` on a new ConPTY, unless `closing` says that the pane has been
/// closed meanwhile. Call on the pane thread only: it starts a process and may
/// panic.
pub(in crate::pane) fn open(
    shell: &ShellCommand,
    start: &StartDirectory,
    env: &[(String, String)],
    size: PaneSize,
    closing: &dyn Fn() -> bool,
) -> Result<ConPty, String> {
    let shown = shell.program.display();
    shell.quoted().map_err(|err| err.to_string())?;
    let env = environment(env)?;
    // Checked here because a failed `CreateProcessW` inside `tty::new` leaks
    // the pseudoconsole it has already created.
    if !shell.program.is_file() {
        return Err(format!("cannot start {shown}: the file does not exist"));
    }
    let (pty, notice) = spawn_unless_closed(
        shell,
        || folder::resolve(shell, start),
        closing,
        |shell, directory| spawn(shell, directory, env.clone(), size),
    )?;
    Ok(ConPty {
        pty,
        notice,
        heard: false,
        writes_first: newer_host_beside_the_program(),
        started: Instant::now(),
    })
}

/// With the two files beside the program a pane gets the host in
/// `OpenConsole.exe`, which writes while a client is still connecting.
fn newer_host_beside_the_program() -> bool {
    std::env::current_exe().is_ok_and(|exe| {
        ["conpty.dll", "OpenConsole.exe"]
            .iter()
            .all(|name| exe.with_file_name(name).is_file())
    })
}

/// How long after its start a child of such a host may not have connected yet.
const CONNECT_TIME: Duration = Duration::from_secs(3);

/// Whether a child of a pane that closes has to be ended, as the close of the
/// terminal may not reach it. `heard` says that the terminal wrote something,
/// `writes_first` that it may do so before the child has connected.
fn must_be_ended(heard: bool, writes_first: bool, age: Duration) -> bool {
    if writes_first {
        age < CONNECT_TIME
    } else {
        !heard
    }
}

fn spawn(
    shell: &ShellCommand,
    directory: Option<&Path>,
    env: HashMap<String, String>,
    size: PaneSize,
) -> Result<tty::Pty, String> {
    let (program, args) = shell.quoted().map_err(|err| err.to_string())?;
    let options = Options {
        shell: Some(Shell::new(program, args)),
        working_directory: directory.map(Path::to_owned),
        // Only read by the crate's event loop, which is not used.
        drain_on_exit: false,
        env,
        // Quoted above.
        escape_args: false,
    };
    tty::new(&options, size.window_size(), 0).map_err(|err| err.to_string())
}

pub(in crate::pane) struct ConPty {
    pty: tty::Pty,
    notice: Option<String>,
    /// Whether anything has been read from the terminal.
    heard: bool,
    /// Whether the host may write before the child has connected.
    writes_first: bool,
    started: Instant,
}

impl Drop for ConPty {
    /// Ends a child that the close of the terminal would not end. This runs
    /// before `pty` is dropped, which is what closes the pseudoconsole.
    ///
    /// The console host passes the close on to the processes connected to it at
    /// that moment, and never again. One that connects later stays for ever,
    /// and the host with it. The host writes its first bytes when the child
    /// connects, and a console program connects before any of its own code
    /// runs, so a child of a terminal that nothing was read from has done next
    /// to nothing yet. The host in `OpenConsole.exe` writes while the child is still
    /// connecting, so there only the age of the child tells.
    #[allow(unsafe_code)] // `TerminateProcess` is an FFI function.
    fn drop(&mut self) {
        // The first bytes may have come and not been read yet. The reader may
        // say once that nothing is there although bytes are, so it is asked a
        // few times.
        let mut waiting = || matches!(self.pty.reader().read(&mut [0]), Ok(1..));
        let heard = self.heard || (!self.writes_first && (0..8).any(|_| waiting()));
        if !must_be_ended(heard, self.writes_first, self.started.elapsed()) {
            return;
        }
        let child = self.pty.child_watcher().raw_handle();
        // The result is not looked at: with the handle that created the
        // process the call fails only for a process that has ended already.
        // SAFETY: the handle is the one `CreateProcessW` gave to `tty::new`.
        // The crate never closes it, and `self.pty` is alive.
        unsafe { TerminateProcess(child, 1) };
    }
}

impl PtyIo for ConPty {
    #[allow(unsafe_code)] // `EventedReadWrite::register` is an unsafe fn.
    fn register(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        // SAFETY: the contract is that the registered sources outlive their
        // registration. On Windows `tty::Pty` registers no raw handle with the
        // poller: its pipes and its child watcher only keep a clone of the
        // `Arc<Poller>` and post completion packets to it. All of them are
        // owned by `self.pty`, so none can post after it is dropped.
        unsafe {
            self.pty
                .register(poller, Event::all(PTY_CHILD_EVENT_TOKEN), PollMode::Level)
        }
    }

    fn deregister(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        self.pty.deregister(poller)
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.pty.reader().read(buf)?;
        self.heard |= read > 0;
        Ok(read)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.pty.writer().write(bytes)
    }

    fn resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size);
    }

    fn child_exit(&mut self) -> Option<Option<i32>> {
        self.pty
            .next_child_event()
            .map(|ChildEvent::Exited(status)| status.and_then(|s| s.code()))
    }

    fn child_pid(&self) -> Option<u32> {
        self.pty
            .child_watcher()
            .pid()
            .map(std::num::NonZeroU32::get)
    }

    fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn a_child_that_may_not_have_connected_is_ended_with_its_pane() {
        let (young, old) = (Duration::from_millis(100), CONNECT_TIME);
        // The host of Windows writes when the child has connected.
        assert!(must_be_ended(false, false, old));
        assert!(!must_be_ended(true, false, young));
        // The other one may write before the child has connected.
        assert!(must_be_ended(true, true, young));
        assert!(!must_be_ended(true, true, old));
    }

    /// The other half of what the drop of a [`ConPty`] decides: a child whose
    /// terminal was heard is left to the close of the terminal, which lets it
    /// end by itself.
    #[test]
    #[allow(unsafe_code)] // Waits for the child and asks how it ended.
    fn a_child_that_was_heard_is_not_ended_by_force() {
        use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
        use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};

        let root = std::env::var_os("SystemRoot").expect("SystemRoot is set on Windows");
        let program = PathBuf::from(root).join("System32").join("cmd.exe");
        let shell = ShellCommand::new(program, ["/d"]);
        let (start, size) = (StartDirectory::Inherit, PaneSize::default());
        let mut pty = open(&shell, &start, &[], size, &|| false).expect("a terminal");
        // Everything the shell writes at its start is read, so that the drop
        // finds nothing waiting and goes by what was heard before.
        let started = Instant::now();
        let mut buffer = [0; 4096];
        let mut last = None;
        while last.is_none_or(|at: Instant| at.elapsed() < Duration::from_millis(500)) {
            if pty.read(&mut buffer).expect("a read") > 0 {
                last = Some(Instant::now());
            } else {
                assert!(started.elapsed() < Duration::from_secs(60), "no output");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        if pty.writes_first {
            // There a young child is ended whatever was heard.
            std::thread::sleep(CONNECT_TIME.saturating_sub(pty.started.elapsed()));
        }
        let child = pty.pty.child_watcher().raw_handle();
        drop(pty);
        // SAFETY: the handle of the child, which the crate never closes. A
        // child that stays is ended, so that the test leaves none behind.
        let (ended, code) = unsafe {
            let ended = WaitForSingleObject(child, 60_000) == WAIT_OBJECT_0;
            if !ended {
                TerminateProcess(child, 2);
            }
            let mut code = 0;
            GetExitCodeProcess(child, &mut code);
            (ended, code)
        };
        assert!(ended, "the child did not end");
        // What the drop gives a child that it ends itself.
        assert_ne!(code, 1);
    }
}
