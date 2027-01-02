//! The settings file on Windows: reading it, and putting a new content in its
//! place.
//!
//! A file that is there is replaced with `ReplaceFileW`, which keeps its access
//! rights, attributes and alternate streams and gives the file as it was the
//! name of the backup. So the backup is not a copy: it has the same access
//! rights as before and is as hidden as before. A rename would give the file
//! the rights of its folder instead.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use t3k_core::claude_settings::MAX_BYTES;

use super::{WriteError, Written, without_verbatim};
use crate::cli::layout_files::Temporary;
use crate::platform::files;

/// Most names tried for a backup.
const BACKUP_TRIES: u32 = 100;

/// The content of the file at `path`, or `None` if nothing is there. At most
/// one byte more than is edited.
pub(super) fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let shown = path.display();
    let failed = |error: io::Error| format!("{shown}: cannot be read: {error}");
    match fs::metadata(path) {
        Ok(found) if found.is_dir() => return Err(format!("{shown}: is a folder, not a file")),
        Ok(found) if !found.is_file() => return Err(format!("{shown}: is not a file")),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failed(error)),
    }
    // One byte more than is edited, so that a larger file is told apart
    // without being held.
    let limit = u64::try_from(MAX_BYTES).map_or(u64::MAX, |max| max.saturating_add(1));
    let mut bytes = Vec::new();
    let file = File::open(path).map_err(failed)?;
    file.take(limit).read_to_end(&mut bytes).map_err(failed)?;
    Ok(Some(bytes))
}

/// The two points of a writing at which another program can come between.
pub(super) trait Steps {
    /// The new content is complete beside the file.
    fn written(&mut self) {}

    /// Puts `new` in the place of `target`, which becomes `backup`.
    fn replace(&mut self, target: &Path, new: &Path, backup: &Path) -> io::Result<()> {
        files::replace(target, new, backup)
    }
}

/// The steps as they are.
pub(super) struct Real;

impl Steps for Real {}

/// Puts `after` in the place of the content `before` of the file at `path`,
/// `None` for a file that is not there, and keeps the file as it was beside it
/// under a name that ends in `suffix` and `.bak`. Nothing is written if the
/// file is not as `before` says any more.
pub(super) fn write(
    path: &Path,
    before: Option<&[u8]>,
    after: &str,
    suffix: &str,
    steps: &mut impl Steps,
) -> Result<Written, WriteError> {
    let target = resolved(path)?;
    let shown = target.display();
    let failed =
        |error: io::Error| WriteError::Failed(format!("{shown}: cannot be written: {error}"));
    if before.is_none()
        && let Some(folder) = target.parent()
    {
        fs::create_dir_all(folder).map_err(|error| {
            WriteError::Failed(format!(
                "{}: the folder cannot be created: {error}",
                folder.display()
            ))
        })?;
    }
    // Goes with the value unless it gets the name of the file.
    let new = Temporary::write(&target, after.as_bytes()).map_err(failed)?;
    steps.written();

    let Some(before) = before else {
        // Never over a file that has appeared meanwhile.
        return match files::rename(new.path(), &target, false) {
            Ok(()) => Ok(Written::default()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Err(WriteError::Changed),
            Err(error) => Err(failed(error)),
        };
    };
    let backup = reserve(&target, suffix).map_err(WriteError::Failed)?;
    // The last look, with nothing but the replacing after it.
    let same = read(&target).map(|now| now.as_deref() == Some(before));
    if same != Ok(true) {
        discard(&backup);
        return Err(match same {
            Ok(_) => WriteError::Changed,
            Err(why) => WriteError::Failed(why),
        });
    }
    if let Err(error) = steps.replace(&target, new.path(), &backup) {
        return Err(WriteError::Failed(give_up(&target, &backup, &error)));
    }
    let displaced = matches!(read(&backup), Ok(Some(kept)) if kept != before);
    Ok(Written {
        backup: Some(backup.display().to_string()),
        displaced,
    })
}

/// The file that is written for `path`: what a link leads to, as a rename or a
/// replacing would take the place of the link itself.
fn resolved(path: &Path) -> Result<PathBuf, WriteError> {
    if !fs::symlink_metadata(path).is_ok_and(|found| found.is_symlink()) {
        return Ok(path.to_owned());
    }
    let target = fs::canonicalize(path).map_err(|e| {
        WriteError::Failed(format!(
            "{}: the file the link leads to is not reachable: {e}",
            path.display()
        ))
    })?;
    Ok(match target.to_str() {
        Some(text) => PathBuf::from(without_verbatim(text)),
        None => target,
    })
}

/// Makes an empty file beside `path`, named after it and `suffix`, so that the
/// name is this writing's: a file that is there is never written over.
fn reserve(path: &Path, suffix: &str) -> Result<PathBuf, String> {
    for number in 0..BACKUP_TRIES {
        let mut name = path.file_name().unwrap_or_default().to_owned();
        name.push(format!(".{suffix}"));
        if number > 0 {
            name.push(format!("-{number}"));
        }
        name.push(".bak");
        let backup = path.with_file_name(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)
        {
            Ok(_) => return Ok(backup),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(format!(
                    "{}: the backup cannot be written: {error}",
                    backup.display()
                ));
            }
        }
    }
    Err(format!(
        "{}: there are too many backups of this second",
        path.display()
    ))
}

