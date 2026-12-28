//! The control channel: a named pipe on which the running program serves and on
//! which the same program, started as a command line tool, asks.
//!
//! Only the transport and its security live here. A request is one line of
//! UTF-8 text and so is the reply; what the lines mean is not known to this
//! module. The lines in between, which settle who acts, are in [`protocol`],
//! as is the line of an event, which is not replied to.
//!
//! Who may talk to whom: the pipe is made for the current user only, refuses
//! remote clients, and carries the integrity level of the server. An elevated
//! process uses a name of its own. A client sends nothing before it has checked
//! that the server belongs to the same user.

pub mod client;
mod io;
pub mod protocol;
mod security;
pub mod server;

#[cfg(test)]
mod tests;

pub use client::{ClientError, Limits};
pub use server::{Accepted, FixedReplies, Server, ServerError, ServerOptions};
#[cfg(test)]
pub use server::{ReplyError, Responder, ServerLimits};

use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::GetCurrentProcessId;

use t3k_core::alerts::MAX_ENVELOPE_BYTES;

use crate::branding::APP_ID;
use security::Identity;

/// The longest request or reply, in bytes, without its line end.
pub const MAX_LINE: usize = 1 << 20;

/// The longest event line, in bytes, without its line end. It holds the
/// longest envelope of an event, see [`t3k_core::alerts::Envelope`].
pub const MAX_EVENT_LINE: usize = 128 * 1024;
const _: () = assert!(MAX_EVENT_LINE >= protocol::EVENT.len() + MAX_ENVELOPE_BYTES);

/// The longest name of a pipe after [`NAMESPACE`], in characters.
const MAX_NAME: usize = 256;

/// Where every pipe name starts. Names of pipes on other computers start
/// differently and are refused.
const NAMESPACE: &str = r"\\.\pipe\";

/// The name the program of this user serves on: one for each logon session, and
/// another one for elevated processes.
pub fn default_name() -> Result<String, String> {
    OwnNames::current().map(|own| own.default_name().to_owned())
}

/// The default names of this user and logon session, and which of them is that
/// of this process.
#[derive(Debug, Clone)]
pub struct OwnNames {
    plain: String,
    admin: String,
    pub elevated: bool,
}

impl OwnNames {
    pub fn current() -> Result<Self, String> {
        let identity = Identity::current()?;
        let mut session = 0;
        // SAFETY: the id of this process and a live out pointer.
        unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) }
            .map_err(|e| format!("ProcessIdToSessionId failed: {e}"))?;
        let sid = identity.sid.to_text()?;
        Ok(Self::of(session, &sid, identity.elevated))
    }

    fn of(session: u32, sid: &str, elevated: bool) -> Self {
        Self {
            plain: name_of(session, sid, false),
            admin: name_of(session, sid, true),
            elevated,
        }
    }

    /// The default name of this process.
    pub fn default_name(&self) -> &str {
        if self.elevated {
            &self.admin
        } else {
            &self.plain
        }
    }

    /// Whether `name`, taken from the environment, is used. If not, the process
    /// goes by its default name. `served` says whether something serves a name.
    ///
    /// Two sorts of names are left out. Those of the other elevation: an
    /// elevated process must neither ask a program that is not, nor take its
    /// name away, and the other way round. And the name of a second program of
    /// this user, the default with a process number, once that program is gone:
    /// whoever claimed it would run beside the main program unseen.
    pub fn uses(&self, name: &str, served: impl FnOnce(&str) -> bool) -> bool {
        // The system does not tell the cases of a pipe name apart, and it drops
        // dots and spaces at the end of one.
        let spelled = name.trim_end_matches(['.', ' ']);
        let is = |base: &str| spelled.eq_ignore_ascii_case(base);
        let numbered = |base: &str| {
            let split = spelled.split_at_checked(base.len());
            split.is_some_and(|(start, rest)| {
                let number = rest.strip_prefix('.');
                start.eq_ignore_ascii_case(base)
                    && number.is_some_and(|number| {
                        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                    })
            })
        };
        let other = if self.elevated {
            &self.plain
        } else {
            &self.admin
        };
        if is(other) || numbered(other) {
            return false;
        }
        !numbered(self.default_name()) || served(name)
    }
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
