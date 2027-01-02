//! [`PtyIo`] over the Unix pseudoterminal of `alacritty_terminal`.
//!
//! This is the least that runs a shell. The drop waits for a child that ignores
//! `SIGHUP`, the shell is not started as a login shell, and no locale is set
//! for it.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::Arc;

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, EventedReadWrite, Options, Shell};
use polling::{Event, PollMode, Poller};

use super::{PtyIo, environment, spawn_unless_closed};
use crate::cmdline::ShellCommand;
use crate::pane::folder;
use crate::size::PaneSize;
use crate::start::StartDirectory;

/// The key of the events of the terminal, which the pane loop does not look at.
const KEY: usize = 0;

/// `EIO`, which has this number on Linux and macOS: what the terminal gives once
/// nothing holds its other end open.
const EIO: i32 = 5;

/// What the terminal says it is, unless the pane is told otherwise.
const TERMINAL_TYPE: [(&str, &str); 2] = [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")];

/// Starts `shell` on a new pseudoterminal, unless `closing` says that the pane
/// has been closed meanwhile. Call on the pane thread only: it starts a process
/// and may panic.
pub(in crate::pane) fn open(
    shell: &ShellCommand,
    start: &StartDirectory,
    env: &[(String, String)],
    size: PaneSize,
    closing: &dyn Fn() -> bool,
) -> Result<UnixPty, String> {
    shell.raw().map_err(|err| err.to_string())?;
    let mut env = environment(env)?;
    for (name, value) in TERMINAL_TYPE {
        env.entry(name.to_owned())
            .or_insert_with(|| value.to_owned());
    }
    let (pty, notice) = spawn_unless_closed(
        shell,
        || folder::resolve(shell, start),
        closing,
        |shell, directory| spawn(shell, directory, env.clone(), size),
    )?;
    Ok(UnixPty {
        pty,
        notice,
        poller: None,
        write_blocked: false,
    })
}

fn spawn(
    shell: &ShellCommand,
    directory: Option<&Path>,
    env: HashMap<String, String>,
    size: PaneSize,
) -> Result<tty::Pty, String> {
    let (program, args) = shell.raw().map_err(|err| err.to_string())?;
    let options = Options {
        shell: Some(Shell::new(program, args)),
        working_directory: directory.map(Path::to_owned),
        // Only read by the crate's event loop, which is not used.
        drain_on_exit: false,
        env,
    };
    tty::new(&options, size.window_size(), 0).map_err(|err| err.to_string())
}

pub(in crate::pane) struct UnixPty {
    pty: tty::Pty,
    notice: Option<String>,
    /// Set while the terminal is registered.
    poller: Option<Arc<Poller>>,
    /// Whether the last write could take nothing, so that the next wait has to
    /// be for room as well.
    write_blocked: bool,
}

impl UnixPty {
    /// Asks for one wakeup: when there is something to read or, with
    /// `writable`, room to write. Anything more lasting would fire again and
    /// again, as there is nearly always room to write.
    fn arm(&mut self, writable: bool) -> io::Result<()> {
        let Some(poller) = &self.poller else {
            return Ok(());
        };
        let interest = Event::new(KEY, true, writable);
        self.pty.reregister(poller, interest, PollMode::Oneshot)
    }
}

impl Drop for UnixPty {
    /// Takes back a registration that is still there, before the descriptors
    /// are closed.
    fn drop(&mut self) {
        if let Some(poller) = self.poller.take() {
            // Nobody is left to be told.
            let _ = self.pty.deregister(&poller);
        }
    }
}

impl PtyIo for UnixPty {
    #[allow(unsafe_code)] // `EventedReadWrite::register` is an unsafe fn.
    fn register(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        // Kept first, so that the drop also undoes a registration that failed
        // half way.
        self.poller = Some(Arc::clone(poller));
        // SAFETY: the contract is that the registered sources outlive their
        // registration. They are the descriptors of `self.pty`, and they are
        // deregistered by `deregister` or by the drop of `self`, both of which
        // run before `self.pty` is dropped.
        unsafe {
            self.pty
                .register(poller, Event::readable(KEY), PollMode::Oneshot)
        }
    }

    fn deregister(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        self.poller = None;
        self.pty.deregister(poller)
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.pty.reader().read(buf) {
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                let writable = std::mem::take(&mut self.write_blocked);
                self.arm(writable)?;
                Ok(0)
            }
            // The end of the output. Nothing is armed, as it would fire for
            // ever; the end of the child wakes the loop.
            Err(err) if err.raw_os_error() == Some(EIO) => Ok(0),
            read => read,
        }
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = match self.pty.writer().write(bytes) {
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => 0,
            // Nothing will read it. The input stays queued until the end of the
            // child ends the pane.
            Err(err) if err.raw_os_error() == Some(EIO) => return Ok(0),
            written => written?,
        };
        self.write_blocked = written == 0;
        if self.write_blocked {
            self.arm(true)?;
        }
        Ok(written)
    }

    /// The crate ends the whole process if the system refuses the new size.
    fn resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size);
    }

    fn child_exit(&mut self) -> Option<Option<i32>> {
        self.pty
            .next_child_event()
            .map(|ChildEvent::Exited(status)| status.and_then(|s| s.code()))
    }

    fn child_pid(&self) -> Option<u32> {
        Some(self.pty.child().id())
    }

    fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }
}
