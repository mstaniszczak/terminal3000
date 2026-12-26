use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::mpsc;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Folder,
    File(Vec<u8>),
    Link,
    Special,
}

#[derive(Default)]
struct State {
    nodes: BTreeMap<String, Node>,
    /// Paths whose final name differs from the one asked for.
    aliases: HashMap<String, PathBuf>,
    /// Copying to these targets or creating these folders fails.
    failures: HashMap<String, Residue>,
    /// What a stopped overwrite leaves.
    partial_overwrites: bool,
    /// Copying to this target panics.
    panics: Option<String>,
    /// What `list` was asked for, folder by folder.
    limits: Vec<usize>,
    /// Names listed in a folder besides those of its nodes.
    odd: HashMap<String, Vec<String>>,
    /// Every write, in order.
    writes: Vec<String>,
}

/// A file system in memory that, like NTFS, finds a name in any case.
#[derive(Clone, Default)]
struct Fake(Rc<RefCell<State>>);

impl Fake {
    /// The root of the sources, `C:\s`, and the destination, `C:\d`.
    fn new() -> Self {
        let fake = Self::default();
        fake.folder(r"C:\s");
        fake.folder(r"C:\d");
        fake
    }

    fn set(&self, path: &str, node: Node) -> &Self {
        self.0.borrow_mut().nodes.insert(path.to_owned(), node);
        self
    }

    fn folder(&self, path: &str) -> &Self {
        self.set(path, Node::Folder)
    }

    fn file(&self, path: &str, text: &str) -> &Self {
        self.set(path, Node::File(text.as_bytes().to_vec()))
    }

    fn name_of(&self, path: &Path) -> Option<String> {
        let text = path.to_str()?.trim_end_matches('\\');
        let state = self.0.borrow();
        if state.nodes.contains_key(text) {
            return Some(text.to_owned());
        }
        let lower = text.to_lowercase();
        state
            .nodes
            .keys()
            .find(|name| name.to_lowercase() == lower)
            .cloned()
    }

    fn node(&self, path: &str) -> Option<Node> {
        let name = self.name_of(Path::new(path))?;
        self.0.borrow().nodes.get(&name).cloned()
    }

    fn text(&self, path: &str) -> Option<String> {
        match self.node(path)? {
            Node::File(data) => String::from_utf8(data).ok(),
            _ => None,
        }
    }

    fn writes(&self) -> Vec<String> {
        self.0.borrow().writes.clone()
    }

    fn write(
        &mut self,
        source: &Path,
        target: &Path,
        over: bool,
        progress: &mut dyn FnMut(u64) -> Flow,
    ) -> Result<(), CopyError> {
        let Some(Node::File(data)) = source.to_str().and_then(|path| self.node(path)) else {
            return Err(CopyError::Failed {
                error: io::ErrorKind::NotFound.into(),
                residue: Residue::Nothing,
            });
        };
        let taken = self.name_of(target);
        if !over && taken.is_some() {
            return Err(CopyError::Failed {
                error: io::ErrorKind::AlreadyExists.into(),
                residue: Residue::Nothing,
            });
        }
        let target = target.to_str().expect("a test path");
        let panics = self.0.borrow().panics.as_deref() == Some(target);
        assert!(!panics, "the fake panics here");
        let failure = self.0.borrow().failures.get(target).cloned();
        if let Some(residue) = failure {
            return Err(CopyError::Failed {
                error: io::Error::other("disk full"),
                residue,
            });
        }
        // Once before the first byte, then after every part.
        let mut done = 0;
        for chunk in std::iter::once(&[][..]).chain(data.chunks(4)) {
            done += chunk.len() as u64;
            if progress(done) == Flow::Stop {
                let partial = over && done > 0 && self.0.borrow().partial_overwrites;
                return Err(CopyError::Stopped(if partial {
                    Residue::Partial
                } else {
                    Residue::Nothing
                }));
            }
        }
        let name = taken.unwrap_or_else(|| target.to_owned());
        let mut state = self.0.borrow_mut();
        state.writes.push(name.clone());
        state.nodes.insert(name, Node::File(data));
        Ok(())
    }
}

