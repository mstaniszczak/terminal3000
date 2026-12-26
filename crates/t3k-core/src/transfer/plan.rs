//! The look at everything before anything is written.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};

use super::{
    DestinationKind, EntryKind, FileSystem, Ignored, MAX_DEPTH, MAX_ENTRIES, Refusal, Request,
};
use crate::directory::is_device;

/// A folder to create or to merge into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directory {
    pub source: PathBuf,
    pub target: PathBuf,
    pub exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub source: PathBuf,
    pub target: PathBuf,
    pub bytes: u64,
    /// Whether `target` was there, and so is overwritten only after a yes.
    pub exists: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Every folder stands after the one it is in.
    pub directories: Vec<Directory>,
    pub files: Vec<File>,
    /// The files that would be overwritten.
    pub existing: Vec<PathBuf>,
    pub ignored: Vec<(PathBuf, Ignored)>,
    pub bytes: u64,
}

/// Why there is no plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoPlan {
    Refused(Refusal),
    Cancelled,
}

impl From<Refusal> for NoPlan {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

/// Whether the path is in the files of a WSL distribution.
pub fn is_wsl(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(Component::Prefix(prefix)) if matches!(
            prefix.kind(),
            Prefix::UNC(server, _) | Prefix::VerbatimUNC(server, _)
                if server.eq_ignore_ascii_case("wsl.localhost")
                    || server.eq_ignore_ascii_case("wsl$")
        )
    )
}

/// A name as NTFS compares it: by the upper case of single characters.
fn folded(name: &str) -> String {
    name.chars()
        .map(|c| {
            let mut upper = c.to_uppercase();
            match (upper.next(), upper.next()) {
                (Some(upper), None) => upper,
                _ => c,
            }
        })
        .collect()
}

/// What two spellings of one path have in common: the folded names without the
/// `\\?\` prefix and spare separators.
fn key(path: &Path) -> String {
    let text = folded(&path.to_string_lossy()).replace('/', "\\");
    let (network, rest) = if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        (true, rest)
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        (false, rest)
    } else {
        (text.starts_with(r"\\"), text.as_str())
    };
    let mut key = String::new();
    for (index, name) in rest.split('\\').filter(|name| !name.is_empty()).enumerate() {
        if index == 0 {
            key.push_str(match name {
                "WSL$" if network => "WSL.LOCALHOST",
                name => name,
            });
        } else {
            key.push('\\');
            key.push_str(name);
        }
    }
    key
}

/// Whether the path with the key `inner` is `outer` or below it.
fn within(inner: &str, outer: &str) -> bool {
    inner
        .strip_prefix(outer)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
}

/// Whether Windows would make another name, or a device, of this one.
fn misread(name: &str) -> bool {
    name.ends_with(['.', ' '])
        || is_device(name)
        || name.contains(['*', '?', '"', '<', '>', '|'])
        || name.chars().any(|c| c < ' ')
}

/// `folder` with `name` in it. `None` if that would be a path anywhere else: a
/// name with a colon or a separator is read as a path of its own, `C:x` even
/// as one that replaces the folder.
fn child(folder: &Path, name: &OsStr) -> Option<PathBuf> {
    let text = name.to_string_lossy();
    if text.is_empty() || text == "." || text == ".." || text.contains(['\\', '/', ':']) {
        return None;
    }
    let path = folder.join(name);
    (path.parent() == Some(folder) && path.file_name() == Some(name)).then_some(path)
}

/// Looks at the sources and at what they would meet in the destination. Writes
/// nothing.
pub fn plan(
    files: &dyn FileSystem,
    request: &Request,
    cancel: &AtomicBool,
) -> Result<Plan, NoPlan> {
    if request.sources.is_empty() {
        return Err(Refusal::NothingToCopy.into());
    }
    let destination = &request.destination;
    if !destination.is_absolute() {
        return Err(Refusal::NotFullPath(destination.clone()).into());
    }
    match files.is_directory(destination) {
        Ok(true) => {}
        _ => return Err(Refusal::DestinationGone(destination.clone()).into()),
    }
    let mut walk = Walk {
        files,
        kind: request.kind,
        cancel,
        entries: 0,
        pending: request.sources.len(),
        names: HashSet::new(),
        source_keys: HashSet::new(),
        existing_keys: Vec::new(),
        plan: Plan::default(),
    };
    if walk.pending > MAX_ENTRIES {
        return Err(Refusal::TooMany.into());
    }
    let destination_key = walk.canonical_key(destination);
    for source in &request.sources {
        walk.source(source, destination, &destination_key)?;
    }
    for (key, target) in walk.existing_keys {
        if walk.source_keys.contains(&key) {
            return Err(Refusal::OverSource(target).into());
        }
    }
    Ok(walk.plan)
}

/// One item on the way down.
struct Item {
    source: PathBuf,
    /// Its key, with links above it resolved.
    source_key: String,
    target: PathBuf,
    target_key: String,
    /// Whether the folder around the target exists, so that the target may.
    parent_exists: bool,
    depth: usize,
}

