//! One terminal pane: the public handle and the state it shares with the pane
//! thread. The loop itself is in `worker`.

mod folder;
#[cfg(windows)]
mod linux_folder;
mod listener;
mod pty;
#[cfg(test)]
mod tests;
mod wire;
mod worker;

use std::fmt;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use polling::Poller;

use crate::cmdline::ShellCommand;
use crate::colors::Palette;
use crate::size::PaneSize;
use crate::start::StartDirectory;
use crate::wake::WakeFlags;

#[cfg(unix)]
pub use pty::unix::{login_shell, raise_file_limit};

pub use listener::{Listener, PromptMark, Signals};
pub use wire::{Heard, Wire, WireError};

use listener::EventSink;
use pty::{PtyIo, open_pty};
use wire::Tap;

/// Most bytes of user input that may wait to be written.
pub const INPUT_QUEUE_CAP: usize = 8 * 1024 * 1024;

/// Largest paste accepted by [`Pane::write_paste`]. It covers the UTF-8 form of
/// 16 MiB of UTF-16 text and the paste markers.
pub const PASTE_CAP: usize = 32 * 1024 * 1024;

/// Largest scrollback a pane accepts.
pub const MAX_SCROLLBACK: usize = 100_000;

pub(crate) const DEFAULT_SCROLLBACK: usize = 5000;

/// ETX, the control code of Ctrl+C.
const INTERRUPT: u8 = 0x03;

/// What a pane is started with.
#[derive(Debug, Clone)]
pub struct PaneConfig {
    pub shell: ShellCommand,
    /// Where the shell starts. It is looked for when the pane is launched; if
    /// a preferred directory is not used, [`Signals::notice`] says why.
    pub start_directory: StartDirectory,
    pub size: PaneSize,
    /// Lines of history, at most [`MAX_SCROLLBACK`].
    pub scrollback: usize,
    /// Variables added to the environment the child inherits; they replace
    /// inherited ones of the same name.
    pub env: Vec<(String, String)>,
    /// Whether programs may turn on the kitty keyboard protocol. Off here;
    /// the application turns it on as its settings say.
    ///
    /// `alacritty_terminal` 0.26.0 does not limit its stack of keyboard modes
    /// properly, so all output passes a guard on its way to the terminal.
    pub kitty_keyboard: bool,
    /// The colours that answer a program that asks for one it has not changed.
    pub palette: Palette,
}

impl PaneConfig {
    pub fn new(shell: ShellCommand) -> Self {
        Self {
            shell,
            start_directory: StartDirectory::Inherit,
            size: PaneSize::default(),
            scrollback: DEFAULT_SCROLLBACK,
            env: Vec::new(),
            kitty_keyboard: false,
            palette: Palette::BUILT_IN,
        }
    }
}

/// The settings of a pane's `Term`.
fn term_config(config: &PaneConfig) -> Config {
    Config {
        scrolling_history: config.scrollback.min(MAX_SCROLLBACK),
        kitty_keyboard: config.kitty_keyboard,
        // Programs may put text on the clipboard but never read it.
        osc52: Osc52::OnlyCopy,
        ..Config::default()
    }
}

/// Life of a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneState {
    Starting,
    Running,
    /// The child ended, with its exit code if it is known. Also the state
    /// after a requested shutdown, without a code.
    Exited(Option<i32>),
    /// The pane failed; the text says why.
    Dead(String),
}

impl PaneState {
    pub fn is_finished(&self) -> bool {
        matches!(self, Self::Exited(_) | Self::Dead(_))
    }
}

/// When a pane got how far in its start.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PaneTimes {
    /// The process of the shell had been created.
    pub launched: Option<Instant>,
    /// The pane left [`PaneState::Starting`].
    pub settled: Option<Instant>,
    /// The process of the shell was seen to have ended.
    pub exited: Option<Instant>,
}

impl PaneTimes {
    /// How long the shell ran, once it has ended.
    pub fn ran_for(self) -> Option<Duration> {
        Some(self.exited?.saturating_duration_since(self.launched?))
    }
}

