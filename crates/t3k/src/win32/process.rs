//! Processes: those that run on the machine, and measurements of the current
//! one.

use std::collections::HashSet;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Instant;

use t3k_core::foreground::{Process, Session, tree_ids};
use windows::Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation};
use windows::Win32::Foundation::{
    ERROR_NO_MORE_FILES, FILETIME, HANDLE, HLOCAL, LocalFree, STATUS_INFO_LENGTH_MISMATCH,
    UNICODE_STRING, WAIT_TIMEOUT,
};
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
    WaitForSingleObject,
};
use windows::Win32::System::WindowsProgramming::{QueryProcessCycleTime, QueryThreadCycleTime};
use windows::Win32::UI::Shell::CommandLineToArgvW;
use windows::core::{PCWSTR, PWSTR, Result};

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

/// Whether the process of a handle of [`open_to_wait`] has ended.
pub fn has_ended(handle: &OwnedHandle) -> bool {
    // SAFETY: the handle is open for as long as it is borrowed; nothing waits.
    let waited = unsafe { WaitForSingleObject(raw(handle), 0) };
    waited != WAIT_TIMEOUT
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

/// Calls `visit` for every process of one snapshot of the system.
fn each_process(mut visit: impl FnMut(&PROCESSENTRY32W)) -> Result<()> {
    // SAFETY: no pointers are passed; the new handle has no other owner.
    let snapshot = unsafe { owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the snapshot is open and `entry` is live with dwSize set.
    unsafe { Process32FirstW(raw(&snapshot), &mut entry)? };
    loop {
        visit(&entry);
        // SAFETY: as above.
        match unsafe { Process32NextW(raw(&snapshot), &mut entry) } {
            Ok(()) => {}
            // How the end of the list is reported.
            Err(e) if e.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(()),
            // A list cut short would pass for one without the missing ones.
            Err(e) => return Err(e),
        }
    }
}

/// When the process `pid` was created. `None` if it has ended or may not be
/// opened.
fn created_of(pid: u32) -> Option<u64> {
    // SAFETY: no pointers are passed.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    // SAFETY: the new handle has no other owner.
    let handle = unsafe { owned(handle) };
    created(raw(&handle)).ok()
}

/// The process ids of the running children of this process. One that only
/// carries our id as its parent because the id was used before is older than we
/// are, and left out.
pub fn children() -> Result<Vec<u32>> {
    // SAFETY: the pseudo handle and no input.
    let (own, started) = unsafe { (GetCurrentProcessId(), created(GetCurrentProcess())?) };
    let mut ids = Vec::new();
    each_process(|entry| {
        // One that ended since the snapshot is not running.
        if entry.th32ParentProcessID == own
            && created_of(entry.th32ProcessID).is_some_and(|at| at >= started)
        {
            ids.push(entry.th32ProcessID);
        }
    })?;
    Ok(ids)
}

/// Every running process with its parent and name, without creation times.
fn list() -> std::result::Result<Vec<Process>, String> {
    let mut processes = Vec::new();
    each_process(|entry| {
        let name = &entry.szExeFile;
        let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        processes.push(Process {
            id: entry.th32ProcessID,
            parent: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&name[..length]),
            created: 0,
        });
    })
    .map_err(|e| format!("listing the running processes failed: {e}"))?;
    Ok(processes)
}

/// Every running process, for [`t3k_core::foreground`]. One whose creation time
/// cannot be read, of another user for one, has zero there. Opens every process,
/// which takes tens of milliseconds on a busy machine: see [`snapshot_below`].
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "no part of the application asks yet")
)]
pub fn snapshot() -> std::result::Result<Vec<Process>, String> {
    let mut processes = list()?;
    for process in &mut processes {
        process.created = created_of(process.id).unwrap_or(0);
    }
    Ok(processes)
}

/// Like [`snapshot`], but reads the creation time of `root` and of the processes
/// below it only; all others have zero. Enough for
/// [`t3k_core::foreground::foreground`] with that root.
pub fn snapshot_below(root: u32) -> std::result::Result<Vec<Process>, String> {
    let mut processes = list()?;
    let tree: HashSet<u32> = tree_ids(&processes, root).into_iter().collect();
    for process in &mut processes {
        if tree.contains(&process.id) {
            process.created = created_of(process.id).unwrap_or(0);
        }
    }
    Ok(processes)
}

