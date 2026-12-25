//! Measurements of the current process.

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, GetProcessTimes};
use windows::core::Result;

/// 100 ns units.
fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// The current system time in 100 ns units.
pub fn now() -> u64 {
    // SAFETY: the function takes no input and returns a value.
    ticks(unsafe { GetSystemTimePreciseAsFileTime() })
}

pub struct Times {
    /// Creation time of the process, comparable with [`now`].
    pub created: u64,
    /// Kernel plus user CPU time in milliseconds.
    pub cpu_ms: f64,
}

pub fn times() -> Result<Times> {
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: the pseudo handle is always valid and all four out pointers
    // refer to live locals.
    unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )?;
    }
    Ok(Times {
        created: ticks(created),
        cpu_ms: (ticks(kernel) + ticks(user)) as f64 / 10_000.0,
    })
}

pub struct Memory {
    pub peak_working_set: usize,
    pub working_set: usize,
    pub private_bytes: usize,
}

pub fn memory() -> Result<Memory> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: `counters` is a live struct of `size` bytes; the _EX layout
    // starts with PROCESS_MEMORY_COUNTERS and `cb` tells the API which one it
    // got.
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        )?;
    }
    Ok(Memory {
        peak_working_set: counters.PeakWorkingSetSize,
        working_set: counters.WorkingSetSize,
        private_bytes: counters.PrivateUsage,
    })
}

struct Snapshot(HANDLE);

impl Drop for Snapshot {
    fn drop(&mut self) {
        // SAFETY: the handle came from CreateToolhelp32Snapshot and is closed
        // only here. A failure to close leaves nothing to do.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub fn thread_count() -> Result<u32> {
    // SAFETY: no pointers are passed; the returned handle is owned by Snapshot.
    let snapshot = Snapshot(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)? });
    // SAFETY: the function takes no input.
    let own = unsafe { GetCurrentProcessId() };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut count = 0;
    // SAFETY: the snapshot is open and `entry` is live with dwSize set.
    let mut more = unsafe { Thread32First(snapshot.0, &mut entry) };
    while more.is_ok() {
        if entry.th32OwnerProcessID == own {
            count += 1;
        }
        // SAFETY: as above. An error here means the list has ended.
        more = unsafe { Thread32Next(snapshot.0, &mut entry) };
    }
    Ok(count)
}