/// Why input was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputError {
    /// Taking `len` more bytes would exceed [`INPUT_QUEUE_CAP`].
    QueueFull { len: usize, queued: usize },
    /// A paste of `len` bytes is larger than [`PASTE_CAP`].
    PasteTooLarge { len: usize },
    /// An earlier paste still has `queued` bytes to be sent.
    PasteBusy { queued: usize },
    /// The pane has ended or is shutting down.
    Closed,
    /// The pane thread could not be woken.
    Wake(String),
    /// A [`Wire`] is open: nothing else reaches the program meanwhile.
    Wired,
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QueueFull { len, queued } => write!(
                f,
                "input of {len} bytes refused: {queued} bytes are still waiting to be sent \
                 and the limit is {INPUT_QUEUE_CAP}"
            ),
            Self::PasteTooLarge { len } => write!(
                f,
                "a paste of {len} bytes is too large: the limit is {PASTE_CAP}"
            ),
            Self::PasteBusy { queued } => write!(
                f,
                "the previous paste is still being sent: {queued} bytes are left"
            ),
            Self::Closed => f.write_str("the pane is closed"),
            Self::Wake(reason) => write!(f, "cannot wake the pane: {reason}"),
            Self::Wired => f.write_str("the pane takes no input while files are sent through it"),
        }
    }
}

impl std::error::Error for InputError {}

/// Messages from the handle to the pane thread.
#[derive(Debug, Default)]
struct Inbox {
    shutdown: bool,
    /// No more input is taken.
    closed: bool,
    /// Only the latest size matters.
    resize: Option<PaneSize>,
    input: Vec<u8>,
    /// A paste, and the length of `input` it comes after.
    paste: Option<(usize, Vec<u8>)>,
    /// What has not been written of the paste is to be given up.
    interrupt: bool,
    /// `input` holds bytes of a wire, which no answer of the terminal may get
    /// ahead of, even once the wire is dropped.
    wire_unsent: bool,
}

struct Shared {
    term: FairMutex<Term<Listener>>,
    /// The most rows the scrollback of `term` holds.
    scrollback: usize,
    /// Set when the pane thread panicked; `term` must not be read again.
    poisoned: AtomicBool,
    events: Arc<EventSink>,
    /// Lock order: terminal, then `inbox`, then `state` or `tap`. Nothing takes
    /// the terminal while it holds the inbox.
    inbox: Mutex<Inbox>,
    /// A wire is open. Changed only under the lock of `inbox`.
    wired: AtomicBool,
    /// What hears the output for the open wire.
    tap: Mutex<Option<Tap>>,
    /// Input bytes accepted and not yet written.
    input_queued: AtomicUsize,
    /// Pasted bytes accepted and not yet written.
    paste_queued: AtomicUsize,
    /// The paste on its way was interrupted: what is left of it only ends it.
    paste_interrupted: AtomicBool,
    /// Read when a program asks for a colour. Nothing else is taken while it
    /// is held.
    palette: Mutex<Palette>,
    state: Mutex<PaneState>,
    times: Mutex<PaneTimes>,
    finished: Condvar,
    mode: AtomicU32,
    wake: WakeFlags,
    /// A wake could not be delivered and nothing has replaced it yet.
    wake_lost: AtomicBool,
    /// The terminal is closed, or there never was one to close.
    closed: AtomicBool,
    notify: Box<dyn Fn() -> bool + Send + Sync>,
    poller: Option<Arc<Poller>>,
    /// 0 until the child exists.
    child_pid: AtomicU32,
}

/// Locks a mutex whose data stays valid if a holder panicked: every critical
/// section here is a plain assignment or append.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Marks the terminal as unusable if it is dropped by an unwinding thread.
struct PoisonOnPanic<'a>(&'a AtomicBool);

impl Drop for PoisonOnPanic<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            self.0.store(true, Ordering::SeqCst);
        }
    }
}

impl Shared {
    /// Every change to the terminal goes through here.
    fn with_term_mut<R>(&self, change: impl FnOnce(&mut Term<Listener>) -> R) -> R {
        let mut term = self.term.lock();
        // Declared after the guard so that it is dropped first: the flag is
        // set before anyone else can take the lock.
        let _poison = PoisonOnPanic(&self.poisoned);
        change(&mut term)
    }

    fn wake_ui(&self) {
        if self.wake.mark() {
            let delivered = catch_unwind(AssertUnwindSafe(|| (self.notify)())).unwrap_or(false);
            if !delivered {
                // The next change, or the retry of the pane thread, tries again.
                self.wake.retract();
            }
            self.wake_lost.store(!delivered, Ordering::SeqCst);
        }
    }

    fn wake_is_lost(&self) -> bool {
        self.wake_lost.load(Ordering::SeqCst)
    }

    fn mark_closed(&self) {
        {
            // Under the lock of the condition variable, so that a waiter
            // cannot miss the notification.
            let _state = lock(&self.state);
            self.closed.store(true, Ordering::SeqCst);
        }
        self.finished.notify_all();
    }

    fn poke(&self) -> Result<(), InputError> {
        match &self.poller {
            Some(poller) => poller
                .notify()
                .map_err(|err| InputError::Wake(err.to_string())),
            None => Err(InputError::Closed),
        }
    }

