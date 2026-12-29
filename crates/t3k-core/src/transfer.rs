//! Copying files and folders into a folder: what to copy, what stands in the
//! way, the one question, the copying itself and what to say about it.
//!
//! The rules:
//!
//! - Everything is looked at before anything is written, and a conflict that
//!   has no safe answer refuses the whole transfer.
//! - An existing file is replaced only after a yes to the one question. A name
//!   that appears after that look is left as it is.
//! - Links and special files are neither read nor written through.
//! - An existing file that is written in place, as in WSL, is finished once its
//!   first byte is written, whatever is asked meanwhile: half of the new and
//!   half of the old would look like a file. A cancel then takes effect after
//!   it, and [`Status::finishing`] names it.
//! - Whatever was not done is said.
//!
//! Every folder below the destination is looked at again just before something
//! is written into it. A race remains: a folder that is swapped for a link
//! between that look and the write is written through.
//!
//! The messages of the system that end some texts are in the display language
//! of Windows.
//!
//! The file names are data and are never interpreted. The file system is
//! behind [`FileSystem`]; nothing here touches it directly.
//!
//! [`far`] sends files through the session of a pane instead, and tells of it
//! with the same events and report.

pub mod far;
mod plan;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use crate::quote::Shown;
pub use plan::{Directory, File, NoPlan, Plan, is_wsl, plan};

/// Most files, folders and links of one transfer.
pub const MAX_ENTRIES: usize = 100_000;
/// Deepest level below the destination.
pub const MAX_DEPTH: usize = 64;
/// Least time between two wakes that only report progress.
pub const WAKE_INTERVAL: Duration = Duration::from_millis(250);

/// The kind of file system the destination is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DestinationKind {
    Windows,
    /// A folder under `\\wsl.localhost\<distro>`.
    Wsl,
}

impl DestinationKind {
    /// The kind of a Windows path. A directory of WSL under `/mnt/<letter>` has
    /// a path on a drive and is therefore [`DestinationKind::Windows`].
    pub fn of(path: &Path) -> Self {
        if is_wsl(path) {
            Self::Wsl
        } else {
            Self::Windows
        }
    }
}

/// What to copy and where to. All paths are full paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub sources: Vec<PathBuf>,
    /// An existing folder.
    pub destination: PathBuf,
    pub kind: DestinationKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Directory,
    /// A symbolic link or a junction.
    Link,
    /// A pipe, a socket, a device: opening it may never return.
    Special,
}

/// One name in the file system, a link not followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub kind: EntryKind,
    pub len: u64,
}

/// Whether a copy goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Stop,
}

/// What a copy that did not finish has left behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Residue {
    /// The destination is as it was.
    Nothing,
    /// The file at the destination is incomplete.
    Partial,
    /// This temporary file could not be removed.
    Temporary(PathBuf),
}

/// Why one file was not copied.
#[derive(Debug)]
pub enum CopyError {
    /// The progress function answered [`Flow::Stop`].
    Stopped(Residue),
    Failed {
        error: io::Error,
        residue: Residue,
    },
}

/// What the engine needs from the file system.
pub trait FileSystem {
    /// The entry itself: a link is not followed.
    fn entry(&self, path: &Path) -> io::Result<Entry>;

    /// Whether `path`, links followed, is a directory that can be reached.
    fn is_directory(&self, path: &Path) -> io::Result<bool>;

    /// The names in a directory, at most `limit` of them.
    fn list(&self, path: &Path, limit: usize) -> io::Result<Vec<(OsString, Entry)>>;

    /// The one spelling of an existing path, with links resolved.
    fn canonical(&self, path: &Path) -> io::Result<PathBuf>;

    fn create_directory(&mut self, path: &Path) -> io::Result<()>;

    /// Creates `target` as a copy of `source`. Fails with
    /// [`io::ErrorKind::AlreadyExists`] if the name is taken. `progress` gets
    /// the number of bytes copied so far; after [`Flow::Stop`] the copy ends
    /// with [`CopyError::Stopped`].
    fn copy_new(
        &mut self,
        source: &Path,
        target: &Path,
        progress: &mut dyn FnMut(u64) -> Flow,
    ) -> Result<(), CopyError>;

    /// Replaces the contents of the file `target` with those of `source`. For a
    /// destination in WSL the file is written in place: `progress(0)` comes
    /// before the first byte, and a greater number says that `target` has
    /// been written into.
    fn overwrite(
        &mut self,
        source: &Path,
        target: &Path,
        progress: &mut dyn FnMut(u64) -> Flow,
    ) -> Result<(), CopyError>;
}

