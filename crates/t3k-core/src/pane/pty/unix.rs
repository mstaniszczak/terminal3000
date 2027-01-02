//! The pseudoterminal of Unix.
//!
//! [`tty`] does the start. What it leaves open is seen to here: it ignores a
//! folder that is not there, ends the whole program when a resize fails, and
//! waits without limit for a child when it is dropped.

use std::collections::HashMap;
use std::ffi::{CStr, OsStr};
use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, EventedReadWrite, Options, Shell};
use polling::{Event, PollMode, Poller};
use rustix::fs::{Access, Mode, OFlags, access, open as open_file};
use rustix::io::{Errno, FdFlags, fcntl_setfd};
use rustix::process::{
    Pid, Resource, Signal, WaitId, WaitIdOptions, getrlimit, kill_process_group, setrlimit, waitid,
};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Action, Winsize, tcflow, tcgetpgrp, tcsetwinsize};

use super::{PtyIo, environment, spawn_unless_closed};
use crate::cmdline::ShellCommand;
use crate::pane::folder;
use crate::size::PaneSize;
use crate::start::StartDirectory;

/// How long a shell may take to end after it was told that its terminal is
/// gone. An editor saves its work in this time.
const HANGUP_TIME: Duration = Duration::from_secs(1);
/// How long to wait for a shell that was killed.
const KILL_TIME: Duration = Duration::from_secs(2);
/// Most bytes thrown away between two looks at a shell that is ending.
const DISCARD: usize = 1024 * 1024;

/// The shell of an account that names none that can be started.
const FALLBACK_SHELL: &str = "/bin/zsh";
/// Used if nothing says which characters the terminal shows. It is a name that
/// other systems know too, because `ssh` passes it on.
const FALLBACK_LOCALE: &str = "en_US.UTF-8";

/// Held while a terminal is opened and its shell started. The system cannot open
/// one that is closed in other programs from the beginning, so a shell started
/// by another pane in that moment would keep it open.
static STARTING: Mutex<()> = Mutex::new(());

/// More open files than any number of panes needs, and no more than the system
/// accepts for a process.
const FILE_LIMIT: u64 = 10_240;

/// Starts `shell` on a new terminal, unless `closing` says that the pane has
/// been closed meanwhile. Call on the pane thread only: it starts a process.
pub(in crate::pane) fn open(
    shell: &ShellCommand,
    start: &StartDirectory,
    env: &[(String, String)],
    size: PaneSize,
    closing: &dyn Fn() -> bool,
) -> Result<UnixPty, String> {
    shell.raw().map_err(|err| err.to_string())?;
    // Checked here because a start that fails inside `tty::new` leaks the
    // signal handler it has already registered.
    check_program(&shell.program)
        .map_err(|problem| format!("cannot start {}: {problem}", shell.program.display()))?;
    let mut env = environment(env)?;
    complete(&mut env, |name| std::env::var(name).ok());
    let ((pty, shell_end), notice) = spawn_unless_closed(
        shell,
        || folder::resolve(shell, start),
        closing,
        |shell, directory| spawn(shell, directory, env.clone(), size),
    )?;
    Ok(UnixPty {
        pty,
        _shell_end: shell_end,
        notice,
        reaped: false,
    })
}

fn check_program(program: &Path) -> Result<(), &'static str> {
    match fs::metadata(program) {
        Ok(found) if !found.is_file() => Err("it is not a file"),
        Ok(_) if access(program, Access::EXEC_OK).is_err() => {
            Err("the file is not a program that may be run")
        }
        Ok(_) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Err("the file does not exist"),
        Err(_) => Err("the file cannot be looked at"),
    }
}

/// The crate starts the shell elsewhere, and says nothing, if it cannot enter
/// the folder.
fn check_directory(directory: &Path) -> Result<(), String> {
    let found = fs::metadata(directory).map_err(|err| err.to_string())?;
    if !found.is_dir() {
        return Err("it is not a folder".to_owned());
    }
    access(directory, Access::EXEC_OK).map_err(|err| io::Error::from(err).to_string())
}

