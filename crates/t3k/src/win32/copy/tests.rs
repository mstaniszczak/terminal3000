//! Against the real file system: NTFS under `target/`, and WSL where there is
//! one.

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use t3k_core::transfer::{self, Event, Ignored, Phase, Refusal, Report, Request, Status};

use super::*;
use crate::transfer::copy::{Transfer, start};

/// Generous: WSL may have to start first.
const LIMIT: Duration = Duration::from_secs(60);

/// A folder of one test, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    /// With the folders `from` and `to` in it.
    fn new(name: &str) -> Self {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("the workspace")
            .join("target")
            .join("copy-tests")
            .join(format!("{name}-{}", std::process::id()));
        // Left by an earlier run.
        let _ = fs::remove_dir_all(&root);
        for folder in ["from", "to"] {
            fs::create_dir_all(root.join(folder)).expect("a test folder");
        }
        Self(root)
    }

    fn path(&self, relative: &str) -> PathBuf {
        // `mklink` reads a forward slash as the start of a switch.
        self.0.join(relative.replace('/', "\\"))
    }

    fn write(&self, relative: &str, content: &[u8]) {
        let path = self.path(relative);
        fs::create_dir_all(path.parent().expect("a parent")).expect("folders");
        fs::write(path, content).expect("a test file");
    }

    fn read(&self, relative: &str) -> Vec<u8> {
        fs::read(self.path(relative)).expect(relative)
    }

    /// Every name below `to`, sorted.
    fn results(&self) -> Vec<String> {
        fn walk(folder: &Path, prefix: &str, names: &mut Vec<String>) {
            for found in fs::read_dir(folder).expect("a folder") {
                let found = found.expect("an entry");
                let name = format!("{prefix}{}", found.file_name().to_string_lossy());
                if found.file_type().expect("a type").is_dir() {
                    walk(&found.path(), &format!("{name}/"), names);
                }
                names.push(name);
            }
        }
        let mut names = Vec::new();
        walk(&self.path("to"), "", &mut names);
        names.sort();
        names
    }

    fn request(&self, sources: &[&str]) -> Request {
        Request {
            sources: sources
                .iter()
                .map(|source| self.path("from").join(source))
                .collect(),
            destination: self.path("to"),
            kind: DestinationKind::Windows,
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Read-only copies go as well: the standard library removes them.
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("left behind: {}: {error}", self.0.display());
        }
    }
}

/// Runs a transfer on this thread; `at` sees every event and may cancel.
fn run(request: &Request, answer: bool, at: &mut dyn FnMut(&Event, &AtomicBool)) -> Report {
    let (sender, receiver) = mpsc::channel();
    sender.send(answer).expect("the receiver is here");
    let cancel = AtomicBool::new(false);
    let mut report = None;
    let mut files = WindowsFiles::new(request.kind);
    transfer::run(&mut files, request, &receiver, &cancel, &mut |event| {
        at(&event, &cancel);
        if let Event::Finished(last) = event {
            report = Some(last);
        }
    });
    report.expect("an end")
}

fn copy(request: &Request, answer: bool) -> Report {
    run(request, answer, &mut |_, _| {})
}

/// Bytes that tell their place, so that a part out of place shows.
fn pattern(length: usize) -> Vec<u8> {
    (0..length).map(|n| (n % 251) as u8).collect()
}

