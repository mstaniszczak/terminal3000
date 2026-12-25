//! Measurements of the current process.

use std::time::Instant;

use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HMODULE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::ProcessStatus::{
    EnumProcessModules, GetModuleBaseNameW, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::SystemInformation::GetSystemTimePreciseAsFileTime;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId, GetProcessTimes,
    GetThreadTimes, OpenThread, THREAD_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::WindowsProgramming::{QueryProcessCycleTime, QueryThreadCycleTime};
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

/// Owns a kernel handle.
pub struct Handle(pub HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: every `Handle` is built from a handle this program owns and
        // closes it only here. A failure to close leaves nothing to do.
        let _ = unsafe { CloseHandle(self.0) };
    }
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

/// CPU used by a thread or a process so far.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cpu {
    /// Resolution of the system clock tick, about 15.6 ms.
    pub ms: f64,
    /// Much finer than `ms`; useful to see whether a thread ran at all.
    pub cycles: u64,
}

impl Cpu {
    fn since(self, earlier: Cpu) -> Cpu {
        Cpu {
            ms: (self.ms - earlier.ms).max(0.0),
            cycles: self.cycles.saturating_sub(earlier.cycles),
        }
    }
}

fn thread_cpu(thread: HANDLE) -> Result<Cpu> {
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    let mut cycles = 0;
    // SAFETY: `thread` is an open handle or the pseudo handle and all out
    // pointers refer to live locals.
    unsafe {
        GetThreadTimes(thread, &mut created, &mut exited, &mut kernel, &mut user)?;
        QueryThreadCycleTime(thread, &mut cycles)?;
    }
    Ok(Cpu {
        ms: (ticks(kernel) + ticks(user)) as f64 / 10_000.0,
        cycles,
    })
}

fn process_cpu() -> Result<Cpu> {
    let ms = times()?.cpu_ms;
    let mut cycles = 0;
    // SAFETY: pseudo handle and a live out pointer.
    unsafe { QueryProcessCycleTime(GetCurrentProcess(), &mut cycles)? };
    Ok(Cpu { ms, cycles })
}

fn thread_ids() -> Result<Vec<u32>> {
    // SAFETY: no pointers are passed; the returned handle is owned by Handle.
    let snapshot = Handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)? });
    // SAFETY: the function takes no input.
    let own = unsafe { GetCurrentProcessId() };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut ids = Vec::new();
    // SAFETY: the snapshot is open and `entry` is live with dwSize set.
    let mut more = unsafe { Thread32First(snapshot.0, &mut entry) };
    while more.is_ok() {
        if entry.th32OwnerProcessID == own {
            ids.push(entry.th32ThreadID);
        }
        // SAFETY: as above. An error here means the list has ended.
        more = unsafe { Thread32Next(snapshot.0, &mut entry) };
    }
    Ok(ids)
}

pub fn thread_count() -> Result<usize> {
    Ok(thread_ids()?.len())
}

/// CPU time of all threads except the calling one.
fn other_threads() -> Result<Vec<(u32, Cpu)>> {
    // SAFETY: the function takes no input.
    let own = unsafe { GetCurrentThreadId() };
    let mut threads = Vec::new();
    for id in thread_ids()? {
        if id == own {
            continue;
        }
        // A thread may end between the snapshot and here; it is skipped.
        // SAFETY: no pointers are passed; the handle is owned by Handle.
        let Ok(handle) = (unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, id) })
        else {
            continue;
        };
        let handle = Handle(handle);
        if let Ok(cpu) = thread_cpu(handle.0) {
            threads.push((id, cpu));
        }
    }
    Ok(threads)
}

/// The UI thread is the caller of [`sample_start`] and [`sample_end`].
pub struct Sample {
    at: Instant,
    process: Cpu,
    ui: Cpu,
    others: Vec<(u32, Cpu)>,
}

/// Takes the sample that opens an interval. The UI thread is read last, so the
/// cost of walking the threads stays outside the interval.
pub fn sample_start() -> Result<Sample> {
    let others = other_threads()?;
    let process = process_cpu()?;
    // SAFETY: the function takes no input.
    let ui = thread_cpu(unsafe { GetCurrentThread() })?;
    Ok(Sample {
        at: Instant::now(),
        process,
        ui,
        others,
    })
}

/// Takes the sample that closes an interval, in the opposite order.
pub fn sample_end() -> Result<Sample> {
    let at = Instant::now();
    // SAFETY: the function takes no input.
    let ui = thread_cpu(unsafe { GetCurrentThread() })?;
    let process = process_cpu()?;
    Ok(Sample {
        at,
        process,
        ui,
        others: other_threads()?,
    })
}

/// What was used between two samples.
#[derive(Debug, PartialEq)]
pub struct Usage {
    pub wall_ms: f64,
    pub process: Cpu,
    pub ui: Cpu,
    pub others: Cpu,
    pub other_threads: usize,
    /// Other threads that used any cycles at all.
    pub busy_threads: usize,
}

impl Sample {
    pub fn until(&self, end: &Sample) -> Usage {
        let mut others = Cpu::default();
        let mut busy = 0;
        for &(id, cpu) in &end.others {
            let before = self
                .others
                .iter()
                .find(|(other, _)| *other == id)
                .map_or_else(Cpu::default, |&(_, cpu)| cpu);
            let used = cpu.since(before);
            others.ms += used.ms;
            others.cycles += used.cycles;
            busy += usize::from(used.cycles > 0);
        }
        Usage {
            wall_ms: end.at.duration_since(self.at).as_secs_f64() * 1000.0,
            process: end.process.since(self.process),
            ui: end.ui.since(self.ui),
            others,
            other_threads: end.others.len(),
            busy_threads: busy,
        }
    }
}

/// Names of the modules loaded into this process.
pub fn modules() -> Result<Vec<String>> {
    let mut handles = [HMODULE::default(); 1024];
    let mut needed = 0;
    // SAFETY: the array is live and its size in bytes is passed with it.
    unsafe {
        EnumProcessModules(
            GetCurrentProcess(),
            handles.as_mut_ptr(),
            size_of_val(&handles) as u32,
            &mut needed,
        )?;
    }
    let count = (needed as usize / size_of::<HMODULE>()).min(handles.len());
    Ok(handles[..count]
        .iter()
        .map(|&module| {
            let mut name = [0u16; 260];
            // SAFETY: `module` was just returned for this process and the
            // buffer length travels with the slice.
            let length =
                unsafe { GetModuleBaseNameW(GetCurrentProcess(), Some(module), &mut name) };
            String::from_utf16_lossy(&name[..length as usize]).to_ascii_lowercase()
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu(ms: f64, cycles: u64) -> Cpu {
        Cpu { ms, cycles }
    }

    #[test]
    fn usage_matches_threads_by_id() {
        let at = Instant::now();
        let start = Sample {
            at,
            process: cpu(100.0, 1000),
            ui: cpu(50.0, 500),
            others: vec![(1, cpu(10.0, 100)), (2, cpu(5.0, 50))],
        };
        let end = Sample {
            at,
            process: cpu(160.0, 1900),
            ui: cpu(80.0, 900),
            // Thread 2 is gone, thread 3 is new, thread 1 did not run.
            others: vec![(1, cpu(10.0, 100)), (3, cpu(15.0, 300))],
        };
        let usage = start.until(&end);
        assert_eq!(usage.process, cpu(60.0, 900));
        assert_eq!(usage.ui, cpu(30.0, 400));
        assert_eq!(usage.others, cpu(15.0, 300));
        assert_eq!((usage.other_threads, usage.busy_threads), (2, 1));
    }
}