fn spawn(
    shell: &ShellCommand,
    directory: Option<&Path>,
    env: HashMap<String, String>,
    size: PaneSize,
) -> Result<(tty::Pty, OwnedFd), String> {
    let (program, args) = shell.raw().map_err(|err| err.to_string())?;
    if let Some(directory) = directory {
        check_directory(directory)?;
    }
    let options = Options {
        shell: Some(Shell::new(program, args)),
        working_directory: directory.map(Path::to_owned),
        // Only read by the crate's event loop, which is not used.
        drain_on_exit: false,
        env,
    };
    let _alone = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
    let started = open_terminal(size.text_area_window_size()).and_then(|(terminal, shell_end)| {
        let pty = tty::from_fd(&options, 0, terminal, shell_end.try_clone()?)?;
        Ok((pty, shell_end))
    });
    started.map_err(|err| err.to_string())
}

/// A new terminal of this size: the end for this program and the end for the
/// shell.
fn open_terminal(size: WindowSize) -> io::Result<(OwnedFd, OwnedFd)> {
    let terminal = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
    fcntl_setfd(&terminal, FdFlags::CLOEXEC)?;
    grantpt(&terminal)?;
    unlockpt(&terminal)?;
    let name = ptsname(&terminal, Vec::new())?;
    let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
    let shell_end = open_file(name.as_c_str(), flags, Mode::empty())?;
    set_size(&shell_end, size)?;
    Ok((terminal, shell_end))
}

/// Adds what a program needs to know about the terminal. `inherited` looks up
/// a variable of this process, which the child gets too.
fn complete(env: &mut HashMap<String, String>, inherited: impl Fn(&str) -> Option<String>) {
    // Not inherited: those would describe the terminal this program was
    // started from.
    for (name, value) in [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")] {
        env.entry(name.to_owned())
            .or_insert_with(|| value.to_owned());
    }
    // A program started from the desktop has none of these, and then a shell
    // takes each byte of a letter beyond ASCII for a character. An empty one
    // counts as not set.
    let set = ["LC_ALL", "LC_CTYPE", "LANG"].iter().any(|name| {
        let value = env.get(*name).cloned().or_else(|| inherited(name));
        value.is_some_and(|value| !value.is_empty())
    });
    if !set {
        env.insert("LANG".to_owned(), FALLBACK_LOCALE.to_owned());
    }
}

/// The shell of the user's account, started as a login shell, which reads the
/// files where the search path is set up.
pub fn login_shell() -> ShellCommand {
    let program = account_shell()
        .filter(|shell| check_program(shell).is_ok())
        .unwrap_or_else(|| PathBuf::from(FALLBACK_SHELL));
    ShellCommand::new(program, ["-l"])
}

/// Not `SHELL`, which a shell can have set for its own children.
#[allow(unsafe_code)] // The user database has a C interface only.
fn account_shell() -> Option<PathBuf> {
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut text = vec![0; 16 * 1024];
    let mut found = ptr::null_mut();
    // SAFETY: every pointer is to a live local of the type asked for, and the
    // length is that of the buffer.
    let result = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            entry.as_mut_ptr(),
            text.as_mut_ptr(),
            text.len(),
            &mut found,
        )
    };
    if result != 0 || found.is_null() {
        return None;
    }
    // SAFETY: on success `found` points to `entry`, which has been filled in,
    // and its texts end with a NUL and are in `text`, which is still alive.
    let shell = unsafe {
        let shell = (*found).pw_shell;
        (!shell.is_null()).then(|| CStr::from_ptr(shell).to_bytes())
    }?;
    (!shell.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(shell)))
}

/// Lets this process open enough files for many panes. Each takes several, and
/// a program started from the desktop may have only 256. The shells inherit
/// the new limit. Call once, at the start.
pub fn raise_file_limit() -> io::Result<()> {
    let mut limit = getrlimit(Resource::Nofile);
    let wanted = limit
        .maximum
        .map_or(FILE_LIMIT, |most| most.min(FILE_LIMIT));
    if limit.current.is_some_and(|current| current < wanted) {
        limit.current = Some(wanted);
        setrlimit(Resource::Nofile, limit)?;
    }
    Ok(())
}

fn set_size(terminal: impl AsFd, size: WindowSize) -> io::Result<()> {
    let size = Winsize {
        ws_row: size.num_lines,
        ws_col: size.num_cols,
        ws_xpixel: size.num_cols.saturating_mul(size.cell_width),
        ws_ypixel: size.num_lines.saturating_mul(size.cell_height),
    };
    Ok(tcsetwinsize(terminal, size)?)
}

