//! Files copied by a drop on a pane of a running application, on real files
//! under the folder of the tests: the developer driver gives the drag as the
//! system would. Its window is never activated, no drag of the system is made
//! and nothing of the user's is reached.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
/// Generous: the first start of a shell on a busy machine takes seconds.
const LIMIT: Duration = Duration::from_secs(120);
/// A cell of the left half of a pane of 160x30, where the copy zone is, and one
/// of the right half, which pastes.
const COPY: &str = "5,5";
const PASTE: &str = "150,5";

/// A process started here, killed if the test ends before it does.
struct Own(Child);

impl Drop for Own {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            // Nothing is left to do about a failure.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// A folder of one test: `from` holds what is dropped, `project-a` is where the
/// shell of the pane stands.
struct Place {
    from: PathBuf,
    to: PathBuf,
}

impl Place {
    fn new(test: &str) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("drop-copy-{test}"));
        // What an earlier run of this test left.
        if root.exists() {
            fs::remove_dir_all(&root).expect("removing the folder of an earlier run");
        }
        let (from, to) = (root.join("from"), root.join("project-a"));
        fs::create_dir_all(&from).expect("a folder");
        fs::create_dir_all(&to).expect("a folder");
        Self { from, to }
    }

    fn source(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.from.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("a folder");
        }
        fs::write(&path, bytes).expect("a source file");
        path
    }

    /// A folder of `count` small files.
    fn many(&self, count: usize) -> PathBuf {
        for number in 0..count {
            self.source(&format!("many/{number}.txt"), contents(number).as_bytes());
        }
        self.from.join("many")
    }

    /// The files that have arrived of [`Place::many`], each of them complete,
    /// and nothing beside them.
    fn arrived(&self) -> usize {
        let Ok(found) = fs::read_dir(self.to.join("many")) else {
            return 0;
        };
        let mut count = 0;
        for entry in found {
            let path = entry.expect("an entry").path();
            let number = path.file_stem().and_then(|name| name.to_str());
            let number = number.and_then(|name| name.parse().ok());
            let number: usize = number.unwrap_or_else(|| panic!("left behind: {path:?}"));
            let found = fs::read_to_string(&path).expect("a copied file");
            assert_eq!(found, contents(number), "{path:?}");
            count += 1;
        }
        count
    }
}

fn contents(number: usize) -> String {
    format!("file {number}\n").repeat(64)
}

fn system(path: &str) -> String {
    let root = std::env::var("SystemRoot").expect("SystemRoot");
    format!(r"{root}\System32\{path}")
}

/// PowerShell 7, from its installer or from the Store, if either is there.
fn pwsh() -> Option<String> {
    let under = |variable, path| Some(PathBuf::from(std::env::var_os(variable)?).join(path));
    let found = [
        under("ProgramFiles", r"PowerShell\7\pwsh.exe"),
        under(
            "LOCALAPPDATA",
            r"Microsoft\WindowsApps\Microsoft.PowerShell_8wekyb3d8bbwe\pwsh.exe",
        ),
    ]
    .into_iter()
    .flatten()
    .find(|path| path.is_file());
    if found.is_none() {
        eprintln!("SKIPPED: PowerShell 7 is not installed");
    }
    found?.into_os_string().into_string().ok()
}

/// The driver while it runs, and the thread that takes its report.
struct Driver {
    process: Own,
    report: std::thread::JoinHandle<String>,
    started: Instant,
}

impl Driver {
    fn ended(&mut self) -> bool {
        self.process
            .0
            .try_wait()
            .expect("waiting for the driver")
            .is_some()
    }