    /// Appends to the input of `inbox`, all of `bytes` or none of them. Who may
    /// write now is for the caller to decide.
    fn queue_input(&self, inbox: &mut Inbox, bytes: &[u8]) -> Result<(), InputError> {
        let queued = self.input_queued.load(Ordering::SeqCst);
        if bytes.len() > INPUT_QUEUE_CAP.saturating_sub(queued) {
            return Err(InputError::QueueFull {
                len: bytes.len(),
                queued,
            });
        }
        // Only while a paste is on its way: one that is accepted later must not
        // be taken for it.
        if bytes.iter().all(|&byte| byte == INTERRUPT)
            && self.paste_queued.load(Ordering::SeqCst) > 0
        {
            inbox.interrupt = true;
        }
        inbox.input.extend_from_slice(bytes);
        self.input_queued.fetch_add(bytes.len(), Ordering::SeqCst);
        Ok(())
    }

    /// Whether input from outside a wire is taken now.
    fn gate(&self, inbox: &Inbox) -> Result<(), InputError> {
        if inbox.closed {
            Err(InputError::Closed)
        } else if self.wired.load(Ordering::SeqCst) {
            Err(InputError::Wired)
        } else {
            Ok(())
        }
    }

    fn settled(&self) {
        lock(&self.times).settled.get_or_insert_with(Instant::now);
    }

    fn publish_running(&self) {
        *lock(&self.state) = PaneState::Running;
        self.settled();
        self.wake_ui();
    }

    fn publish_final(&self, state: PaneState) {
        {
            let mut inbox = lock(&self.inbox);
            inbox.closed = true;
            inbox.input = Vec::new();
            inbox.paste = None;
        }
        // Only a child that ends or a failure leaves a paste behind, and the
        // user must not take it for complete.
        let unsent = self.paste_queued.swap(0, Ordering::SeqCst);
        if unsent > 0 && !self.paste_interrupted.load(Ordering::SeqCst) {
            self.events.update(|signals| {
                signals.error = Some(format!(
                    "the paste was cut off: {unsent} bytes of it were not sent"
                ));
            });
        }
        // Before the state is out, so that a finished pane has told its wire.
        self.end_wire();
        *lock(&self.state) = state;
        self.settled();
        self.finished.notify_all();
        self.wake_ui();
    }
}

/// Starts the thread of a pane.
type Launch = Box<dyn FnOnce(Arc<Shared>) -> io::Result<()> + Send>;

/// Handle of a pane, owned by the UI. No method blocks on the pane's process.
/// Dropping it asks the pane to shut down without waiting.
pub struct Pane {
    shared: Arc<Shared>,
    /// Until the pane is launched or closed, whichever takes it first.
    launch: Mutex<Option<Launch>>,
}

impl Pane {
    /// Makes a pane with a blank terminal and neither a thread nor a process:
    /// it stays [`PaneState::Starting`] until [`Pane::launch`]. All that it is
    /// told before then waits: input reaches the shell first and in order, so
    /// a command to begin with can be written here, and the shell starts with
    /// the latest size.
    ///
    /// `notify` is called, on the pane thread, when there is something new and
    /// the previous call has been acknowledged by [`Pane::take_dirty`]. It
    /// must not block. It returns whether the wake was delivered; after `false`
    /// (or a panic) the pane thread calls it again shortly, with or without a
    /// further change. After the final state it gives up after a few seconds.
    /// For a pane that ends without a thread it is called once, on the thread
    /// that ended it.
    ///
    /// A pane that cannot be launched has its final state when this returns,
    /// so the caller should look at [`Pane::state`] once.
    pub fn prepare(config: PaneConfig, notify: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        let shell = config.shell.clone();
        let start = config.start_directory.clone();
        let env = config.env.clone();
        Self::prepare_opening(config, notify, move |size, closing| {
            open_pty(&shell, &start, &env, size, closing)
        })
    }

    /// [`Pane::prepare_opening`] for a terminal that opens at once.
    #[cfg(test)]
    fn prepare_with<P, F>(
        config: PaneConfig,
        notify: impl Fn() -> bool + Send + Sync + 'static,
        open: F,
    ) -> Self
    where
        P: PtyIo + 'static,
        F: FnOnce(PaneSize) -> Result<P, String> + Send + 'static,
    {
        Self::prepare_opening(config, notify, move |size, _| open(size))
    }