struct Walk<'a> {
    files: &'a dyn FileSystem,
    kind: DestinationKind,
    cancel: &'a AtomicBool,
    entries: usize,
    /// Names held in memory that have not been looked at yet.
    pending: usize,
    /// The names the sources get in the destination itself.
    names: HashSet<String>,
    source_keys: HashSet<String>,
    existing_keys: Vec<(String, PathBuf)>,
    plan: Plan,
}

impl Walk<'_> {
    fn canonical_key(&self, path: &Path) -> String {
        // Not every file system can name the final path.
        match self.files.canonical(path) {
            Ok(canonical) => key(&canonical),
            Err(_) => key(path),
        }
    }

    /// A name as the destination tells names apart.
    fn name_key(&self, name: &OsStr) -> String {
        let name = name.to_string_lossy();
        match self.kind {
            DestinationKind::Windows => folded(&name),
            DestinationKind::Wsl => name.into_owned(),
        }
    }

    /// One of the items of the request.
    fn source(
        &mut self,
        source: &Path,
        destination: &Path,
        destination_key: &str,
    ) -> Result<(), NoPlan> {
        self.pending -= 1;
        if !source.is_absolute() {
            return Err(Refusal::NotFullPath(source.to_owned()).into());
        }
        let Some(name) = source.file_name() else {
            // `..` is another folder than the text names.
            let refusal = match source.components().next_back() {
                Some(Component::ParentDir) => Refusal::NameWindowsMisreads,
                _ => Refusal::WholeDrive,
            };
            return Err(refusal(source.to_owned()).into());
        };
        // Before anything is made of the name.
        let Some(target) = child(destination, name) else {
            return Err(Refusal::NameWindowsMisreads(source.to_owned()).into());
        };
        let entry = match self.files.entry(source) {
            Ok(entry) => entry,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(Refusal::SourceGone(source.to_owned()).into());
            }
            Err(error) => return Err(unreadable(source, &error)),
        };
        if !self.names.insert(self.name_key(name)) {
            return Err(Refusal::SameName(source.to_owned()).into());
        }
        // A link is not resolved, and so not compared with anything.
        let source_key = match entry.kind {
            EntryKind::File | EntryKind::Directory => {
                let source_key = self.canonical_key(source);
                if entry.kind == EntryKind::Directory && within(destination_key, &source_key) {
                    return Err(Refusal::IntoItself(source.to_owned()).into());
                }
                let parent = source_key.rsplit_once('\\').map(|(parent, _)| parent);
                if parent == Some(destination_key) {
                    return Err(Refusal::AlreadyThere(source.to_owned()).into());
                }
                source_key
            }
            EntryKind::Link | EntryKind::Special => String::new(),
        };
        let item = Item {
            source: source.to_owned(),
            source_key,
            target,
            target_key: format!("{destination_key}\\{}", folded(&name.to_string_lossy())),
            parent_exists: true,
            depth: 1,
        };
        self.item(item, entry.kind, entry.len)
    }

    fn item(&mut self, item: Item, kind: EntryKind, len: u64) -> Result<(), NoPlan> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(NoPlan::Cancelled);
        }
        self.entries += 1;
        if self.entries > MAX_ENTRIES {
            return Err(Refusal::TooMany.into());
        }
        if item.depth > MAX_DEPTH {
            return Err(Refusal::TooDeep(item.source).into());
        }
        match kind {
            EntryKind::Link => self.plan.ignored.push((item.source, Ignored::Link)),
            EntryKind::Special => self.plan.ignored.push((item.source, Ignored::Special)),
            EntryKind::File | EntryKind::Directory => {
                let name = item.source.file_name().unwrap_or_default();
                if self.kind == DestinationKind::Windows && misread(&name.to_string_lossy()) {
                    return Err(Refusal::NameWindowsMisreads(item.source).into());
                }
                let found = self.found(&item)?;
                if kind == EntryKind::File {
                    self.file(item, len, found)?;
                } else {
                    self.directory(item, found)?;
                }
            }
        }
        Ok(())
    }

    /// What is at the target of `item` now.
    fn found(&self, item: &Item) -> Result<Option<EntryKind>, NoPlan> {
        if !item.parent_exists {
            return Ok(None);
        }
        let target = &item.target;
        let found = match self.files.entry(target) {
            Ok(entry) => entry.kind,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(unreadable(target, &error)),
        };
        if matches!(found, EntryKind::Link | EntryKind::Special) {
            return Err(Refusal::LinkInDestination(target.clone()).into());
        }
        // A short name such as `PROGRA~1` finds a file of another name.
        if self.kind == DestinationKind::Windows
            && let Ok(canonical) = self.files.canonical(target)
            && let (Some(real), Some(asked)) = (canonical.file_name(), target.file_name())
            && folded(&real.to_string_lossy()) != folded(&asked.to_string_lossy())
        {
            return Err(Refusal::NameWindowsMisreads(item.source.clone()).into());
        }
        Ok(Some(found))
    }

    fn file(&mut self, item: Item, bytes: u64, found: Option<EntryKind>) -> Result<(), NoPlan> {
        if found == Some(EntryKind::Directory) {
            return Err(Refusal::FileWhereFolderIs(item.target).into());
        }
        let exists = found.is_some();
        if exists {
            self.plan.existing.push(item.target.clone());
            self.existing_keys
                .push((item.target_key, item.target.clone()));
        }
        self.source_keys.insert(item.source_key);
        self.plan.bytes = self.plan.bytes.saturating_add(bytes);
        self.plan.files.push(super::File {
            source: item.source,
            target: item.target,
            bytes,
            exists,
        });
        Ok(())
    }

    fn directory(&mut self, item: Item, found: Option<EntryKind>) -> Result<(), NoPlan> {
        if found == Some(EntryKind::File) {
            return Err(Refusal::FolderWhereFileIs(item.target).into());
        }
        let exists = found.is_some();
        self.plan.directories.push(super::Directory {
            source: item.source.clone(),
            target: item.target.clone(),
            exists,
        });
        // One more than there is room for shows that there are too many. The
        // names still waiting in the folders above take room as well.
        let room = MAX_ENTRIES.saturating_sub(self.entries + self.pending);
        let mut names = self
            .files
            .list(&item.source, room + 1)
            .map_err(|error| unreadable(&item.source, &error))?;
        if names.len() > room {
            return Err(Refusal::TooMany.into());
        }
        names.sort_by(|left, right| left.0.cmp(&right.0));
        self.pending += names.len();
        let mut taken = HashSet::with_capacity(names.len());
        for (name, entry) in names {
            self.pending -= 1;
            let (Some(source), Some(target)) =
                (child(&item.source, &name), child(&item.target, &name))
            else {
                let mut shown = item.source.clone().into_os_string();
                shown.push("\\");
                shown.push(&name);
                return Err(Refusal::NameWindowsMisreads(shown.into()).into());
            };
            if !taken.insert(self.name_key(&name)) {
                return Err(Refusal::SameName(source).into());
            }
            let folded = folded(&name.to_string_lossy());
            let child = Item {
                source,
                source_key: format!("{}\\{folded}", item.source_key),
                target,
                target_key: format!("{}\\{folded}", item.target_key),
                parent_exists: exists,
                depth: item.depth + 1,
            };
            self.item(child, entry.kind, entry.len)?;
        }
        Ok(())
    }
}