/// Why a whole transfer was refused. Nothing has been written then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NothingToCopy,
    NotFullPath(PathBuf),
    /// A drive or a share as a source.
    WholeDrive(PathBuf),
    SourceGone(PathBuf),
    DestinationGone(PathBuf),
    IntoItself(PathBuf),
    AlreadyThere(PathBuf),
    /// Two items would get the same name at the destination.
    SameName(PathBuf),
    NameWindowsMisreads(PathBuf),
    /// A file would be copied where this folder is.
    FileWhereFolderIs(PathBuf),
    /// A folder would be copied where this file is.
    FolderWhereFileIs(PathBuf),
    /// Something would be written where this link or special file is.
    LinkInDestination(PathBuf),
    /// This file is one of the sources and would be overwritten by another.
    OverSource(PathBuf),
    TooMany,
    TooDeep(PathBuf),
    Unreadable(PathBuf, String),
    /// A file to send that cannot arrive under its name.
    Name(far::NameRefusal),
    /// A link, a pipe or a device as a file to send.
    LinkAsSource(PathBuf),
    /// A send through a session, which failed before anything arrived.
    Far(far::Fault),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NothingToCopy => write!(f, "there is nothing to copy"),
            Self::NotFullPath(path) => write!(f, "\"{}\" is not a full path", path.display()),
            Self::WholeDrive(path) => write!(
                f,
                "\"{}\" is a whole drive or share; copy the folders or files in it",
                path.display()
            ),
            Self::SourceGone(path) => write!(f, "\"{}\" no longer exists", path.display()),
            Self::DestinationGone(path) => write!(
                f,
                "the folder \"{}\" does not exist or cannot be reached from Windows \
                 (a Linux symbolic link cannot)",
                path.display()
            ),
            Self::IntoItself(path) => write!(
                f,
                "the folder \"{}\" cannot be copied into itself",
                path.display()
            ),
            Self::AlreadyThere(path) => write!(
                f,
                "\"{}\" is already in the destination folder",
                path.display()
            ),
            Self::SameName(path) => write!(
                f,
                "\"{}\" has the same name as another item being copied; one would \
                 replace the other",
                path.display()
            ),
            Self::NameWindowsMisreads(path) => write!(
                f,
                "\"{}\" has a name that Windows would read as another name",
                path.display()
            ),
            Self::FileWhereFolderIs(path) => write!(
                f,
                "\"{}\" is a folder, and a file of the same name would be copied there",
                path.display()
            ),
            Self::FolderWhereFileIs(path) => write!(
                f,
                "\"{}\" is a file, and a folder of the same name would be copied there",
                path.display()
            ),
            Self::LinkInDestination(path) => write!(
                f,
                "\"{}\" is a link or a special file, and nothing is written through it",
                path.display()
            ),
            Self::OverSource(path) => write!(
                f,
                "\"{}\" is one of the files being copied and would be overwritten",
                path.display()
            ),
            Self::TooMany => write!(f, "there are more than {MAX_ENTRIES} files and folders"),
            Self::TooDeep(path) => write!(
                f,
                "\"{}\" is more than {MAX_DEPTH} folders deep",
                path.display()
            ),
            Self::Unreadable(path, why) => {
                write!(f, "\"{}\" could not be read: {why}", path.display())
            }
            Self::Name(refusal) => write!(f, "{refusal}"),
            Self::LinkAsSource(path) => write!(
                f,
                "{} is a link or a special file, and only plain files are sent",
                Shown(path)
            ),
            Self::Far(fault) => write!(f, "{fault}"),
        }
    }
}

/// Something among the sources that is left out on purpose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ignored {
    Link,
    Special,
}