    /// Waits for the driver and returns its report.
    fn finish(mut self) -> String {
        while !self.ended() {
            assert!(self.started.elapsed() < LIMIT, "the driver did not end");
            std::thread::sleep(Duration::from_millis(50));
        }
        let report = self.report.join().expect("the reader");
        let status = self.process.0.wait().expect("the status of the driver");
        assert!(status.success(), "{status}: {report}");
        assert!(report.contains(r#""took_focus":false"#), "{report}");
        report
    }
}

/// Runs the driver with its shell in `folder`.
fn start(folder: &Path, shell: &str, args: &[&str], files: &[&Path], script: &str) -> Driver {
    start_with(None, folder, shell, args, files, script)
}

/// [`start`] with a settings file, if one is given.
fn start_with(
    settings: Option<&Path>,
    folder: &Path,
    shell: &str,
    args: &[&str],
    files: &[&Path],
    script: &str,
) -> Driver {
    let mut command = Command::new(EXE);
    command.args(["dev", "workspace", "--shell", shell]);
    if let Some(settings) = settings {
        command.arg("--settings").arg(settings);
    }
    for arg in args {
        command.args(["--arg", arg]);
    }
    for file in files {
        command.arg("--drop-file").arg(file);
    }
    let child = command
        .args(["--cells", "160x30", "--keys", script, "--run-ms", "90000"])
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("starting the driver");
    let mut process = Own(child);
    let mut stdout = process.0.stdout.take().expect("a pipe");
    let report = std::thread::spawn(move || {
        let mut report = String::new();
        stdout.read_to_string(&mut report).expect("the report");
        report
    });
    Driver {
        process,
        report,
        started: Instant::now(),
    }
}

/// Runs the driver with its shell in `folder` and returns its report.
fn drive(folder: &Path, shell: &str, args: &[&str], files: &[&Path], script: &str) -> String {
    start(folder, shell, args, files, script).finish()
}

fn drive_cmd(folder: &Path, files: &[&Path], script: &str) -> String {
    drive(folder, &system("cmd.exe"), &["/d"], files, script)
}

/// [`drive_cmd`] with the settings `json`, written beside the folders.
fn drive_cmd_set(place: &Place, json: &str, files: &[&Path], script: &str) -> String {
    let settings = place.from.join("settings.json");
    fs::write(&settings, json).expect("the settings");
    let cmd = system("cmd.exe");
    start_with(Some(&settings), &place.to, &cmd, &["/d"], files, script).finish()
}

/// What the only pane or the first one shows over its text, in each snapshot.
fn overlays(report: &str) -> Vec<&str> {
    let key = r#"{"id":"p1","changes""#;
    let panes = report.split(key).skip(1);
    panes
        .map(|pane| {
            let key = r#""overlay":""#;
            let rest = &pane[pane.find(key).expect("an overlay") + key.len()..];
            &rest[..rest.find(r#"","unseen""#).expect("its end")]
        })
        .collect()
}

const ASKS: &str = r#"{"confirm_close":"alive"}"#;

/// Waits for the shell, hovers until the zone that copies is there and lets go
/// on it. Without that zone nothing is dropped: the paths would be typed at the
/// shell instead.
fn hover_and_drop(shell_wait: u32) -> String {
    format!("wait:{shell_wait} dragenter:{COPY} untilcopy snap drop:{COPY}")
}

/// [`hover_and_drop`] for a pane that offers no copy, where nothing says that
/// the look at it has ended. The paths are typed: the script sends no line end.
fn hover_and_drop_where_nothing_copies(shell_wait: u32) -> String {
    format!("wait:{shell_wait} dragenter:{COPY} wait:1500 dragover:{COPY} snap drop:{COPY}")
}

#[test]
fn dropped_files_and_folders_arrive_in_the_folder_of_the_shell() {
    let powershell = system(r"WindowsPowerShell\v1.0\powershell.exe");
    let cmd = system("cmd.exe");
    let mut shells: Vec<(&str, &str, &[&str], u32)> = vec![
        ("cmd", &cmd, &["/d"], 3000),
        ("powershell", &powershell, &["-NoLogo", "-NoProfile"], 8000),
    ];
    let pwsh = pwsh();
    if let Some(pwsh) = &pwsh {
        shells.push(("pwsh", pwsh, &["-NoLogo", "-NoProfile"], 8000));
    }
    for (name, shell, args, wait) in shells {
        let place = Place::new(name);
        let bytes: Vec<u8> = (0..=255).cycle().take(100_000).collect();
        let first = place.source("first.bin", &bytes);
        let second = place.source("second file.txt", b"two");
        place.source("folder/inner/third.txt", b"three");
        let folder = place.from.join("folder");
        let script = format!("{} wait:3000 snap quit", hover_and_drop(wait));
        let report = drive(&place.to, shell, args, &[&first, &second, &folder], &script);
        // The zone named the whole folder before the files were let go.
        let named = place.to.display().to_string().replace('\\', r"\\");
        assert!(
            report.contains(&format!("Copy to project-a {named}")),
            "{report}"
        );
        let read = |path: &str| fs::read(place.to.join(path)).expect("a copy");
        assert_eq!(read("first.bin"), bytes, "{name}");
        assert_eq!(read("second file.txt"), b"two");
        assert_eq!(read("folder/inner/third.txt"), b"three");
        let told = "Copy to project-a: copied 3, overwritten 0, skipped 0, failed 0";
        assert!(report.contains(told), "{report}");
        // The files of the source stay: it was a copy.
        assert!(first.exists() && second.exists() && folder.exists());
    }
}

#[test]
fn an_existing_file_is_overwritten_only_after_enter() {
    for (answer, expected, other) in [("Enter", "new", true), ("Esc", "old", false)] {
        let place = Place::new(&format!("conflict-{answer}"));
        let there = place.source("there.txt", b"new");
        let beside = place.source("beside.txt", b"beside");
        fs::write(place.to.join("there.txt"), "old").expect("the file in the way");
        let script = format!(
            "{} untilask wait:1500 snap {answer} wait:2000 snap quit",
            hover_and_drop(3000)
        );
        let report = drive_cmd(&place.to, &[&there, &beside], &script);
        let question = "Overwrite 1 of 2 files in project-a? Enter = overwrite, Esc = cancel";
        assert!(report.contains(question), "{report}");
        let found = fs::read_to_string(place.to.join("there.txt")).expect("the file");
        assert_eq!(found, expected, "{report}");
        // A no cancels all of the copy, the new files too.
        assert_eq!(place.to.join("beside.txt").exists(), other, "{report}");
        let told = if other {
            "copied 1, overwritten 1"
        } else {
            "Copy to project-a cancelled: nothing was copied"
        };
        assert!(report.contains(told), "{report}");
    }
}

#[test]
fn an_enter_that_comes_with_the_question_overwrites_nothing() {
    // The second run answers once the question has stood for a while.
    for (name, wait, expected) in [("early", 200, "old"), ("armed", 1500, "new")] {
        let place = Place::new(&format!("enter-{name}"));
        let there = place.source("there.txt", b"new");
        fs::write(place.to.join("there.txt"), "old").expect("the file in the way");
        let script = format!(
            "{} untilask wait:{wait} Enter wait:2000 snap quit",
            hover_and_drop(3000)
        );
        let report = drive_cmd(&place.to, &[&there], &script);
        let found = fs::read_to_string(place.to.join("there.txt")).expect("the file");
        assert_eq!(found, expected, "{name}: {report}");
        // The early one leaves the question standing.
        let question = "Overwrite 1 of 1 file in project-a?";
        if expected == "old" {
            // Seen two seconds after that Enter.
            assert!(report.contains(question), "{report}");
            assert!(!report.contains("overwritten 1"), "{report}");
        } else {
            assert!(report.contains("copied 0, overwritten 1"), "{report}");
        }
    }
}

#[test]
fn a_folder_that_is_left_between_hover_and_drop_gets_nothing() {
    let place = Place::new("moved");
    let many = place.many(6000);
    let sub = place.to.join("sub");
    fs::create_dir(&sub).expect("a folder");
    // The shell goes into a folder while the drag rests over the pane. The
    // second drag, over the zone that now names that folder, is taken.
    let script = format!(
        "wait:3000 dragenter:{COPY} untilcopy snap c d Space s u b Enter \
         wait:1500 drop:{COPY} wait:2000 snap dragenter:{COPY} untilcopy \
         drop:{COPY} wait:1800 snap cmd:transfer.cancel wait:2000 quit"
    );
    let report = drive_cmd(&place.to, &[&many], &script);
    let refused = "no longer the one that was shown";
    assert!(report.contains(refused), "{report}");
    // Nothing went into the folder that was shown, and nothing into the other
    // one before it was shown.
    assert!(!place.to.join("many").exists(), "{report}");
    assert!(report.contains("Copy to sub "), "{report}");
    // The line about the first drop does not hide how far the second copy is.
    assert!(report.contains("of 6000 files to sub"), "{report}");
}

#[test]
fn a_cancelled_copy_leaves_complete_files_only() {
    let place = Place::new("cancel");
    let many = place.many(6000);
    let script = format!(
        "{} wait:1500 dragenter:{COPY} wait:200 snap dragleave cmd:transfer.cancel wait:3000 \
         snap cmd:transfer.cancel quit",
        hover_and_drop(3000)
    );
    let report = drive_cmd(&place.to, &[&many], &script);
    let arrived = place.arrived();
    assert!(arrived < 6000, "all files arrived before the cancel");
    assert!(report.contains("Copy to project-a cancelled: "), "{report}");
    // While it ran there was no zone to start another one.
    let busy = "Paste path nothing is run a copy is still running here";
    assert!(report.contains(busy), "{report}");
    assert!(
        report.contains(r#"{"command":"transfer.cancel","result":"done"}"#),
        "{report}"
    );
    // Nothing is left to cancel.
    assert!(
        report.contains(r#"{"command":"transfer.cancel","result":"disabled"}"#),
        "{report}"
    );
}

#[test]
fn closing_the_program_ends_its_copy() {
    let place = Place::new("close-program");
    let many = place.many(6000);
    let script = format!("{} wait:500 quit", hover_and_drop(3000));
    drive_cmd(&place.to, &[&many], &script);
    let arrived = place.arrived();
    assert!(arrived < 6000, "the copy was not stopped");
    // And it does not go on.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(place.arrived(), arrived);
}

#[test]
fn closing_the_pane_ends_its_copy_while_the_program_goes_on() {
    let place = Place::new("close-pane");
    let many = place.many(6000);
    // The drop is on the left pane, which has the focus from then on.
    let script = format!(
        "cmd:pane.split:right {} wait:500 cmd:pane.close wait:500 Enter wait:12000 quit",
        hover_and_drop(3000)
    );
    let mut driver = start(&place.to, &system("cmd.exe"), &["/d"], &[&many], &script);
    // Until no file has been added for a while.
    let there = || fs::read_dir(place.to.join("many")).map_or(0, Iterator::count);
    let (mut count, mut since) = (0, Instant::now());
    while count == 0 || since.elapsed() < Duration::from_secs(3) {
        assert!(!driver.ended(), "the copy went on until the program ended");
        std::thread::sleep(Duration::from_millis(100));
        let now = there();
        if now != count {
            (count, since) = (now, Instant::now());
        }
    }
    assert!(!driver.ended(), "the copy went on until the program ended");
    assert!(count < 6000, "the copy was not stopped");
    driver.finish();
    assert_eq!(place.arrived(), count);
}

#[test]
fn nothing_is_copied_while_a_program_runs_in_the_pane() {
    let place = Place::new("busy");
    let file = place.source("first.txt", b"one");
    let dropped = hover_and_drop_where_nothing_copies(3500);
    let script = format!("{dropped} wait:2500 snap quit");
    // A shell inside the shell of the pane.
    let report = drive(
        &place.to,
        &system("cmd.exe"),
        &["/d", "/k", "cmd /d"],
        &[&file],
        &script,
    );
    assert!(report.contains("a program is running here"), "{report}");
    assert!(!place.to.join("first.txt").exists(), "{report}");
}

#[test]
fn nothing_is_copied_on_the_alternate_screen() {
    let place = Place::new("alternate");
    let file = place.source("first.txt", b"one");
    let dropped = hover_and_drop_where_nothing_copies(3500);
    let script = format!("{dropped} wait:2500 snap quit");
    let report = drive(
        &place.to,
        &system("cmd.exe"),
        &["/d", "/k", "echo \u{1b}[?1049h"],
        &[&file],
        &script,
    );
    assert!(report.contains("a program is running here"), "{report}");
    assert!(!report.contains("Copy to "), "{report}");
    assert!(!place.to.join("first.txt").exists(), "{report}");
}

#[test]
fn the_paste_zone_types_the_path_and_copies_nothing() {
    let place = Place::new("paste");
    let file = place.source("first.txt", b"one");
    let script = format!(
        "wait:3000 dragenter:{PASTE} wait:1500 dragover:{PASTE} snap drop:{PASTE} \
         wait:2500 snap quit"
    );
    let report = drive_cmd(&place.to, &[&file], &script);
    assert!(report.contains(r#""hot":"paste""#), "{report}");
    assert!(report.contains("first.txt"), "{report}");
    assert!(!place.to.join("first.txt").exists(), "{report}");
}

const DISTRO: &str = "Ubuntu-22.04";

/// What a program of the distribution printed; `None` if it cannot be run or
/// does not end.
fn linux(args: &[&str]) -> Option<String> {
    let child = Command::new(system("wsl.exe"))
        .args(["-d", DISTRO, "-e"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut child = Own(child);
    // Little is printed by any of them, which the pipe holds.
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.0.try_wait().ok()? {
            break status;
        }
        if started.elapsed() > Duration::from_secs(60) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut printed = String::new();
    child.0.stdout.take()?.read_to_string(&mut printed).ok()?;
    status.success().then(|| printed.trim().to_owned())
}

/// A folder made here inside the distribution, removed at the end.
struct Inside(String);

impl Inside {
    const PREFIX: &str = "/tmp/t3k-drop-test-";

    fn new() -> Option<Self> {
        let template = format!("{}XXXXXX", Self::PREFIX);
        let made = linux(&["mktemp", "-d", &template])?;
        // Built only for what may be removed again.
        Self::ours(&made).then(|| Self(made))
    }

    /// Whether `folder` is one that the template above makes, and nothing that
    /// leads elsewhere.
    fn ours(folder: &str) -> bool {
        folder.strip_prefix(Self::PREFIX).is_some_and(|random| {
            random.len() == 6 && random.chars().all(|ch| ch.is_ascii_alphanumeric())
        })
    }

    fn windows(&self, name: &str) -> PathBuf {
        let folder = self.0.replace('/', r"\");
        PathBuf::from(format!(r"\\wsl.localhost\{DISTRO}{folder}\{name}"))
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        // By the exact name that `mktemp` gave, and by no other.
        if Self::ours(&self.0) {
            let _ = linux(&["rm", "-rf", "--", &self.0]);
        }
    }
}

#[test]
fn only_a_folder_of_the_template_is_removed_inside_wsl() {
    assert!(Inside::ours("/tmp/t3k-drop-test-a1B2c3"));
    for other in [
        "",
        "/",
        "/tmp",
        "/tmp/t3k-drop-test-",
        "/tmp/t3k-drop-test-abc",
        "/tmp/t3k-drop-test-a1B2c3/..",
        "/tmp/t3k-drop-test-a1/../",
        "/tmp/t3k-drop-test-a1B2c3 /home",
        "/tmp/t3k-drop-test-a1B2c3\n/home",
        "/tmp/t3k-drop-test-../../",
        "/tmp/t3k-probe-a1B2c3",
    ] {
        assert!(!Inside::ours(other), "{other:?}");
    }
}

#[test]
fn files_reach_a_folder_of_wsl_behind_a_link_and_a_script_stays_executable() {
    let Some(inside) = Inside::new() else {
        eprintln!("skipped: {DISTRO} cannot be run");
        return;
    };
    let folder = &inside.0;
    let (real, link) = (format!("{folder}/real"), format!("{folder}/link"));
    let script_there = format!("{real}/run.sh");
    linux(&["mkdir", &real]).expect("a folder");
    linux(&["ln", "-s", "real", &link]).expect("a link");
    fs::write(inside.windows(r"real\run.sh"), "old\n").expect("the file in the way");
    linux(&["chmod", "755", &script_there]).expect("a mode");

    let place = Place::new("wsl");
    let script = place.source("run.sh", b"new\n");
    let added = place.source("added.txt", b"added");
    let keys = format!(
        "wait:6000 c d Space l i n k Enter wait:1500 \
         dragenter:{COPY} untilcopy snap drop:{COPY} \
         untilask wait:1500 snap Enter wait:4000 snap quit"
    );
    let report = drive(
        &place.to,
        &system("wsl.exe"),
        &["-d", DISTRO, "--cd", folder],
        &[&script, &added],
        &keys,
    );
    // The shell reported the way through the link.
    assert!(
        report.contains(&format!(r#""directory":"{DISTRO}:{link}""#)),
        "{report}"
    );
    // Named by where the files really go.
    assert!(
        report.contains(&format!("Copy to real {DISTRO}:{real}")),
        "{report}"
    );
    assert!(
        report.contains("Overwrite 1 of 2 files in real?"),
        "{report}"
    );
    assert_eq!(
        linux(&["cat", &script_there]).as_deref(),
        Some("new"),
        "{report}"
    );
    let mode = linux(&["stat", "-c", "%a", &script_there]);
    assert_eq!(mode.as_deref(), Some("755"), "{report}");
    let added = linux(&["cat", &format!("{real}/added.txt")]);
    assert_eq!(added.as_deref(), Some("added"), "{report}");
    // No file of Windows about where a copy came from.
    let listed = linux(&["ls", "-A", &real]);
    assert_eq!(listed.as_deref(), Some("added.txt\nrun.sh"), "{report}");
}

/// The frames drawn at each snapshot of a report.
fn frames(report: &str) -> Vec<u64> {
    let counts = report.split(r#""frames":"#).skip(1).filter_map(|rest| {
        // A count of one window has its messages after it.
        let (number, after) = rest.split_once(',')?;
        let of_all = after.starts_with(r#""pty_resizes":"#);
        number.parse().ok().filter(|_| of_all)
    });
    counts.collect()
}

#[test]
fn a_frame_is_drawn_only_when_the_pointer_changes_zones() {
    let place = Place::new("frames");
    let file = place.source("first.txt", b"one");
    let moves: String = (0..200)
        .map(|step| format!(" dragover:{},{}", 3 + step % 40, 3 + step % 20))
        .collect();
    let script = format!(
        "wait:3000 dragenter:{COPY} wait:1500 dragover:{COPY} wait:1500 snap{moves} wait:500 snap \
         dragover:{PASTE} wait:500 snap dragover:{COPY} wait:500 snap dragleave quit"
    );
    let report = drive_cmd(&place.to, &[&file], &script);
    let frames = frames(&report);
    // The four snapshots; the state at the end follows them.
    assert!(frames.len() >= 4, "{report}");
    assert_eq!(frames[1], frames[0], "{report}");
    assert_eq!(frames[2], frames[1] + 1, "{report}");
    assert_eq!(frames[3], frames[2] + 1, "{report}");
}

#[test]
fn closing_a_pane_that_copies_asks_and_esc_lets_the_copy_go_on() {
    let place = Place::new("close-ask");
    let many = place.many(6000);
    let script = format!(
        "cmd:pane.split:right {} wait:300 cmd:pane.close wait:800 snap Esc wait:1500 snap \
         cmd:pane.close wait:800 Enter wait:3000 snap quit",
        hover_and_drop(3000)
    );
    let report = drive_cmd_set(&place, ASKS, &[&many], &script);
    // The snapshot of the drag, the two of the script, then closed and the end.
    let shown = overlays(&report);
    let question = "Close this pane and cancel its copy? Enter = close, Esc = keep";
    assert_eq!(shown[1], question, "{report}");
    assert!(shown[2].contains("of 6000 files to project-a"), "{report}");
    assert_eq!(shown.len(), 3, "the pane was not closed: {report}");
    let arrived = place.arrived();
    assert!(arrived < 6000, "the copy was not stopped");
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(place.arrived(), arrived);
}

#[test]
fn a_copy_that_waits_is_asked_about_and_its_question_is_read_anew_after_that() {
    let place = Place::new("close-waiting");
    let there = place.source("there.txt", b"new");
    fs::write(place.to.join("there.txt"), "old").expect("the file in the way");
    // The Enter right after the Esc is too early for the question that comes
    // back, however long it stood before the other one covered it.
    let script = format!(
        "cmd:pane.split:right {} untilask wait:1500 cmd:pane.close wait:1000 snap Esc Enter \
         wait:1500 snap cmd:pane.close wait:800 Enter wait:2000 snap quit",
        hover_and_drop(3000)
    );
    let report = drive_cmd_set(&place, ASKS, &[&there], &script);
    let shown = overlays(&report);
    assert!(shown[1].starts_with("Close"), "{report}");
    assert!(shown[1].contains("copy"), "{report}");
    let overwrite = "Overwrite 1 of 1 file in project-a?";
    assert!(shown[2].starts_with(overwrite), "{report}");
    assert_eq!(shown.len(), 3, "the pane was not closed: {report}");
    let found = fs::read_to_string(place.to.join("there.txt")).expect("the file");
    assert_eq!(found, "old", "{report}");
}

#[test]
fn a_question_that_left_the_screen_with_its_tab_is_read_anew() {
    let place = Place::new("tab-away");
    let there = place.source("there.txt", b"new");
    fs::write(place.to.join("there.txt"), "old").expect("the file in the way");
    let script = format!(
        "{} untilask wait:1500 cmd:tab.new wait:500 cmd:tab.previous Enter wait:300 snap \
         wait:1500 Enter wait:2000 snap quit",
        hover_and_drop(3000)
    );
    let report = drive_cmd(&place.to, &[&there], &script);
    let shown = overlays(&report);
    // The first Enter left the question standing.
    assert!(shown[1].starts_with("Overwrite 1 of 1 file"), "{report}");
    assert!(report.contains("copied 0, overwritten 1"), "{report}");
}

#[test]
fn a_message_during_a_copy_stays_over_its_progress() {
    let place = Place::new("message");
    let many = place.many(6000);
    // Reading the settings again says what is wrong with them on the pane that
    // copies.
    let settings = r#"{"confirm_close":"never","no_such_setting":1}"#;
    let script = format!(
        "{} wait:1200 cmd:settings.reload wait:1500 snap cmd:transfer.cancel quit",
        hover_and_drop(3000)
    );
    let report = drive_cmd_set(&place, settings, &[&many], &script);
    let shown = overlays(&report);
    // The copy went on meanwhile.
    assert!(shown[1].contains("no_such_setting"), "{report}");
    assert!(report.contains(r#""phase":"copying""#), "{report}");
}

#[test]
fn a_question_that_named_a_copy_is_asked_anew_when_the_copy_is_over() {
    let place = Place::new("close-ended");
    let many = place.many(6000);
    let script = format!(
        "cmd:pane.split:right {} wait:300 cmd:pane.close wait:800 snap wait:40000 snap quit",
        hover_and_drop(3000)
    );
    let report = drive_cmd_set(&place, ASKS, &[&many], &script);
    assert_eq!(place.arrived(), 6000, "the copy did not end: {report}");
    let shown = overlays(&report);
    let question = "Close this pane and cancel its copy? Enter = close, Esc = keep";
    assert_eq!(shown[1], question, "{report}");
    let after = "Close this pane? Its program is still running. Enter = close, Esc = keep";
    assert_eq!(shown[2], after, "{report}");
}

/// The pane that is asked about has ended and only its copy goes on, so that
/// nothing is left to lose when that is over. The question is on the pane with
/// the shell, which must not get the Enter that was meant for it.
#[test]
fn a_question_stays_when_all_it_named_is_over_and_its_enter_reaches_no_shell() {
    let place = Place::new("close-kept");
    let many = place.many(6000);
    let script = format!(
        "wait:2000 cmd:tab.new wait:2000 {} wait:500 text:exit\\s1\\r wait:800 cmd:tab.previous \
         wait:300 tabclose:2 wait:800 snap wait:40000 snap Enter wait:2000 snap quit",
        hover_and_drop(1000)
    );
    let report = drive_cmd_set(&place, ASKS, &[&many], &script);
    assert_eq!(place.arrived(), 6000, "the copy did not end: {report}");
    let taken: Vec<&str> = report.split(r#"{"layout":"#).skip(1).collect();
    let asked = |snap: &str| {
        let key = r#""question":{"#;
        snap.find(key).map(|at| {
            let rest = &snap[at + key.len()..];
            rest[..rest.find('}').expect("its end")].to_owned()
        })
    };
    let first = asked(taken[1]).unwrap_or_else(|| panic!("asked: {report}"));
    assert!(first.contains("cancel a copy to project-a?"), "{report}");
    let second = asked(taken[2]).expect("still asked");
    let plain = r#"Close tab 2 \"cmd\"? Enter = close, Esc = keep"#;
    assert!(second.contains(plain), "{report}");
    assert_eq!(asked(taken[3]), None, "{report}");
    // One tab is left, and its shell has had no Enter: one prompt, as before.
    let tabs = |snap: &str| snap.matches(r#","zoomed":"#).count();
    assert_eq!((tabs(taken[2]), tabs(taken[3])), (2, 1), "{report}");
    let prompts = |snap: &str| snap.matches("project-a>\"").count();
    assert_eq!(prompts(taken[3]), 1, "{report}");
}

#[test]
fn a_question_asked_before_a_copy_starts_names_it_then() {
    let place = Place::new("close-early");
    let many = place.many(6000);
    // The question comes before the drop has been looked into.
    let script = format!(
        "cmd:pane.split:right {} cmd:pane.close wait:1500 snap Esc cmd:transfer.cancel quit",
        hover_and_drop(3000)
    );
    let report = drive_cmd_set(&place, ASKS, &[&many], &script);
    let shown = overlays(&report);
    let question = "Close this pane and cancel its copy? Enter = close, Esc = keep";
    assert_eq!(shown[1], question, "{report}");
}

/// Whether a line of a pane in the report is `text` and nothing else.
fn has_line(snap: &str, text: &str) -> bool {
    let lines = snap.split(r#""lines":[""#).skip(1);
    lines
        .filter_map(|rest| rest.split(r#""]"#).next())
        .any(|lines| lines.split(r#"",""#).any(|line| line.trim_end() == text))
}

fn snapshots(report: &str) -> Vec<&str> {
    report.split(r#"{"layout":"#).skip(1).collect()
}

#[test]
fn a_drop_on_the_half_still_being_checked_copies_once_the_look_answers() {
    let place = Place::new("checking");
    let there = place.source("there.txt", b"new");
    fs::write(place.to.join("there.txt"), "old").expect("the file in the way");
    // The driver sends this Enter only while a question is up.
    let script = format!(
        "wait:3000 slowlook:2000 dragenter:{COPY} snap drop:{COPY} untilask wait:1500 \
         Enter wait:2000 snap quit"
    );
    let report = drive_cmd(&place.to, &[&there], &script);
    let taken = snapshots(&report);
    assert!(
        taken[0].contains("Copy checking what runs here"),
        "{report}"
    );
    let found = fs::read_to_string(place.to.join("there.txt")).expect("the file");
    assert_eq!(found, "new", "{report}");
    assert!(report.contains("copied 0, overwritten 1"), "{report}");
}

/// Regression: an Enter typed before the question about overwriting was there
/// went to the shell and ran what stood on its line.
#[test]
fn an_enter_between_the_drop_and_the_question_reaches_neither() {
    let place = Place::new("early-enter");
    let there = place.source("there.txt", b"new");
    fs::write(place.to.join("there.txt"), "old").expect("the file in the way");
    let script = format!(
        "wait:3000 slowlook:2000 text:echo\\sran dragenter:{COPY} untilcopy drop:{COPY} \
         Enter C-m C-j wait:500 snap untilask wait:1500 snap Enter wait:2000 snap quit"
    );
    let report = drive_cmd(&place.to, &[&there], &script);
    let taken = snapshots(&report);
    for snap in &taken[..3] {
        assert!(!has_line(snap, "ran"), "{report}");
    }
    let question = "Overwrite 1 of 1 file in project-a?";
    assert!(!taken[0].contains(question), "{report}");
    assert!(taken[1].contains(question), "{report}");
    let found = fs::read_to_string(place.to.join("there.txt")).expect("the file");
    assert_eq!(found, "new", "{report}");
}

#[test]
fn enter_is_the_shells_again_once_a_copy_asks_nothing() {
    let place = Place::new("enter-after");
    let file = place.source("there.txt", b"new");
    // The line is typed before the drop: a path that the drop typed after all
    // would be an argument of `echo`, and nothing that the line end runs.
    let script = format!(
        "wait:3000 text:echo\\sran dragenter:{COPY} untilcopy snap drop:{COPY} wait:3000 \
         Enter wait:1500 snap quit"
    );
    let report = drive_cmd(&place.to, &[&file], &script);
    let taken = snapshots(&report);
    assert!(place.to.join("there.txt").exists(), "{report}");
    let last = taken.last().expect("a snapshot");
    assert!(has_line(last, "ran"), "{report}");
}
