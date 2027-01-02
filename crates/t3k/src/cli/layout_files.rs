//! The layout files, as the client of `open` and `save-layout` reads and
//! writes them. The running instance never gets the path of one: it is given
//! the text of a file, and answers with the text to be written.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use t3k_core::jsonc;
use t3k_core::layout::{MAX_FILE_BYTES, MAX_PATH_CHARS};

use super::control::LayoutRef;
use crate::platform::files;

/// Numbers the temporary files of this process.
static NEXT_TEMPORARY: AtomicU32 = AtomicU32::new(0);
/// Names of temporary files tried before giving up.
const TEMPORARY_TRIES: u32 = 100;

/// The file that `layout` means. `data_dir` is the folder of the settings file,
/// which layouts given by name are kept beside; there is none when `%APPDATA%`
/// is not usable.
pub fn file_of(layout: &LayoutRef, data_dir: Option<&Path>) -> Result<PathBuf, String> {
    match (layout, data_dir) {
        (LayoutRef::File(path), _) => Ok(path.clone()),
        (LayoutRef::Name(_), Some(data_dir)) => Ok(layout.file(data_dir)),
        (LayoutRef::Name(name), None) => Err(format!(
            "%APPDATA% is not set to a full path, so there is no folder for the layout \
             '{name}'; give the path of a file"
        )),
    }
}

/// The text of the layout file at `path`. Whether it says a layout is for the
/// receiver to judge.
pub fn read(path: &Path) -> Result<String, String> {
    let shown = path.display();
    let failed = |error: io::Error| format!("{shown}: cannot be read: {error}");
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(format!("{shown}: there is no such layout file"));
        }
        // Windows says "access denied" for a folder, which misleads.
        Err(_) if path.is_dir() => return Err(format!("{shown}: is a folder, not a file")),
        Err(error) => return Err(failed(error)),
    };
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(format!("{shown}: is not a file"));
    }
    // One byte more than a layout may be, so that a larger file is told apart
    // without being held.
    let limit = u64::try_from(MAX_FILE_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes).map_err(failed)?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!(
            "{shown}: larger than {} KiB, the most a layout can be",
            MAX_FILE_BYTES / 1024
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| format!("{shown}: the text is not UTF-8; save the file as UTF-8"))
}

/// [`read`] for a file that the user writes, which may hold comments and
/// trailing commas. What is returned is plain JSON with every line and column
/// where it was in the file.
pub fn read_hand_written(path: &Path) -> Result<String, String> {
    jsonc::strip(&read(path)?).map_err(|error| format!("{}: {error}", path.display()))
}

/// What the receiver may call the layout of `path` in its messages.
pub fn title_of(path: &Path) -> Option<String> {
    path.file_name()?
        .to_str()
        .filter(|name| name.chars().count() <= MAX_PATH_CHARS && !name.contains(char::is_control))
        .map(str::to_owned)
}

/// Refuses a `path` that must not be written: a folder, or without `replace`
/// anything that is there.
pub fn check_writable(path: &Path, replace: bool) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => Err(format!("{}: is a folder, not a file", path.display())),
        Ok(_) if !replace => Err(taken(path)),
        // Anything else is for the writing to find.
        _ => Ok(()),
    }
}

fn taken(path: &Path) -> String {
    format!(
        "{}: is there already; --force writes over it",
        path.display()
    )
}

/// Writes `text` to `path` in one step: to a new file beside it, which is then
/// given its name. Without `replace` a file that is there stays as it is. With
/// `make_folder` the folder is created if it is missing.
pub fn write(path: &Path, text: &str, replace: bool, make_folder: bool) -> Result<(), String> {
    check_writable(path, replace)?;
    let failed = |error: io::Error| format!("{}: cannot be written: {error}", path.display());
    let folder = path
        .parent()
        .ok_or_else(|| format!("{}: is not a file name", path.display()))?;
    if make_folder {
        fs::create_dir_all(folder).map_err(|error| {
            format!(
                "{}: the folder cannot be created: {error}",
                folder.display()
            )
        })?;
    }
    let temporary = Temporary::write(path, text.as_bytes()).map_err(failed)?;
    files::rename(&temporary.0, path, replace).map_err(|error| {
        if !replace && error.kind() == io::ErrorKind::AlreadyExists {
            taken(path)
        } else {
            failed(error)
        }
    })
}

