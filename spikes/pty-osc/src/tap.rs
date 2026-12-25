//! The OSC tap: a PTY wrapper that lets `alacritty_terminal`'s `EventLoop` run
//! unchanged while every byte it reads also goes through our own `vte` parser.

use std::io::{self, Read};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use alacritty_terminal::event::{OnResize, WindowSize};
use alacritty_terminal::tty::{
    self, ChildEvent, EventedPty, EventedReadWrite, PTY_READ_WRITE_TOKEN,
};
use polling::os::iocp::{CompletionPacket, PollerIocpExt};
use polling::{Event, PollMode, Poller};

/// Upper bound of the raw byte log, so that a runaway child cannot fill memory.
const RAW_LOG_LIMIT: usize = 32 * 1024 * 1024;

/// `EventLoop` leaves its read loop after this many bytes
/// (`MAX_LOCKED_READ`, private in `event_loop.rs`).
const LOOP_BATCH_LIMIT: usize = u16::MAX as usize;

/// One OSC sequence seen by the tap.
#[derive(Debug, Clone)]
pub struct Osc {
    pub params: Vec<Vec<u8>>,
    pub bell_terminated: bool,
    /// Byte length of the printed text that preceded this sequence.
    pub text_pos: usize,
}

impl Osc {
    /// The parameters as they were sent, `;` separated.
    pub fn joined(&self) -> Vec<u8> {
        self.params.join(&b';')
    }
}

/// What the parser saw: printed characters and OSC sequences, in stream order.
#[derive(Default)]
pub struct Transcript {
    pub text: String,
    pub oscs: Vec<Osc>,
}

impl vte::Perform for Transcript {
    fn print(&mut self, c: char) {
        self.text.push(c);
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], bell_terminated: bool) {
        self.oscs.push(Osc {
            params: params.iter().map(|p| p.to_vec()).collect(),
            bell_terminated,
            text_pos: self.text.len(),
        });
    }
}

#[derive(Default)]
pub struct Tap {
    parser: vte::Parser,
    pub raw: Vec<u8>,
    pub raw_truncated: bool,
    pub transcript: Transcript,
}

impl Tap {
    pub fn feed(&mut self, bytes: &[u8]) {
        let room = RAW_LOG_LIMIT.saturating_sub(self.raw.len());
        self.raw.extend_from_slice(&bytes[..bytes.len().min(room)]);
        self.raw_truncated |= bytes.len() > room;
        self.parser.advance(&mut self.transcript, bytes);
    }
}

pub type SharedTap = Arc<Mutex<Tap>>;

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `tty::Pty` with a tapped reader.
///
/// `tty::Pty` owns its read pipe and only lends it out, so the wrapper is its
/// own reader: `Reader = Self`.
pub struct TapPty {
    inner: tty::Pty,
    tap: SharedTap,
    /// Candidate workaround for the output stall, see `rearm_if_batch_full`.
    rearm: bool,
    poller: Option<Arc<Poller>>,
    batch: usize,
}

impl TapPty {
    pub fn new(inner: tty::Pty, tap: SharedTap, rearm: bool) -> Self {
        Self {
            inner,
            tap,
            rearm,
            poller: None,
            batch: 0,
        }
    }

    /// The pipe only registers a wakeup when a read finds it empty. When the
    /// loop stops reading because its batch is full, nothing wakes it again, so
    /// post the readiness packet ourselves.
    fn rearm_if_batch_full(&mut self, read: usize) {
        self.batch = if read == 0 { 0 } else { self.batch + read };
        if !self.rearm || self.batch < LOOP_BATCH_LIMIT {
            return;
        }
        self.batch = 0;
        if let Some(poller) = &self.poller {
            let packet = CompletionPacket::new(Event::readable(PTY_READ_WRITE_TOKEN));
            // A failed post leaves the behaviour of the unwrapped loop.
            if let Err(err) = poller.post(packet) {
                println!("  ! wakeup not posted: {err}");
            }
        }
    }
}

impl Read for TapPty {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.reader().read(buf)?;
        if n > 0 {
            lock(&self.tap).feed(&buf[..n]);
        }
        self.rearm_if_batch_full(n);
        Ok(n)
    }
}

impl EventedReadWrite for TapPty {
    type Reader = Self;
    type Writer = <tty::Pty as EventedReadWrite>::Writer;

    unsafe fn register(
        &mut self,
        poll: &Arc<Poller>,
        interest: Event,
        poll_opts: PollMode,
    ) -> io::Result<()> {
        self.poller = Some(poll.clone());
        // SAFETY: the caller upholds the trait contract (the sources outlive
        // their registration); the sources live inside `self.inner`, which lives
        // as long as `self`.
        unsafe { self.inner.register(poll, interest, poll_opts) }
    }

    fn reregister(
        &mut self,
        poll: &Arc<Poller>,
        interest: Event,
        poll_opts: PollMode,
    ) -> io::Result<()> {
        self.inner.reregister(poll, interest, poll_opts)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.inner.deregister(poll)
    }

    fn reader(&mut self) -> &mut Self::Reader {
        self
    }

    fn writer(&mut self) -> &mut Self::Writer {
        self.inner.writer()
    }
}

impl EventedPty for TapPty {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.inner.next_child_event()
    }
}

impl OnResize for TapPty {
    fn on_resize(&mut self, window_size: WindowSize) {
        self.inner.on_resize(window_size);
    }
}
