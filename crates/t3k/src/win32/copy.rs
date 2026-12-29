//! The real file system behind [`t3k_core::transfer`], and the thread that
//! carries out one transfer.
//!
//! No file ever stands incomplete under its own name in a Windows folder: it
//! is copied to a temporary name beside the target with `CopyFileExW`, which
//! keeps attributes, the time of the last change and alternate data streams,
//! and then renamed. A read-only source therefore makes a read-only copy, and a
//! read-only file is not overwritten.
//!
//! `CopyFileExW` leaves a `:Zone.Identifier` file beside each copy in a WSL
//! folder, so there the bytes are copied here. An existing file is written in
//! place. Renaming a new file over it works through `\\wsl.localhost` too, but
//! the result has the mode of the new file, so a script would stop being
//! executable. The price: a write that fails midway, or a process that ends
//! during one, leaves the file incomplete. A cancel does not: the engine lets
//! such a file finish.

#[cfg(test)]
mod tests;

use std::ffi::{OsString, c_void};
use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use t3k_core::transfer::{
    self, CopyError, DestinationKind, Entry, EntryKind, Event, Feed, FileSystem, Flow, Request,
    Residue, Status, is_wsl,
};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    COPY_FILE_FAIL_IF_EXISTS, COPYPROGRESSROUTINE_PROGRESS, CopyFileExW,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, LPPROGRESS_ROUTINE_CALLBACK_REASON,
    MOVE_FILE_FLAGS, MOVEFILE_REPLACE_EXISTING, MoveFileExW, PROGRESS_CANCEL, PROGRESS_CONTINUE,
    REPLACE_FILE_FLAGS, ReplaceFileW,
};
use windows::core::PCWSTR;

use crate::branding::APP_ID;

/// The buffer of the copy into WSL.
const BUFFER: usize = 1024 * 1024;
/// Temporary names tried before giving up.
const TEMPORARY_TRIES: u32 = 16;

/// The files as Windows shows them. Paths longer than 260 characters and names
/// Windows would otherwise change are taken as they are.
pub struct WindowsFiles {
    kind: DestinationKind,
    /// The root of a path that leads to WSL without saying so.
    mapped: Option<PathBuf>,
    /// Empty until the first copy into WSL.
    buffer: Vec<u8>,
}

impl WindowsFiles {
    /// For copies into a folder of the given kind.
    pub fn new(kind: DestinationKind) -> Self {
        Self {
            kind,
            mapped: None,
            buffer: Vec::new(),
        }
    }

    /// The kind of `destination` by where it really is: a drive letter mapped to
    /// a WSL folder looks like a drive of Windows. This asks the file system,
    /// so it does not belong on a thread that must not wait.
    pub fn look_at(&mut self, destination: &Path) -> DestinationKind {
        let leads_to_wsl =
            |path: &Path| fs::canonicalize(verbatim(path)).is_ok_and(|real| is_wsl(&real));
        if is_wsl(destination) {
            self.kind = DestinationKind::Wsl;
        } else if leads_to_wsl(destination) {
            self.kind = DestinationKind::Wsl;
            // The whole drive, if it is the drive that leads there.
            let root = destination.ancestors().last();
            let root = root.filter(|root| leads_to_wsl(root));
            self.mapped = Some(root.unwrap_or(destination).to_owned());
        }
        self.kind
    }

    fn in_wsl(&self, path: &Path) -> bool {
        is_wsl(path)
            || self
                .mapped
                .as_ref()
                .is_some_and(|root| path.starts_with(root))
    }

    fn copy(
        &mut self,
        source: &Path,
        target: &Path,
        replace: bool,
        progress: &mut dyn FnMut(u64) -> Flow,
    ) -> Result<(), CopyError> {
        full(target).map_err(unchanged)?;
        match self.kind {
            DestinationKind::Windows => copy_beside(source, target, replace, progress),
            DestinationKind::Wsl => self.copy_stream(source, target, replace, progress),
        }
    }

