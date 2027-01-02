//! The control commands against a running application: the developer driver
//! serves a pipe of its own, the program as a client asks on it. Its windows are
//! never activated and nothing of the user's is reached.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
/// What a command starts if it starts a program at all: never that of the user,
/// but the developer driver, which ends at once.
const UNWANTED: &str = "--run-ms\n1";
/// Generous: the first start of a shell on a busy machine takes seconds.
const LIMIT: Duration = Duration::from_secs(20);
/// The requests the running application answers in the test below; the driver
/// goes on to the user's split after the last one.
const REQUESTS: usize = 16;

fn pipe_name(tag: &str) -> String {
    format!(r"\\.\pipe\t3k-test-{}-{tag}", std::process::id())
}

/// The program as a client of `pipe`, typed in the pane `from`, a pane and the
/// stamp of its instance, or outside of any.
fn client(pipe: &str, args: &[&str], from: Option<(&str, &str)>) -> Output {
    let mut command = Command::new(EXE);
    command
        .args(args)
        .env("T3K_PIPE", pipe)
        .env("T3K_DEV_INSTANCE", UNWANTED)
        .env_remove("T3K_PANE")
        .env_remove("T3K_INSTANCE")
        .current_dir(env!("CARGO_TARGET_TMPDIR"))
        .stdin(Stdio::null());
    if let Some((pane, instance)) = from {
        command.env("T3K_PANE", pane).env("T3K_INSTANCE", instance);
    }
    command.output().expect("running the client")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The exit code and the line on standard output. While nothing serves the name
/// nothing is sent to it, so it is asked again, for [`LIMIT`] at most.
fn asked_from(pipe: &str, args: &[&str], from: Option<(&str, &str)>) -> (i32, String) {
    let started = Instant::now();
    let output = loop {
        let output = client(pipe, args, from);
        if output.status.code() != Some(3) || started.elapsed() > LIMIT {
            break output;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let code = output.status.code().expect("an exit code");
    println!(
        "t3k {args:?} -> {code}\n  out: {}\n  err: {}",
        text(&output.stdout).trim_end(),
        text(&output.stderr).trim_end()
    );
    (code, text(&output.stdout))
}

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

#[test]
fn a_command_without_a_running_instance_says_so() {
    let pipe = pipe_name("absent");
    let output = client(&pipe, &["focus", "--pane", "p1"], None);
    assert_eq!(output.status.code(), Some(3), "{}", text(&output.stderr));
    assert!(output.stdout.is_empty());
    assert!(text(&output.stderr).contains("is not running"));
}

#[test]
fn a_bad_pipe_name_is_a_usage_error() {
    let output = client("project-a", &["split"], None);
    assert_eq!(output.status.code(), Some(2), "{}", text(&output.stderr));
}

/// The part of `report` about the pane `id` in a snapshot.
fn pane_of<'a>(report: &'a str, id: &str) -> &'a str {
    let start = format!(r#"{{"id":"{id}","changes""#);
    let at = report.find(&start).expect("the pane in the snapshot");
    let rest = &report[at + start.len()..];
    &rest[..rest.find(r#"{"id":""#).unwrap_or(rest.len())]
}

#[test]
fn the_commands_act_on_a_running_instance() {
    let pipe = pipe_name("acts");
    let system = std::env::var("SystemRoot").expect("SystemRoot");
    let cmd = format!(r"{system}\System32\cmd.exe");
    let script = format!("served:{REQUESTS} cmd:pane.split:right wait:300 quit");
    let child = Command::new(EXE)
        .args(["dev", "workspace", "--pipe", &pipe, "--shell", &cmd])
        .args(["--keys", &script, "--run-ms", "30000"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("starting the driver");
    let mut driver = Own(child);
    let mut stdout = driver.0.stdout.take().expect("a pipe");
    let reader = std::thread::spawn(move || {
        let mut report = String::new();
        stdout.read_to_string(&mut report).expect("the report");
        report
    });

    let mut requests = 0;
    let mut ask = |args: &[&str], from: Option<(&str, &str)>, code: i32, reply: &[&str]| {
        requests += 1;
        let answer = asked_from(&pipe, args, from);
        assert_eq!(answer.0, code, "{args:?}: {}", answer.1);
        assert_eq!(answer.1.lines().count(), 1, "{args:?}");
        for part in reply {
            assert!(answer.1.contains(part), "{args:?}: {part}: {}", answer.1);
        }
    };
    // Written by the shell of the new pane, in the folder of the client.
    let stamp_name = format!("stamp-{}.txt", std::process::id());
    let stamp_file = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(&stamp_name);
    let _ = std::fs::remove_file(&stamp_file);
    let run = format!("echo ok-%OS%& >{stamp_name} echo %T3K_INSTANCE%");
    ask(
        &["split", "--size", "30", "--name", "tests", "--run", &run],
        None,
        0,
        &[r#""pane":"p2""#],
    );
    let started = Instant::now();
    let instance = loop {
        match std::fs::read_to_string(&stamp_file) {
            Ok(text) if text.ends_with('\n') => break text.trim().to_owned(),
            _ => assert!(started.elapsed() < LIMIT, "the line was not run"),
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let _ = std::fs::remove_file(&stamp_file);

    let first = [r#""tab":"t1","pane":"p1""#];
    ask(&["focus", "--pane", "p1"], None, 0, &first);
    // Neither becomes the shown tab: one asks for it, one comes from a pane
    // that does not have the focus. `focus --window` answers what is shown.
    ask(&["new-tab", "--no-focus"], None, 0, &[r#""pane":"p3""#]);
    ask(&["focus", "--window", "w1"], None, 0, &first);
    let background = Some(("p2", instance.as_str()));
    ask(&["new-tab"], background, 0, &[r#""pane":"p4""#]);
    ask(&["focus", "--window", "w1"], None, 0, &first);

    ask(
        &["new-window", "--name", "apart", "--no-focus"],
        None,
        0,
        &[r#""window":"w2""#, r#""pane":"p5""#],
    );
    // The window used last is still the first, also after the second was
    // brought to the front by a request.
    ask(&["new-tab", "--no-focus"], None, 0, &[r#""window":"w1""#]);
    ask(&["focus", "--window", "w2"], None, 0, &[r#""pane":"p5""#]);
    ask(&["new-tab", "--no-focus"], None, 0, &[r#""window":"w1""#]);

    ask(&["focus", "--pane", "p99"], None, 1, &["no_such_pane"]);
    ask(
        &["split", "--shell", "project-a"],
        None,
        1,
        &["unknown_shell"],
    );

    // A program instead of a shell, in a tab that is shown: the caller is not
    // known.
    ask(
        &["new-tab", "--", &cmd, "/c", "pause"],
        None,
        0,
        &[r#""pane":"p8""#],
    );
    ask(&["focus", "--window", "w1"], None, 0, &[r#""pane":"p8""#]);
    // A split of it starts the shell, and so does the user's below.
    ask(&["split"], None, 0, &[r#""pane":"p9""#]);
    ask(&["focus", "--pane", "p8"], None, 0, &[r#""pane":"p8""#]);
    assert_eq!(requests, REQUESTS);

    let started = Instant::now();
    let status = loop {
        if let Some(status) = driver.0.try_wait().expect("waiting for the driver") {
            break status;
        }
        assert!(started.elapsed() < LIMIT, "the driver did not end");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status}");
    let report = reader.join().expect("the reader");
    assert!(report.contains(r#""took_focus":false"#), "{report}");
    assert!(
        report.contains(r#""steps_total":4,"steps_run":4"#),
        "{report}"
    );
    let last = &report[report.find(r#""final":"#).expect("a final snapshot")..];

    // Typed as `%OS%`, so this is what the shell printed.
    let split = pane_of(last, "p2");
    let lines = &split[split.find(r#""lines":"#).expect("lines")..];
    assert!(lines.contains("ok-Windows_NT"), "{split}");

    assert!(pane_of(last, "p8").contains(r#""instead_of_shell":true"#));
    for shell in ["p9", "p10"] {
        let pane = pane_of(last, shell);
        assert!(pane.contains(r#""instead_of_shell":false"#), "{pane}");
        assert!(pane.contains(r#""args":[]"#), "{pane}");
    }

    // Raised once, by `focus --window w2`, and not by `new-window --no-focus`.
    let second = &last[last.find(r#""id":"w2","focus""#).expect("the window")..];
    let second = &second[..second.find('}').unwrap_or(second.len())];
    assert!(second.contains(r#""raise_requests":1"#), "{second}");
    assert!(report.contains(r#""name":"apart""#), "{report}");
}

/// A folder of this test under the build output, removed with the value. It
/// stands in for `%APPDATA%` too.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let name = format!("layouts-{}", std::process::id());
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        std::fs::create_dir_all(&folder).expect("a folder for the test");
        Self(folder)
    }

    /// The path of `name` in the folder, as it is written in a layout.
    fn quoted(&self, name: &str) -> String {
        let path = self.0.join(name).display().to_string();
        path.replace('\\', r"\\")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The client with `app_data` as `%APPDATA%`: its exit code, standard output
/// and standard error. Asked again while nothing serves the name.
fn with_data(pipe: &str, app_data: &Scratch, args: &[&str]) -> (i32, String, String) {
    let started = Instant::now();
    loop {
        let output = Command::new(EXE)
            .args(args)
            .env("T3K_PIPE", pipe)
            .env("T3K_DEV_INSTANCE", UNWANTED)
            .env("APPDATA", &app_data.0)
            .env_remove("T3K_PANE")
            .env_remove("T3K_INSTANCE")
            .current_dir(&app_data.0)
            .stdin(Stdio::null())
            .output()
            .expect("running the client");
        let code = output.status.code().expect("an exit code");
        if code != 3 || started.elapsed() > LIMIT {
            let (out, err) = (text(&output.stdout), text(&output.stderr));
            println!(
                "t3k {args:?} -> {code}\n  out: {}\n  err: {}",
                out.trim_end(),
                err.trim_end()
            );
            return (code, out, err);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn layout_in(path: &std::path::Path) -> t3k_core::layout::Layout {
    let bytes = std::fs::read(path).expect("a layout file");
    t3k_core::layout::parse(&bytes, &t3k_core::settings::Settings::default())
        .expect("a layout that reads")
}

/// `layout` without the jump slots, which only one open pane can have.
fn without_jumps(mut layout: t3k_core::layout::Layout) -> t3k_core::layout::Layout {
    fn clear(node: &mut t3k_core::layout::Node) {
        match node {
            t3k_core::layout::Node::Pane(pane) => pane.jump = None,
            t3k_core::layout::Node::Split { children, .. } => {
                children.iter_mut().for_each(|child| clear(&mut child.node));
            }
        }
    }
    let tabs = layout
        .windows
        .iter_mut()
        .flat_map(|window| &mut window.tabs);
    tabs.for_each(|tab| clear(&mut tab.root));
    layout
}

#[test]
fn layouts_are_opened_and_saved_in_a_running_instance() {
    /// What the driver answers before it ends.
    const ASKED: usize = 10;
    let scratch = Scratch::new();
    let here = scratch.quoted("");
    let here = here.trim_end_matches(['\\']);
    let pipe = pipe_name("layouts");
    let system = std::env::var("SystemRoot").expect("SystemRoot");
    let cmd = format!(r"{system}\System32\cmd.exe");
    let program = cmd.replace('\\', r"\\");
    let good = format!(
        r#"{{"version":1,"windows":[
          {{"size":{{"columns":80,"rows":24}},"active_tab":1,"tabs":[
            {{"name":"project-a","color":"blue","root":{{"split":"row","children":[
              {{"size":2,"name":"editor","shell":"cmd","cwd":"{here}","run":"echo ran>stamp-cmd.txt"}},
              {{"size":1,"split":"column","children":[
                {{"color":"orange","jump":5,"focus":true,"shell":"cmd","cwd":"{here}"}},
                {{"shell":{{"program":"{program}","args":["/c","pause"]}},"cwd":"{here}"}}
              ]}}
            ]}}}},
            {{"root":{{"shell":"powershell","cwd":"{here}","run":"Set-Content stamp-ps.txt ran"}}}}
          ]}},
          {{"size":{{"columns":70,"rows":20}},"maximized":true,"tabs":[{{"root":{{"split":"row","children":[
            {{"cwd":"{here}"}},{{}}
          ]}}}}]}}
        ]}}"#
    );
    // The second pane of its split cannot be started, so none of it is: its
    // folder is in another distribution than the one its shell starts.
    let wsl = format!(r"{system}\System32\wsl.exe").replace('\\', r"\\");
    let bad = format!(
        r#"{{"version":1,"windows":[{{"tabs":[{{"root":{{"split":"row","children":[
          {{"cwd":"{here}"}},
          {{"shell":{{"program":"{wsl}","args":["-d","Debian"]}},
            "cwd":"\\\\wsl.localhost\\Ubuntu\\home"}}
        ]}}}}]}}]}}"#
    );
    // Eight panes side by side in twenty columns: no window is made for them.
    // The comments and the trailing comma are those of a file written by hand.
    let tiny = format!(
        r#"// tiny
        {{"version":1,"windows":[{{"size":{{"columns":20,"rows":5}}, /* small */
          "tabs":[{{"root":{{"split":"row","children":[{},]}}}}]}}]}}"#,
        ["{}"; 8].join(",")
    );
    std::fs::write(scratch.0.join("tiny.json"), tiny).expect("a file");
    std::fs::write(scratch.0.join("good.json"), &good).expect("a file");
    std::fs::write(scratch.0.join("bad.json"), bad).expect("a file");

    let script = format!("served:{} quit", ASKED + 1);
    let child = Command::new(EXE)
        .args(["dev", "workspace", "--pipe", &pipe, "--shell", &cmd])
        .args(["--keys", &script, "--run-ms", "60000"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("starting the driver");
    let mut driver = Own(child);
    let mut stdout = driver.0.stdout.take().expect("a pipe");
    let reader = std::thread::spawn(move || {
        let mut report = String::new();
        stdout.read_to_string(&mut report).expect("the report");
        report
    });
    // A command such as `open` would start a program of its own if it came
    // before the driver serves.
    assert_ne!(asked_from(&pipe, &["focus", "--window", "w99"], None).0, 3);
    let ask = |args: &[&str]| with_data(&pipe, &scratch, args);
    let refused = |args: &[&str], words: &[&str]| {
        let (code, _, err) = ask(args);
        assert_eq!(code, 1, "{args:?}: {err}");
        for word in words {
            assert!(err.contains(word), "{args:?}: {word}: {err}");
        }
    };

    let (code, out, err) = ask(&["open", "--layout", "bad.json"]);
    assert_eq!(code, 1, "{err}");
    assert!(out.contains(r#""code":"bad_layout""#), "{out}");
    let place = "windows[0].tabs[0].root.children[1].cwd";
    assert!(out.contains(place) && err.contains(place), "{out}\n{err}");
    assert!(err.contains("Debian"), "{err}");
    refused(&["open", "--layout", "none.json"], &["no such layout file"]);
    let (code, out, err) = ask(&["open", "--layout", "tiny.json"]);
    assert_eq!(code, 1, "{err}");
    assert!(out.contains(r#""code":"no_room""#), "{out}");

    // The refused layouts used up no identifier.
    let (code, out, err) = ask(&["open", "--layout", "good.json"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.contains(r#""window":"w2""#) && out.contains(r#""window":"w3""#),
        "{out}"
    );
    for stamp in ["stamp-cmd.txt", "stamp-ps.txt"] {
        let started = Instant::now();
        let path = scratch.0.join(stamp);
        while !std::fs::read_to_string(&path).is_ok_and(|text| text.trim() == "ran") {
            assert!(started.elapsed() < LIMIT, "{stamp}: the line was not run");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    // By name: the folder is made beside the settings file.
    let named = scratch.0.join(r"terminal3000\layouts\project-a.json");
    let save = ["save-layout", "project-a", "--window", "w2"];
    let (code, out, err) = ask(&save);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains(r#""file":"#), "{out}");
    assert!(!out.contains(r#""layout""#), "{out}");
    let first = std::fs::read(&named).expect("the saved file");
    refused(&save, &["--force"]);
    let forced = [&save[..], &["--force"]].concat();
    assert_eq!(ask(&forced).0, 0);
    assert_eq!(std::fs::read(&named).expect("written over"), first);

    let mut wanted = layout_in(&scratch.0.join("good.json"));
    wanted.windows.truncate(1);
    assert_eq!(layout_in(&named), wanted);

    // The saved file opens again; its jump slot is taken by now.
    let (code, _, err) = ask(&["open", "--layout", "project-a"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("warning: jump slot 5 stays with"), "{err}");
    assert_eq!(
        ask(&["save-layout", r".\again.json", "--window", "w4"]).0,
        0
    );
    assert_eq!(
        without_jumps(layout_in(&scratch.0.join("again.json"))),
        without_jumps(wanted)
    );

    assert_eq!(ask(&["save-layout", r".\all.json"]).0, 0);
    let all = layout_in(&scratch.0.join("all.json"));
    assert_eq!(all.windows.len(), 4);
    let maximized: Vec<bool> = all.windows.iter().map(|w| w.maximized).collect();
    assert_eq!(maximized, [false, false, true, false]);
    let size = all.windows[2].size.expect("a size");
    assert_eq!((size.columns, size.rows), (70, 20));
    refused(
        &["save-layout", r".\none.json", "--window", "w9"],
        &["no such window", "nothing was saved"],
    );
    assert!(!scratch.0.join("none.json").exists());
    // Only the folder of a layout given by name is made.
    refused(
        &["save-layout", r".\nowhere\a.json"],
        &["cannot be written"],
    );
    assert!(!scratch.0.join("nowhere").exists());

    let started = Instant::now();
    let status = loop {
        if let Some(status) = driver.0.try_wait().expect("waiting for the driver") {
            break status;
        }
        assert!(started.elapsed() < LIMIT, "the driver did not end");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status}");
    let report = reader.join().expect("the reader");
    assert!(report.contains(r#""took_focus":false"#), "{report}");
    // A pane of a layout is told the folder of the file or none, never where
    // the client was, which is the scratch folder.
    let last = &report[report.find(r#""final":"#).expect("a final snapshot")..];
    assert!(pane_of(last, "p6").contains(r#""cwd_from":"asked""#));
    let unsaid = pane_of(last, "p7");
    assert!(unsaid.contains(r#""cwd":null"#), "{unsaid}");
    assert!(unsaid.contains(r#""cwd_from":null"#), "{unsaid}");
}
