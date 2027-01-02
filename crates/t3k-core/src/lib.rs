//! Headless core of one terminal pane: the PTY reader loop on top of
//! `alacritty_terminal`, with failure isolation and bounded memory. Nothing in
//! this crate opens a window or touches the GPU.

#![deny(unsafe_code)]

pub mod alerts;
pub mod claude_settings;
mod cmdline;
mod colors;
pub mod command;
pub mod control;
pub mod directory;
pub mod foreground;
pub mod input;
pub mod integration;
mod json;
pub mod jsonc;
mod keyboard_guard;
pub mod keys;
pub mod layout;
mod links;
pub mod model;
mod osc;
mod pane;
mod queue;
pub mod quote;
mod resize;
pub mod search;
pub mod session;
pub mod settings;
mod size;
pub mod start;
pub mod text_size;
pub mod transfer;
mod wake;

/// Re-exported so that users of [`Pane::read_term`] use the same version.
pub use alacritty_terminal;

pub use cmdline::{ShellCommand, ShellError, quote_argument, quote_program};
pub use colors::{COLOR_NAMES, Palette, default_color};
pub use json::disturbs;
pub use links::{Link, MAX_ADDRESS, address_in, is_web_address, link_at};
pub use osc::{CLIPBOARD_CAP, OSC_CAP, OscReport, OscScanner, ScanSink, TITLE_CAP};
pub use pane::{
    Heard, INPUT_QUEUE_CAP, InputError, Listener, MAX_SCROLLBACK, PASTE_CAP, Pane, PaneConfig,
    PaneState, PaneTimes, PromptMark, Signals, Wire, WireError,
};
#[cfg(unix)]
pub use pane::{login_shell, raise_file_limit};
pub use queue::REPLY_CAP;
pub use size::{MAX_COLUMNS, MAX_ROWS, MIN_COLUMNS, MIN_ROWS, PaneSize};
pub use start::StartDirectory;