    fn copy_stream(
        &mut self,
        source: &Path,
        target: &Path,
        replace: bool,
        progress: &mut dyn FnMut(u64) -> Flow,
    ) -> Result<(), CopyError> {
        if progress(0) == Flow::Stop {
            return Err(CopyError::Stopped(Residue::Nothing));
        }
        let target = verbatim(target);
        let mut from = fs::File::open(verbatim(source)).map_err(unchanged)?;
        let mut options = OpenOptions::new();
        options.write(true);
        if replace {
            // Neither truncated, so that nothing is lost before the first
            // write even if this is the source itself, nor followed, should
            // it be a link by now.
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
        } else {
            options.create_new(true);
        }
        let mut to = options.open(&target).map_err(unchanged)?;
        if replace {
            let metadata = to.metadata().map_err(unchanged)?;
            if entry_of(true, &metadata).kind != EntryKind::File {
                return Err(unchanged(io::Error::other("it is no longer a plain file")));
            }
        }
        self.buffer.resize(BUFFER, 0);
        let mut written = 0;
        let mut touched = false;
        let stopped = loop {
            let count = match from.read(&mut self.buffer) {
                Ok(0) => {
                    // What is left of a longer old file goes.
                    match to.set_len(written) {
                        Ok(()) => return Ok(()),
                        Err(error) => break Some(error),
                    }
                }
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => break Some(error),
            };
            if progress(written) == Flow::Stop {
                break None;
            }
            touched = true;
            if let Err(error) = to.write_all(&self.buffer[..count]) {
                break Some(error);
            }
            written += count as u64;
        };
        drop(to);
        let residue = if replace {
            if touched {
                Residue::Partial
            } else {
                Residue::Nothing
            }
        } else {
            // Made here, so removed here.
            match fs::remove_file(&target) {
                Ok(()) => Residue::Nothing,
                Err(_) => Residue::Partial,
            }
        };
        Err(match stopped {
            Some(error) => CopyError::Failed { error, residue },
            None => CopyError::Stopped(residue),
        })
    }
}

impl FileSystem for WindowsFiles {
    fn entry(&self, path: &Path) -> io::Result<Entry> {
        let metadata = fs::symlink_metadata(verbatim(path))?;
        Ok(entry_of(self.in_wsl(path), &metadata))
    }

    fn is_directory(&self, path: &Path) -> io::Result<bool> {
        Ok(fs::metadata(verbatim(path))?.is_dir())
    }

    fn list(&self, path: &Path, limit: usize) -> io::Result<Vec<(OsString, Entry)>> {
        let wsl = self.in_wsl(path);
        fs::read_dir(verbatim(path))?
            .take(limit)
            .map(|found| {
                let found = found?;
                let entry = entry_of(wsl, &found.metadata()?);
                Ok((found.file_name(), entry))
            })
            .collect()
    }

    fn canonical(&self, path: &Path) -> io::Result<PathBuf> {
        fs::canonicalize(verbatim(path))
    }

    fn create_directory(&mut self, path: &Path) -> io::Result<()> {
        full(path)?;
        fs::create_dir(verbatim(path))
    }

    fn copy_new(
        &mut self,
        source: &Path,
        target: &Path,
        progress: &mut dyn FnMut(u64) -> Flow,
    ) -> Result<(), CopyError> {
        self.copy(source, target, false, progress)
    }

    fn overwrite(
        &mut self,
        source: &Path,
        target: &Path,
        progress: &mut dyn FnMut(u64) -> Flow,
    ) -> Result<(), CopyError> {
        self.copy(source, target, true, progress)
    }
}

fn entry_of(wsl: bool, metadata: &Metadata) -> Entry {
    let kind = if metadata.file_type().is_symlink() {
        EntryKind::Link
    } else if wsl && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        // How a pipe or a socket of Linux shows. Opening one blocks.
        EntryKind::Special
    } else if metadata.is_dir() {
        EntryKind::Directory
    } else {
        EntryKind::File
    };
    Entry {
        kind,
        len: metadata.len(),
    }
}

