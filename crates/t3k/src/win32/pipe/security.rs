//! Who the current process runs as, who may open its pipe, and whether the
//! server behind an open pipe runs as the same user.

use std::ffi::c_void;
use std::os::windows::io::OwnedHandle;

use windows::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_NOT_CONNECTED, HANDLE, HLOCAL, LocalFree,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    ACE_HEADER, ACL, CopySid, EqualSid, GetAce, GetLengthSid, GetSidSubAuthority,
    GetSidSubAuthorityCount, GetTokenInformation, INHERIT_ONLY_ACE, LABEL_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
    SYSTEM_MANDATORY_LABEL_ACE, TOKEN_ELEVATION, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER,
    TokenElevation, TokenUser,
};
use windows::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows::Win32::System::SystemServices::{
    SECURITY_MANDATORY_HIGH_RID, SECURITY_MANDATORY_MEDIUM_RID, SYSTEM_MANDATORY_LABEL_ACE_TYPE,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::core::{Error, HSTRING, PWSTR};

use super::io::{owned, raw};

/// Memory that Windows allocated for the caller to free with `LocalFree`.
struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the value was made from a pointer that a call returned
            // for `LocalFree`, and it is the only owner.
            unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }
}

/// A security identifier, in memory of our own.
pub(super) struct Sid(Vec<u64>);

impl Sid {
    /// Copies the identifier at `sid`.
    ///
    /// # Safety
    /// `sid` must point to a valid identifier.
    unsafe fn copy(sid: PSID) -> Result<Self, String> {
        // SAFETY: guaranteed by the caller.
        let length = unsafe { GetLengthSid(sid) };
        let mut copy = vec![0_u64; (length as usize).div_ceil(size_of::<u64>())];
        // SAFETY: the destination holds at least `length` bytes.
        unsafe { CopySid(length, PSID(copy.as_mut_ptr().cast()), sid) }
            .map_err(|e| format!("CopySid failed: {e}"))?;
        Ok(Self(copy))
    }

    /// For the calls that read an identifier; they do not write through it.
    fn as_psid(&self) -> PSID {
        PSID(self.0.as_ptr().cast_mut().cast())
    }

    fn equals(&self, other: PSID) -> bool {
        // SAFETY: both point to valid identifiers for the length of the call.
        unsafe { EqualSid(self.as_psid(), other) }.is_ok()
    }

    /// The `S-1-...` form.
    pub fn to_text(&self) -> Result<String, String> {
        let mut text = PWSTR::null();
        // SAFETY: a valid identifier and a live out pointer.
        unsafe { ConvertSidToStringSidW(self.as_psid(), &mut text) }
            .map_err(|e| format!("ConvertSidToStringSidW failed: {e}"))?;
        let _memory = LocalMemory(text.0.cast());
        // SAFETY: the call returned a NUL-terminated string, alive until
        // `_memory` is dropped.
        unsafe { text.to_string() }.map_err(|e| format!("the user id is not text: {e}"))
    }

    /// An identifier no user has: "Everyone".
    #[cfg(test)]
    pub fn everyone() -> Self {
        // Revision 1, one sub-authority, the world authority 1, then 0.
        Self(vec![u64::from_le_bytes([1, 1, 0, 0, 0, 0, 0, 1]), 0])
    }
}

/// The access token of a process.
fn token_of(process: HANDLE) -> Result<OwnedHandle, String> {
    let mut token = HANDLE::default();
    // SAFETY: an open or the pseudo handle of a process, and a live out
    // pointer; the new handle has no other owner.
    unsafe {
        OpenProcessToken(process, TOKEN_QUERY, &mut token)
            .map_err(|e| format!("OpenProcessToken failed: {e}"))?;
        Ok(owned(token))
    }
}

/// What `class` says about `token`, in a buffer aligned for any of the answers.
fn token_information(
    token: &OwnedHandle,
    class: TOKEN_INFORMATION_CLASS,
) -> Result<Vec<u64>, String> {
    let mut length = 0;
    // SAFETY: without a buffer the call only reports the length it needs.
    let sized = unsafe { GetTokenInformation(raw(token), class, None, 0, &mut length) };
    if length == 0 {
        return Err(format!("GetTokenInformation failed: {sized:?}"));
    }
    let mut buffer = vec![0_u64; (length as usize).div_ceil(size_of::<u64>())];
    // SAFETY: the buffer holds at least `length` bytes.
    unsafe {
        GetTokenInformation(
            raw(token),
            class,
            Some(buffer.as_mut_ptr().cast()),
            length,
            &mut length,
        )
    }
    .map_err(|e| format!("GetTokenInformation failed: {e}"))?;
    Ok(buffer)
}

