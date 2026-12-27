//! Input encoders: key presses, mouse events, pastes and focus changes turned
//! into the bytes written to the PTY.
//!
//! Everything here is a pure function of its arguments. The terminal modes are
//! passed by value (see [`Pane::mode`](crate::Pane::mode)), so no caller needs
//! the terminal lock to encode input.
//!
//! "xterm ctlseqs" in comments refers to Thomas Dickey's "XTerm Control
//! Sequences"; the name after it is the section.

mod focus;
mod key;
mod kitty;
#[cfg(test)]
mod kitty_tests;
mod mouse;
mod paste;

pub use focus::encode_focus;
pub use key::{KeyEvent, encode_key};
pub use kitty::{encode_release, encode_text, is_modifier_key};
pub use mouse::{MouseAction, MouseButton, MouseEvent, encode_mouse};
pub(crate) use paste::{END as PASTE_END, START as PASTE_START};
pub use paste::{paste_needs_confirmation, prepare_paste};

/// The bytes to write to the PTY, or `None` when the event sends nothing.
pub type Encoded = Option<Vec<u8>>;

/// Modifier keys held while an event happened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// The Windows key. No encoding here uses it.
    pub win: bool,
}
