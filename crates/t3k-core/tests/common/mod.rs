//! Driving panes with real shells from tests.

// Each test binary uses its own part of this module.
#![allow(dead_code)]
#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use t3k_core::{Pane, PaneConfig, PaneSize, PaneState, ShellCommand};

/// Generous: the machine runs many other things.
pub const TIMEOUT: Duration = Duration::from_secs(180);

pub const WSL_DISTRO: &str = "Ubuntu-22.04";

pub fn system32(path: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").expect("SystemRoot is set on Windows");
    PathBuf::from(root).join("System32").join(path)
}

pub fn cmd() -> ShellCommand {
    ShellCommand::new(system32("cmd.exe"), ["/d"])
}

pub fn powershell() -> ShellCommand {
    ShellCommand::new(
        system32(r"WindowsPowerShell\v1.0\powershell.exe"),
        [
            "-NoLogo",
            "-NoProfile",
            "-NoExit",
            // Keeps what the tests type out of the user's history file.
            "-Command",
            "Set-PSReadLineOption -HistorySaveStyle SaveNothing",
        ],
    )
}

/// Where PowerShell 7 is: what its installer puts under Program Files, or the
/// app execution alias of the Store package. Prints why a test is skipped if
/// neither is there.
pub fn pwsh_program() -> Option<PathBuf> {
    let under = |variable: &str, path: &str| {
        std::env::var_os(variable).map(|root| PathBuf::from(root).join(path))
    };
    let found = [
        under("ProgramFiles", r"PowerShell\7\pwsh.exe"),
        under(
            "LOCALAPPDATA",
            r"Microsoft\WindowsApps\Microsoft.PowerShell_8wekyb3d8bbwe\pwsh.exe",
        ),
    ]
    .into_iter()
    .flatten()
    .find(|path| path.is_file());
    if found.is_none() {
        eprintln!("SKIPPED: PowerShell 7 is not installed");
    }
    found
}

/// [`powershell`] with PowerShell 7.
pub fn pwsh() -> Option<ShellCommand> {
    Some(ShellCommand::new(pwsh_program()?, powershell().args))
}

pub fn wsl() -> ShellCommand {
    ShellCommand::new(
        system32("wsl.exe"),
        [
            "-d",
            WSL_DISTRO,
            "--exec",
            "/usr/bin/env",
            // Keeps the tests out of the user's bash history.
            "HISTFILE=/dev/null",
            "/bin/bash",
            "--norc",
            "--noprofile",
            "-i",
        ],
    )
}

/// Runs a command of the tests themselves, for 60 s at most.
pub fn run_bounded(command: &mut Command) -> Result<ExitStatus, String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("it cannot be started: {err}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if start.elapsed() < Duration::from_secs(60) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                // Our own process, nothing else.
                let _ = child.kill();
                let _ = child.wait();
                return Err("it did not answer in 60 s".to_owned());
            }
            Err(err) => return Err(format!("it cannot be waited for: {err}")),
        }
    }
}

/// Whether the distribution starts. Prints why a test is skipped if not.
pub fn wsl_available() -> bool {
    let mut probe = Command::new(system32("wsl.exe"));
    let reason = match run_bounded(probe.args(["-d", WSL_DISTRO, "--exec", "/bin/true"])) {
        Ok(status) if status.success() => return true,
        Ok(status) => format!("{WSL_DISTRO} answered with {status}"),
        Err(reason) => format!("wsl.exe: {reason}"),
    };
    eprintln!("SKIPPED: WSL is unavailable: {reason}");
    false
}

/// Whether a process with this id exists.
pub fn process_exists(pid: u32) -> bool {
    let output = Command::new(system32("tasklist.exe"))
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
        .expect("tasklist runs");
    String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
}

pub struct Shell {
    pub pane: Pane,
    wakes: Arc<(Mutex<u64>, Condvar)>,
}

impl Shell {
    pub fn start(command: ShellCommand) -> Self {
        Self::start_with(PaneConfig::new(command))
    }

    pub fn start_with(config: PaneConfig) -> Self {
        let shell = Self::prepare_with(config);
        shell.pane.launch();
        shell
    }

    /// A shell that is not launched yet.
    pub fn prepare(command: ShellCommand) -> Self {
        Self::prepare_with(PaneConfig::new(command))
    }

    pub fn prepare_with(mut config: PaneConfig) -> Self {
        config.size = PaneSize::new(120, 30);
        let wakes = Arc::new((Mutex::new(0), Condvar::new()));
        let pane = Pane::prepare(config, {
            let wakes = Arc::clone(&wakes);
            move || {
                *wakes.0.lock().unwrap_or_else(PoisonError::into_inner) += 1;
                wakes.1.notify_all();
                true
            }
        });
        Self { pane, wakes }
    }

    /// Waits for `done`, looking again after every wake. Nothing is ever sent
    /// to the shell meanwhile.
    pub fn until(&self, what: &str, mut done: impl FnMut(&Self) -> bool) {
        assert!(
            self.wait(TIMEOUT, &mut done),
            "timed out waiting for {what}; state {:?}, screen:\n{}",
            self.pane.state(),
            self.screen().join("\n")
        );
    }

    pub fn wait(&self, timeout: Duration, done: &mut impl FnMut(&Self) -> bool) -> bool {
        let start = Instant::now();
        loop {
            let seen = *self.wakes.0.lock().unwrap_or_else(PoisonError::into_inner);
            self.pane.take_dirty();
            if done(self) {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            let guard = self.wakes.0.lock().unwrap_or_else(PoisonError::into_inner);
            // The short limit is for conditions that no wake announces.
            drop(
                self.wakes
                    .1
                    .wait_timeout_while(guard, Duration::from_millis(100), |n| *n == seen),
            );
        }
    }

    fn rows_from(&self, history: bool) -> Vec<String> {
        self.pane
            .read_term(|term| {
                let grid = term.grid();
                let top = if history { grid.topmost_line().0 } else { 0 };
                (top..=grid.bottommost_line().0)
                    .map(|line| {
                        let mut text = String::new();
                        for column in 0..grid.columns() {
                            let cell = &grid[Line(line)][Column(column)];
                            if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                                text.push(cell.c);
                            }
                        }
                        text.trim_end().to_owned()
                    })
                    .collect()
            })
            .expect("the terminal is readable")
    }

    /// The visible rows.
    pub fn screen(&self) -> Vec<String> {
        self.rows_from(false)
    }

    /// History and visible rows.
    pub fn all_rows(&self) -> Vec<String> {
        self.rows_from(true)
    }

    pub fn has_row(&self, wanted: &str) -> bool {
        self.screen().iter().any(|row| row == wanted)
    }

    pub fn until_row(&self, wanted: &str) {
        self.until(wanted, |shell| shell.has_row(wanted));
    }

    /// Waits for a prompt: a row that ends like one.
    pub fn until_prompt(&self, end: char) {
        self.until("the prompt", |shell| {
            shell.screen().iter().any(|row| row.ends_with(end))
        });
    }

    /// Types a line and presses Enter.
    pub fn line(&self, text: &str) {
        self.pane
            .write_input(format!("{text}\r").as_bytes())
            .expect("input is accepted");
    }

    pub fn finished(&self) -> PaneState {
        assert!(
            self.pane.wait_finished(TIMEOUT),
            "the pane did not finish, screen:\n{}",
            self.screen().join("\n")
        );
        self.pane.state()
    }
}