impl FileSystem for Fake {
    fn entry(&self, path: &Path) -> io::Result<Entry> {
        let name = self.name_of(path).ok_or(io::ErrorKind::NotFound)?;
        let (kind, len) = match &self.0.borrow().nodes[&name] {
            Node::Folder => (EntryKind::Directory, 0),
            Node::File(data) => (EntryKind::File, data.len() as u64),
            Node::Link => (EntryKind::Link, 0),
            Node::Special => (EntryKind::Special, 0),
        };
        Ok(Entry { kind, len })
    }

    fn is_directory(&self, path: &Path) -> io::Result<bool> {
        Ok(self.entry(path)?.kind == EntryKind::Directory)
    }

    fn list(&self, path: &Path, limit: usize) -> io::Result<Vec<(OsString, Entry)>> {
        let folder = self.name_of(path).ok_or(io::ErrorKind::NotFound)?;
        let prefix = format!("{folder}\\");
        self.0.borrow_mut().limits.push(limit);
        let odd = self.0.borrow().odd.get(&folder).cloned();
        let names: Vec<String> = self
            .0
            .borrow()
            .nodes
            .range(prefix.clone()..)
            .map(|(name, _)| name)
            .take_while(|name| name.starts_with(&prefix))
            .filter(|name| !name[prefix.len()..].contains('\\'))
            .take(limit)
            .cloned()
            .collect();
        let odd = odd.into_iter().flatten().map(|name| {
            let entry = Entry {
                kind: EntryKind::File,
                len: 0,
            };
            Ok((OsString::from(name), entry))
        });
        names
            .into_iter()
            .map(|name| {
                let entry = self.entry(Path::new(&name))?;
                Ok((OsString::from(&name[prefix.len()..]), entry))
            })
            .chain(odd)
            .collect()
    }

    fn canonical(&self, path: &Path) -> io::Result<PathBuf> {
        let name = self.name_of(path).ok_or(io::ErrorKind::NotFound)?;
        let alias = self.0.borrow().aliases.get(&name).cloned();
        Ok(alias.unwrap_or_else(|| PathBuf::from(name)))
    }

    fn create_directory(&mut self, path: &Path) -> io::Result<()> {
        if self.name_of(path).is_some() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let path = path.to_str().expect("a test path");
        if self.0.borrow().failures.contains_key(path) {
            return Err(io::Error::other("access denied"));
        }
        self.0.borrow_mut().writes.push(path.to_owned());
        self.folder(path);
        Ok(())
    }

    fn copy_new(
        &mut self,
        source: &Path,
        target: &Path,
        progress: &mut dyn FnMut(u64) -> Flow,
    ) -> Result<(), CopyError> {
        self.write(source, target, false, progress)
    }

    fn overwrite(
        &mut self,
        source: &Path,
        target: &Path,
        progress: &mut dyn FnMut(u64) -> Flow,
    ) -> Result<(), CopyError> {
        self.write(source, target, true, progress)
    }
}

fn request(sources: &[&str]) -> Request {
    Request {
        sources: sources.iter().map(PathBuf::from).collect(),
        destination: PathBuf::from(r"C:\d"),
        kind: DestinationKind::Windows,
    }
}

struct Ran {
    events: Vec<Event>,
    report: Report,
}

/// Runs a transfer, giving `answer` (or none) to the question. `at` sees every
/// event as it happens and may cancel.
fn run_with(
    fake: &Fake,
    request: &Request,
    answer: Option<bool>,
    at: &mut dyn FnMut(&Event, &AtomicBool),
) -> Ran {
    let (sender, receiver) = mpsc::channel();
    if let Some(answer) = answer {
        sender.send(answer).expect("the receiver is here");
    }
    drop(sender);
    let cancel = AtomicBool::new(false);
    let mut events = Vec::new();
    let mut files = fake.clone();
    run(&mut files, request, &receiver, &cancel, &mut |event| {
        at(&event, &cancel);
        events.push(event);
    });
    let Some(Event::Finished(report)) = events.last().cloned() else {
        panic!("no end: {events:?}");
    };
    Ran { events, report }
}

fn ran(fake: &Fake, sources: &[&str], answer: Option<bool>) -> Ran {
    run_with(fake, &request(sources), answer, &mut |_, _| {})
}

fn refused(fake: &Fake, sources: &[&str]) -> Refusal {
    let ran = ran(fake, sources, Some(true));
    assert_eq!(fake.writes(), Vec::<String>::new(), "{sources:?}");
    assert_eq!(ran.events.len(), 1, "{sources:?}");
    ran.report.refused.expect("a refusal")
}

