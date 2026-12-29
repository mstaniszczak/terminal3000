//! The wire: the one writer of a pane while files are sent through it, and the
//! way its replies are heard.
//!
//! While a [`Wire`] is open nothing else reaches the pane's program:
//! [`Pane::write_input`] and [`Pane::write_paste`] refuse with
//! [`InputError::Wired`], and what the terminal would answer by itself to a
//! query in the output is dropped. A stray byte would land inside the data
//! being sent. A change of size and a shutdown are not bytes and still apply.
//!
//! Dropping the wire does not let an answer in late. No answer gets ahead of
//! bytes the wire has written, and output read while the wire was open is not
//! answered, also when a synchronized update holds it back until after the drop.
//! Replies then stay dropped until a slice of output ends outside an update, so
//! back-to-back updates carry this over, and queries that arrive later in them
//! go unanswered too.
//!
//! Locks are taken in the order inbox, then tap, and only [`Pane::open_wire`]
//! holds both, at a time when no wire is open and so no callback is running.
//! The pane thread looks at the inbox while it holds the terminal, so the
//! terminal is never taken under the inbox.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{InputError, Pane, PaneState, Shared, lock};
use crate::transfer::far::{Reply, ReplyScanner};

/// Most replies handed on from one batch of output. A far end that sends more
/// floods the pane.
const REPLIES_PER_BATCH: usize = 1024;

/// What a wire hears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// A reply found in the output.
    Reply(Reply),
    /// Too many replies came at once. No further reply is told to this wire.
    Overrun,
    /// The pane ended, or was closed, while the wire was open. Told once, and
    /// after an [`Heard::Overrun`] as well. Dropping the wire does not tell it,
    /// and a callback that has panicked is not there to be told.
    Closed,
}

/// Why no wire was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    /// The pane has not started yet, has ended or is shutting down.
    NotRunning,
    /// Input or a paste has not been written yet.
    InputWaiting,
    /// A wire is open already.
    AlreadyOpen,
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotRunning => "the pane is not running",
            Self::InputWaiting => "input of the pane is still being sent",
            Self::AlreadyOpen => "files are being sent through the pane already",
        })
    }
}

impl std::error::Error for WireError {}

/// The listening side of a wire, held by the pane while the wire is open.
pub(super) struct Tap {
    scanner: ReplyScanner,
    heard: Box<dyn FnMut(Heard) + Send>,
    /// No more output is scanned.
    deaf: bool,
}

impl Tap {
    /// Scans one batch of output. Returns `false` if the callback panicked: the
    /// tap must not be used again then, and the pane goes on.
    pub(super) fn hear(&mut self, bytes: &[u8]) -> bool {
        if self.deaf {
            return true;
        }
        let Self {
            scanner,
            heard,
            deaf,
        } = self;
        let fed = catch_unwind(AssertUnwindSafe(|| {
            let mut replies = 0;
            scanner.feed(bytes, &mut |reply| {
                if *deaf {
                    return;
                }
                if replies < REPLIES_PER_BATCH {
                    replies += 1;
                    heard(Heard::Reply(reply));
                } else {
                    *deaf = true;
                    heard(Heard::Overrun);
                }
            });
        }));
        fed.is_ok()
    }
}

impl Shared {
    /// Tells an open wire that the pane has ended, and takes its tap away so
    /// that it is told once.
    pub(super) fn end_wire(&self) {
        let mut slot = lock(&self.tap);
        let mut tap = slot.take();
        if let Some(tap) = &mut tap {
            // A panic must not keep the pane from publishing its final state.
            let _ = catch_unwind(AssertUnwindSafe(|| (tap.heard)(Heard::Closed)));
        }
        // What the callback owns is dropped without the lock.
        drop(slot);
    }
}

impl Pane {
    /// Opens the wire of a running pane: from the return of this call until the
    /// wire is dropped, only [`Wire::write`] reaches the pane's program, and
    /// every reply `scanner` finds in output read after the call returned is
    /// given to `heard`. The output goes to the terminal unchanged.
    ///
    /// `heard` is called on the pane thread, which reads and writes nothing
    /// meanwhile: it must only hand the value on, without blocking, and must
    /// neither own nor drop the wire. After the drop of the wire has returned it
    /// is not called again. If it panics it is dropped at once; the other
    /// writers stay shut out until the wire is dropped.
    pub fn open_wire(
        &self,
        scanner: ReplyScanner,
        heard: Box<dyn FnMut(Heard) + Send>,
    ) -> Result<Wire, WireError> {
        let shared = &self.shared;
        // Held to the end: no writer and no end of the pane comes in between.
        let inbox = lock(&shared.inbox);
        if inbox.closed || *lock(&shared.state) != PaneState::Running {
            return Err(WireError::NotRunning);
        }
        if shared.wired.load(Ordering::SeqCst) {
            return Err(WireError::AlreadyOpen);
        }
        if shared.input_queued.load(Ordering::SeqCst) > 0
            || shared.paste_queued.load(Ordering::SeqCst) > 0
        {
            return Err(WireError::InputWaiting);
        }
        shared.wired.store(true, Ordering::SeqCst);
        *lock(&shared.tap) = Some(Tap {
            scanner,
            heard,
            deaf: false,
        });
        drop(inbox);
        Ok(Wire {
            shared: Arc::clone(shared),
        })
    }
}

/// The exclusive way into a pane, see [`Pane::open_wire`]. Dropping it gives the
/// pane back to its other writers at once; what it has written and the pane has
/// not sent yet is still sent, before anything written afterwards.
pub struct Wire {
    shared: Arc<Shared>,
}

impl Wire {
    /// Queues bytes for the pane's program: whole lines, or one control key.
    /// Either all of them are taken or none, and they are sent in the order of
    /// the calls. Does not block.
    ///
    /// At most [`INPUT_QUEUE_CAP`](super::INPUT_QUEUE_CAP) bytes may wait to be
    /// written; a call that would exceed it, and so any single one that is
    /// larger, is refused with [`InputError::QueueFull`].
    pub fn write(&self, lines: &[u8]) -> Result<(), InputError> {
        if lines.is_empty() {
            return Ok(());
        }
        {
            let mut inbox = lock(&self.shared.inbox);
            if inbox.closed {
                return Err(InputError::Closed);
            }
            self.shared.queue_input(&mut inbox, lines)?;
            inbox.wire_unsent = true;
        }
        self.shared.poke()
    }
}

impl Drop for Wire {
    fn drop(&mut self) {
        // The tap goes first: while the gate is shut no other wire can put its
        // own in this place.
        let tap = lock(&self.shared.tap).take();
        {
            let _inbox = lock(&self.shared.inbox);
            self.shared.wired.store(false, Ordering::SeqCst);
        }
        drop(tap);
    }
}

impl fmt::Debug for Wire {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Wire")
    }
}
