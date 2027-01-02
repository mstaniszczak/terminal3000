//! The one way from shared code to the layer of the system it runs on.
//!
//! [`events`] and [`types`] are what the two have in common; nothing in them
//! names a type of a system. Every other name here is the platform layer's own,
//! and the layer of each system provides it.

pub mod events;
pub mod types;

#[cfg(windows)]
pub(crate) use crate::win32::{
    about, clipboard, console, host_name, hub, icon, input, launch, menu, open_console_in_use,
    pipe, process, random, restrict_dll_search, send, set_dpi_awareness, shell, spawn,
    system_directory, ticks_now, window, wsl,
};

/// The real file system, and how a file is moved into place on it.
#[cfg(windows)]
pub(crate) mod files {
    pub(crate) use crate::win32::copy::{WindowsFiles as Files, rename, replace};
}
