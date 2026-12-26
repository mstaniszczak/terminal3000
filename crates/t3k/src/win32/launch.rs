//! Starting a program that shares nothing with this process: no handle, no
//! console, not its Ctrl+C and, where allowed, not its job.
//!
//! `std::process::Command` lets the child inherit handles, among them the pipe
//! a shell reads the output of this program from. The shell would then wait for
//! the child to end as well.

use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use t3k_core::{quote_argument, quote_program};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HANDLE};
use windows::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CreateProcessW, DETACHED_PROCESS,
    PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
};
use windows::core::{PCWSTR, PWSTR};

/// A process started by [`start_detached`]. It goes on when this is dropped.
pub struct Child {
    /// The handle of the process, closed on drop.
    #[expect(dead_code, reason = "the client that waits for it is not written yet")]
    pub process: OwnedHandle,
    pub id: u32,
}

/// The command line that gives `program` exactly these arguments.
fn command_line(program: &Path, args: &[OsString]) -> Result<String, String> {
    let mut line = quote_program(program).map_err(|e| e.to_string())?;
    for (index, arg) in args.iter().enumerate() {
        let arg = arg
            .to_str()
            .filter(|arg| !arg.contains('\0'))
            .ok_or_else(|| {
                format!(
                    "argument {} is not valid Unicode or holds a NUL character",
                    index + 1
                )
            })?;
        line.push(' ');
        line.push_str(&quote_argument(arg));
    }
    Ok(line)
}

/// The user's profile, so that the child does not keep the directory of the
/// caller in use; the directory of the program if there is no profile.
fn start_directory(program: &Path) -> Option<PathBuf> {
    std::env::home_dir()
        .filter(|home| home.is_absolute() && home.is_dir())
        .or_else(|| program.parent().map(Path::to_owned))
}

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

fn create(
    program: &[u16],
    line: &str,
    directory: Option<&[u16]>,
    flags: PROCESS_CREATION_FLAGS,
) -> windows::core::Result<Child> {
    // `CreateProcessW` may write into the command line, so each call gets its
    // own copy.
    let mut line = wide(line);
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        // With the three handles left null the child has no standard streams,
        // not even copies of the console handles of this process.
        dwFlags: STARTF_USESTDHANDLES,
        ..Default::default()
    };
    let mut information = PROCESS_INFORMATION::default();
    // SAFETY: the strings are NUL-terminated and live across the call, the
    // command line is writable, and `startup` and `information` are live locals
    // of the right size. No handle is inherited.
    unsafe {
        CreateProcessW(
            PCWSTR(program.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            flags,
            None,
            directory.map_or(PCWSTR::null(), |directory| PCWSTR(directory.as_ptr())),
            &startup,
            &mut information,
        )
    }?;
    // SAFETY: the call succeeded, so both handles are new and ours to close.
    let owned = |handle: HANDLE| unsafe { OwnedHandle::from_raw_handle(handle.0) };
    // The thread handle is of no use and closes here.
    drop(owned(information.hThread));
    Ok(Child {
        process: owned(information.hProcess),
        id: information.dwProcessId,
    })
}

/// Starts `program`, a full path, without a console and without inheriting
/// anything, in the profile directory.
pub fn start_detached(program: &Path, args: &[OsString]) -> Result<Child, String> {
    let failed = |why: &dyn std::fmt::Display| format!("starting {}: {why}", program.display());
    let line = command_line(program, args).map_err(|e| failed(&e))?;
    let application = wide(program);
    let directory = start_directory(program).map(wide);
    let directory = directory.as_deref();
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    // Out of the job of the caller, which may end everything in it; a job that
    // does not let its processes leave refuses the flag.
    match create(
        &application,
        &line,
        directory,
        flags | CREATE_BREAKAWAY_FROM_JOB,
    ) {
        Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => {
            create(&application, &line, directory, flags)
        }
        other => other,
    }
    .map_err(|e| failed(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_line_quotes_program_and_arguments() {
        let args = ["dev", "a b", "", r#"q"q"#].map(OsString::from);
        assert_eq!(
            command_line(Path::new(r"C:\Program Files\app.exe"), &args),
            Ok(r#""C:\Program Files\app.exe" dev "a b" "" q\"q"#.to_owned())
        );
    }

    #[test]
    fn what_cannot_be_started_is_refused() {
        assert!(command_line(Path::new("app.exe"), &[]).is_err());
        assert!(command_line(Path::new(r"C:\x.cmd"), &[]).is_err());
        assert!(command_line(Path::new(r"C:\a.exe"), &[OsString::from("a\0b")]).is_err());
        let error = start_detached(Path::new(r"C:\no such directory\nothing.exe"), &[])
            .err()
            .expect("there is no such program");
        assert!(error.starts_with("starting C:\\no such directory\\nothing.exe: "));
    }
}