/// What a transfer did.
///
/// `failed` holds folders as well as files, and `copied` and `overwritten` only
/// files: the length of `failed` is not the number of files that were not
/// copied.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub folders_created: u64,
    /// New files.
    pub copied: u64,
    pub overwritten: u64,
    /// Existing files left as they were because the answer was not to
    /// overwrite them, and everything in `ignored`. A caller that cancels
    /// instead of giving that answer has only the latter.
    pub skipped: u64,
    /// Links and special files among the sources.
    pub ignored: Vec<(PathBuf, Ignored)>,
    /// The source, a file or a folder, and what went wrong.
    pub failed: Vec<(PathBuf, String)>,
    /// Files that the cancel kept from being copied, other than those in
    /// `failed`. Zero if it came before all sources had been looked at.
    pub cancelled_files: u64,
    /// Stopped before the end.
    pub cancelled: bool,
    pub refused: Option<Refusal>,
    /// Why a send through a session ended early or badly, when `refused`
    /// cannot say it because something arrived or may have.
    pub cut_short: Option<far::Fault>,
    /// The receiver of a send through a session never said that it had ended,
    /// so its terminal may be left without echo. Says nothing about the files.
    pub unconfirmed_end: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Planned {
        files: u64,
        bytes: u64,
        /// Files at the destination that would be overwritten.
        existing: Vec<PathBuf>,
    },
    /// Waiting for the answer whether to overwrite them.
    Asked,
    /// `Some`: this existing file is being written in place, so a cancel waits
    /// until it is complete. `None`: that file is done with.
    InPlace(Option<PathBuf>),
    Progress {
        files_done: u64,
        bytes_done: u64,
    },
    /// Always the last event.
    Finished(Report),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Planning,
    Asking,
    Copying,
    Finished,
}

/// The state of a transfer as its events have told it. Cheap to clone.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub phase: Phase,
    pub files: u64,
    pub bytes: u64,
    pub existing: Arc<[PathBuf]>,
    pub files_done: u64,
    pub bytes_done: u64,
    /// A cancel has been asked for.
    pub cancelling: bool,
    /// While `cancelling`: the file that is completed before the cancel takes
    /// effect.
    pub finishing: Option<Arc<Path>>,
    /// Present in [`Phase::Finished`].
    pub report: Option<Arc<Report>>,
}

/// Folds events into a [`Status`] and decides when the reader has to be woken:
/// at once for the question and the end, else at most once in
/// [`WAKE_INTERVAL`] and only for a change.
#[derive(Debug, Default)]
pub struct Feed {
    status: Status,
    woke: Option<Instant>,
    /// The existing file that is being written in place.
    in_place: Option<Arc<Path>>,
}

impl Feed {
    pub fn status(&self) -> &Status {
        &self.status
    }

    /// Takes note of an event. `true` if the reader is to be woken.
    pub fn apply(&mut self, event: Event, now: Instant) -> bool {
        let status = &mut self.status;
        let (changed, urgent) = match event {
            Event::Planned {
                files,
                bytes,
                existing,
            } => {
                status.files = files;
                status.bytes = bytes;
                // The question follows at once and wakes the reader then.
                let changed = existing.is_empty();
                status.existing = existing.into();
                status.phase = Phase::Copying;
                (changed, false)
            }
            Event::Asked => {
                status.phase = Phase::Asking;
                (true, true)
            }
            Event::InPlace(path) => {
                self.in_place = path.map(Arc::from);
                // Seen by the reader only while a cancel is waiting.
                let finishing = self.in_place.clone().filter(|_| status.cancelling);
                let changed = finishing != status.finishing;
                status.finishing = finishing;
                (changed, true)
            }
            Event::Progress {
                files_done,
                bytes_done,
            } => {
                let changed = (status.files_done, status.bytes_done) != (files_done, bytes_done);
                status.files_done = files_done;
                status.bytes_done = bytes_done;
                status.phase = Phase::Copying;
                (changed, false)
            }
            Event::Finished(report) => {
                status.report = Some(Arc::new(report));
                status.phase = Phase::Finished;
                (true, true)
            }
        };
        let due = self
            .woke
            .is_none_or(|woke| now.saturating_duration_since(woke) >= WAKE_INTERVAL);
        let wake = changed && (urgent || due);
        if wake {
            self.woke = Some(now);
        }
        wake
    }

    /// Takes note that a cancel has been asked for.
    pub fn cancel_requested(&mut self) {
        self.status.cancelling = true;
        self.status.finishing = self.in_place.clone();
    }

    /// Takes note that the question has been answered. `false` if none was open.
    pub fn answered(&mut self) -> bool {
        let open = self.status.phase == Phase::Asking;
        if open {
            self.status.phase = Phase::Copying;
        }
        open
    }
}

/// Carries out a request from start to end on the calling thread.
///
/// `answer` gives the reply to [`Event::Asked`], `true` to overwrite; a dropped
/// sender cancels. `cancel` is looked at between files and while one is copied.
/// The last event is always [`Event::Finished`], also if this function panics.
pub fn run(
    files: &mut dyn FileSystem,
    request: &Request,
    answer: &Receiver<bool>,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(Event),
) {
    let mut teller = Teller {
        report: Report::default(),
        destination: &request.destination,
        emit,
    };
    carry_out(
        files,
        request,
        answer,
        cancel,
        &mut *teller.emit,
        &mut teller.report,
    );
}