/// The arguments of the process of `run`, the program first, as
/// `CommandLineToArgvW` splits its command line, which for some uses of quotes
/// is not how the C runtime of a program splits it. `None` if the process has
/// ended, may not be asked, as one of another user may not, or if its command
/// line is empty or no text. Also `None` if the process by that id was not
/// started when the run was: the id has been used again, or the time of the run
/// could not be read.
pub fn command_line_of(run: Session) -> Option<Vec<String>> {
    // SAFETY: no pointers are passed.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, run.id) }.ok()?;
    // SAFETY: the new handle has no other owner.
    let handle = unsafe { owned(handle) };
    // Asked of the same handle as the command line, so both are of one process.
    if run.created == 0 || created(raw(&handle)).ok()? != run.created {
        return None;
    }
    split(command_line(raw(&handle))?)
}

/// The command line of the process behind `process`, as it is written.
fn command_line(process: HANDLE) -> Option<Vec<u16>> {
    // A `UNICODE_STRING` and behind it the text, whose length in bytes is a
    // `u16`, with its NUL.
    const MOST: usize = size_of::<UNICODE_STRING>() + u16::MAX as usize + 2;
    let mut needed = 0u32;
    // SAFETY: there is no buffer and its length says so; `needed` is a live
    // local.
    let status = unsafe {
        NtQueryInformationProcess(
            process,
            ProcessCommandLineInformation,
            std::ptr::null_mut(),
            0,
            &mut needed,
        )
    };
    // A process may rewrite its command line between two calls.
    for _ in 0..3 {
        let size = usize::try_from(needed).ok()?;
        if status != STATUS_INFO_LENGTH_MISMATCH
            || !(size_of::<UNICODE_STRING>()..=MOST).contains(&size)
        {
            return None;
        }
        // Words, so that the `UNICODE_STRING` at the start is aligned.
        let mut buffer = vec![0u64; size.div_ceil(size_of::<u64>())];
        let length = u32::try_from(size_of_val(buffer.as_slice())).ok()?;
        // SAFETY: `buffer` is live and writable for `length` bytes.
        let filled = unsafe {
            NtQueryInformationProcess(
                process,
                ProcessCommandLineInformation,
                buffer.as_mut_ptr().cast(),
                length,
                &mut needed,
            )
        };
        if filled == STATUS_INFO_LENGTH_MISMATCH {
            continue;
        }
        if filled.is_err() {
            return None;
        }
        // SAFETY: the buffer is aligned for the struct and at least as long, and
        // every bit pattern is one of its values.
        let head = unsafe { buffer.as_ptr().cast::<UNICODE_STRING>().read() };
        // The text lies in the same buffer; it is taken from there by its place
        // and not through the pointer.
        let at = (head.Buffer.0 as usize).checked_sub(buffer.as_ptr() as usize)?;
        let count = usize::from(head.Length);
        if at.checked_add(count)? > size_of_val(buffer.as_slice()) {
            return None;
        }
        let bytes: Vec<u8> = buffer
            .iter()
            .flat_map(|word| word.to_ne_bytes())
            .skip(at)
            .take(count)
            .collect();
        let (units, _) = bytes.as_chunks::<2>();
        return Some(units.iter().map(|&unit| u16::from_ne_bytes(unit)).collect());
    }
    None
}

/// What [`CommandLineToArgvW`] returned.
struct Arguments(*mut PWSTR);

impl Drop for Arguments {
    fn drop(&mut self) {
        // SAFETY: the block came from `CommandLineToArgvW` and is freed once. A
        // failure leaves nothing to do.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.0.cast()))) };
    }
}