#[test]
fn the_verbatim_form_of_paths() {
    for (path, expected) in [
        (r"C:\a\b.", r"\\?\C:\a\b."),
        (r"c:/a//./b\", r"\\?\c:\a\b"),
        (r"C:\", r"\\?\C:\"),
        (
            r"\\wsl.localhost\U\tmp\nul",
            r"\\?\UNC\wsl.localhost\U\tmp\nul",
        ),
        (r"\\server\share", r"\\?\UNC\server\share\"),
        (r"\\?\C:\a", r"\\?\C:\a"),
        (r"a\b", r"a\b"),
        // Relative to a current directory: never to the root of the drive.
        ("C:x", "C:x"),
        ("C:", "C:"),
        (r"\x", r"\x"),
        (r"C:\a\..\b", r"C:\a\..\b"),
    ] {
        assert_eq!(verbatim(Path::new(path)), Path::new(expected), "{path}");
    }
}

#[test]
fn a_tree_arrives_as_it_is() {
    let scratch = Scratch::new("tree");
    let long = format!("tree/{0}/{0}/{0}/file", "l".repeat(100));
    let files: [(&str, Vec<u8>); 6] = [
        ("tree/a b/c d.txt", b"spaces".to_vec()),
        (
            "tree/za\u{17c}\u{f3}\u{142}\u{107} \u{1f600}",
            b"text".to_vec(),
        ),
        ("tree/zero", Vec::new()),
        ("tree/large", pattern(3 * 1024 * 1024 + 7)),
        (&long, b"deep".to_vec()),
        ("loose 100%", b"loose".to_vec()),
    ];
    for (name, content) in &files {
        scratch.write(&format!("from/{name}"), content);
    }
    assert!(scratch.path(&format!("to/{long}")).as_os_str().len() > 300);
    fs::create_dir(scratch.path("from/tree/empty")).expect("a folder");
    let stream = |relative: &str| {
        let mut path = scratch.path(relative).into_os_string();
        path.push(":extra");
        PathBuf::from(path)
    };
    fs::write(stream("from/tree/zero"), b"stream").expect("a stream");

    let request = scratch.request(&["tree", "loose 100%"]);
    let report = copy(&request, false);
    assert_eq!(report.failed, []);
    assert_eq!(report.refused, None);
    assert_eq!((report.copied, report.folders_created), (6, 6));
    for (name, content) in &files {
        assert!(scratch.read(&format!("to/{name}")) == *content, "{name}");
    }
    assert!(scratch.path("to/tree/empty").is_dir());
    assert_eq!(
        fs::read(stream("to/tree/zero")).expect("a stream"),
        b"stream"
    );
    assert_eq!(scratch.results().len(), 12);

    // Again, over what is there.
    scratch.write("from/loose 100%", b"newer");
    let report = copy(&request, true);
    assert_eq!(report.failed, []);
    assert_eq!((report.copied, report.overwritten), (0, 6));
    assert_eq!(scratch.read("to/loose 100%"), b"newer");
    assert_eq!(scratch.results().len(), 12, "{:?}", scratch.results());
}

#[test]
fn an_overwrite_that_fails_keeps_the_old_file() {
    let scratch = Scratch::new("overwrite");
    for name in ["gone", "held", "locked"] {
        scratch.write(&format!("from/{name}"), b"new");
        scratch.write(&format!("to/{name}"), b"old");
    }
    // Its temporary copy is read-only, and is removed all the same.
    let source = scratch.path("from/held");
    let mut permissions = fs::metadata(&source).expect("metadata").permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&source, permissions).expect("read-only");
    let mut held = None;
    let report = run(
        &scratch.request(&["gone", "held", "locked"]),
        true,
        &mut |event, _| {
            if matches!(event, Event::Asked) {
                fs::remove_file(scratch.path("from/gone")).expect("removing");
                // Not shared with anyone: the target, then a source.
                let open = |path: &str| {
                    OpenOptions::new()
                        .read(true)
                        .share_mode(0)
                        .open(scratch.path(path))
                        .expect("opening")
                };
                held = Some((open("to/held"), open("from/locked")));
            }
        },
    );
    drop(held);
    assert_eq!(report.overwritten, 0);
    let failed: Vec<_> = report.failed.iter().map(|(path, _)| path.clone()).collect();
    assert_eq!(
        failed,
        ["gone", "held", "locked"].map(|name| scratch.path("from").join(name))
    );
    for (_, why) in &report.failed {
        eprintln!("{why}");
    }
    for name in ["gone", "held", "locked"] {
        assert_eq!(scratch.read(&format!("to/{name}")), b"old", "{name}");
    }
    assert_eq!(scratch.results(), ["gone", "held", "locked"]);
}

#[test]
fn a_read_only_source_makes_a_copy_that_is_not_overwritten() {
    let scratch = Scratch::new("readonly");
    scratch.write("from/fixed", b"first");
    let source = scratch.path("from/fixed");
    let mut permissions = fs::metadata(&source).expect("metadata").permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&source, permissions).expect("read-only");
    let request = scratch.request(&["fixed"]);
    assert_eq!(copy(&request, false).copied, 1);
    let copied = fs::metadata(scratch.path("to/fixed")).expect("the copy");
    assert!(copied.permissions().readonly());

    let report = copy(&request, true);
    assert_eq!(report.overwritten, 0);
    let why = &report.failed[0].1;
    assert!(
        why.ends_with("the file there is read-only and was left as it is"),
        "{why}"
    );
    assert_eq!(scratch.results(), ["fixed"]);

    // The rename itself does not replace a read-only file either.
    scratch.write("to/other", b"other");
    let moved = move_file(
        &scratch.path("to/other"),
        &scratch.path("to/fixed"),
        MOVEFILE_REPLACE_EXISTING,
    );
    assert_eq!(
        moved.map_err(|e| e.kind()),
        Err(io::ErrorKind::PermissionDenied)
    );
}

#[test]
fn a_name_that_appears_is_not_overwritten() {
    let scratch = Scratch::new("appears");
    scratch.write("from/f", b"mine");
    let mut files = WindowsFiles::new(DestinationKind::Windows);
    scratch.write("to/f", b"theirs");
    let result = files.copy_new(&scratch.path("from/f"), &scratch.path("to/f"), &mut |_| {
        Flow::Continue
    });
    let Err(CopyError::Failed { error, residue }) = result else {
        panic!("{result:?}");
    };
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(residue, Residue::Nothing);
    assert_eq!(scratch.read("to/f"), b"theirs");

    // Appearing while the file is being copied, the rename finds it.
    fs::remove_file(scratch.path("to/f")).expect("removing");
    let result = files.copy_new(&scratch.path("from/f"), &scratch.path("to/f"), &mut |_| {
        scratch.write("to/f", b"theirs");
        Flow::Continue
    });
    let Err(CopyError::Failed { error, .. }) = result else {
        panic!("{result:?}");
    };
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(scratch.read("to/f"), b"theirs");
    assert_eq!(scratch.results(), ["f"]);
}

#[test]
fn a_cancel_leaves_no_part_of_a_file() {
    let scratch = Scratch::new("cancel");
    let large = pattern(16 * 1024 * 1024);
    scratch.write("from/large", &large);
    for old in [None, Some(b"old".as_slice())] {
        if let Some(old) = old {
            scratch.write("to/large", old);
        }
        let mut at_stop = 0;
        let report = run(&scratch.request(&["large"]), true, &mut |event, cancel| {
            if let Event::Progress { bytes_done, .. } = *event
                && bytes_done > 0
                && !cancel.load(Ordering::SeqCst)
            {
                at_stop = bytes_done;
                cancel.store(true, Ordering::SeqCst);
            }
        });
        assert!(at_stop < large.len() as u64, "stopped at {at_stop}");
        assert!(report.cancelled);
        assert_eq!(report.failed, []);
        assert_eq!((report.copied, report.overwritten), (0, 0));
        match old {
            None => assert_eq!(scratch.results(), Vec::<String>::new()),
            Some(old) => {
                assert_eq!(scratch.results(), ["large"]);
                assert_eq!(scratch.read("to/large"), old);
            }
        }
    }
}

/// A junction needs no privilege, so a failure to make one fails the test.
fn junction(link: &Path, to: &Path) {
    let mut command = Command::new("cmd.exe");
    command.args(["/d", "/c", "mklink", "/J"]).arg(link).arg(to);
    assert!(output(&mut command).is_some(), "mklink /J {link:?} failed");
}

#[test]
fn junctions_are_not_followed() {
    let scratch = Scratch::new("junction");
    scratch.write("outside/marker", b"outside");
    scratch.write("from/tree/inside", b"inside");
    junction(&scratch.path("from/tree/link"), &scratch.path("outside"));
    let report = copy(&scratch.request(&["tree"]), true);
    assert_eq!(
        report.ignored,
        [(scratch.path("from").join(r"tree\link"), Ignored::Link)]
    );
    assert_eq!((report.copied, report.skipped), (1, 1));
    assert_eq!(scratch.results(), ["tree", "tree/inside"]);

    // One in the destination refuses the whole transfer.
    scratch.write("from/other/marker", b"new");
    junction(&scratch.path("to/other"), &scratch.path("outside"));
    let report = copy(&scratch.request(&["other"]), true);
    assert_eq!(
        report.refused,
        Some(Refusal::LinkInDestination(scratch.path("to").join("other")))
    );
    assert_eq!(scratch.read("outside/marker"), b"outside");

    // A destination that is itself a junction is used.
    let mut request = scratch.request(&["tree"]);
    request.destination = scratch.path("to/other");
    assert_eq!(copy(&request, false).copied, 1);
    assert_eq!(scratch.read("outside/tree/inside"), b"inside");

    // And is seen through: the source is in that folder already.
    request.sources = vec![scratch.path("outside").join("tree")];
    assert_eq!(
        copy(&request, true).refused,
        Some(Refusal::AlreadyThere(request.sources[0].clone()))
    );
}

#[test]
fn a_folder_is_not_copied_into_itself() {
    let scratch = Scratch::new("itself");
    scratch.write("from/tree/sub/f", b"f");
    let mut request = scratch.request(&["tree"]);
    let source = request.sources[0].clone();
    request.destination = scratch.path("FROM/Tree/sub/");
    assert_eq!(
        copy(&request, true).refused,
        Some(Refusal::IntoItself(source.clone()))
    );
    request.destination = scratch.path("from");
    assert_eq!(
        copy(&request, true).refused,
        Some(Refusal::AlreadyThere(source))
    );
}

#[test]
fn a_source_name_with_a_colon_is_refused() {
    let scratch = Scratch::new("colon");
    // NTFS has no such names, but a path can name a stream of a file so.
    for (file, stream) in [("C", "x"), ("a", "b")] {
        scratch.write(&format!("from/{file}"), b"file");
        let mut path = scratch.path("from").into_os_string();
        path.push(format!("\\{file}:{stream}"));
        let source = PathBuf::from(path);
        fs::write(&source, b"stream").expect("a stream");
        for kind in [DestinationKind::Windows, DestinationKind::Wsl] {
            let mut request = scratch.request(&[]);
            request.sources = vec![source.clone()];
            request.kind = kind;
            assert_eq!(
                copy(&request, true).refused,
                Some(Refusal::NameWindowsMisreads(source.clone()))
            );
        }
    }
    assert_eq!(scratch.results(), Vec::<String>::new());
}

#[test]
fn nothing_is_written_to_a_path_that_is_not_full() {
    let scratch = Scratch::new("relative");
    scratch.write("from/f", b"f");
    let name = format!("t3k-relative-{}", std::process::id());
    let target = PathBuf::from(format!("C:{name}"));
    for kind in [DestinationKind::Windows, DestinationKind::Wsl] {
        let mut files = WindowsFiles::new(kind);
        let result = files.copy_new(&scratch.path("from/f"), &target, &mut |_| Flow::Continue);
        assert!(
            matches!(result, Err(CopyError::Failed { .. })),
            "{result:?}"
        );
        assert!(files.create_directory(&target).is_err());
    }
    assert!(!target.exists());
    assert!(!Path::new(r"C:\").join(name).exists());
}

/// Waits until the status of the transfer satisfies `done`.
fn until(transfer: &Transfer, done: impl Fn(&Status) -> bool) -> Status {
    let started = Instant::now();
    loop {
        let status = transfer.status();
        if done(&status) {
            return status;
        }
        assert!(started.elapsed() < LIMIT, "{status:?}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn the_thread_asks_copies_and_ends() {
    let scratch = Scratch::new("thread");
    scratch.write("from/f", b"new");
    scratch.write("to/f", b"old");
    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    let started = Instant::now();
    let mut transfer = start(scratch.request(&["f"]), move || {
        counted.fetch_add(1, Ordering::SeqCst);
    })
    .expect("a thread");
    let status = until(&transfer, |status| status.phase == Phase::Asking);
    assert_eq!((status.files, status.bytes), (1, 3));
    assert_eq!(*status.existing, [scratch.path("to").join("f")]);
    // Nothing happens while the question is open.
    assert!(!transfer.wait(Duration::from_millis(50)));
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    transfer.answer(true);
    assert!(transfer.wait(LIMIT));
    let status = transfer.status();
    assert_eq!(status.phase, Phase::Finished);
    assert_eq!(status.report.expect("a report").overwritten, 1);
    assert_eq!(scratch.read("to/f"), b"new");
    // The question, the end, and progress four times a second.
    let most = 3 + started.elapsed().as_millis() / 250;
    assert!((wakes.load(Ordering::SeqCst) as u128) <= most);
}

#[test]
fn a_cancel_or_a_drop_ends_the_thread() {
    let scratch = Scratch::new("drop");
    scratch.write("from/f", b"new");
    scratch.write("to/f", b"old");
    let mut transfer = start(scratch.request(&["f"]), || {}).expect("a thread");
    until(&transfer, |status| status.phase == Phase::Asking);
    transfer.cancel();
    assert!(transfer.status().cancelling);
    assert!(transfer.wait(LIMIT));
    // Too late: there is no question any more.
    transfer.answer(true);
    assert!(transfer.status().report.expect("a report").cancelled);
    assert!(transfer.wait(LIMIT));

    let (woke, wakes) = mpsc::channel();
    let transfer = start(scratch.request(&["f"]), move || {
        let _ = woke.send(());
    })
    .expect("a thread");
    wakes.recv_timeout(LIMIT).expect("the question");
    drop(transfer);
    wakes.recv_timeout(LIMIT).expect("the end");
    assert_eq!(
        wakes.recv_timeout(LIMIT),
        Err(RecvTimeoutError::Disconnected)
    );
    assert_eq!(scratch.read("to/f"), b"old");
}

/// The standard output of a program that succeeds within [`LIMIT`]; a program
/// that takes longer is killed.
fn output(command: &mut Command) -> Option<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?;
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).map(|_| bytes)
    });
    let started = Instant::now();
    while child.try_wait().ok()?.is_none() {
        if started.elapsed() > LIMIT {
            // Started here.
            let _ = child.kill();
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let status = child.wait().ok()?;
    let bytes = reader.join().ok()?.ok()?;
    status.success().then_some(bytes)
}

/// The first WSL distribution that is not one of Docker.
fn distribution() -> Option<String> {
    let listed = output(Command::new("wsl.exe").args(["-l", "-q"]))?;
    let units: Vec<u16> = listed
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
        .lines()
        .map(str::trim)
        .find(|name| !name.is_empty() && !name.starts_with("docker-"))
        .map(str::to_owned)
}

/// A folder under `/tmp` of a distribution, removed when the test ends.
struct Linux {
    distro: String,
    path: String,
    windows: PathBuf,
}

impl Linux {
    /// `None`, with a message, where there is no WSL to test with.
    fn new(test: &str) -> Option<Self> {
        let found = Self::make(test);
        if found.is_none() {
            eprintln!("SKIPPED: no WSL distribution with a reachable /tmp");
        }
        found
    }

    fn make(test: &str) -> Option<Self> {
        let distro = distribution()?;
        let tmp = PathBuf::from(format!(r"\\wsl.localhost\{distro}\tmp"));
        let name = format!("t3k-copy-test-{}-{test}", std::process::id());
        if !tmp.is_dir() {
            return None;
        }
        let windows = tmp.join(&name);
        fs::create_dir(&windows).ok()?;
        Some(Self {
            distro,
            path: format!("/tmp/{name}"),
            windows,
        })
    }

    /// A program of the distribution, started in the folder.
    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new("wsl.exe");
        command
            .args(["-d", &self.distro, "--cd", &self.path, "-e"])
            .args(arguments);
        command
    }

    fn run(&self, arguments: &[&str]) -> String {
        let bytes = output(&mut self.command(arguments));
        let bytes = bytes.unwrap_or_else(|| panic!("{arguments:?} failed"));
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

impl Drop for Linux {
    fn drop(&mut self) {
        // From inside: Windows cannot remove a link of Linux, and a walk must
        // not open the pipe. Neither is there if the test ended early.
        for made in ["to/linked", "to/pipe", "src/link", "src/pipe"] {
            let _ = output(&mut self.command(&["unlink", made]));
        }
        if let Err(error) = fs::remove_dir_all(&self.windows) {
            eprintln!("left behind: {}: {error}", self.path);
        }
    }
}

#[test]
fn into_wsl() {
    let Some(linux) = Linux::new("into") else {
        return;
    };
    let scratch = Scratch::new("wsl");
    let large = pattern(3 * 1024 * 1024 + 7);
    scratch.write("from/tree/100% new name", b"percent");
    scratch.write("from/tree/large", &large);
    scratch.write("from/tree/zero", b"");
    scratch.write("from/script", b"new");
    scratch.write("from/after", b"after");
    fs::create_dir(linux.windows.join("to")).expect("the destination");
    linux.run(&[
        "sh",
        "-c",
        "printf 'longer old' > to/script; chmod 755 to/script",
    ]);
    let mut request = scratch.request(&["tree", "script"]);
    request.destination = linux.windows.join("to");
    request.kind = DestinationKind::of(&request.destination);
    assert_eq!(request.kind, DestinationKind::Wsl);

    let report = copy(&request, true);
    assert_eq!(report.failed, []);
    assert_eq!(report.refused, None);
    assert_eq!((report.copied, report.overwritten), (3, 1));
    let mode = || linux.run(&["stat", "-c", "%a", "to/script"]);
    assert_eq!(mode().trim(), "755");
    assert_eq!(linux.run(&["cat", "to/script"]), "new");
    assert_eq!(linux.run(&["cat", "to/tree/100% new name"]), "percent");
    let arrived = fs::read(linux.windows.join(r"to\tree\large")).expect("large");
    assert!(arrived == large);
    let listed = linux.run(&["ls", "-A", "-R", "to"]);
    assert!(!listed.contains("Zone.Identifier"), "{listed}");
    assert!(listed.contains("100% new name"), "{listed}");

    let mut files = WindowsFiles::new(DestinationKind::Wsl);
    // Written over itself, a file loses nothing.
    let tree = request.destination.join(r"tree\large");
    let same = files.overwrite(&tree, &tree, &mut |_| Flow::Continue);
    assert!(same.is_ok(), "{same:?}");
    assert!(fs::read(&tree).expect("large") == large);

    // A new file never takes the place of one that has appeared.
    let zero = request.destination.join(r"tree\zero");
    fs::write(&zero, b"theirs").expect("their file");
    let result = files.copy_new(&scratch.path("from/script"), &zero, &mut |_| Flow::Continue);
    let Err(CopyError::Failed { error, residue }) = result else {
        panic!("{result:?}");
    };
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(residue, Residue::Nothing);
    assert_eq!(fs::read(&zero).expect("their file"), b"theirs");

    // A cancel in the middle of an overwrite lets the file finish.
    scratch.write("from/script", &large);
    let script = request.destination.join("script");
    request.sources = vec![scratch.path("from/script"), scratch.path("from/after")];
    let cancel_midway = |event: &Event, cancel: &AtomicBool| {
        if matches!(*event, Event::Progress { bytes_done, .. } if bytes_done > 0) {
            cancel.store(true, Ordering::SeqCst);
        }
    };
    let mut at = |event: &Event, cancel: &AtomicBool| cancel_midway(event, cancel);
    let report = run(&request, true, &mut at);
    assert!(report.cancelled);
    assert_eq!((report.overwritten, report.copied), (1, 0));
    assert_eq!(report.cancelled_files, 1);
    assert_eq!(report.failed, []);
    assert!(fs::read(&script).expect("the script") == large);
    assert_eq!(mode().trim(), "755");
    assert!(!request.destination.join("after").exists());

    // A new file cancelled midway is removed.
    fs::remove_file(&script).expect("removing");
    let report = run(&request, true, &mut at);
    assert!(report.cancelled);
    assert_eq!(report.cancelled_files, 2);
    assert_eq!(report.failed, []);
    assert!(!script.exists());

    // Why not a rename over the old file: it works, and loses the mode.
    linux.run(&[
        "sh",
        "-c",
        "printf old > kept; chmod 755 kept; printf new > fresh",
    ]);
    move_file(
        &verbatim(&linux.windows.join("fresh")),
        &verbatim(&linux.windows.join("kept")),
        MOVEFILE_REPLACE_EXISTING,
    )
    .expect("a rename over an existing file");
    assert_eq!(linux.run(&["stat", "-c", "%a", "kept"]).trim(), "644");

    // Links and pipes of Linux are neither written through nor opened.
    linux.run(&[
        "sh",
        "-c",
        "mkdir real; ln -s ../real to/linked; mkfifo to/pipe",
    ]);
    scratch.write("from/linked/f", b"f");
    scratch.write("from/pipe", b"p");
    for name in ["linked", "pipe"] {
        request.sources = vec![scratch.path("from").join(name)];
        assert_eq!(
            copy(&request, true).refused,
            Some(Refusal::LinkInDestination(request.destination.join(name))),
        );
    }
    assert_eq!(linux.run(&["ls", "-A", "real"]), "");
    // Nor can such a folder be the destination.
    let linked = request.destination.join("linked");
    request.destination = linked.clone();
    assert_eq!(
        copy(&request, true).refused,
        Some(Refusal::DestinationGone(linked))
    );
}

#[test]
fn out_of_wsl() {
    let Some(linux) = Linux::new("from") else {
        return;
    };
    let scratch = Scratch::new("from-wsl");
    linux.run(&[
        "sh",
        "-c",
        "mkdir src; printf x > src/file; ln -s file src/link; mkfifo src/pipe; \
         printf y > 'src/a:b'; printf z > 'src/C:x'",
    ]);
    let source = linux.windows.join("src");
    let mut request = scratch.request(&[]);
    request.sources = vec![source.clone(), source.join("pipe"), source.join("link")];
    // On a thread and with a limit: opening the pipe would block.
    let mut transfer = start(request, || {}).expect("a thread");
    assert!(transfer.wait(LIMIT), "the copy hangs");
    let report = transfer.status().report.expect("a report");
    assert_eq!(report.refused, None);
    assert_eq!(report.failed, []);
    assert_eq!((report.copied, report.skipped), (3, 4));
    let mut ignored: Vec<_> = report.ignored.clone();
    ignored.sort_by(|left, right| left.0.cmp(&right.0));
    // A folder is walked and the others are given by themselves.
    assert_eq!(
        ignored,
        [
            (source.join("link"), Ignored::Link),
            (source.join("link"), Ignored::Link),
            (source.join("pipe"), Ignored::Special),
            (source.join("pipe"), Ignored::Special),
        ]
    );
    // Windows never sees a colon: a private-use character stands for it.
    assert_eq!(
        scratch.results(),
        ["src", "src/C\u{f03a}x", "src/a\u{f03a}b", "src/file"]
    );
    assert_eq!(scratch.read("to/src/C\u{f03a}x"), b"z");
}

/// A drive letter mapped by a `cmd.exe` that unmaps it when its input closes,
/// which also happens if the test ends early.
struct Mapped {
    child: Child,
    folder: PathBuf,
}

impl Mapped {
    fn new(folder: &Path) -> Option<Self> {
        let mut command = Command::new("cmd.exe");
        command
            .raw_arg(format!(
                "/d /c pushd {} && (cd & set /p wait= & popd)",
                folder.display()
            ))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command.spawn().ok()?;
        let printed = child.stdout.take()?;
        let (send, line) = mpsc::channel();
        thread::spawn(move || {
            let mut first = String::new();
            let _ = BufReader::new(printed).read_line(&mut first);
            let _ = send.send(first);
        });
        let printed = line.recv_timeout(LIMIT).ok()?;
        // Nothing is printed when no drive letter could be mapped.
        let folder = PathBuf::from(printed.trim_end());
        if folder.as_os_str().is_empty() {
            // Started here, and it has ended or waits for nothing.
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        Some(Self { child, folder })
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let started = Instant::now();
        while matches!(self.child.try_wait(), Ok(None)) {
            if started.elapsed() > LIMIT {
                // Started here.
                let _ = self.child.kill();
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
#[ignore = "maps a drive letter for its duration; run it by name"]
fn a_drive_mapped_to_wsl_is_wsl() {
    let Some(linux) = Linux::new("mapped") else {
        return;
    };
    let scratch = Scratch::new("mapped");
    scratch.write("from/script", b"new");
    scratch.write("from/added", b"added");
    fs::create_dir(linux.windows.join("to")).expect("the destination");
    linux.run(&["sh", "-c", "printf old > to/script; chmod 755 to/script"]);
    // Dropped before `linux`, which removes the folder.
    let Some(mapped) = Mapped::new(&linux.windows.join("to")) else {
        eprintln!("SKIPPED: no drive letter could be mapped");
        return;
    };
    assert_eq!(
        DestinationKind::of(&mapped.folder),
        DestinationKind::Windows
    );
    let mut request = scratch.request(&["script", "added"]);
    request.destination = mapped.folder.clone();
    let mut transfer = start(request, || {}).expect("a thread");
    until(&transfer, |status| status.phase == Phase::Asking);
    transfer.answer(true);
    assert!(transfer.wait(LIMIT));
    let report = transfer.status().report.expect("a report");
    assert_eq!(report.failed, []);
    assert_eq!((report.copied, report.overwritten), (1, 1));
    // The mode is kept and no `Zone.Identifier` is made: it was copied as into
    // WSL.
    assert_eq!(linux.run(&["stat", "-c", "%a", "to/script"]).trim(), "755");
    let listed = linux.run(&["ls", "-A", "to"]);
    assert_eq!(
        listed.split_whitespace().collect::<Vec<_>>(),
        ["added", "script"]
    );
}
