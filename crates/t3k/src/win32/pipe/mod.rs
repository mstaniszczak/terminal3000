//! The control channel: a named pipe on which the running program serves and on
//! which the same program, started as a command line tool, asks.
//!
//! Only the transport and its security live here. A request is one line of
//! UTF-8 text and so is the reply; what the lines mean is not known to this
//! module.
//!
//! Who may talk to whom: the pipe is made for the current user only, refuses
//! remote clients, and carries the integrity level of the server. An elevated
//! process uses a name of its own. A client sends nothing before it has checked
//! that the server belongs to the same user.

pub mod client;
mod io;
mod security;
pub mod server;

#[cfg(test)]
mod tests;

pub use client::{ClientError, Limits};
#[cfg(test)]
pub use server::{Accepted, ReplyError, Responder, ServerLimits};
pub use server::{FixedReplies, Server, ServerError, ServerOptions};

use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::GetCurrentProcessId;

use crate::branding::APP_ID;
use security::Identity;

/// The longest request or reply, in bytes, without its line end.
pub const MAX_LINE: usize = 1 << 20;

/// The longest name of a pipe after [`NAMESPACE`], in characters.
const MAX_NAME: usize = 256;

/// Where every pipe name starts. Names of pipes on other computers start
/// differently and are refused.
const NAMESPACE: &str = r"\\.\pipe\";

/// The name the program of this user serves on: one for each logon session, and
/// another one for elevated processes.
pub fn default_name() -> Result<String, String> {
    let identity = Identity::current()?;
    let mut session = 0;
    // SAFETY: the id of this process and a live out pointer.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }
        .map_err(|e| format!("ProcessIdToSessionId failed: {e}"))?;
    Ok(name_of(
        session,
        &identity.sid.to_text()?,
        identity.elevated,
    ))
}

fn name_of(session: u32, sid: &str, elevated: bool) -> String {
    let admin = if elevated { ".admin" } else { "" };
    format!("{NAMESPACE}{APP_ID}.{session}.{sid}{admin}")
}

/// Refuses what is not the name of a pipe on this computer: opening such a name
/// could reach a file or another machine. The system resolves `.` and `..` in
/// these names, so after the start only one plain component is allowed.
pub fn check_name(name: &str) -> Result<(), String> {
    let plain = |rest: &str| {
        // Trailing dots and spaces are dropped by the system.
        !rest.trim_end_matches(['.', ' ']).is_empty()
            && !rest.contains(['\\', '/', '\0'])
            && rest.chars().count() <= MAX_NAME
    };
    match name.strip_prefix(NAMESPACE) {
        Some(rest) if plain(rest) => Ok(()),
        _ => Err(format!("not the name of a local pipe: {name}")),
    }
}
