//! Alerts for Claude Code: what its hooks report about the session in a pane,
//! and the state that follows from it. No input or output here.
//!
//! [`reduce`] runs in the process that a hook starts and turns the hook's input
//! into one short line, which travels to the terminal in an [`Envelope`].
//! [`Event::parse`] reads that line in the terminal,
//! [`Alert`] keeps the state of one pane, and [`longest_waiting`],
//! [`next_waiting`] and [`summarize`] answer for several panes.
//!
//! Times are milliseconds since the Unix epoch, all from one clock: the hook
//! process takes one when it starts, the terminal one for what the user does.

mod hook;
mod order;
mod state;
mod stop;
mod wire;

pub use hook::{Event, EventKind, MAX_ID_BYTES, MAX_REDUCED_BYTES, reduce};
pub use order::{longest_waiting, next_waiting, summarize};
pub use state::{Alert, Status, Why};
pub use stop::{DEFAULT_WAIT_MARKER, MESSAGE_TAIL_BYTES, Verdict, classify};
pub use wire::{Envelope, MAX_ENVELOPE_BYTES, MAX_FIELD_BYTES, TOKEN_BYTES, Token};