/// Refuses to write to a path that depends on a current directory.
fn full(path: &Path) -> io::Result<()> {
    if path.is_absolute() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the target is not a full path",
        ))
    }
}

/// The `\\?\` form of a full path, in which there is no limit of 260 characters
/// and no name is read as another. Any other path is returned as it is.
pub(super) fn verbatim(path: &Path) -> PathBuf {
    // `C:x` is relative to the current directory of the drive, not `C:\x`.
    if !path.has_root() {
        return path.to_owned();
    }
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return path.to_owned();
    };
    let mut out = match prefix.kind() {
        Prefix::Disk(letter) => OsString::from(format!(r"\\?\{}:", char::from(letter))),
        Prefix::UNC(server, share) => {
            let mut out = OsString::from(r"\\?\UNC\");
            out.push(server);
            out.push(r"\");
            out.push(share);
            out
        }
        _ => return path.to_owned(),
    };
    let mut names = false;
    for part in parts {
        match part {
            Component::RootDir | Component::CurDir => {}
            Component::Normal(name) => {
                out.push(r"\");
                out.push(name);
                names = true;
            }
            _ => return path.to_owned(),
        }
    }
    if !names {
        out.push(r"\");
    }
    out.into()
}

fn unchanged(error: io::Error) -> CopyError {
    CopyError::Failed {
        error,
        residue: Residue::Nothing,
    }
}

/// Copies to a temporary name in the folder of the target, then renames.
fn copy_beside(
    source: &Path,
    target: &Path,
    replace: bool,
    progress: &mut dyn FnMut(u64) -> Flow,
) -> Result<(), CopyError> {
    // Both are looked at again by the rename; this spares a copy in vain.
    match fs::symlink_metadata(verbatim(target)) {
        Ok(_) if !replace => return Err(unchanged(io::ErrorKind::AlreadyExists.into())),
        Ok(found) if found.permissions().readonly() => {
            return Err(unchanged(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the file there is read-only and was left as it is",
            )));
        }
        _ => {}
    }
    let Some(folder) = target.parent() else {
        return Err(unchanged(io::ErrorKind::InvalidInput.into()));
    };
    let temporary = copy_to_temporary(source, folder, progress)?;
    let flags = if replace {
        MOVEFILE_REPLACE_EXISTING
    } else {
        MOVE_FILE_FLAGS(0)
    };
    move_file(&temporary, &verbatim(target), flags).map_err(|error| CopyError::Failed {
        error,
        residue: discard(&temporary),
    })
}

/// Copies `source` to a new file in `folder` and returns its path.
fn copy_to_temporary(
    source: &Path,
    folder: &Path,
    progress: &mut dyn FnMut(u64) -> Flow,
) -> Result<PathBuf, CopyError> {
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let source = verbatim(source);
    for _ in 0..TEMPORARY_TRIES {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("~{APP_ID}-{}-{number}.partial", std::process::id());
        let temporary = verbatim(&folder.join(name));
        let mut context = Context {
            progress: &mut *progress,
            stopped: false,
        };
        match copy_file(&source, &temporary, &mut context) {
            Ok(()) => return Ok(temporary),
            // A file of that name is not ours.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                let residue = discard(&temporary);
                return Err(if context.stopped {
                    CopyError::Stopped(residue)
                } else {
                    CopyError::Failed { error, residue }
                });
            }
        }
    }
    Err(unchanged(io::Error::other("no temporary name is free")))
}

/// Removes a temporary file, if it is there.
fn discard(temporary: &Path) -> Residue {
    let mut removed = fs::remove_file(temporary);
    // The copy of a read-only file is read-only.
    if removed.is_err()
        && let Ok(metadata) = fs::symlink_metadata(temporary)
    {
        let mut permissions = metadata.permissions();
        #[expect(
            clippy::permissions_set_readonly_false,
            reason = "on Windows this only clears the read-only attribute"
        )]
        permissions.set_readonly(false);
        removed =
            fs::set_permissions(temporary, permissions).and_then(|()| fs::remove_file(temporary));
    }
    match removed {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Residue::Temporary(temporary.to_owned())
        }
        _ => Residue::Nothing,
    }
}

