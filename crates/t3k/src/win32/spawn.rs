//! Starts a process that owes nothing to this one: it inherits no handle, has
//! no console and, where the job allows it, is in no job of the caller.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CreateProcessW, DETACHED_PROCESS, PROCESS_CREATION_FLAGS,
    PROCESS_INFORMATION, STARTUPINFOW, WaitForSingleObject,
};
use windows::core::{PCWSTR, PWSTR};

/// A process started by [`detached`]. It goes on when this is dropped.
pub struct Started {
    process: OwnedHandle,
}

impl Started {
    /// Waits `wait` at most for it to end. Returns whether it still runs.
    pub fn runs_after(&self, wait: Duration) -> bool {
        let milliseconds = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: a process handle that this value owns.
        let waited =
            unsafe { WaitForSingleObject(HANDLE(self.process.as_raw_handle()), milliseconds) };
        waited == WAIT_TIMEOUT
    }
}

/// Starts `program` with `arguments` in `folder`, or in the folder of this
/// process. It gets the environment of this process.
pub fn detached(
    program: &Path,
    arguments: &[String],
    folder: Option<&Path>,
) -> Result<Started, String> {
    let line = command_line(program.as_os_str(), arguments)?;
    let application = wide(program.as_os_str());
    let folder = folder.map(|folder| wide(folder.as_os_str()));
    // No process group of its own: that would make the shells of its panes
    // ignore Ctrl+C.
    let start = |flags: PROCESS_CREATION_FLAGS| {
        // The call may write into the command line.
        let mut line = line.clone();
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..STARTUPINFOW::default()
        };
        let mut process = PROCESS_INFORMATION::default();
        let folder = folder
            .as_ref()
            .map_or(PCWSTR::null(), |folder| PCWSTR(folder.as_ptr()));
        // SAFETY: NUL-terminated strings and live structures, all alive for the
        // call; no handle is inherited.
        unsafe {
            CreateProcessW(
                PCWSTR(application.as_ptr()),
                Some(PWSTR(line.as_mut_ptr())),
                None,
                None,
                false,
                flags,
                None,
                folder,
                &startup,
                &mut process,
            )
        }
        .map(|()| process)
    };
    let process = start(DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB)
        // A job may forbid to leave it.
        .or_else(|_| start(DETACHED_PROCESS))
        .map_err(|e| format!("CreateProcessW failed: {e}"))?;
    let owned = |handle: HANDLE| {
        // SAFETY: a new handle of the process just created, with no other
        // owner.
        unsafe { OwnedHandle::from_raw_handle(handle.0) }
    };
    drop(owned(process.hThread));
    Ok(Started {
        process: owned(process.hProcess),
    })
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

/// The command line that gives a program these arguments, NUL-terminated. A
/// quote cannot be passed on: none of the arguments may hold one.
fn command_line(program: &OsStr, arguments: &[String]) -> Result<Vec<u16>, String> {
    let quote = u16::from(b'"');
    let mut line = vec![quote];
    line.extend(program.encode_wide());
    line.push(quote);
    for argument in arguments {
        if argument.contains(['"', '\0']) {
            return Err(format!("this argument cannot be passed on: {argument}"));
        }
        line.extend([u16::from(b' '), quote]);
        line.extend(argument.encode_utf16());
        // Before the closing quote a backslash would escape it.
        let trailing = argument.len() - argument.trim_end_matches('\\').len();
        line.extend(std::iter::repeat_n(u16::from(b'\\'), trailing));
        line.push(quote);
    }
    line.push(0);
    Ok(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_quoted() {
        let line = |arguments: &[&str]| {
            let arguments: Vec<String> = arguments.iter().map(|&a| a.to_owned()).collect();
            command_line(OsStr::new(r"D:\a b\t3k.exe"), &arguments)
                .map(|line| String::from_utf16_lossy(&line))
        };
        assert_eq!(
            line(&["--instance", r"D:\work\"]).as_deref(),
            Ok("\"D:\\a b\\t3k.exe\" \"--instance\" \"D:\\work\\\\\"\0")
        );
        assert!(line(&["a\"b"]).is_err());
    }
}
