//! The Win32 boundary: process setup, the window and measurements of the
//! process.

pub mod about;
pub mod clipboard;
pub mod console;
pub mod copy;
pub mod drop;
pub mod hub;
pub mod icon;
pub mod input;
pub mod launch;
pub mod menu;
pub mod picture;
pub mod pipe;
pub mod process;
pub mod random;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the application does not send files yet")
)]
pub mod send;
pub mod shell;
pub mod spawn;
pub mod window;
pub mod wsl;

use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, LOAD_LIBRARY_SEARCH_APPLICATION_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
    SetDefaultDllDirectories,
};
use windows::Win32::System::SystemInformation::{
    ComputerNamePhysicalDnsHostname, GetComputerNameExW, GetSystemDirectoryW,
    GetSystemTimePreciseAsFileTime,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::core::{PWSTR, w};

/// Limits every later `LoadLibrary` to the program's directory and System32.
/// Without this a `conpty.dll` in the current directory or on PATH would be
/// loaded into the terminal.
pub fn restrict_dll_search() -> Result<(), String> {
    // SAFETY: takes flags only and changes the loader's search order.
    unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)
    }
    .map_err(|e| format!("restricting the DLL search path failed: {e}"))
}

/// Whether the panes of this process get the console host in
/// `OpenConsole.exe`: a pane has loaded `conpty.dll`, which only a library
/// beside the program can be, and the host lies beside it.
pub fn open_console_in_use() -> bool {
    // SAFETY: the name is a terminated constant; the call only looks for a
    // module that is loaded and takes no reference to it.
    let loaded = unsafe { GetModuleHandleW(w!("conpty.dll")) }.is_ok();
    loaded
        && std::env::current_exe().is_ok_and(|exe| exe.with_file_name("OpenConsole.exe").is_file())
}

/// Per-monitor DPI awareness; must come before the first window.
pub fn set_dpi_awareness() -> Result<(), String> {
    // SAFETY: the argument is one of the documented constants.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
        .map_err(|e| format!("setting DPI awareness failed: {e}"))
}

/// The system directory, where the shells that ship with Windows live.
pub fn system_directory() -> Result<std::path::PathBuf, String> {
    use std::os::windows::ffi::OsStringExt;

    let mut buffer = [0u16; 512];
    // SAFETY: the call writes at most the length of the slice.
    let length = unsafe { GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    // Zero is a failure; a length above the buffer is the size it would need.
    match buffer.get(..length) {
        Some(path) if length > 0 => Ok(std::ffi::OsString::from_wide(path).into()),
        _ => Err("finding the system directory failed".to_owned()),
    }
}

/// The DNS host name of this computer.
pub fn host_name() -> Option<String> {
    // A host name is at most 63 characters.
    let mut buffer = [0u16; 256];
    let mut length = buffer.len() as u32;
    // SAFETY: the call writes at most `length` characters, the size of the live
    // buffer, and sets `length` to what it wrote.
    unsafe {
        GetComputerNameExW(
            ComputerNamePhysicalDnsHostname,
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut length,
        )
    }
    .ok()?;
    String::from_utf16(buffer.get(..length as usize)?).ok()
}

/// The current system time in 100 ns units.
pub fn ticks_now() -> u64 {
    // SAFETY: the function takes no input and returns a value.
    process::ticks(unsafe { GetSystemTimePreciseAsFileTime() })
}