/// A file that goes when the value does, unless it was renamed before.
pub(crate) struct Temporary(PathBuf);

impl Temporary {
    /// Where it is.
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    /// Writes `content` to a new file beside `target`, under a name that
    /// nothing has.
    pub(crate) fn write(target: &Path, content: &[u8]) -> io::Result<Self> {
        let mut tries = 0;
        loop {
            let number = NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed);
            let mut name = target.file_name().unwrap_or_default().to_owned();
            name.push(format!(".{}-{number}.tmp", std::process::id()));
            let path = target.with_file_name(name);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    // From here on the file is ours and goes if this fails.
                    let temporary = Self(path);
                    file.write_all(content).and_then(|()| file.sync_all())?;
                    return Ok(temporary);
                }
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists && tries < TEMPORARY_TRIES =>
                {
                    tries += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        // After a rename there is nothing under this name any more.
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use t3k_core::layout;
    use t3k_core::settings::Settings;

    use super::*;

    /// A folder of its own under the build output, removed with the value.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join(r"..\..\target\tmp")
                .join(format!("layout-files-{name}-{}", std::process::id()));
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
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_name_is_a_file_beside_the_settings() {
        let data = Path::new(r"C:\data\app");
        let name = LayoutRef::Name("project-a".into());
        assert_eq!(
            file_of(&name, Some(data)),
            Ok(PathBuf::from(r"C:\data\app\layouts\project-a.json"))
        );
        assert!(file_of(&name, None).is_err_and(|why| why.contains("project-a")));
        let path = PathBuf::from(r"D:\work\project-a.json");
        let file = LayoutRef::File(path.clone());
        assert_eq!(file_of(&file, None), Ok(path));
    }

    #[test]
    fn a_file_is_read_as_far_as_a_layout_can_be_long() {
        let scratch = Scratch::new("read");
        let file = |name: &str, content: &[u8]| {
            let path = scratch.0.join(name);
            fs::write(&path, content).expect("a file");
            path
        };
        let refused = |path: &Path, word: &str| {
            let why = read(path).expect_err(word);
            assert!(why.contains(word), "{why}");
            assert!(why.contains(&path.display().to_string()), "{why}");
        };
        // The byte order mark goes along: the reader takes it.
        assert_eq!(
            read(&file("a.json", "\u{feff}{ż}".as_bytes())).as_deref(),
            Ok("\u{feff}{ż}")
        );
        let longest = file("longest.json", &vec![b' '; MAX_FILE_BYTES]);
        assert_eq!(read(&longest).map(|text| text.len()), Ok(MAX_FILE_BYTES));
        let large = file("large.json", &vec![b' '; MAX_FILE_BYTES + 1]);
        refused(&large, "larger than 256 KiB");
        refused(&file("latin.json", b"{\"a\":\"\xbf\"}"), "UTF-8");
        refused(&scratch.0.join("missing.json"), "no such layout file");
        refused(&scratch.0, "is a folder");
    }

    #[test]
    fn a_layout_written_by_hand_may_hold_comments() {
        let scratch = Scratch::new("comments");
        let path = scratch.0.join("work.json");
        let text = "// mine\n{\n  \"version\": 1, /* ż */\n  \"windows\": [\n    \
                    {\"tabs\": [{\"root\": {\"name\": \"// one\"}},]},\n  ],\n}\n";
        fs::write(&path, text).expect("a file");
        let settings = Settings::default();
        let plain = read_hand_written(&path).expect("read");
        assert_eq!(plain.len(), text.len());
        layout::parse(plain.as_bytes(), &settings).expect("a layout");
        // What is sent and what the program writes for itself stay plain JSON.
        assert_eq!(read(&path).as_deref(), Ok(text));
        layout::parse(text.as_bytes(), &settings).expect_err("comments");

        fs::write(&path, "{\n /* open").expect("a file");
        assert_eq!(
            read_hand_written(&path),
            Err(format!(
                "{}: line 2, column 2: a comment opened with /* is not closed",
                path.display()
            ))
        );
    }

    #[test]
    fn a_file_that_is_there_is_replaced_only_when_asked() {
        let scratch = Scratch::new("write");
        let path = scratch.0.join("project-a.json");
        write(&path, "first", false, false).expect("a new file");
        assert!(check_writable(&path, false).is_err_and(|why| why.contains("--force")));
        assert!(write(&path, "second", false, false).is_err_and(|why| why.contains("--force")));
        assert_eq!(fs::read_to_string(&path).expect("read"), "first");
        write(&path, "third", true, false).expect("written over");
        assert_eq!(fs::read_to_string(&path).expect("read"), "third");
        // Nothing but the file is left.
        assert_eq!(scratch.names(), ["project-a.json"]);
    }

    #[test]
    fn a_name_taken_between_the_look_and_the_writing_is_not_written_over() {
        let scratch = Scratch::new("race");
        let path = scratch.0.join("project-a.json");
        let temporary = Temporary::write(&path, b"ours").expect("written");
        fs::write(&path, "theirs").expect("another writer");
        let error = files::rename(&temporary.0, &path, false).expect_err("taken");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        drop(temporary);
        assert_eq!(fs::read_to_string(&path).expect("read"), "theirs");
        assert_eq!(scratch.names(), ["project-a.json"]);
    }

    #[test]
    fn the_folder_of_a_named_layout_is_created() {
        let scratch = Scratch::new("folder");
        let path = scratch.0.join("layouts").join("project-a.json");
        assert!(write(&path, "text", false, false).is_err());
        assert!(scratch.names().is_empty());
        write(&path, "text", false, true).expect("with its folder");
        assert_eq!(fs::read_to_string(&path).expect("read"), "text");
    }

    #[test]
    fn what_cannot_be_written_is_refused_and_nothing_is_left() {
        let scratch = Scratch::new("refused");
        // A file where the folder should be.
        let blocker = scratch.0.join("layouts");
        fs::write(&blocker, "a file").expect("a file");
        let why = write(&blocker.join("a.json"), "text", false, true).expect_err("no folder");
        assert!(why.contains("cannot be created"), "{why}");
        // A folder where the file should be.
        let folder = scratch.0.join("folder.json");
        fs::create_dir(&folder).expect("a folder");
        for replace in [false, true] {
            let why = write(&folder, "text", replace, false).expect_err("a folder");
            assert!(why.contains("is a folder"), "{why}");
        }
        // A file that may not be changed.
        let fixed = scratch.0.join("fixed.json");
        fs::write(&fixed, "kept").expect("a file");
        let mut permissions = fs::metadata(&fixed).expect("metadata").permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&fixed, permissions.clone()).expect("read only");
        let why = write(&fixed, "text", true, false).expect_err("read only");
        assert!(why.contains("cannot be written"), "{why}");
        assert_eq!(fs::read_to_string(&fixed).expect("read"), "kept");
        assert_eq!(scratch.names(), ["fixed.json", "folder.json", "layouts"]);
        // So that the folder of the test can be removed.
        #[expect(
            clippy::permissions_set_readonly_false,
            reason = "on Windows this only clears the read-only attribute"
        )]
        permissions.set_readonly(false);
        fs::set_permissions(&fixed, permissions).expect("writable again");
    }
}