fn token_user(token: &OwnedHandle) -> Result<Sid, String> {
    let buffer = token_information(token, TokenUser)?;
    if size_of_val(buffer.as_slice()) < size_of::<TOKEN_USER>() {
        return Err("the answer about the user of a process is too short".to_owned());
    }
    // SAFETY: the buffer is aligned and large enough for `TOKEN_USER`, which
    // the call filled; its identifier points into the same buffer, which lives
    // until after the copy.
    unsafe {
        let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
        Sid::copy(user.User.Sid)
    }
}

fn token_elevated(token: &OwnedHandle) -> Result<bool, String> {
    let buffer = token_information(token, TokenElevation)?;
    // SAFETY: the buffer is aligned and at least as large as the one-number
    // structure the call filled.
    let elevation = unsafe { &*buffer.as_ptr().cast::<TOKEN_ELEVATION>() };
    Ok(elevation.TokenIsElevated != 0)
}

/// Who a process runs as.
pub(super) struct Identity {
    pub sid: Sid,
    pub elevated: bool,
}

impl Identity {
    pub fn current() -> Result<Self, String> {
        // SAFETY: the pseudo handle of this process.
        let token = token_of(unsafe { GetCurrentProcess() })?;
        Ok(Self {
            sid: token_user(&token)?,
            elevated: token_elevated(&token)?,
        })
    }
}

/// Who may open the pipe: the user alone, and from the integrity level of the
/// server or above; below it the pipe cannot be opened for reading, writing or
/// executing. The owner is named, as objects of an elevated process belong to
/// the group of administrators otherwise.
pub(super) struct Descriptor(LocalMemory);

impl Descriptor {
    pub fn for_pipe(identity: &Identity) -> Result<Self, String> {
        let sid = identity.sid.to_text()?;
        let level = if identity.elevated { "HI" } else { "ME" };
        let text = HSTRING::from(format!(
            "O:{sid}G:{sid}D:P(A;;GA;;;{sid})S:(ML;;NWNRNX;;;{level})"
        ));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: a NUL-terminated string and a live out pointer.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &text,
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(|e| format!("ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {e}"))?;
        Ok(Self(LocalMemory(descriptor.0)))
    }

    /// The attributes for a new object; they point into `self`.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: false.into(),
        }
    }
}

/// Why a server is not to be told anything.
pub(super) enum Refusal {
    /// It closed the connection before it could be checked.
    Gone,
    Untrusted(String),
}

impl From<String> for Refusal {
    fn from(why: String) -> Self {
        Self::Untrusted(why)
    }
}

/// Whether the error says that the other end of a pipe has gone.
pub(super) fn is_gone(error: &Error) -> bool {
    [ERROR_BROKEN_PIPE, ERROR_PIPE_NOT_CONNECTED, ERROR_NO_DATA]
        .iter()
        .any(|code| error.code() == code.to_hresult())
}

/// Sorts out a failed question about the pipe itself.
fn unanswered(call: &str, error: &Error) -> Refusal {
    if is_gone(error) {
        Refusal::Gone
    } else {
        Refusal::Untrusted(format!("{call} failed: {error}"))
    }
}