    /// `open` runs on the pane thread. It is given the size, and a way to ask
    /// whether the pane has been closed since.
    fn prepare_opening<P, F>(
        config: PaneConfig,
        notify: impl Fn() -> bool + Send + Sync + 'static,
        open: F,
    ) -> Self
    where
        P: PtyIo + 'static,
        F: FnOnce(PaneSize, &dyn Fn() -> bool) -> Result<P, String> + Send + 'static,
    {
        let size = config.size.clamped();
        let events = Arc::new(EventSink::default());
        let term_config = term_config(&config);
        let scrollback = term_config.scrolling_history;
        let term = Term::new(term_config, &size, Listener(Arc::clone(&events)));
        let (poller, poller_error) = match Poller::new() {
            Ok(poller) => (Some(Arc::new(poller)), None),
            Err(err) => (None, Some(format!("cannot create the pane poller: {err}"))),
        };
        let shared = Arc::new(Shared {
            mode: AtomicU32::new(term.mode().bits()),
            term: FairMutex::new(term),
            scrollback,
            poisoned: AtomicBool::new(false),
            events,
            inbox: Mutex::default(),
            wired: AtomicBool::new(false),
            tap: Mutex::default(),
            input_queued: AtomicUsize::new(0),
            paste_queued: AtomicUsize::new(0),
            paste_interrupted: AtomicBool::new(false),
            palette: Mutex::new(config.palette),
            state: Mutex::new(PaneState::Starting),
            times: Mutex::default(),
            finished: Condvar::new(),
            wake: WakeFlags::default(),
            wake_lost: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            notify: Box::new(notify),
            poller,
            child_pid: AtomicU32::new(0),
        });

        if let Some(reason) = poller_error {
            shared.publish_final(PaneState::Dead(reason));
            shared.mark_closed();
            return Self {
                shared,
                launch: Mutex::new(None),
            };
        }
        let launch: Launch = Box::new(move |shared| {
            static NUMBER: AtomicUsize = AtomicUsize::new(1);
            let number = NUMBER.fetch_add(1, Ordering::Relaxed);
            // The handle is dropped: the thread ends on its own after a shutdown
            // request, a child exit or a failure, and publishes a final state.
            thread::Builder::new()
                .name(format!("t3k-pane-{number}"))
                .spawn(move || worker::run_pane(&shared, size, open))
                .map(drop)
        });
        Self {
            shared,
            launch: Mutex::new(Some(launch)),
        }
    }

    /// Starts the shell of a prepared pane, on a thread of its own. Failures are
    /// reported through [`Pane::state`]; one to start the thread is there when
    /// this returns. Does nothing for a pane that was launched or closed before.
    pub fn launch(&self) {
        let Some(launch) = self.take_launch() else {
            return;
        };
        if let Err(err) = launch(Arc::clone(&self.shared)) {
            self.shared.publish_final(PaneState::Dead(format!(
                "cannot start the pane thread: {err}"
            )));
            self.shared.mark_closed();
        }
    }

    fn take_launch(&self) -> Option<Launch> {
        lock(&self.launch).take()
    }

    /// Queues bytes for the child. Either all of them are taken or none.
    ///
    /// Input that is nothing but interrupts (`0x03`, what Ctrl+C sends) does not
    /// wait for a paste that is still being written: what is left of the paste
    /// is given up first, see [`Signals::error`].
    ///
    /// While a [`Wire`] is open this is refused, interrupts too.
    pub fn write_input(&self, bytes: &[u8]) -> Result<(), InputError> {
        if bytes.is_empty() {
            return Ok(());
        }
        {
            let mut inbox = lock(&self.shared.inbox);
            self.shared.gate(&inbox)?;
            self.shared.queue_input(&mut inbox, bytes)?;
        }
        self.shared.poke()
    }

    /// Queues a paste for the child, up to [`PASTE_CAP`] bytes, without
    /// blocking: the pane thread writes it as fast as the terminal takes it.
    /// It keeps its place among the bytes of [`Pane::write_input`], which is
    /// still accepted meanwhile and sent after it. One paste can be on its way
    /// at a time. If the pane ends before all of it is written,
    /// [`Signals::error`] says so.
    pub fn write_paste(&self, bytes: Vec<u8>) -> Result<(), InputError> {
        if bytes.is_empty() {
            return Ok(());
        }
        if bytes.len() > PASTE_CAP {
            return Err(InputError::PasteTooLarge { len: bytes.len() });
        }
        {
            let mut inbox = lock(&self.shared.inbox);
            self.shared.gate(&inbox)?;
            let queued = self.shared.paste_queued.load(Ordering::SeqCst);
            if queued > 0 || inbox.interrupt {
                return Err(InputError::PasteBusy { queued });
            }
            self.shared.paste_interrupted.store(false, Ordering::SeqCst);
            self.shared
                .paste_queued
                .store(bytes.len(), Ordering::SeqCst);
            inbox.paste = Some((inbox.input.len(), bytes));
        }
        self.shared.poke()
    }