fn split(mut line: Vec<u16>) -> Option<Vec<String>> {
    // For an empty text the call names the program that asks.
    if line.first().is_none_or(|&unit| unit == 0) {
        return None;
    }
    line.push(0);
    let mut count = 0;
    // SAFETY: `line` ends with a NUL and `count` is a live local.
    let parts = unsafe { CommandLineToArgvW(PCWSTR(line.as_ptr()), &mut count) };
    if parts.is_null() {
        return None;
    }
    let parts = Arguments(parts);
    let count = usize::try_from(count).ok()?;
    // SAFETY: the call returned `count` pointers in this block, which lives as
    // long as `parts`.
    let list = unsafe { std::slice::from_raw_parts(parts.0, count) };
    list.iter()
        // SAFETY: each points to a NUL-terminated text in the same block.
        .map(|part| String::from_utf16(unsafe { part.as_wide() }).ok())
        .collect()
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

/// Ends this process at once with status 0. Unlike an exit it waits for none of
/// its threads, also not for one that is loading a library.
pub fn end_at_once() {
    use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: the pseudo handle of this process and a number. It does not
    // return when it succeeds, and there is nothing to do when it fails.
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 0) };
}

#[cfg(test)]
mod tests {
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command, Stdio};
    use std::time::Duration;

    use t3k_core::foreground::{Foreground, Remoteness, ShellKind, foreground};

    use super::*;

    /// Waits for a process started here and kills it if it does not end.
    fn end(child: &mut Child) {
        let started = Instant::now();
        while matches!(child.try_wait(), Ok(None)) {
            if started.elapsed() > Duration::from_secs(30) {
                child.kill().expect("killing the process started here");
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        child.wait().expect("waiting for the process started here");
    }

    #[test]
    fn a_snapshot_shows_a_chain_of_children() {
        let cmd = crate::win32::system_directory()
            .expect("the system directory")
            .join("cmd.exe");
        // Ends by itself after three seconds.
        let mut child = Command::new(cmd)
            .args(["/d", "/c", "ping -n 4 127.0.0.1 >nul"])
            .stdin(Stdio::null())
            .spawn()
            .expect("starting cmd");
        let shell = child.id();
        let started = Instant::now();
        let (processes, found) = loop {
            let processes = snapshot();
            let found = processes.as_ref().is_ok_and(|processes| {
                processes
                    .iter()
                    .any(|p| p.parent == shell && p.name.eq_ignore_ascii_case("ping.exe"))
            });
            if found || started.elapsed() > Duration::from_secs(10) {
                break (processes, found);
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let below = snapshot_below(shell);
        end(&mut child);

        assert!(found, "no ping below cmd");
        let processes = processes.expect("a snapshot");
        let by_id = |id: u32| processes.iter().find(|p| p.id == id).expect("in the list");
        let own = by_id(std::process::id());
        let shell_entry = by_id(shell);
        let ping = processes
            .iter()
            .find(|p| p.parent == shell && p.name.eq_ignore_ascii_case("ping.exe"))
            .expect("ping");
        assert_eq!(shell_entry.parent, own.id);
        assert!(shell_entry.name.eq_ignore_ascii_case("cmd.exe"));
        assert!(own.created > 0);
        assert!(shell_entry.created >= own.created);
        assert!(ping.created >= shell_entry.created);
        let expected = Foreground {
            shell: ShellKind::Cmd,
            remote: Remoteness::Local,
        };
        assert_eq!(foreground(&processes, shell), expected);

        // Times for the tree below cmd and for nothing else.
        let below = below.expect("a snapshot");
        let time = |id: u32| below.iter().find(|p| p.id == id).map(|p| p.created);
        assert_eq!(time(shell), Some(shell_entry.created));
        assert_eq!(time(ping.id), Some(ping.created));
        assert_eq!(time(own.id), Some(0));
        assert_eq!(foreground(&below, shell), expected);
    }

    /// A `cmd.exe` that waits until its input is closed, started with `extra`
    /// at the end of its command line. It is ended when the test lets go of it.
    struct Waiting(Child);

    impl Waiting {
        fn start(extra: &str) -> Self {
            let cmd = crate::win32::system_directory()
                .expect("the system directory")
                .join("cmd.exe");
            let child = Command::new(cmd)
                .raw_arg("/d /k rem ")
                .raw_arg(extra)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("starting cmd");
            Self(child)
        }
    }

    impl Drop for Waiting {
        fn drop(&mut self) {
            drop(self.0.stdin.take());
            end(&mut self.0);
        }
    }

    /// The run of the process `id`, with zero for a time that cannot be read.
    fn run(id: u32) -> Session {
        Session {
            id,
            created: created_of(id).unwrap_or(0),
        }
    }

    #[test]
    fn a_command_line_is_of_one_run_only() {
        let own = run(std::process::id());
        assert!(command_line_of(own).is_some());
        for created in [own.created - 1, own.created + 1, 0] {
            let other = Session { created, ..own };
            assert_eq!(command_line_of(other), None, "{created}");
        }
    }

    #[test]
    fn the_command_line_of_this_process() {
        let own = command_line_of(run(std::process::id())).expect("our own command line");
        let expected: Vec<String> = std::env::args().collect();
        assert_eq!(own, expected);
    }

    #[test]
    fn the_command_line_of_a_child_is_split_into_its_arguments() {
        let child = Waiting::start(r#""two words" a\"b "" C:\dir\ end"#);
        let argv = command_line_of(run(child.0.id())).expect("the command line");
        assert!(argv[0].ends_with("cmd.exe"), "{argv:?}");
        assert_eq!(
            argv[1..],
            [
                "/d",
                "/k",
                "rem",
                "two words",
                r#"a"b"#,
                "",
                r"C:\dir\",
                "end"
            ],
            "{argv:?}"
        );
    }

    #[test]
    fn a_very_long_command_line_is_read_whole() {
        // Close to the 32 767 units that a command line can have.
        let long = "x".repeat(32_000);
        let child = Waiting::start(&format!("{long} last"));
        let argv = command_line_of(run(child.0.id())).expect("the command line");
        assert_eq!(argv[argv.len() - 2..], [long.as_str(), "last"]);
    }

    #[test]
    fn a_process_that_cannot_be_asked_has_no_command_line() {
        // The idle process and the system, which no program may open for this or
        // which have no command line.
        // No process has the last id.
        for id in [0, 4, u32::MAX] {
            let any = Session { id, created: 1 };
            assert_eq!(command_line_of(run(id)), None, "{id}");
            assert_eq!(command_line_of(any), None, "{id}");
        }
    }

    #[test]
    fn a_process_that_has_ended_has_no_command_line() {
        let mut child = Waiting::start("");
        let ran = run(child.0.id());
        assert!(command_line_of(ran).is_some());
        drop(child.0.stdin.take());
        end(&mut child.0);
        // The handle in `child` is still open, so the id is not used again.
        assert_eq!(command_line_of(ran), None);
    }

    #[test]
    fn an_empty_command_line_has_no_arguments() {
        assert_eq!(split(Vec::new()), None);
        assert_eq!(split(vec![0]), None);
        // Half of a pair is no text.
        assert_eq!(split(vec![u16::from(b'a'), 0x20, 0xd800]), None);
    }

    #[test]
    #[ignore = "a measurement; run it in a release build with --nocapture"]
    fn command_line_cost() {
        let child = Waiting::start("");
        let ran = run(child.0.id());
        let mut times: Vec<Duration> = (0..200)
            .map(|_| {
                let started = Instant::now();
                command_line_of(ran).expect("the command line");
                started.elapsed()
            })
            .collect();
        times.sort();
        println!(
            "command_line_of: median {:?}, min {:?}, max {:?}",
            (times[99] + times[100]) / 2,
            times[0],
            times[199]
        );
    }

    #[test]
    #[ignore = "a measurement; run it in a release build with --nocapture"]
    fn snapshot_cost() {
        fn measure(name: &str, take: impl Fn() -> std::result::Result<Vec<Process>, String>) {
            let mut times = Vec::new();
            let mut count = 0;
            let mut timed = 0;
            for _ in 0..20 {
                let started = Instant::now();
                let processes = take().expect("a snapshot");
                times.push(started.elapsed());
                count = processes.len();
                timed = processes.iter().filter(|p| p.created != 0).count();
            }
            times.sort();
            println!(
                "{name}: {count} processes, {timed} with a time: median {:?}, min {:?}, max {:?}",
                (times[9] + times[10]) / 2,
                times[0],
                times[19]
            );
        }

        measure("list", list);
        measure("snapshot", snapshot);
        measure("snapshot_below", || snapshot_below(std::process::id()));
    }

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