pub(in crate::pane) struct UnixPty {
    pty: tty::Pty,
    /// The end of the shell, held open and never used: macOS now and then
    /// throws away all that a short program wrote when the program was the
    /// last to have it open. Closed after `pty`, when nobody waits for output.
    _shell_end: OwnedFd,
    notice: Option<String>,
    /// Whether the end of the shell has been taken note of. Its process id may
    /// belong to another process from then on, so nothing here signals it. The
    /// crate still does, once, when it is dropped.
    reaped: bool,
}

impl UnixPty {
    /// Ends the shell, by force if it does not go by itself.
    fn end_shell(&mut self) {
        let Some(shell) = i32::try_from(self.pty.child().id())
            .ok()
            .and_then(Pid::from_raw)
        else {
            return;
        };
        // The shell leads a session and with it a group of its own. Errors
        // mean that nobody is left in a group.
        let _ = kill_process_group(shell, Signal::HUP);
        // A stopped process gets the other signal only when it goes on.
        let _ = kill_process_group(shell, Signal::CONT);
        if self.ends_within(shell, HANGUP_TIME) {
            return;
        }
        // What runs in the foreground of a shell has a group of its own.
        if let Ok(front) = tcgetpgrp(self.pty.file())
            && front != shell
        {
            let _ = kill_process_group(front, Signal::KILL);
        }
        let _ = kill_process_group(shell, Signal::KILL);
        self.ends_within(shell, KILL_TIME);
    }

    fn ends_within(&mut self, shell: Pid, limit: Duration) -> bool {
        let start = Instant::now();
        let mut pause = Duration::from_millis(1);
        loop {
            // A process does not end, not even when killed, before what it
            // wrote has left the terminal, which Ctrl+S may have stopped. A
            // program can do that too, and again.
            let _ = tcflow(self.pty.file(), Action::OOn);
            self.discard_output();
            // Looks without taking note: the crate waits for the process too.
            let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
            if !matches!(waitid(WaitId::Pid(shell), options), Ok(None)) {
                return true;
            }
            if start.elapsed() >= limit {
                return false;
            }
            thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(10));
        }
    }

    fn discard_output(&mut self) {
        let mut buffer = [0; 16 * 1024];
        let mut discarded = 0;
        while discarded < DISCARD
            && let Ok(read @ 1..) = self.pty.reader().read(&mut buffer)
        {
            discarded += read;
        }
    }
}

impl Drop for UnixPty {
    /// Runs before `pty` is dropped, which waits for the shell without limit:
    /// only a process that the system cannot end, such as one that waits for
    /// a server that is gone, holds that up.
    fn drop(&mut self) {
        if !self.reaped {
            self.end_shell();
        }
    }
}

impl PtyIo for UnixPty {
    #[allow(unsafe_code)] // `EventedReadWrite::register` is an unsafe fn.
    fn register(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        // Told of changes only, which is what the contract of `read` and
        // `write` asks for. A terminal can nearly always be written to, so
        // being told of the state would never let the pane sleep.
        //
        // SAFETY: the contract is that the registered sources outlive their
        // registration. Both are owned by `self.pty`. The pane deregisters
        // them before it drops this, and where that fails the kernel removes
        // a closed descriptor by itself.
        unsafe { self.pty.register(poller, Event::all(0), PollMode::Edge) }
    }

    fn deregister(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        self.pty.deregister(poller)
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        nothing_now(self.pty.reader().read(buf))
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        nothing_now(self.pty.writer().write(bytes))
    }

    fn resize(&mut self, size: WindowSize) {
        // Not `OnResize` of the crate, which ends the program if this fails. A
        // terminal that cannot be resized has no one left to tell.
        let _ = set_size(self.pty.file(), size);
    }

    fn child_exit(&mut self) -> Option<Option<i32>> {
        let ChildEvent::Exited(status) = self.pty.next_child_event()?;
        self.reaped = true;
        Some(status.and_then(|status| status.code()))
    }

    fn child_pid(&self) -> Option<u32> {
        Some(self.pty.child().id())
    }

    fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }
}

/// A terminal that no program has open any more answers with `EIO`. That is not
/// a failure: the end of the shell follows, or it goes on without a terminal.
fn nothing_now(result: io::Result<usize>) -> io::Result<usize> {
    match result {
        Err(err)
            if err.kind() == ErrorKind::WouldBlock
                || err.raw_os_error() == Some(Errno::IO.raw_os_error()) =>
        {
            Ok(0)
        }
        other => other,
    }
}

#[cfg(test)]
mod tests;