    /// Asks for a new size and returns it as it will be applied. Has no effect
    /// once the pane has finished.
    pub fn resize(&self, size: PaneSize) -> PaneSize {
        let size = size.clamped();
        lock(&self.shared.inbox).resize = Some(size);
        // Failure means there is no pane thread left to resize.
        let _ = self.shared.poke();
        size
    }

    /// The colours that answer the queries of programs.
    pub fn palette(&self) -> Palette {
        *lock(&self.shared.palette)
    }

    /// Other colours to answer the queries of programs with from now on.
    pub fn set_palette(&self, palette: Palette) {
        *lock(&self.shared.palette) = palette;
    }

    /// Asks the pane to close its terminal, which ends the child. Returns at
    /// once; see [`Pane::wait_finished`].
    pub fn request_shutdown(&self) {
        {
            let mut inbox = lock(&self.shared.inbox);
            inbox.shutdown = true;
            inbox.closed = true;
        }
        if self.take_launch().is_some() {
            // There is no thread to do it, and no terminal to close.
            self.shared.publish_final(PaneState::Exited(None));
            self.shared.mark_closed();
            return;
        }
        // Failure means there is no pane thread left to stop.
        let _ = self.shared.poke();
    }

    /// Waits until the pane has published its final state. Not for the UI
    /// thread while the application runs; meant for shutdown and tests.
    pub fn wait_finished(&self, timeout: Duration) -> bool {
        let state = lock(&self.shared.state);
        let (state, _) = self
            .shared
            .finished
            .wait_timeout_while(state, timeout, |state| !state.is_finished())
            .unwrap_or_else(PoisonError::into_inner);
        state.is_finished()
    }

    /// Waits until the terminal of a finished pane is closed as well, which is
    /// what ends the processes attached to it. Like [`Pane::wait_finished`],
    /// with a short timeout, for shutdown only.
    pub fn wait_closed(&self, timeout: Duration) -> bool {
        let state = lock(&self.shared.state);
        drop(
            self.shared
                .finished
                .wait_timeout_while(state, timeout, |_| {
                    !self.shared.closed.load(Ordering::SeqCst)
                })
                .unwrap_or_else(PoisonError::into_inner),
        );
        self.shared.closed.load(Ordering::SeqCst)
    }

    pub fn state(&self) -> PaneState {
        lock(&self.shared.state).clone()
    }

    /// When the pane got how far in its start.
    pub fn times(&self) -> PaneTimes {
        *lock(&self.shared.times)
    }

    /// Acknowledges the last wake and returns whether anything changed since
    /// the previous call.
    pub fn take_dirty(&self) -> bool {
        self.shared.wake.take_dirty()
    }

    /// Terminal modes as of the last parsed output, without taking a lock.
    pub fn mode(&self) -> TermMode {
        TermMode::from_bits_truncate(self.shared.mode.load(Ordering::Acquire))
    }

    /// Runs `read` on the terminal, holding its lock: keep it short. `None` if
    /// the pane panicked, because the terminal may be half updated.
    pub fn read_term<R>(&self, read: impl FnOnce(&Term<Listener>) -> R) -> Option<R> {
        let term = self.shared.term.lock();
        // Checked under the lock, see `PoisonOnPanic`.
        if self.shared.poisoned.load(Ordering::SeqCst) {
            return None;
        }
        Some(read(&term))
    }

    /// Like [`Pane::read_term`] with mutable access, for reading and resetting
    /// the damage. A panic of `change` leaves the terminal unusable, as a panic
    /// of the pane thread does.
    pub fn update_term<R>(&self, change: impl FnOnce(&mut Term<Listener>) -> R) -> Option<R> {
        let mut term = self.shared.term.lock();
        // Checked under the lock, see `PoisonOnPanic`.
        if self.shared.poisoned.load(Ordering::SeqCst) {
            return None;
        }
        // Declared after the guard so that it is dropped first.
        let _poison = PoisonOnPanic(&self.shared.poisoned);
        Some(change(&mut term))
    }

    /// Takes the title, bell, OSC and error values collected since the last
    /// call.
    pub fn take_signals(&self) -> Signals {
        self.shared.events.take_signals()
    }

    /// Process id of the shell, once it has started.
    pub fn child_pid(&self) -> Option<u32> {
        Some(self.shared.child_pid.load(Ordering::SeqCst)).filter(|&pid| pid != 0)
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}
