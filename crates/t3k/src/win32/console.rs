//! The console and the standard handles of the process: whether somebody reads
//! them, and their modes for the developer programs that run inside a pane.

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FILE_TYPE, FILE_TYPE_CHAR, FILE_TYPE_UNKNOWN, GetFileType,
};
use windows::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_ECHO_INPUT, ENABLE_LINE_INPUT, ENABLE_PROCESSED_INPUT,
    ENABLE_PROCESSED_OUTPUT, ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
    FreeConsole, GetConsoleMode, GetConsoleProcessList, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode, SetStdHandle,
};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;

/// From this build on, Windows 11 24H2, the console policy of the manifest
/// holds: a start from Explorer gets no console, so a console made for this
/// process is one that somebody asked for.
const FIRST_BUILD_WITH_CONSOLE_POLICY: u32 = 26100;

/// What the process can see of who started it.
#[derive(Debug, Clone, Copy)]
struct Surroundings {
    /// Processes attached to the console of this one; 0 without a console.
    console_processes: u32,
    stdout_is_character_device: bool,
    /// Any of the three standard handles is a file, a pipe or a device.
    any_standard_handle: bool,
    windows_build: u32,
    /// Started without arguments: the application, not a command.
    bare_start: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attendance {
    Attended,
    Unattended,
    /// Alone in a console that Windows made for this process, which happens
    /// where the manifest's console policy is not known: nobody reads it.
    FreshConsole,
}

/// Only the bare start of the application can be anything but attended. A
/// command is typed or scripted, so somebody waits for its answer: it must
/// keep its console and must not stop at a message box, whatever it looks like
/// from here (a script's `Start-Process`, a launcher without a window, a pane
/// whose program it is).
fn attendance(seen: Surroundings) -> Attendance {
    if !seen.bare_start {
        return Attendance::Attended;
    }
    // Being alone is not enough: under WSL interop the count is 1 too, but the
    // output is a pipe.
    if seen.windows_build < FIRST_BUILD_WITH_CONSOLE_POLICY
        && seen.console_processes == 1
        && seen.stdout_is_character_device
    {
        Attendance::FreshConsole
    } else if seen.console_processes > 0 || seen.any_standard_handle {
        Attendance::Attended
    } else {
        Attendance::Unattended
    }
}

/// The type of one standard handle; `FILE_TYPE_UNKNOWN` without a usable one.
fn standard_handle_type(which: STD_HANDLE) -> FILE_TYPE {
    // SAFETY: takes a constant and returns a handle that the process owns.
    match unsafe { GetStdHandle(which) } {
        // SAFETY: the call checks the handle and only reads its type.
        Ok(handle) => unsafe { GetFileType(handle) },
        Err(_) => FILE_TYPE_UNKNOWN,
    }
}

/// The build number of Windows. `u32::MAX` if it cannot be had, so that no
/// console is given up on a guess.
fn windows_build() -> u32 {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure states its own size and is a live local.
    if unsafe { RtlGetVersion(&mut version) }.is_ok() {
        version.dwBuildNumber
    } else {
        u32::MAX
    }
}

/// Whether there is somebody to read what is written to the standard streams.
/// `false` only for a bare start (`bare_start`: without arguments) from
/// Explorer or a shortcut, and only then may a message box be shown: every
/// command reports on stderr and with its exit code.
///
/// On Windows before 11 24H2, a bare start that is alone in a console leaves
/// it, which closes its window.
pub fn attended(bare_start: bool) -> bool {
    let standard = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    let types = standard.map(standard_handle_type);
    let mut list = [0u32; 1];
    let seen = Surroundings {
        // SAFETY: the call writes at most the length of the slice and returns
        // the number of processes, also if that is more.
        console_processes: unsafe { GetConsoleProcessList(&mut list) },
        stdout_is_character_device: types[1] == FILE_TYPE_CHAR,
        any_standard_handle: types.iter().any(|&kind| kind != FILE_TYPE_UNKNOWN),
        windows_build: windows_build(),
        bare_start,
    };
    match attendance(seen) {
        Attendance::Attended => true,
        Attendance::Unattended => false,
        Attendance::FreshConsole => {
            // SAFETY: takes nothing. If it fails the console stays, which
            // costs nothing but its window.
            let _ = unsafe { FreeConsole() };
            // The values of the console handles may be given to other objects
            // from now on, so writing to them must find nothing instead.
            for (which, kind) in standard.into_iter().zip(types) {
                if kind == FILE_TYPE_CHAR {
                    // SAFETY: a null handle means "no such stream".
                    let _ = unsafe { SetStdHandle(which, HANDLE::default()) };
                }
            }
            false
        }
    }
}

/// Lets nothing that is written to standard output or standard error arrive
/// anywhere, for a process that must print nothing whatever happens. The
/// handles it was started with stay open until it ends.
pub fn mute_output() {
    for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: a null handle means "no such stream". It fails for no
        // constant that names a standard handle.
        let _ = unsafe { SetStdHandle(which, HANDLE::default()) };
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: u32 = FIRST_BUILD_WITH_CONSOLE_POLICY - 1;
    const NEW: u32 = FIRST_BUILD_WITH_CONSOLE_POLICY;
    const BARE: bool = true;
    const COMMAND: bool = false;

    #[test]
    fn who_is_there_to_read() {
        use Attendance::{Attended, FreshConsole, Unattended};
        // Console processes, stdout is a character device, any handle, build,
        // bare start.
        let cases = [
            // Explorer or a shortcut, with the console policy.
            ((0, false, false, NEW, BARE), Unattended),
            // The same where the policy is not known.
            ((1, true, true, OLD, BARE), FreshConsole),
            ((1, true, true, 19045, BARE), FreshConsole),
            // With the policy, a console of its own was asked for: `start`
            // in cmd, a launcher that makes one without a window.
            ((1, true, true, NEW, BARE), Attended),
            ((1, true, true, 26200, BARE), Attended),
            // Typed into a shell, which shares its console.
            ((2, true, true, OLD, BARE), Attended),
            ((3, false, true, NEW, BARE), Attended),
            // Captured by a shell: a pipe or a file.
            ((2, false, true, OLD, BARE), Attended),
            // Without a console, output redirected or to the null device.
            ((0, false, true, NEW, BARE), Attended),
            ((0, true, true, OLD, BARE), Attended),
            // WSL interop: alone, but the output is a pipe.
            ((1, false, true, OLD, BARE), Attended),
            ((1, false, false, OLD, BARE), Attended),
            // `Start-Process t3k -ArgumentList split -Wait` in a script: a new
            // console on an old system, none with the policy.
            ((1, true, true, OLD, COMMAND), Attended),
            ((0, false, false, NEW, COMMAND), Attended),
            // A launcher with `CREATE_NO_WINDOW`, or a service.
            ((1, true, true, NEW, COMMAND), Attended),
            ((1, true, true, OLD, COMMAND), Attended),
            // A pane whose program is `t3k focus`, and a command typed at a
            // WSL prompt, where the output is a terminal.
            ((1, true, true, 19045, COMMAND), Attended),
        ];
        for ((console_processes, stdout, handle, windows_build, bare_start), expected) in cases {
            let seen = Surroundings {
                console_processes,
                stdout_is_character_device: stdout,
                any_standard_handle: handle,
                windows_build,
                bare_start,
            };
            assert_eq!(attendance(seen), expected, "{seen:?}");
        }
    }

    /// So a command never gives up its console and never opens a message box.
    #[test]
    fn a_command_is_attended_whatever_is_seen() {
        for console_processes in [0, 1, 2] {
            for bits in 0..4 {
                for windows_build in [OLD, NEW] {
                    let seen = Surroundings {
                        console_processes,
                        stdout_is_character_device: bits & 1 != 0,
                        any_standard_handle: bits & 2 != 0,
                        windows_build,
                        bare_start: COMMAND,
                    };
                    assert_eq!(attendance(seen), Attendance::Attended, "{seen:?}");
                }
            }
        }
    }

    #[test]
    fn the_build_number_is_the_real_one() {
        // The oldest build with ConPTY, which the terminal cannot do without.
        assert!((17763..u32::MAX).contains(&windows_build()));
    }
}
