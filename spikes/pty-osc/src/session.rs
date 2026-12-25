//! One terminal session: `Term` + ConPTY + the crate's `EventLoop`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg, State};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty::{self, Options, Shell};

use crate::tap::{SharedTap, Tap, TapPty, lock};

const COLUMNS: u16 = 100;
const LINES: u16 = 30;

#[derive(Clone, Copy)]
struct Size {
    columns: u16,
    lines: u16,
}

impl Size {
    fn window(self) -> WindowSize {
        WindowSize {
            num_lines: self.lines,
            num_cols: self.columns,
            cell_width: 8,
            cell_height: 16,
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.lines)
    }

    fn columns(&self) -> usize {
        usize::from(self.columns)
    }
}

/// Events from the crate, with consecutive duplicates merged so the log stays
/// small however fast the child writes.
#[derive(Default)]
pub struct EventLog {
    pub entries: Vec<(Instant, String, u32)>,
}

impl EventLog {
    fn push(&mut self, name: String) {
        match self.entries.last_mut() {
            Some((_, last, count)) if *last == name => *count += 1,
            _ => self.entries.push((Instant::now(), name, 1)),
        }
    }
}

#[derive(Clone, Default)]
pub struct Listener {
    pub log: Arc<Mutex<EventLog>>,
    reply: Arc<OnceLock<EventLoopSender>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let name = match &event {
            // Answers to terminal queries must go back to the child.
            Event::PtyWrite(text) => {
                if let Some(sender) = self.reply.get() {
                    let bytes = Cow::Owned(text.clone().into_bytes());
                    if let Err(err) = sender.send(Msg::Input(bytes)) {
                        println!("  ! reply to terminal query failed: {err}");
                    }
                }
                format!("PtyWrite({:?})", text)
            }
            // Titles can carry user and host names; only the kind is logged.
            Event::Title(_) => "Title".to_owned(),
            other => format!("{other:?}"),
        };
        lock(&self.log).push(name);
    }
}

type LoopThread = JoinHandle<(EventLoop<TapPty, Listener>, State)>;

pub struct Session {
    term: Arc<FairMutex<Term<Listener>>>,
    sender: EventLoopSender,
    thread: Option<LoopThread>,
    pub tap: SharedTap,
    pub listener: Listener,
    pub child_pid: Option<u32>,
}

impl Session {
    pub fn spawn(program: &str, args: &[&str]) -> Result<Self, String> {
        Self::spawn_with(program, args, false)
    }

    /// `rearm` turns on the tap's workaround for the output stall.
    pub fn spawn_with(program: &str, args: &[&str], rearm: bool) -> Result<Self, String> {
        Self::spawn_configured(
            program,
            args,
            None,
            HashMap::new(),
            Config::default(),
            rearm,
        )
    }

    /// Spawn with a working directory, extra environment variables for the
    /// child and a terminal configuration.
    pub fn spawn_configured(
        program: &str,
        args: &[&str],
        working_directory: Option<PathBuf>,
        env: HashMap<String, String>,
        config: Config,
        rearm: bool,
    ) -> Result<Self, String> {
        let size = Size {
            columns: COLUMNS,
            lines: LINES,
        };
        let options = Options {
            shell: Some(Shell::new(
                program.to_owned(),
                args.iter().map(|a| (*a).to_owned()).collect(),
            )),
            working_directory,
            drain_on_exit: true,
            env,
            escape_args: true,
        };
        let pty = tty::new(&options, size.window(), 0)
            .map_err(|e| format!("cannot start {program}: {e}"))?;
        let child_pid = pty.child_watcher().pid().map(|p| p.get());
        let tap: SharedTap = Arc::new(Mutex::new(Tap::default()));
        let listener = Listener::default();
        let term = Arc::new(FairMutex::new(Term::new(config, &size, listener.clone())));
        let event_loop = EventLoop::new(
            term.clone(),
            listener.clone(),
            TapPty::new(pty, tap.clone(), rearm),
            options.drain_on_exit,
            false,
        )
        .map_err(|e| format!("cannot create the event loop: {e}"))?;
        let sender = event_loop.channel();
        // The cell is new, so it cannot be set already.
        let _ = listener.reply.set(sender.clone());
        let thread = Some(event_loop.spawn());
        Ok(Self {
            term,
            sender,
            thread,
            tap,
            listener,
            child_pid,
        })
    }

    pub fn send(&self, bytes: &str) {
        let bytes = Cow::Owned(bytes.as_bytes().to_vec());
        if let Err(err) = self.sender.send(Msg::Input(bytes)) {
            println!("  ! input not sent: {err}");
        }
    }

    /// Type a line and press Enter.
    pub fn line(&self, text: &str) {
        self.send(text);
        self.send("\r");
    }

    /// The modes `Term` currently has set.
    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn raw_len(&self) -> usize {
        lock(&self.tap).raw.len()
    }

    /// Keep the raw stream next to the executable (inside `target/`).
    pub fn dump_raw(&self, name: &str) {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        let path = exe.with_file_name(format!("raw-{name}.bin"));
        if let Err(err) = std::fs::write(&path, &lock(&self.tap).raw) {
            println!("  ! cannot write {path:?}: {err}");
        }
    }