/// What the progress routine of `CopyFileExW` works with.
struct Context<'a> {
    progress: &'a mut dyn FnMut(u64) -> Flow,
    stopped: bool,
}

unsafe extern "system" fn progress_routine(
    _total: i64,
    transferred: i64,
    _stream_size: i64,
    _stream_transferred: i64,
    _stream: u32,
    _reason: LPPROGRESS_ROUTINE_CALLBACK_REASON,
    _source: HANDLE,
    _target: HANDLE,
    data: *const c_void,
) -> COPYPROGRESSROUTINE_PROGRESS {
    // SAFETY: `data` is the `Context` that `copy_file` gave to the call that is
    // running this routine; it outlives the call and nothing else uses it then.
    let context = unsafe { &mut *data.cast_mut().cast::<Context<'_>>() };
    match (context.progress)(u64::try_from(transferred).unwrap_or(0)) {
        Flow::Continue => PROGRESS_CONTINUE,
        Flow::Stop => {
            context.stopped = true;
            PROGRESS_CANCEL
        }
    }
}

/// `CopyFileExW`, which fails if `target` exists.
fn copy_file(source: &Path, target: &Path, context: &mut Context<'_>) -> io::Result<()> {
    let (source, target) = (wide(source)?, wide(target)?);
    let data = std::ptr::from_mut(context).cast_const().cast::<c_void>();
    // SAFETY: both names end in a zero and live through the call, and `data`
    // points at the context the routine expects, borrowed until the call ends.
    unsafe {
        CopyFileExW(
            PCWSTR(source.as_ptr()),
            PCWSTR(target.as_ptr()),
            Some(progress_routine),
            Some(data),
            None,
            COPY_FILE_FAIL_IF_EXISTS,
        )
    }
    .map_err(system_error)
}

/// Gives the file `from` the name `to` in one step. Without `replace` a name
/// that is taken is an [`io::ErrorKind::AlreadyExists`] error.
pub fn rename(from: &Path, to: &Path, replace: bool) -> io::Result<()> {
    let flags = if replace {
        MOVEFILE_REPLACE_EXISTING
    } else {
        MOVE_FILE_FLAGS(0)
    };
    move_file(&verbatim(from), &verbatim(to), flags)
}

/// Puts the file `with` in the place of the file `target`, which keeps its
/// access rights, attributes, creation time and alternate streams, and gives
/// the file that was there the name `backup`, as it is. What is under that name
/// is written over. Another hard link of the file stays with what was there.
///
/// All three are on one volume. If this fails, the file that was there may
/// stand under `backup` and nothing under `target`.
pub fn replace(target: &Path, with: &Path, backup: &Path) -> io::Result<()> {
    let target = wide(&verbatim(target))?;
    let with = wide(&verbatim(with))?;
    let backup = wide(&verbatim(backup))?;
    // SAFETY: the three names end in a zero and live through the call, and the
    // two reserved arguments are not given.
    unsafe {
        ReplaceFileW(
            PCWSTR(target.as_ptr()),
            PCWSTR(with.as_ptr()),
            PCWSTR(backup.as_ptr()),
            REPLACE_FILE_FLAGS(0),
            None,
            None,
        )
    }
    .map_err(system_error)
}

fn move_file(from: &Path, to: &Path, flags: MOVE_FILE_FLAGS) -> io::Result<()> {
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both names end in a zero and live through the call.
    unsafe { MoveFileExW(PCWSTR(from.as_ptr()), PCWSTR(to.as_ptr()), flags) }.map_err(system_error)
}

fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    wide.push(0);
    Ok(wide)
}

