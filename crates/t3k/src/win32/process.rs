//! Measurements of the current process.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Instant;

use windows::Win32::Foundation::{FILETIME, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, GetCurrentThreadId,
    GetProcessHandleCount, GetProcessTimes, GetThreadTimes, OpenProcess, OpenThread,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, THREAD_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::WindowsProgramming::{QueryProcessCycleTime, QueryThreadCycleTime};
use windows::core::Result;

/// A handle of a running process that can only be waited on: it is signalled
/// when the process ends.
pub fn open_to_wait(pid: u32) -> Option<OwnedHandle> {
    // SAFETY: no pointers are passed; the new handle has no other owner.
    unsafe {
        OpenProcess(PROCESS_SYNCHRONIZE, false, pid)
            .ok()
            .map(|handle| owned(handle))
    }
}

/// 100 ns units.
pub(super) fn ticks(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// Takes ownership of a handle that Windows just returned.
///
/// # Safety
/// `handle` must be a valid handle that nothing else closes.
unsafe fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: guaranteed by the caller.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// Handles this process holds.
pub fn handle_count() -> Result<u32> {
    let mut count = 0;
    // SAFETY: pseudo handle and a live out pointer.
    unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut count)? };
    Ok(count)
}

/// When the process behind `handle` was created.
fn created(handle: HANDLE) -> Result<u64> {
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: `handle` is open or the pseudo handle and all out pointers refer
    // to live locals.
    unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user)? };
    Ok(ticks(created))
}

/// The process ids of the running children of this process. One that only
/// carries our id as its parent because the id was used before is older than we
/// are, and left out.
pub fn children() -> Result<Vec<u32>> {
    // SAFETY: the pseudo handle and no input.
    let (own, started) = unsafe { (GetCurrentProcessId(), created(GetCurrentProcess())?) };
    // SAFETY: no pointers are passed; the new handle has no other owner.
    let snapshot = unsafe { owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut ids = Vec::new();
    // SAFETY: the snapshot is open and `entry` is live with dwSize set.
    let mut more = unsafe { Process32FirstW(raw(&snapshot), &mut entry) };
    while more.is_ok() {
        if entry.th32ParentProcessID == own {
            // SAFETY: no pointers are passed.
            let opened = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    entry.th32ProcessID,
                )
            };
            // One that ended since the snapshot is not running.
            if let Ok(handle) = opened {
                // SAFETY: the new handle has no other owner.
                let handle = unsafe { owned(handle) };
                if created(raw(&handle)).is_ok_and(|at| at >= started) {
                    ids.push(entry.th32ProcessID);
                }
            }
        }
        // SAFETY: as above. An error here means the list has ended.
        more = unsafe { Process32NextW(raw(&snapshot), &mut entry) };
    }
    Ok(ids)
}

/// The time stamp counter, whose rate the cycle counts of threads are in.
#[cfg(target_arch = "x86_64")]
fn time_stamp() -> u64 {
    // SAFETY: reads a counter; every x86_64 processor has it.
    #[allow(unused_unsafe)]
    unsafe {
        core::arch::x86_64::_rdtsc()
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn time_stamp() -> u64 {
    0
}

pub struct Times {
    /// Creation time of the process, comparable with `win32::ticks_now`.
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
    // SAFETY: no pointers are passed; the new handle has no other owner.
    let snapshot = unsafe { owned(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?) };
    // SAFETY: the function takes no input.
    let own = unsafe { GetCurrentProcessId() };
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut ids = Vec::new();
    // SAFETY: the snapshot is open and `entry` is live with dwSize set.
    let mut more = unsafe { Thread32First(raw(&snapshot), &mut entry) };
    while more.is_ok() {
        if entry.th32OwnerProcessID == own {
            ids.push(entry.th32ThreadID);
        }
        // SAFETY: as above. An error here means the list has ended.
        more = unsafe { Thread32Next(raw(&snapshot), &mut entry) };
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
        // SAFETY: no pointers are passed.
        let Ok(handle) = (unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, id) })
        else {
            continue;
        };
        // SAFETY: the new handle has no other owner.
        let handle = unsafe { owned(handle) };
        if let Ok(cpu) = thread_cpu(raw(&handle)) {
            threads.push((id, cpu));
        }
    }
    Ok(threads)
}

/// The UI thread is the caller of [`sample_start`] and [`sample_end`].
pub struct Sample {
    at: Instant,
    stamp: u64,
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
        stamp: time_stamp(),
        process,
        ui,
        others,
    })
}

/// Takes the sample that closes an interval, in the opposite order.
pub fn sample_end() -> Result<Sample> {
    let at = Instant::now();
    let stamp = time_stamp();
    // SAFETY: the function takes no input.
    let ui = thread_cpu(unsafe { GetCurrentThread() })?;
    let process = process_cpu()?;
    Ok(Sample {
        at,
        stamp,
        process,
        ui,
        others: other_threads()?,
    })
}

/// What was used between two samples.
#[derive(Debug, PartialEq)]
pub struct Usage {
    pub wall_ms: f64,
    /// Counts of the time stamp counter in the interval: the cycles one core
    /// would have had. Zero where it cannot be read.
    pub stamps: u64,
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
            stamps: end.stamp.saturating_sub(self.stamp),
            process: end.process.since(self.process),
            ui: end.ui.since(self.ui),
            others,
            other_threads: end.others.len(),
            busy_threads: busy,
        }
    }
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
            stamp: 10,
            process: cpu(100.0, 1000),
            ui: cpu(50.0, 500),
            others: vec![(1, cpu(10.0, 100)), (2, cpu(5.0, 50))],
        };
        let end = Sample {
            at,
            stamp: 5010,
            process: cpu(160.0, 1900),
            ui: cpu(80.0, 900),
            // Thread 2 is gone, thread 3 is new, thread 1 did not run.
            others: vec![(1, cpu(10.0, 100)), (3, cpu(15.0, 300))],
        };
        let usage = start.until(&end);
        assert_eq!(usage.process, cpu(60.0, 900));
        assert_eq!(usage.ui, cpu(30.0, 400));
        assert_eq!(usage.stamps, 5000);
        assert_eq!(usage.others, cpu(15.0, 300));
        assert_eq!((usage.other_threads, usage.busy_threads), (2, 1));
    }
}