    pub fn resize(&self, columns: u16, lines: u16) {
        let size = Size { columns, lines };
        if let Err(err) = self.sender.send(Msg::Resize(size.window())) {
            println!("  ! resize not sent: {err}");
        }
        self.term.lock().resize(size);
    }

    /// The whole grid, scrollback included, one string per row.
    pub fn grid_lines(&self) -> Vec<String> {
        let term = self.term.lock();
        let grid = term.grid();
        let mut lines = Vec::new();
        for line in grid.topmost_line().0..=grid.bottommost_line().0 {
            let mut text = String::new();
            for column in 0..grid.columns() {
                let cell = &grid[Line(line)][Column(column)];
                if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    text.push(cell.c);
                }
            }
            lines.push(text.trim_end().to_owned());
        }
        lines
    }

    pub fn grid_has_line(&self, expected: &str) -> bool {
        self.grid_lines().iter().any(|l| l == expected)
    }

    /// Poll `done` until it holds or the timeout passes.
    pub fn wait(&self, timeout: Duration, mut done: impl FnMut(&Self) -> bool) -> bool {
        let start = Instant::now();
        loop {
            if done(self) {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn wait_text(&self, timeout: Duration, needle: &str) -> bool {
        self.wait(timeout, |s| lock(&s.tap).transcript.text.contains(needle))
    }

    /// Wait until the child has written something and then stayed quiet.
    pub fn wait_quiet(&self, quiet: Duration, timeout: Duration) -> bool {
        let mut seen = 0;
        let mut since = Instant::now();
        self.wait(timeout, |s| {
            let len = lock(&s.tap).raw.len();
            if len != seen {
                seen = len;
                since = Instant::now();
            }
            seen > 0 && since.elapsed() >= quiet
        })
    }

    pub fn loop_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Stop the loop (if still running) and drop the PTY. Returns how long
    /// dropping took, or `None` if the loop thread did not stop in time.
    pub fn close(mut self) -> Option<Duration> {
        if !self.loop_finished() {
            if let Err(err) = self.sender.send(Msg::Shutdown) {
                println!("  ! shutdown not sent: {err}");
            }
            if !self.wait(Duration::from_secs(5), Session::loop_finished) {
                println!("  ! event loop thread did not stop; leaving it behind");
                return None;
            }
        }
        let thread = self.thread.take()?;
        let Ok(parts) = thread.join() else {
            println!("  ! event loop thread panicked");
            return None;
        };
        let start = Instant::now();
        drop(parts);
        Some(start.elapsed())
    }
}

/// Control run for the output stall: the crate's loop over a plain `tty::Pty`,
/// with no wrapper and no tap. Types `lines`, then waits for a screen row equal
/// to `marker`, typing a space whenever the screen stops changing for 2 s.
/// Returns whether the marker arrived and how many spaces that took.
pub fn unwrapped_flood(
    program: &str,
    args: &[&str],
    lines: &[&str],
    marker: &str,
) -> Result<(bool, u32), String> {
    let size = Size {
        columns: COLUMNS,
        lines: LINES,
    };
    let options = Options {
        shell: Some(Shell::new(
            program.to_owned(),
            args.iter().map(|a| (*a).to_owned()).collect(),
        )),
        drain_on_exit: true,
        escape_args: true,
        ..Options::default()
    };
    let pty =
        tty::new(&options, size.window(), 0).map_err(|e| format!("cannot start {program}: {e}"))?;
    let listener = Listener::default();
    let term = Arc::new(FairMutex::new(Term::new(
        Config::default(),
        &size,
        listener.clone(),
    )));
    let event_loop = EventLoop::new(term.clone(), listener.clone(), pty, true, false)
        .map_err(|e| format!("cannot create the event loop: {e}"))?;
    let sender = event_loop.channel();
    let _ = listener.reply.set(sender.clone());
    let thread = event_loop.spawn();

    let send = |text: String| {
        if let Err(err) = sender.send(Msg::Input(Cow::Owned(text.into_bytes()))) {
            println!("  ! input not sent: {err}");
        }
    };
    let screen = || {
        let term = term.lock();
        let grid = term.grid();
        (0..grid.screen_lines() as i32)
            .map(|line| {
                let row: String = (0..grid.columns())
                    .map(|column| grid[Line(line)][Column(column)].c)
                    .collect();
                row.trim_end().to_owned()
            })
            .collect::<Vec<String>>()
    };
    thread::sleep(Duration::from_secs(5));
    for line in lines {
        send(format!("{line}\r"));
        thread::sleep(Duration::from_millis(500));
    }
    let start = Instant::now();
    let mut nudges = 0;
    let mut last = screen();
    let mut changed = Instant::now();
    let mut arrived = false;
    while !arrived && start.elapsed() < Duration::from_secs(45) {
        thread::sleep(Duration::from_millis(100));
        let now = screen();
        arrived = now.iter().any(|row| row == marker);
        if now != last {
            last = now;
            changed = Instant::now();
        } else if changed.elapsed() >= Duration::from_secs(2) {
            send(" ".to_owned());
            nudges += 1;
            changed = Instant::now();
        }
    }
    if let Err(err) = sender.send(Msg::Shutdown) {
        println!("  ! shutdown not sent: {err}");
    }
    let start = Instant::now();
    while !thread.is_finished() && start.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(20));
    }
    if thread.is_finished() && thread.join().is_err() {
        println!("  ! event loop thread panicked");
    }
    Ok((arrived, nudges))
}
