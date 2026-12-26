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

use super::folder::{self, Resolved};
use crate::cmdline::ShellCommand;
use crate::size::PaneSize;
use crate::start::StartDirectory;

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
    /// `Some` once, if the start differs from what was asked for in a way the
    /// user has to know about.
    fn take_notice(&mut self) -> Option<String> {
        None
    }
}

/// Starts `shell` on a new ConPTY, unless `closing` says that the pane has been
/// closed meanwhile. Call on the pane thread only: it starts a process and may
/// panic.
pub(super) fn open_conpty(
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
    Ok(ConPty { pty, notice })
}

/// Resolves where the shell starts and starts it there. Looking for the folder
/// can take long, so nothing is started for a pane that was closed meanwhile:
/// what its command does by itself would be begun and cut off.
fn spawn_unless_closed<T>(
    asked: &ShellCommand,
    resolve: impl FnOnce() -> Result<Resolved, String>,
    closing: &dyn Fn() -> bool,
    spawn: impl FnMut(&ShellCommand, Option<&Path>) -> Result<T, String>,
) -> Result<(T, Option<String>), String> {
    let resolved = resolve()?;
    if closing() {
        return Err("the pane was closed before its shell started".to_owned());
    }
    spawn_resolved(asked, resolved, spawn)
}

/// Starts the shell where [`folder::resolve`] placed it, and once more as it
/// was asked for, in the default directory, if that fails and may be done.
/// Returns what `spawn` made and the notice for the user.
fn spawn_resolved<T>(
    asked: &ShellCommand,
    resolved: Resolved,
    mut spawn: impl FnMut(&ShellCommand, Option<&Path>) -> Result<T, String>,
) -> Result<(T, Option<String>), String> {
    let shown = asked.program.display();
    let err = match spawn(&resolved.shell, resolved.process_directory.as_deref()) {
        Ok(started) => return Ok((started, resolved.notice)),
        Err(err) => err,
    };
    // A directory can be there and still not be one a process starts in. The
    // second try is worth the pseudoconsole that the first one leaked.
    match (resolved.folder, resolved.process_directory) {
        (Some(folder), Some(_)) if resolved.may_fall_back => {
            let started =
                spawn(asked, None).map_err(|err| format!("cannot start {shown}: {err}"))?;
            let problem = format!("the folder {folder} could not be used: {err}");
            Ok((started, Some(folder::fell_back(&problem))))
        }
        (Some(folder), _) => Err(format!(
            "cannot start {shown} in the folder {folder}: {err}"
        )),
        (None, _) => Err(format!("cannot start {shown}: {err}")),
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

pub(super) struct ConPty {
    pty: tty::Pty,
    notice: Option<String>,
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
        self.pty.reader().read(buf)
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
    use std::cell::Cell;
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn nothing_is_started_for_a_pane_closed_while_its_folder_was_looked_for() {
        let wsl = ShellCommand::new(r"C:\wsl.exe", Vec::<String>::new());
        let start = StartDirectory::Linux("/srv/project-a".to_owned());
        for close in [true, false] {
            let closed = Cell::new(false);
            let mut spawned = 0;
            let outcome = spawn_unless_closed(
                &wsl,
                || {
                    folder::resolve_asking(&wsl, &start, |_, _, _| {
                        closed.set(close);
                        Ok(())
                    })
                },
                &|| closed.get(),
                |_, _| {
                    spawned += 1;
                    Ok(())
                },
            );
            assert_eq!(spawned, u32::from(!close), "closed: {close}");
            assert_eq!(outcome.is_err(), close, "{outcome:?}");
        }
    }

    /// What a start gives whose tries end as `outcomes` say, and the
    /// directories that were tried.
    fn tried(
        may_fall_back: bool,
        outcomes: &[Result<(), &str>],
    ) -> (Result<Option<String>, String>, Vec<Option<PathBuf>>) {
        let asked = ShellCommand::new(r"C:\sh.exe", ["-asked"]);
        let resolved = Resolved {
            shell: ShellCommand::new(r"C:\sh.exe", ["-placed"]),
            process_directory: Some(PathBuf::from(r"C:\project-a")),
            notice: None,
            folder: Some(r"C:\project-a".to_owned()),
            may_fall_back,
        };
        let mut outcomes = outcomes.iter();
        let mut directories = Vec::new();
        let result = spawn_resolved(&asked, resolved, |shell, directory| {
            let expected = if directory.is_some() {
                "-placed"
            } else {
                "-asked"
            };
            assert_eq!(shell.args, [expected]);
            directories.push(directory.map(Path::to_owned));
            let outcome = outcomes.next().expect("no further try");
            outcome.map_err(str::to_owned)
        });
        (result.map(|((), notice)| notice), directories)
    }

    #[test]
    fn a_failed_start_in_a_preferred_folder_is_tried_once_without_it() {
        let folder = Some(PathBuf::from(r"C:\project-a"));
        let (result, directories) = tried(true, &[Err("denied"), Ok(())]);
        assert_eq!(
            result,
            Ok(Some(
                r"the folder C:\project-a could not be used: denied; started in the default folder"
                    .to_owned()
            ))
        );
        assert_eq!(directories, [folder.clone(), None]);

        let (result, directories) = tried(true, &[Err("denied"), Err("still")]);
        assert_eq!(result, Err(r"cannot start C:\sh.exe: still".to_owned()));
        assert_eq!(directories.len(), 2);

        let (result, directories) = tried(false, &[Err("denied")]);
        assert_eq!(
            result,
            Err(r"cannot start C:\sh.exe in the folder C:\project-a: denied".to_owned())
        );
        assert_eq!(directories, [folder]);

        assert_eq!(tried(true, &[Ok(())]).0, Ok(None));
    }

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