fn path(text: &str) -> PathBuf {
    PathBuf::from(text)
}

/// A folder `C:\s\project-a` with files that are new and files that exist.
fn tree() -> Fake {
    let fake = Fake::new();
    fake.folder(r"C:\s\project-a")
        .folder(r"C:\s\project-a\empty")
        .folder(r"C:\s\project-a\src")
        .file(r"C:\s\project-a\src\main", "new main")
        .file(r"C:\s\project-a\src\zażółć 😀", "")
        .file(r"C:\s\notes", "new notes")
        .folder(r"C:\d\project-a")
        .folder(r"C:\d\project-a\src")
        .file(r"C:\d\project-a\src\Main", "old main")
        .file(r"C:\d\project-a\kept", "kept");
    fake
}

const TREE: [&str; 2] = [r"C:\s\project-a", r"C:\s\notes"];

#[test]
fn folders_are_merged_and_counted() {
    let fake = tree();
    let ran = ran(&fake, &TREE, Some(true));
    assert_eq!(
        ran.events[0],
        Event::Planned {
            files: 3,
            bytes: 17,
            existing: vec![path(r"C:\d\project-a\src\main")],
        }
    );
    assert_eq!(ran.events[1], Event::Asked);
    assert_eq!(
        ran.events[ran.events.len() - 2],
        Event::Progress {
            files_done: 3,
            bytes_done: 17
        }
    );
    let expected = Report {
        folders_created: 1,
        copied: 2,
        overwritten: 1,
        ..Report::default()
    };
    assert_eq!(ran.report, expected);
    assert_eq!(
        fake.text(r"C:\d\project-a\src\main").as_deref(),
        Some("new main")
    );
    assert_eq!(fake.text(r"C:\d\project-a\kept").as_deref(), Some("kept"));
    assert_eq!(fake.node(r"C:\d\project-a\empty"), Some(Node::Folder));
    assert_eq!(fake.text(r"C:\d\notes").as_deref(), Some("new notes"));
}

#[test]
fn after_no_the_existing_file_stays() {
    let fake = tree();
    let ran = ran(&fake, &TREE, Some(false));
    assert_eq!(
        (
            ran.report.copied,
            ran.report.overwritten,
            ran.report.skipped
        ),
        (2, 0, 1)
    );
    assert!(!ran.report.cancelled);
    assert_eq!(
        fake.text(r"C:\d\project-a\src\main").as_deref(),
        Some("old main")
    );
}

#[test]
fn without_an_answer_nothing_is_written() {
    let fake = tree();
    let ran = ran(&fake, &TREE, None);
    assert!(ran.report.cancelled);
    assert_eq!(fake.writes(), Vec::<String>::new());
}

#[test]
fn nothing_is_asked_when_nothing_exists() {
    let fake = Fake::new();
    fake.file(r"C:\s\notes", "n");
    let ran = ran(&fake, &[r"C:\s\notes"], None);
    assert!(!ran.events.contains(&Event::Asked));
    assert_eq!(ran.report.copied, 1);
}

