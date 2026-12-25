//! The console modes of the standard handles, for the developer programs that
//! run inside a pane.

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
    ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    GetConsoleMode, GetStdHandle, STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode,
};

/// The mode of one standard handle, put back when dropped.
pub struct Restore {
    /// Borrowed from the process: the standard handles are not ours to close.
    handle: HANDLE,
    mode: CONSOLE_MODE,
}

impl Drop for Restore {
    fn drop(&mut self) {
        // SAFETY: the handle was a console handle when the mode was read, and
        // the call checks it again. Nothing is left to do if it fails.
        let _ = unsafe { SetConsoleMode(self.handle, self.mode) };
    }
}

/// Changes the mode of a standard handle. `None` if it is not a console.
fn change(
    which: STD_HANDLE,
    set: CONSOLE_MODE,
    clear: CONSOLE_MODE,
) -> Result<Option<Restore>, String> {
    // SAFETY: takes a constant and returns a handle that the process owns.
    let handle = unsafe { GetStdHandle(which) }
        .map_err(|e| format!("getting a standard handle failed: {e}"))?;
    let mut mode = CONSOLE_MODE::default();
    // SAFETY: `mode` is a live local; a handle that is no console fails.
    if unsafe { GetConsoleMode(handle, &mut mode) }.is_err() {
        return Ok(None);
    }
    let restore = Restore { handle, mode };
    // SAFETY: a console handle, as just checked.
    unsafe { SetConsoleMode(handle, CONSOLE_MODE(mode.0 & !clear.0 | set.0)) }
        .map_err(|e| format!("setting the console mode failed: {e}"))?;
    Ok(Some(restore))
}

/// Makes the console read the escape sequences written to standard output.
pub fn virtual_terminal_output() -> Result<Option<Restore>, String> {
    change(
        STD_OUTPUT_HANDLE,
        ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        CONSOLE_MODE(0),
    )
}

/// Hands every byte of input to the program as it comes: no line editing, no
/// echo, no Ctrl+C, keys as escape sequences.
pub fn raw_input() -> Result<Option<Restore>, String> {
    change(
        STD_INPUT_HANDLE,
        ENABLE_VIRTUAL_TERMINAL_INPUT,
        ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT,
    )
}