/// Removes a name that [`reserve`] made and that got nothing to hold.
fn discard(backup: &Path) {
    // An empty file is all that could be left.
    let _ = fs::remove_file(backup);
}

/// What to say of a replacing that failed, after putting right what it left.
/// Windows may fail between its two renames, with the file that was there under
/// the name of the backup.
fn give_up(target: &Path, backup: &Path, error: &io::Error) -> String {
    let mut why = format!("{}: cannot be written: {error}", target.display());
    match fs::metadata(backup) {
        Ok(found) if found.len() == 0 => discard(backup),
        Ok(_) => {
            let gone = matches!(
                fs::symlink_metadata(target),
                Err(e) if e.kind() == io::ErrorKind::NotFound
            );
            if !(gone && files::rename(backup, target, false).is_ok()) {
                why.push_str(&format!("; what was there is in {}", backup.display()));
            }
        }
        // Nothing is there to say anything about.
        Err(_) => {}
    }
    why
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};

    use super::*;

    const HIDDEN: u32 = 0x2;

    /// A folder of its own under the build output, removed with the value.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(r"..\..\target\tmp")
                .join(format!("hooks-files-{name}-{}", std::process::id()));
            fs::create_dir_all(&folder).expect("a folder for the test");
            Self(folder)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0)
                .expect("the folder")
                .map(|entry| {
                    let name = entry.expect("an entry").file_name();
                    name.to_string_lossy().into_owned()
                })
                .collect();
            names.sort();
            names
        }

        /// The file `settings.json` with `content`.
        fn file(&self, content: &str) -> PathBuf {
            let file = self.0.join("settings.json");
            fs::write(&file, content).expect("a file");
            file
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// What stands for the replacing.
    type Replacing<'a> = Box<dyn FnMut(&Path, &Path, &Path) -> io::Result<()> + 'a>;

    /// Another program that does this when the new content is complete, or
    /// instead of the replacing.
    #[derive(Default)]
    struct Between<'a> {
        then: Option<Box<dyn FnMut() + 'a>>,
        replacing: Option<Replacing<'a>>,
    }

    impl Steps for Between<'_> {
        fn written(&mut self) {
            if let Some(then) = &mut self.then {
                then();
            }
        }

        fn replace(&mut self, target: &Path, new: &Path, backup: &Path) -> io::Result<()> {
            match &mut self.replacing {
                Some(replacing) => replacing(target, new, backup),
                None => files::replace(target, new, backup),
            }
        }
    }

    #[test]
    fn a_file_is_written_and_kept() {
        let scratch = Scratch::new("kept");
        let file = scratch.0.join("new folder").join("settings.json");
        let written = write(&file, None, "one", "t3k-x", &mut Real);
        assert_eq!(written, Ok(Written::default()));
        let written = write(&file, Some(b"one"), "two", "t3k-x", &mut Real).expect("written");
        let backup = file.with_file_name("settings.json.t3k-x.bak");
        assert_eq!(written.backup, Some(backup.display().to_string()));
        assert!(!written.displaced);
        assert_eq!(fs::read_to_string(&file).expect("read"), "two");
        assert_eq!(fs::read_to_string(&backup).expect("read"), "one");
        // An older backup of the same second stays.
        write(&file, Some(b"two"), "three", "t3k-x", &mut Real).expect("written");
        assert_eq!(fs::read_to_string(&backup).expect("read"), "one");
        let second = file.with_file_name("settings.json.t3k-x-1.bak");
        assert_eq!(fs::read_to_string(second).expect("read"), "two");
    }

    /// Regression: a file that appeared during the run was written over,
    /// without a backup.
    #[test]
    fn a_file_that_appears_meanwhile_is_not_written_over() {
        let scratch = Scratch::new("appears");
        let file = scratch.0.join("settings.json");
        let mut steps = Between {
            then: Some(Box::new(|| {
                scratch.file("theirs");
            })),
            ..Between::default()
        };
        let written = write(&file, None, "ours", "t3k-x", &mut steps);
        assert_eq!(written, Err(WriteError::Changed));
        drop(steps);
        assert_eq!(fs::read_to_string(&file).expect("read"), "theirs");
        assert_eq!(scratch.names(), ["settings.json"]);
    }

    /// Regression: what was written while the new content went to the disk was
    /// lost.
    #[test]
    fn a_file_that_changes_meanwhile_is_left_as_it_became() {
        let scratch = Scratch::new("changes");
        for change in [Some("theirs"), None] {
            let file = scratch.file("before");
            let mut steps = Between {
                then: Some(Box::new(|| match change {
                    Some(text) => {
                        scratch.file(text);
                    }
                    None => fs::remove_file(&file).expect("removed"),
                })),
                ..Between::default()
            };
            let written = write(&file, Some(b"before"), "ours", "t3k-x", &mut steps);
            assert_eq!(written, Err(WriteError::Changed), "{change:?}");
            drop(steps);
            assert_eq!(fs::read_to_string(&file).ok().as_deref(), change);
            let left: &[&str] = if change.is_some() {
                &["settings.json"]
            } else {
                &[]
            };
            assert_eq!(scratch.names(), left, "no backup and no temporary file");
        }
    }

    #[test]
    fn a_change_after_the_last_look_is_in_the_backup_and_said() {
        let scratch = Scratch::new("displaced");
        let file = scratch.file("before");
        let mut steps = Between {
            replacing: Some(Box::new(|target, new, backup| {
                fs::write(target, "theirs")?;
                files::replace(target, new, backup)
            })),
            ..Between::default()
        };
        let written = write(&file, Some(b"before"), "ours", "t3k-x", &mut steps).expect("written");
        assert!(written.displaced);
        assert_eq!(fs::read_to_string(&file).expect("read"), "ours");
        let backup = scratch.0.join("settings.json.t3k-x.bak");
        assert_eq!(fs::read_to_string(backup).expect("read"), "theirs");
    }

    #[test]
    fn a_replacing_that_fails_leaves_the_file_under_its_name() {
        let scratch = Scratch::new("fails");
        // Failing before anything happened, and between the two renames of
        // Windows.
        for renamed in [false, true] {
            let file = scratch.file("before");
            let mut steps = Between {
                replacing: Some(Box::new(|target, _, backup| {
                    if renamed {
                        fs::rename(target, backup)?;
                    }
                    Err(io::Error::other("no"))
                })),
                ..Between::default()
            };
            let written = write(&file, Some(b"before"), "ours", "t3k-x", &mut steps);
            let why = format!("{}: cannot be written: no", file.display());
            assert_eq!(written, Err(WriteError::Failed(why)), "{renamed}");
            assert_eq!(fs::read_to_string(&file).expect("read"), "before");
            assert_eq!(scratch.names(), ["settings.json"]);
        }
        // With something else under the name, the backup stays and is named.
        let file = scratch.file("before");
        let mut steps = Between {
            replacing: Some(Box::new(|target, _, backup| {
                fs::rename(target, backup)?;
                fs::write(target, "theirs")?;
                Err(io::Error::other("no"))
            })),
            ..Between::default()
        };
        let written = write(&file, Some(b"before"), "ours", "t3k-x", &mut steps);
        let backup = scratch.0.join("settings.json.t3k-x.bak");
        let why = format!(
            "{}: cannot be written: no; what was there is in {}",
            file.display(),
            backup.display()
        );
        assert_eq!(written, Err(WriteError::Failed(why)));
        assert_eq!(fs::read_to_string(backup).expect("read"), "before");
    }

    #[test]
    fn a_hidden_file_with_a_stream_stays_so_and_so_does_its_backup() {
        let scratch = Scratch::new("hidden");
        let file = scratch.0.join("settings.json");
        let stream = |file: &Path| PathBuf::from(format!("{}:extra", file.display()));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .attributes(HIDDEN)
            .open(&file)
            .and_then(|mut made| io::Write::write_all(&mut made, b"before"))
            .expect("a hidden file");
        fs::write(stream(&file), "kept beside").expect("a stream");
        let written = write(&file, Some(b"before"), "after", "t3k-x", &mut Real).expect("written");
        let backup = PathBuf::from(written.backup.expect("a backup"));
        for (path, content) in [(&file, "after"), (&backup, "before")] {
            let attributes = fs::metadata(path).expect("metadata").file_attributes();
            assert_eq!(attributes & HIDDEN, HIDDEN, "{}", path.display());
            assert_eq!(fs::read_to_string(path).expect("read"), content);
            assert_eq!(
                fs::read_to_string(stream(path)).expect("the stream"),
                "kept beside"
            );
        }
    }

    #[test]
    fn what_a_link_leads_to_is_written() {
        let scratch = Scratch::new("link");
        fs::create_dir_all(scratch.0.join("real")).expect("a folder");
        let real = scratch.0.join("real").join("real.json");
        fs::write(&real, "before").expect("a file");
        let link = scratch.0.join("settings.json");
        if let Err(error) = std::os::windows::fs::symlink_file(&real, &link) {
            eprintln!("SKIPPED: links cannot be made here: {error}");
            return;
        }
        let written = write(&link, Some(b"before"), "after", "t3k-x", &mut Real).expect("written");
        assert!(fs::symlink_metadata(&link).expect("the link").is_symlink());
        assert_eq!(fs::read_to_string(&real).expect("read"), "after");
        // Beside the file itself, which may be on another volume than the link.
        let backup = written.backup.expect("a backup");
        assert!(backup.ends_with(r"\real\real.json.t3k-x.bak"), "{backup}");
    }
}