#[test]
fn refusals() {
    let fake = tree();
    let cases: &[(&[&str], Refusal)] = &[
        (&[], Refusal::NothingToCopy),
        (&["notes"], Refusal::NotFullPath(path("notes"))),
        (&[r"C:\"], Refusal::WholeDrive(path(r"C:\"))),
        (&[r"C:\s\gone"], Refusal::SourceGone(path(r"C:\s\gone"))),
        (
            &[r"C:\s\notes", r"C:\s\NOTES"],
            Refusal::SameName(path(r"C:\s\NOTES")),
        ),
        (
            &[r"C:\d\project-a"],
            Refusal::AlreadyThere(path(r"C:\d\project-a")),
        ),
    ];
    for (sources, refusal) in cases {
        assert_eq!(&refused(&fake, sources), refusal, "{sources:?}");
    }
}

#[test]
fn a_folder_is_not_copied_into_itself() {
    let fake = tree();
    for destination in [r"C:\s\project-a", r"c:\S\PROJECT-A\src\"] {
        let mut request = request(&[r"C:\s\project-a"]);
        request.destination = path(destination);
        let ran = run_with(&fake, &request, Some(true), &mut |_, _| {});
        assert_eq!(
            ran.report.refused,
            Some(Refusal::IntoItself(path(r"C:\s\project-a"))),
            "{destination}"
        );
    }
    // The same through a second spelling of the destination.
    fake.0
        .borrow_mut()
        .aliases
        .insert(r"C:\d".to_owned(), path(r"\\?\C:\s\project-a\src"));
    assert_eq!(
        refused(&fake, &[r"C:\s\project-a"]),
        Refusal::IntoItself(path(r"C:\s\project-a"))
    );
}

#[test]
fn a_file_and_a_folder_of_one_name_refuse_everything() {
    let fake = tree();
    fake.folder(r"C:\d\notes");
    assert_eq!(
        refused(&fake, &TREE),
        Refusal::FileWhereFolderIs(path(r"C:\d\notes"))
    );
    let fake = tree();
    fake.file(r"C:\d\project-a\empty", "x");
    assert_eq!(
        refused(&fake, &TREE),
        Refusal::FolderWhereFileIs(path(r"C:\d\project-a\empty"))
    );
}

#[test]
fn nothing_is_written_through_a_link_in_the_destination() {
    for (target, node) in [
        (r"C:\d\project-a\src", Node::Link),
        (r"C:\d\notes", Node::Link),
        (r"C:\d\notes", Node::Special),
    ] {
        let fake = tree();
        fake.set(target, node);
        assert_eq!(
            refused(&fake, &TREE),
            Refusal::LinkInDestination(path(target))
        );
    }
}

#[test]
fn a_destination_must_be_a_folder() {
    let fake = tree();
    let mut request = request(&[r"C:\s\notes"]);
    for destination in [r"C:\nowhere", r"C:\d\project-a\kept"] {
        request.destination = path(destination);
        let ran = run_with(&fake, &request, None, &mut |_, _| {});
        assert_eq!(
            ran.report.refused,
            Some(Refusal::DestinationGone(path(destination)))
        );
    }
}

#[test]
fn names_that_windows_reads_as_others() {
    for name in ["a.", "a ", "nul", "COM1.txt", "a:b"] {
        let fake = tree();
        let source = format!(r"C:\s\project-a\src\{name}");
        fake.file(&source, "x");
        assert_eq!(
            refused(&fake, &TREE),
            Refusal::NameWindowsMisreads(path(&source)),
            "{name:?}"
        );
        // Linux keeps such a name as it is, but a colon is never taken: the
        // path made with it would be another path.
        let mut request = request(&TREE);
        request.kind = DestinationKind::Wsl;
        let ran = run_with(&fake, &request, Some(false), &mut |_, _| {});
        assert_eq!(ran.report.refused.is_some(), name == "a:b", "{name:?}");
    }
    // A short name finds a file that has another name.
    let fake = tree();
    fake.0
        .borrow_mut()
        .aliases
        .insert(r"C:\d\project-a\src\Main".to_owned(), path(r"C:\d\Long"));
    assert_eq!(
        refused(&fake, &TREE),
        Refusal::NameWindowsMisreads(path(r"C:\s\project-a\src\main"))
    );
}

#[test]
fn names_that_differ_in_case_only() {
    let fake = Fake::new();
    fake.folder(r"C:\s\f")
        .file(r"C:\s\f\up", "1")
        .file(r"C:\s\f\UP", "2");
    assert_eq!(
        refused(&fake, &[r"C:\s\f"]),
        Refusal::SameName(path(r"C:\s\f\up"))
    );
}

#[test]
fn a_source_is_not_overwritten_by_another() {
    // `C:\d\x\x\f` is copied over `C:\d\x\f`, which is copied as well.
    let fake = Fake::new();
    fake.folder(r"C:\d\x")
        .folder(r"C:\d\x\x")
        .file(r"C:\d\x\x\f", "inner")
        .folder(r"C:\q")
        .folder(r"C:\q\y")
        .file(r"C:\d\x\f", "outer");
    fake.0
        .borrow_mut()
        .aliases
        .insert(r"C:\q\y".to_owned(), path(r"C:\d\x\f"));
    fake.set(r"C:\q\y", Node::File(Vec::new()));
    assert_eq!(
        refused(&fake, &[r"C:\d\x\x", r"C:\q\y"]),
        Refusal::OverSource(path(r"C:\d\x\f"))
    );
}

#[test]
fn links_and_special_files_are_left_out_and_named() {
    let fake = tree();
    fake.set(r"C:\s\project-a\link", Node::Link)
        .set(r"C:\s\project-a\pipe", Node::Special)
        .set(r"C:\s\top", Node::Link);
    let ran = ran(&fake, &[r"C:\s\project-a", r"C:\s\top"], Some(true));
    assert_eq!(
        ran.report.ignored,
        [
            (path(r"C:\s\project-a\link"), Ignored::Link),
            (path(r"C:\s\project-a\pipe"), Ignored::Special),
            (path(r"C:\s\top"), Ignored::Link),
        ]
    );
    assert_eq!(ran.report.skipped, 3);
    for target in [r"C:\d\project-a\link", r"C:\d\project-a\pipe", r"C:\d\top"] {
        assert_eq!(fake.node(target), None, "{target}");
    }
}

#[test]
fn limits() {
    let fake = Fake::new();
    fake.folder(r"C:\s\many");
    // With the folder itself this is the most there may be.
    for number in 0..MAX_ENTRIES - 1 {
        fake.file(&format!(r"C:\s\many\{number}"), "");
    }
    let cancel = AtomicBool::new(false);
    let request = request(&[r"C:\s\many"]);
    let planned = plan(&fake, &request, &cancel).expect("at the limit");
    assert_eq!(planned.files.len(), MAX_ENTRIES - 1);
    fake.file(r"C:\s\many\more", "");
    assert_eq!(refused(&fake, &[r"C:\s\many"]), Refusal::TooMany);

    let fake = Fake::new();
    let mut deep = r"C:\s\a".to_owned();
    for _ in 1..MAX_DEPTH {
        fake.folder(&deep);
        deep.push_str(r"\a");
    }
    fake.file(&deep, "");
    assert_eq!(ran(&fake, &[r"C:\s\a"], None).report.copied, 1);
    fake.folder(&deep).file(&format!(r"{deep}\a"), "");
    let fake_again = fake.clone();
    fake_again.0.borrow_mut().writes.clear();
    fake_again.folder(r"C:\d");
    let mut request = self::request(&[r"C:\s\a"]);
    fake.folder(r"C:\e");
    request.destination = path(r"C:\e");
    let ran = run_with(&fake, &request, None, &mut |_, _| {});
    assert_eq!(
        ran.report.refused,
        Some(Refusal::TooDeep(path(&format!(r"{deep}\a"))))
    );
}

#[test]
fn a_name_that_appears_after_the_look_is_left_alone() {
    let fake = tree();
    let other = fake.clone();
    let ran = run_with(&fake, &request(&TREE), Some(true), &mut |event, _| {
        if matches!(event, Event::Asked) {
            other.file(r"C:\d\notes", "someone else's");
        }
    });
    assert_eq!(fake.text(r"C:\d\notes").as_deref(), Some("someone else's"));
    assert_eq!((ran.report.copied, ran.report.overwritten), (1, 1));
    let (source, why) = &ran.report.failed[0];
    assert_eq!(source, &path(r"C:\s\notes"));
    assert_eq!(
        why,
        r#"a file "C:\d\notes" appeared while copying and was left as it is"#
    );
}

#[test]
fn what_changes_after_the_look_is_not_written_through() {
    let fake = tree();
    let other = fake.clone();
    let ran = run_with(&fake, &request(&TREE), Some(true), &mut |event, _| {
        if matches!(event, Event::Asked) {
            other.set(r"C:\d\project-a\src", Node::Link);
            other.folder(r"C:\d\notes");
        }
    });
    assert!(fake.writes().iter().all(|name| !name.contains("src")));
    assert_eq!(ran.report.copied, 0);
    let failed: Vec<&Path> = ran.report.failed.iter().map(|(path, _)| &**path).collect();
    assert_eq!(
        failed,
        [
            Path::new(r"C:\s\project-a\src"),
            Path::new(r"C:\s\project-a\src\main"),
            Path::new(r"C:\s\project-a\src\zażółć 😀"),
            Path::new(r"C:\s\notes"),
        ]
    );

    // A file to overwrite that is a link by now.
    let fake = tree();
    let other = fake.clone();
    let ran = run_with(&fake, &request(&TREE), Some(true), &mut |event, _| {
        if matches!(event, Event::Asked) {
            other.set(r"C:\d\project-a\src\Main", Node::Link);
        }
    });
    assert_eq!(ran.report.overwritten, 0);
    assert_eq!(
        ran.report.failed[0].1,
        r#""C:\d\project-a\src\main" is no longer a plain file and was left as it is"#
    );
}

#[test]
fn failures_say_what_is_left() {
    for (residue, tail) in [
        (Residue::Nothing, ""),
        (Residue::Partial, r#"; the file "C:\d\notes" is incomplete"#),
        (
            Residue::Temporary(path(r"C:\d\~t")),
            r#"; the temporary file "C:\d\~t" could not be removed"#,
        ),
    ] {
        let fake = tree();
        fake.file(r"C:\d\notes", "old");
        fake.0
            .borrow_mut()
            .failures
            .insert(r"C:\d\notes".to_owned(), residue);
        let ran = ran(&fake, &TREE, Some(true));
        assert_eq!(
            ran.report.failed,
            [(
                path(r"C:\s\notes"),
                format!(r#"could not be copied to "C:\d\notes": disk full{tail}"#)
            )]
        );
        // The rest goes on.
        assert_eq!((ran.report.copied, ran.report.overwritten), (1, 1));
    }
}

#[test]
fn a_folder_that_cannot_be_made_takes_its_files_with_it() {
    let fake = Fake::new();
    fake.folder(r"C:\s\a")
        .folder(r"C:\s\a\b")
        .file(r"C:\s\a\b\f", "x");
    fake.0
        .borrow_mut()
        .failures
        .insert(r"C:\d\a".to_owned(), Residue::Nothing);
    let ran = ran(&fake, &[r"C:\s\a"], None);
    assert_eq!(fake.writes(), Vec::<String>::new());
    assert_eq!(
        ran.report.failed,
        [
            (
                path(r"C:\s\a"),
                r#"the folder "C:\d\a" could not be created: access denied"#.to_owned()
            ),
            (
                path(r"C:\s\a\b\f"),
                "not copied, because its folder could not be used".to_owned()
            ),
        ]
    );
}

#[test]
fn cancel_at_each_stage() {
    // While looking.
    let fake = tree();
    let cancel = AtomicBool::new(true);
    assert_eq!(
        plan(&fake, &request(&TREE), &cancel),
        Err(NoPlan::Cancelled)
    );

    // At the question, even if the answer is yes.
    let fake = tree();
    let ran = run_with(&fake, &request(&TREE), Some(true), &mut |event, cancel| {
        if matches!(event, Event::Asked) {
            cancel.store(true, Ordering::SeqCst);
        }
    });
    assert!(ran.report.cancelled);
    assert_eq!(ran.report.cancelled_files, 3);
    assert_eq!(fake.writes(), Vec::<String>::new());

    // The links left out are named all the same.
    let fake = tree();
    fake.set(r"C:\s\project-a\link", Node::Link);
    let ran = ran_without_answer(&fake);
    assert!(ran.report.cancelled);
    assert_eq!(
        ran.report.ignored,
        [(path(r"C:\s\project-a\link"), Ignored::Link)]
    );
    assert_eq!(ran.report.skipped, 1);

    // Between two files: what is done stays and is counted.
    let fake = tree();
    let ran = run_with(&fake, &request(&TREE), Some(true), &mut |event, cancel| {
        if matches!(event, Event::Progress { files_done: 1, .. }) {
            cancel.store(true, Ordering::SeqCst);
        }
    });
    assert!(ran.report.cancelled);
    assert_eq!(ran.report.overwritten + ran.report.copied, 1);
    assert_eq!(ran.report.cancelled_files, 2);
    assert_eq!(ran.report.failed, []);

    // In the middle of a file.
    for partial in [false, true] {
        let fake = Fake::new();
        fake.file(r"C:\s\big", "0123456789")
            .file(r"C:\d\big", "old");
        fake.0.borrow_mut().partial_overwrites = partial;
        let ran = run_with(
            &fake,
            &request(&[r"C:\s\big"]),
            Some(true),
            &mut |event, cancel| {
                if matches!(event, Event::Progress { bytes_done: 4, .. }) {
                    cancel.store(true, Ordering::SeqCst);
                }
            },
        );
        assert!(ran.report.cancelled);
        assert_eq!(ran.report.overwritten, 0);
        assert_eq!(ran.report.cancelled_files, u64::from(!partial));
        let expected = partial.then(|| {
            (
                path(r"C:\s\big"),
                r#"the copy was cancelled; the file "C:\d\big" is incomplete"#.to_owned(),
            )
        });
        assert_eq!(ran.report.failed, Vec::from_iter(expected));
    }
}

fn ran_without_answer(fake: &Fake) -> Ran {
    ran(fake, &TREE, None)
}

#[test]
fn a_file_written_in_place_is_finished_before_a_cancel() {
    let fake = Fake::new();
    fake.file(r"C:\s\big", "0123456789")
        .file(r"C:\s\next", "next")
        .file(r"C:\d\big", "old");
    fake.0.borrow_mut().partial_overwrites = true;
    let mut request = request(&[r"C:\s\big", r"C:\s\next"]);
    request.kind = DestinationKind::Wsl;
    let ran = run_with(&fake, &request, Some(true), &mut |event, cancel| {
        if matches!(event, Event::Progress { bytes_done: 4, .. }) {
            cancel.store(true, Ordering::SeqCst);
        }
    });
    assert_eq!(fake.text(r"C:\d\big").as_deref(), Some("0123456789"));
    assert_eq!(fake.node(r"C:\d\next"), None);
    assert!(ran.report.cancelled);
    assert_eq!((ran.report.overwritten, ran.report.cancelled_files), (1, 1));
    assert_eq!(ran.report.failed, []);
    let in_place: Vec<_> = ran
        .events
        .iter()
        .filter(|event| matches!(event, Event::InPlace(_)))
        .collect();
    assert_eq!(
        in_place,
        [
            &Event::InPlace(Some(path(r"C:\d\big"))),
            &Event::InPlace(None)
        ]
    );

    // Before the first byte a cancel is obeyed: nothing is lost by it.
    fake.file(r"C:\d\big", "old");
    let ran = run_with(&fake, &request, Some(true), &mut |event, cancel| {
        if matches!(event, Event::InPlace(Some(_))) {
            cancel.store(true, Ordering::SeqCst);
        }
    });
    assert_eq!((ran.report.overwritten, ran.report.cancelled_files), (0, 2));
    assert_eq!(ran.report.failed, []);
    assert_eq!(fake.text(r"C:\d\big").as_deref(), Some("old"));

    // A new file is stopped and removed at once, there as anywhere.
    let fake = Fake::new();
    fake.file(r"C:\s\big", "0123456789");
    request.sources.truncate(1);
    let ran = run_with(&fake, &request, Some(true), &mut |event, cancel| {
        if matches!(event, Event::Progress { bytes_done: 4, .. }) {
            cancel.store(true, Ordering::SeqCst);
        }
    });
    assert!(ran.report.cancelled);
    assert_eq!(ran.report.cancelled_files, 1);
    assert_eq!(fake.node(r"C:\d\big"), None);
}

#[test]
fn a_cancel_shows_the_file_being_finished() {
    let mut feed = Feed::default();
    let now = Instant::now();
    let file = || Event::InPlace(Some(path(r"C:\d\big")));
    // Of no interest until there is a cancel.
    assert!(!feed.apply(file(), now));
    assert_eq!(feed.status().finishing, None);
    feed.cancel_requested();
    assert!(feed.status().cancelling);
    assert_eq!(
        feed.status().finishing.as_deref(),
        Some(Path::new(r"C:\d\big"))
    );
    assert!(feed.apply(Event::InPlace(None), now));
    assert_eq!(feed.status().finishing, None);
    // A file begun as the cancel came is announced at once.
    assert!(feed.apply(file(), now));
    assert!(feed.status().finishing.is_some());
}

#[test]
fn a_folder_swapped_while_copying_is_not_written_through() {
    for swapped in [r"C:\d\project-a\src", r"C:\d\project-a"] {
        let fake = tree();
        let other = fake.clone();
        let ran = run_with(&fake, &request(&TREE), Some(true), &mut |event, _| {
            // After the first file, with all folders made.
            if matches!(event, Event::Progress { files_done: 1, .. }) {
                other.set(swapped, Node::Link);
            }
        });
        assert_eq!(ran.report.overwritten, 1, "{swapped}");
        assert_eq!(
            ran.report.failed,
            [(
                path(r"C:\s\project-a\src\zażółć 😀"),
                format!(r#""{swapped}" is not a plain folder, and nothing is written through it"#)
            )]
        );
        assert_eq!(fake.node(r"C:\d\project-a\src\zażółć 😀"), None);
    }
}

#[test]
fn a_panic_still_tells_what_was_done() {
    let fake = tree();
    fake.0.borrow_mut().panics = Some(r"C:\d\notes".to_owned());
    let (sender, receiver) = mpsc::channel();
    sender.send(true).expect("the receiver is here");
    let mut last = None;
    let mut files = fake.clone();
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let cancel = AtomicBool::new(false);
        run(
            &mut files,
            &request(&TREE),
            &receiver,
            &cancel,
            &mut |event| last = Some(event),
        );
    }));
    assert!(panicked.is_err());
    let Some(Event::Finished(report)) = last else {
        panic!("no end: {last:?}");
    };
    assert_eq!((report.overwritten, report.copied), (1, 1));
    assert_eq!(
        report.failed,
        [(path(r"C:\d"), "the copy stopped unexpectedly".to_owned())]
    );
}

#[test]
fn a_name_of_a_source_cannot_lead_elsewhere() {
    for kind in [DestinationKind::Windows, DestinationKind::Wsl] {
        let fake = tree();
        let refused_for = |source: &str| {
            let mut request = request(&[source]);
            request.kind = kind;
            let ran = run_with(&fake, &request, Some(true), &mut |_, _| {});
            assert_eq!(fake.writes(), Vec::<String>::new(), "{source:?}");
            ran.report.refused
        };
        // `..` and `C:x` stand for other places than their text says.
        for source in [r"C:\s\C:x", r"C:\s\a:b", r"C:\s\notes:x", r"C:\s\.."] {
            fake.file(source, "hostile");
            assert_eq!(
                refused_for(source),
                Some(Refusal::NameWindowsMisreads(path(source))),
                "{source:?} {kind:?}"
            );
        }
        // A separator cannot be part of the name of a source given as a path;
        // a folder can list such a name.
        for name in [r"a\b", "a/b", "C:x", "a:b", ".."] {
            fake.0
                .borrow_mut()
                .odd
                .insert(r"C:\s\project-a".to_owned(), vec![name.to_owned()]);
            assert_eq!(
                refused_for(r"C:\s\project-a"),
                Some(Refusal::NameWindowsMisreads(path(&format!(
                    r"C:\s\project-a\{name}"
                )))),
                "{name:?} {kind:?}"
            );
        }
    }
}

#[test]
fn names_that_wait_count_against_the_limit() {
    let fake = Fake::new();
    fake.folder(r"C:\s\t").folder(r"C:\s\t\0");
    for number in 1..=10 {
        fake.file(&format!(r"C:\s\t\{number}"), "");
    }
    assert_eq!(ran(&fake, &[r"C:\s\t"], None).report.copied, 10);
    // `t` itself is counted before its list, and the ten files beside `0` wait
    // while that is listed.
    assert_eq!(fake.0.borrow().limits, [MAX_ENTRIES, MAX_ENTRIES - 11]);
}

#[test]
fn wakes_are_merged() {
    let mut feed = Feed::default();
    let start = Instant::now();
    let at = |milliseconds| start + Duration::from_millis(milliseconds);
    let progress = |files_done| Event::Progress {
        files_done,
        bytes_done: 0,
    };
    let planned = |existing| Event::Planned {
        files: 3,
        bytes: 9,
        existing,
    };
    // With a question to come the plan itself wakes nobody.
    assert!(!feed.apply(planned(vec![path(r"C:\d\x")]), at(0)));
    assert!(feed.apply(Event::Asked, at(1)));
    assert_eq!(feed.status().phase, Phase::Asking);
    assert_eq!(feed.status().existing.len(), 1);
    assert!(feed.answered());
    assert!(!feed.answered());
    assert!(!feed.apply(progress(1), at(100)));
    assert!(feed.apply(progress(2), at(251)));
    assert!(!feed.apply(progress(3), at(500)));
    // Nothing new, so no wake however long ago the last one was.
    assert!(!feed.apply(progress(3), at(2000)));
    assert_eq!(feed.status().files_done, 3);
    assert!(feed.apply(Event::Finished(Report::default()), at(2001)));
    assert_eq!(feed.status().phase, Phase::Finished);
    assert!(feed.status().report.is_some());

    assert!(Feed::default().apply(planned(Vec::new()), at(0)));
}

#[test]
fn every_refusal_says_why() {
    let text = Refusal::IntoItself(path(r"C:\a")).to_string();
    assert_eq!(text, r#"the folder "C:\a" cannot be copied into itself"#);
    assert_eq!(
        Refusal::TooMany.to_string(),
        "there are more than 100000 files and folders"
    );
}