/// Holds the report while it is written and tells it when dropped, so that what
/// was done is known even if the work panics.
struct Teller<'a> {
    report: Report,
    destination: &'a Path,
    emit: &'a mut dyn FnMut(Event),
}

impl Drop for Teller<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            let why = "the copy stopped unexpectedly".to_owned();
            self.report.failed.push((self.destination.to_owned(), why));
        }
        (self.emit)(Event::Finished(std::mem::take(&mut self.report)));
    }
}

fn carry_out(
    files: &mut dyn FileSystem,
    request: &Request,
    answer: &Receiver<bool>,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(Event),
    report: &mut Report,
) {
    let mut plan = match plan(files, request, cancel) {
        Ok(plan) => plan,
        Err(NoPlan::Refused(refusal)) => {
            report.refused = Some(refusal);
            return;
        }
        Err(NoPlan::Cancelled) => {
            report.cancelled = true;
            return;
        }
    };
    report.ignored = std::mem::take(&mut plan.ignored);
    report.skipped = report.ignored.len() as u64;
    let asks = !plan.existing.is_empty();
    emit(Event::Planned {
        files: plan.files.len() as u64,
        bytes: plan.bytes,
        existing: std::mem::take(&mut plan.existing),
    });
    let overwrite = if asks {
        emit(Event::Asked);
        answer.recv().ok()
    } else {
        Some(false)
    };
    match overwrite {
        Some(overwrite) if !cancel.load(Ordering::SeqCst) => {
            execute(files, request, &plan, overwrite, cancel, emit, report);
        }
        _ => {
            report.cancelled = true;
            report.cancelled_files = plan.files.len() as u64;
        }
    }
}

fn execute(
    files: &mut dyn FileSystem,
    request: &Request,
    plan: &Plan,
    overwrite: bool,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(Event),
    report: &mut Report,
) {
    let cancelled = || cancel.load(Ordering::SeqCst);
    let destination = &request.destination;
    // How an existing file is overwritten there.
    let in_place = request.kind == DestinationKind::Wsl;
    let total = plan.files.len() as u64;

    // Folders that cannot be used, so that nothing is written below them.
    let mut broken = HashSet::new();
    for directory in &plan.directories {
        if cancelled() {
            report.cancelled = true;
            report.cancelled_files = total;
            return;
        }
        let parent_broken = directory
            .target
            .parent()
            .is_some_and(|parent| broken.contains(parent));
        if parent_broken {
            broken.insert(directory.target.clone());
            continue;
        }
        let made = plain_folders(files, &directory.target, destination)
            .and_then(|()| make_directory(files, directory));
        match made {
            Ok(created) => report.folders_created += u64::from(created),
            Err(why) => {
                report.failed.push((directory.source.clone(), why));
                broken.insert(directory.target.clone());
            }
        }
    }

    let mut bytes_before = 0;
    for (files_before, file) in (0..).zip(&plan.files) {
        if cancelled() {
            report.cancelled = true;
            report.cancelled_files = total - files_before;
            return;
        }
        let parent_broken = file
            .target
            .parent()
            .is_some_and(|parent| broken.contains(parent));
        if parent_broken {
            let why = "not copied, because its folder could not be used".to_owned();
            report.failed.push((file.source.clone(), why));
        } else if file.exists && !overwrite {
            report.skipped += 1;
        } else if let Err(why) = plain_folders(files, &file.target, destination) {
            report.failed.push((file.source.clone(), why));
        } else {
            let mut announced = false;
            let mut progress = |done: u64, replacing: bool| {
                let finishes = in_place && replacing;
                if finishes && !announced {
                    announced = true;
                    emit(Event::InPlace(Some(file.target.clone())));
                }
                emit(Event::Progress {
                    files_done: files_before,
                    bytes_done: bytes_before + done.min(file.bytes),
                });
                // A file that has been written into is finished first.
                if cancelled() && !(finishes && done > 0) {
                    Flow::Stop
                } else {
                    Flow::Continue
                }
            };
            let result = copy_file(files, file, &mut progress);
            if announced {
                emit(Event::InPlace(None));
            }
            match result {
                Ok(Copied::New) => report.copied += 1,
                Ok(Copied::Over) => report.overwritten += 1,
                Err(Failure::Why(why)) => report.failed.push((file.source.clone(), why)),
                Err(Failure::Stopped(why)) => {
                    report.cancelled = true;
                    report.cancelled_files = total - files_before;
                    if let Some(why) = why {
                        report.cancelled_files -= 1;
                        report.failed.push((file.source.clone(), why));
                    }
                    return;
                }
            }
        }
        bytes_before += file.bytes;
        emit(Event::Progress {
            files_done: files_before + 1,
            bytes_done: bytes_before,
        });
    }
}