/// Checks that the object behind `pipe` belongs to the user of `expected`.
pub(super) fn check_owner(pipe: HANDLE, expected: &Identity) -> Result<(), Refusal> {
    let mut owner = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the caller keeps `pipe` open; the out pointers are live locals.
    let error = unsafe {
        GetSecurityInfo(
            pipe,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
    };
    let _memory = LocalMemory(descriptor.0);
    error.ok().map_err(|e| unanswered("GetSecurityInfo", &e))?;
    // The owner points into the descriptor, alive until the end of the call.
    if owner.0.is_null() || !expected.sid.equals(owner) {
        return Err(Refusal::Untrusted(
            "the pipe belongs to another user".to_owned(),
        ));
    }
    Ok(())
}

/// The integrity level that the label in `list` gives, if it has one.
///
/// # Safety
/// `list` must be null or point to a valid access control list.
unsafe fn label_level(list: *const ACL) -> Option<u32> {
    // SAFETY: guaranteed by the caller.
    let entries = unsafe { list.as_ref() }?.AceCount;
    for index in 0..u32::from(entries) {
        let mut entry = std::ptr::null_mut();
        // SAFETY: a valid list and a live out pointer.
        unsafe { GetAce(list, index, &mut entry) }.ok()?;
        // SAFETY: every entry starts with a header.
        let header = unsafe { &*entry.cast::<ACE_HEADER>() };
        if u32::from(header.AceType) != SYSTEM_MANDATORY_LABEL_ACE_TYPE
            || u32::from(header.AceFlags) & INHERIT_ONLY_ACE.0 != 0
        {
            continue;
        }
        let label = entry.cast::<SYSTEM_MANDATORY_LABEL_ACE>();
        // SAFETY: by its type the entry is a label, in which an identifier
        // starts at `SidStart`. The level is its last sub-authority.
        unsafe {
            let sid = PSID((&raw mut (*label).SidStart).cast());
            let last = u32::from(*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
            return Some(*GetSidSubAuthority(sid, last));
        }
    }
    None
}

/// Checks the integrity label of the pipe: there, and no lower than the level
/// of a server of `expected`. A process of a lower level, which may run as the
/// same user, can create a pipe but not give it such a label.
pub(super) fn check_label(pipe: HANDLE, expected: &Identity) -> Result<(), Refusal> {
    let mut list: *mut ACL = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the caller keeps `pipe` open; the out pointers are live locals.
    let error = unsafe {
        GetSecurityInfo(
            pipe,
            SE_KERNEL_OBJECT,
            LABEL_SECURITY_INFORMATION,
            None,
            None,
            None,
            Some(&mut list),
            Some(&mut descriptor),
        )
    };
    let _memory = LocalMemory(descriptor.0);
    error.ok().map_err(|e| unanswered("GetSecurityInfo", &e))?;
    let needed = if expected.elevated {
        SECURITY_MANDATORY_HIGH_RID
    } else {
        SECURITY_MANDATORY_MEDIUM_RID
    };
    // SAFETY: the list is null or points into the descriptor, alive until the
    // end of the call.
    match unsafe { label_level(list) } {
        Some(level) if level >= needed.unsigned_abs() => Ok(()),
        Some(_) => Err(Refusal::Untrusted(
            "the integrity level of the pipe is too low".to_owned(),
        )),
        None => Err(Refusal::Untrusted(
            "the pipe has no integrity label".to_owned(),
        )),
    }
}

/// Checks the process that serves the pipe: the same user, and elevated if the
/// caller is, as a process that is not could have taken the name first.
pub(super) fn check_process(pipe: HANDLE, expected: &Identity) -> Result<(), Refusal> {
    let mut id = 0;
    // SAFETY: the caller keeps `pipe` open; a live out pointer.
    unsafe { GetNamedPipeServerProcessId(pipe, &mut id) }
        .map_err(|e| unanswered("GetNamedPipeServerProcessId", &e))?;
    // SAFETY: no pointers are passed; the new handle has no other owner.
    let process = unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id)
            .map(|handle| owned(handle))
            .map_err(|e| format!("OpenProcess of the server failed: {e}"))?
    };
    let token = token_of(raw(&process))?;
    if !expected.sid.equals(token_user(&token)?.as_psid()) {
        return Err(Refusal::Untrusted(
            "the server runs as another user".to_owned(),
        ));
    }
    if expected.elevated && !token_elevated(&token)? {
        return Err(Refusal::Untrusted(
            "the server of an elevated name is not elevated".to_owned(),
        ));
    }
    Ok(())
}

/// Whether the server behind the client end `pipe` can be told what the user
/// of `expected` has to say.
pub(super) fn check_server(pipe: HANDLE, expected: &Identity) -> Result<(), Refusal> {
    check_owner(pipe, expected)?;
    check_label(pipe, expected)?;
    check_process(pipe, expected)
}
