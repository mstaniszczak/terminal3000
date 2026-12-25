//! Small Win32 queries used by the spike's diagnostics.

use std::path::PathBuf;

use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleW, LOAD_LIBRARY_SEARCH_APPLICATION_DIR,
    LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetProcessHandleCount, GetThreadDescription, OpenProcess, OpenThread,
    PROCESS_SYNCHRONIZE, THREAD_QUERY_LIMITED_INFORMATION, WaitForSingleObject,
};

/// A kernel handle that is closed on drop.
pub struct Handle(HANDLE);

impl Handle {
    fn new(raw: HANDLE) -> Option<Self> {
        (!raw.is_null() && raw != INVALID_HANDLE_VALUE).then_some(Self(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a valid handle that this value owns exclusively.
        unsafe { CloseHandle(self.0) };
    }
}

/// The description (Rust thread name) of every thread in this process.
pub fn thread_names() -> std::io::Result<Vec<String>> {
    // SAFETY: plain call; the returned handle is checked and owned by `Handle`.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) };
    let snapshot = Handle::new(raw).ok_or_else(std::io::Error::last_os_error)?;
    let pid = std::process::id();
    // SAFETY: `THREADENTRY32` is a plain C struct; all zeroes is a valid value.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    let mut names = Vec::new();
    // SAFETY: the snapshot is valid and `entry.dwSize` is set as required.
    let mut more = unsafe { Thread32First(snapshot.0, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == pid {
            names.push(thread_name(entry.th32ThreadID));
        }
        // SAFETY: as for `Thread32First`.
        more = unsafe { Thread32Next(snapshot.0, &mut entry) } != 0;
    }
    names.sort();
    Ok(names)
}

fn thread_name(id: u32) -> String {
    // SAFETY: plain call; the result is checked and owned by `Handle`.
    let raw = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id) };
    let Some(thread) = Handle::new(raw) else {
        return "?".to_owned();
    };
    let mut wide: *mut u16 = std::ptr::null_mut();
    // SAFETY: valid thread handle and a valid out pointer.
    if unsafe { GetThreadDescription(thread.0, &mut wide) } < 0 || wide.is_null() {
        return "?".to_owned();
    }
    // SAFETY: on success `wide` is a NUL terminated string; the scan stops at it.
    let len = (0..).take_while(|&i| unsafe { *wide.add(i) } != 0).count();
    // SAFETY: `len` units before the terminator are initialised.
    let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(wide, len) });
    // SAFETY: `GetThreadDescription` allocates with LocalAlloc; freed once.
    unsafe { LocalFree(wide.cast()) };
    if name.is_empty() {
        "(unnamed)".to_owned()
    } else {
        name
    }
}

pub fn handle_count() -> u32 {
    let mut count = 0;
    // SAFETY: the pseudo handle of the current process and a valid out pointer.
    unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count) };
    count
}

/// Path of a module already loaded into this process, `None` if not loaded.
pub fn loaded_module(name: &str) -> Option<PathBuf> {
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `wide` is NUL terminated and outlives the call.
    let module = unsafe { GetModuleHandleW(wide.as_ptr()) };
    if module.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    // SAFETY: the buffer length passed matches the buffer.
    let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) };
    Some(PathBuf::from(String::from_utf16_lossy(
        &buf[..len as usize],
    )))
}

/// Restrict `LoadLibrary` to the application directory and System32.
pub fn restrict_dll_search() -> std::io::Result<()> {
    // SAFETY: plain call with documented flag values.
    let ok = unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_APPLICATION_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32)
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Open a process for waiting on it.
pub fn open_process(pid: u32) -> Option<Handle> {
    // SAFETY: plain call; the result is checked and owned by `Handle`.
    Handle::new(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) })
}

/// Whether the process exits within `timeout_ms`.
pub fn exits_within(process: &Handle, timeout_ms: u32) -> bool {
    // SAFETY: a valid process handle opened with SYNCHRONIZE access.
    unsafe { WaitForSingleObject(process.0, timeout_ms) == WAIT_OBJECT_0 }
}

/// Processes descended from `root`: id and executable name. Parent ids can be
/// reused by Windows, so this is only for reporting, never for killing.
pub fn descendants(root: u32) -> std::io::Result<Vec<(u32, String)>> {
    // SAFETY: plain call; the returned handle is checked and owned by `Handle`.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    let snapshot = Handle::new(raw).ok_or_else(std::io::Error::last_os_error)?;
    // SAFETY: `PROCESSENTRY32W` is a plain C struct; all zeroes is a valid value.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
    let mut all = Vec::new();
    // SAFETY: the snapshot is valid and `entry.dwSize` is set as required.
    let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) } != 0;
    while more {
        let len = entry.szExeFile.iter().position(|&c| c == 0);
        let name = String::from_utf16_lossy(&entry.szExeFile[..len.unwrap_or(0)]);
        all.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
        // SAFETY: as for `Process32FirstW`.
        more = unsafe { Process32NextW(snapshot.0, &mut entry) } != 0;
    }
    let mut found: Vec<(u32, String)> = Vec::new();
    let mut parents = vec![root];
    while let Some(parent) = parents.pop() {
        for (pid, parent_pid, name) in &all {
            let new = *pid != root && found.iter().all(|f| f.0 != *pid);
            if *parent_pid == parent && *pid != 0 && new {
                found.push((*pid, name.clone()));
                parents.push(*pid);
            }
        }
    }
    Ok(found)
}