/// Looks again at the folders between `destination` and `path`: they were seen
/// or made a while ago, and one may be a link by now.
fn plain_folders(files: &dyn FileSystem, path: &Path, destination: &Path) -> Result<(), String> {
    let folders = path.ancestors().skip(1);
    for folder in folders.take_while(|folder| *folder != destination) {
        match files.entry(folder) {
            Ok(entry) if entry.kind == EntryKind::Directory => {}
            Ok(_) => return Err(not_plain(folder)),
            Err(error) => return Err(unusable(folder, &error)),
        }
    }
    Ok(())
}

fn not_plain(folder: &Path) -> String {
    format!(
        "\"{}\" is not a plain folder, and nothing is written through it",
        folder.display()
    )
}

fn unusable(folder: &Path, error: &io::Error) -> String {
    format!(
        "the folder \"{}\" could not be used: {error}",
        folder.display()
    )
}

/// Makes sure that the target of `directory` is a plain folder. `true` if it
/// was created now.
fn make_directory(files: &mut dyn FileSystem, directory: &Directory) -> Result<bool, String> {
    let target = &directory.target;
    let mut created = false;
    let found = match files.entry(target) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            match files.create_directory(target) {
                Ok(()) => created = true,
                // Taken meanwhile: what took it is looked at below.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(format!(
                        "the folder \"{}\" could not be created: {error}",
                        target.display()
                    ));
                }
            }
            files.entry(target)
        }
        found => found,
    };
    match found {
        Ok(entry) if entry.kind == EntryKind::Directory => Ok(created),
        Ok(_) => Err(not_plain(target)),
        Err(error) => Err(unusable(target, &error)),
    }
}

enum Copied {
    New,
    Over,
}

enum Failure {
    Why(String),
    /// Cancelled; with a text if something was left behind.
    Stopped(Option<String>),
}

/// Copies one file. `progress` is also told whether it replaces a file.
fn copy_file(
    files: &mut dyn FileSystem,
    file: &File,
    progress: &mut dyn FnMut(u64, bool) -> Flow,
) -> Result<Copied, Failure> {
    let (source, target) = (&file.source, &file.target);
    match files.entry(source) {
        Ok(entry) if entry.kind == EntryKind::File => {}
        Ok(_) => return Err(Failure::Why("it is no longer a plain file".to_owned())),
        Err(error) => return Err(Failure::Why(format!("it could not be read: {error}"))),
    }
    // Only a file that was there at the question may be replaced.
    let replace = file.exists
        && match files.entry(target) {
            Ok(entry) if entry.kind == EntryKind::File => true,
            Ok(_) => {
                return Err(Failure::Why(format!(
                    "\"{}\" is no longer a plain file and was left as it is",
                    target.display()
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => {
                return Err(Failure::Why(format!(
                    "\"{}\" could not be looked at: {error}",
                    target.display()
                )));
            }
        };
    let result = if replace {
        files.overwrite(source, target, &mut |done| progress(done, true))
    } else {
        files.copy_new(source, target, &mut |done| progress(done, false))
    };
    match result {
        Ok(()) if replace => Ok(Copied::Over),
        Ok(()) => Ok(Copied::New),
        Err(CopyError::Stopped(Residue::Nothing)) => Err(Failure::Stopped(None)),
        Err(CopyError::Stopped(residue)) => Err(Failure::Stopped(Some(format!(
            "the copy was cancelled{}",
            left_behind(&residue, target)
        )))),
        Err(CopyError::Failed { error, residue }) => {
            let why = if error.kind() == io::ErrorKind::AlreadyExists && !replace {
                format!(
                    "a file \"{}\" appeared while copying and was left as it is",
                    target.display()
                )
            } else {
                format!("could not be copied to \"{}\": {error}", target.display())
            };
            Err(Failure::Why(why + &left_behind(&residue, target)))
        }
    }
}

fn left_behind(residue: &Residue, target: &Path) -> String {
    match residue {
        Residue::Nothing => String::new(),
        Residue::Partial => format!("; the file \"{}\" is incomplete", target.display()),
        Residue::Temporary(path) => format!(
            "; the temporary file \"{}\" could not be removed",
            path.display()
        ),
    }
}