fn unreadable(path: &Path, error: &io::Error) -> NoPlan {
    Refusal::Unreadable(path.to_owned(), error.to_string()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_of_one_path_have_one_key() {
        let same = [
            (r"C:\a\b", r"c:\A\B\"),
            (r"C:\a\b", r"\\?\C:\a\b"),
            (r"C:\a\b", "C:/a//b"),
            (r"\\wsl.localhost\U\x", r"\\?\UNC\wsl$\u\x"),
            (r"\\server\share\x", r"\\?\UNC\server\share\x"),
            (r"C:\zażółć", r"C:\ZAŻÓŁĆ"),
        ];
        for (left, right) in same {
            assert_eq!(
                key(Path::new(left)),
                key(Path::new(right)),
                "{left} {right}"
            );
        }
        assert!(within(r"C:\A\B", r"C:\A"));
        assert!(within(r"C:\A", r"C:\A"));
        assert!(within(r"C:\A", "C:"));
        assert!(!within(r"C:\AB", r"C:\A"));
        assert!(!within(r"C:\A", r"C:\A\B"));
    }

    #[test]
    fn a_name_cannot_lead_out_of_its_folder() {
        let folder = Path::new(r"C:\d");
        for name in [
            "C:x", "c:", "a:b", "..", ".", "", r"a\b", "a/b", r"\x", "/x",
        ] {
            assert_eq!(child(folder, OsStr::new(name)), None, "{name:?}");
        }
        for folder in [r"C:\", r"C:\d\", r"\\wsl.localhost\U", r"\\server\share\x"] {
            let made = child(Path::new(folder), OsStr::new("a."));
            assert_eq!(made, Some(Path::new(folder).join("a.")), "{folder}");
        }
    }

    #[test]
    fn wsl_paths_are_told_apart() {
        for path in [
            r"\\wsl.localhost\Ubuntu\tmp",
            r"\\WSL$\Ubuntu",
            r"\\?\UNC\wsl.localhost\Ubuntu\x",
        ] {
            assert!(is_wsl(Path::new(path)), "{path}");
        }
        for path in [r"C:\wsl.localhost", r"\\server\share", "wsl$"] {
            assert!(!is_wsl(Path::new(path)), "{path}");
        }
        assert_eq!(
            DestinationKind::of(Path::new(r"D:\work")),
            DestinationKind::Windows
        );
    }
}