/// The error as the standard library has it, which knows its kind.
fn system_error(error: windows::core::Error) -> io::Error {
    let code = error.code().0.cast_unsigned();
    // An `HRESULT` made from a Win32 error code.
    if code & 0xffff_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((code & 0xffff).cast_signed())
    } else {
        io::Error::other(error)
    }
}

/// The side of the worker thread that tells what happens.
struct Reporter {
    feed: Arc<Mutex<Feed>>,
    wake: Box<dyn Fn() + Send>,
}

impl Reporter {
    fn emit(&self, event: Event) {
        let wake = lock(&self.feed).apply(event, Instant::now());
        if wake {
            (self.wake)();
        }
    }
}

fn lock(feed: &Mutex<Feed>) -> MutexGuard<'_, Feed> {
    feed.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A transfer running on its own thread. Dropping it cancels the transfer; the
/// thread then ends by itself.
///
/// Before the process exits, call [`Transfer::cancel`] and then
/// [`Transfer::wait`], for dropping does not wait. `false` from `wait` means the
/// thread still works: it is finishing a file written in place
/// ([`Status::finishing`] names it) or waits for the system. A process that
/// exits then may leave that file incomplete, or a temporary file in a Windows
/// folder.
pub struct Transfer {
    feed: Arc<Mutex<Feed>>,
    cancel: Arc<AtomicBool>,
    answer: Option<Sender<bool>>,
    /// Disconnected when the thread ends.
    ended: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

/// Starts a transfer. `wake` is called on the worker thread when
/// [`Transfer::status`] has something to tell; it must neither block nor panic.
pub fn start(request: Request, wake: impl Fn() + Send + 'static) -> Result<Transfer, String> {
    let feed = Arc::new(Mutex::new(Feed::default()));
    let cancel = Arc::new(AtomicBool::new(false));
    let (answer, answers) = mpsc::channel();
    let (end, ended) = mpsc::channel::<()>();
    let thread_feed = Arc::clone(&feed);
    let thread_cancel = Arc::clone(&cancel);
    let thread = thread::Builder::new()
        .name("copy".to_owned())
        .spawn(move || {
            // Dropped after the report, however the thread ends.
            let _end = end;
            let reporter = Reporter {
                feed: thread_feed,
                wake: Box::new(wake),
            };
            let mut request = request;
            let mut files = WindowsFiles::new(request.kind);
            request.kind = files.look_at(&request.destination);
            transfer::run(
                &mut files,
                &request,
                &answers,
                &thread_cancel,
                &mut |event| {
                    reporter.emit(event);
                },
            );
        })
        .map_err(|e| format!("starting the thread that copies files failed: {e}"))?;
    Ok(Transfer {
        feed,
        cancel,
        answer: Some(answer),
        ended,
        thread: Some(thread),
    })
}

impl Transfer {
    pub fn status(&self) -> Status {
        lock(&self.feed).status().clone()
    }

    /// Answers whether the existing files are to be overwritten. Ignored unless
    /// the question is open, so no answer can come before it.
    pub fn answer(&mut self, overwrite: bool) {
        if lock(&self.feed).answered()
            && let Some(answer) = &self.answer
        {
            // A thread that has ended needs no answer.
            let _ = answer.send(overwrite);
        }
    }

    /// Asks the thread to stop. It stops before the next file or part of one,
    /// except within an existing file that is written in place.
    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        lock(&self.feed).cancel_requested();
        // Ends the wait for an answer.
        self.answer = None;
    }

    /// Waits at most `limit` for the thread to end. `false` if it has not.
    pub fn wait(&mut self, limit: Duration) -> bool {
        if matches!(
            self.ended.recv_timeout(limit),
            Err(RecvTimeoutError::Timeout)
        ) {
            return false;
        }
        if let Some(thread) = self.thread.take() {
            // The engine has reported a panic.
            let _ = thread.join();
        }
        true
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.cancel();
    }
}
