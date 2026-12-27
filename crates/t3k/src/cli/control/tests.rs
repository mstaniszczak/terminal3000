use std::cell::Cell;
use std::os::windows::ffi::OsStringExt;

use super::super::{Command, parse_with};
use super::*;

/// A machine with a current directory, a `PATH` and these files.
struct Fake {
    path: &'static str,
    files: &'static [&'static str],
    /// How often the current directory was asked for.
    asked: Cell<u32>,
}

const CURRENT: &str = r"D:\work\project-a";

impl Default for Fake {
    fn default() -> Self {
        Self {
            path: r"C:\tools;.;relative;C:\Program Files\node",
            files: &[
                r"C:\tools\git.exe",
                r"C:\tools\old.com",
                r"C:\tools\python3.11.exe",
                r"C:\Program Files\node\node.exe",
                r"C:\Program Files\node\npm.cmd",
                r"D:\work\project-a\local.exe",
                r".\local.exe",
                r"relative\local.exe",
            ],
            asked: Cell::new(0),
        }
    }
}

impl Lookup for Fake {
    fn current_dir(&self) -> Result<PathBuf, String> {
        self.asked.set(self.asked.get() + 1);
        Ok(PathBuf::from(CURRENT))
    }

    fn search_path(&self) -> Option<OsString> {
        Some(self.path.into())
    }

    fn is_file(&self, path: &Path) -> bool {
        self.files.iter().any(|file| Path::new(file) == path)
    }
}

fn run(args: &[&str]) -> Result<Invocation, ParseError> {
    match parse_with(args.iter().map(OsString::from), &Fake::default())? {
        Command::Control(invocation) => Ok(invocation),
        other => panic!("not a user command: {other:?}"),
    }
}

fn parsed(args: &[&str]) -> Invocation {
    run(args).unwrap_or_else(|error| panic!("{args:?}: {error}"))
}

/// The message of a refused command line.
fn refused(args: &[&str]) -> String {
    match run(args) {
        Ok(invocation) => panic!("{args:?} was taken: {invocation:?}"),
        Err(error) => error.to_string(),
    }
}

/// The pane of `new-window` with these options.
fn pane(args: &[&str]) -> PaneArgs {
    let mut all = vec!["new-window"];
    all.extend_from_slice(args);
    match parsed(&all) {
        Invocation::NewWindow { pane } => pane,
        other => panic!("{other:?}"),
    }
}

fn program_of(args: &[&str]) -> (PathBuf, Vec<String>) {
    match pane(args).start {
        Start::Program { program, args } => (program, args),
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_command_without_options() {
    assert_eq!(
        parsed(&["open", "--layout", "project-a"]),
        Invocation::Open {
            layout: LayoutRef::Name("project-a".into())
        }
    );
    assert_eq!(
        parsed(&["save-layout", "project-a"]),
        Invocation::SaveLayout {
            layout: LayoutRef::Name("project-a".into()),
            window: None,
            force: false,
        }
    );
    assert_eq!(
        parsed(&["new-window"]),
        Invocation::NewWindow {
            pane: PaneArgs::default()
        }
    );
    assert_eq!(
        parsed(&["new-tab"]),
        Invocation::NewTab {
            window: None,
            tab_name: None,
            tab_color: None,
            pane: PaneArgs::default(),
        }
    );
    assert_eq!(
        parsed(&["split"]),
        Invocation::Split {
            target: None,
            side: Side::Right,
            size: None,
            pane: PaneArgs::default(),
        }
    );
    for verb in Verb::ALL {
        assert_eq!(Verb::from_word(verb.word()), Some(verb));
    }
    assert_eq!(parsed(&["split"]).verb(), "split");
}

#[test]
fn every_option() {
    assert_eq!(
        parsed(&["save-layout", "--force", "--window", "w2", "my layout"]),
        Invocation::SaveLayout {
            layout: LayoutRef::Name("my layout".into()),
            window: WindowId::new(2),
            force: true,
        }
    );
    assert_eq!(
        parsed(&[
            "new-tab",
            "--window",
            "w1",
            "--tab-name",
            "project-a",
            "--tab-color",
            "blue",
            "--cwd",
            r"C:\x",
            "--shell",
            "wsl:Ubuntu-22.04",
            "--name",
            "tests",
            "--color",
            "#A0b1C2",
            "--jump",
            "9",
            "--no-focus",
            "--run",
            "npm test",
        ]),
        Invocation::NewTab {
            window: WindowId::new(1),
            tab_name: Some("project-a".into()),
            tab_color: Some(Tint::Blue),
            pane: PaneArgs {
                cwd: Some(r"C:\x".into()),
                shell: Some("wsl:Ubuntu-22.04".into()),
                name: Some("tests".into()),
                color: Some(Tint::Custom(0xA0, 0xB1, 0xC2)),
                jump: Some(9),
                no_focus: true,
                start: Start::Run(RunLine::Text("npm test".into())),
            },
        }
    );
    for (flag, side) in [
        ("--right", Side::Right),
        ("--down", Side::Down),
        ("--left", Side::Left),
        ("--up", Side::Up),
    ] {
        assert_eq!(
            parsed(&["split", "--pane", "p12", flag, "--size", "30"]),
            Invocation::Split {
                target: PaneId::new(12),
                side,
                size: Some(30),
                pane: PaneArgs::default(),
            }
        );
    }
    assert_eq!(pane(&["--run", "-"]).start, Start::Run(RunLine::Stdin));
}

#[test]
fn focus_takes_exactly_one_target() {
    let target = |args: &[&str]| match parsed(args) {
        Invocation::Focus { target } => target,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        target(&["focus", "--pane", "p3"]),
        FocusTarget::Pane(PaneId::new(3).expect("an id"))
    );
    assert_eq!(
        target(&["focus", "--tab", "t3"]),
        FocusTarget::Tab(TabId::new(3).expect("an id"))
    );
    assert_eq!(
        target(&["focus", "--window", "w1"]),
        FocusTarget::Window(WindowId::new(1).expect("an id"))
    );
    assert_eq!(target(&["focus", "--jump", "3"]), FocusTarget::Jump(3));
    for args in [
        &["focus"][..],
        &["focus", "--pane", "p1", "--tab", "t1"],
        &["focus", "--jump", "1", "--window", "w1"],
    ] {
        assert!(refused(args).contains("exactly one"), "{args:?}");
    }
}

#[test]
fn what_does_not_belong_to_a_command_is_refused() {
    for args in [
        &["open", "--force"][..],
        &["open", "project-a"],
        &["open", "--layout", "a", "--window", "w1"],
        &["save-layout", "a", "--layout", "b"],
        &["save-layout", "-f"],
        &["new-window", "--window", "w1"],
        &["new-window", "--tab-name", "x"],
        &["new-window", "extra"],
        &["new-tab", "--pane", "p1"],
        &["new-tab", "--size", "30"],
        &["split", "--window", "w1"],
        &["split", "-h"],
        &["split", "-d"],
        &["focus", "--no-focus"],
        &["focus", "--", "git"],
        &["open", "--", "git"],
    ] {
        let message = refused(args);
        assert!(
            message.starts_with("unknown argument"),
            "{args:?}: {message}"
        );
    }
    assert!(refused(&["save-layout", "a", "b"]).starts_with("unexpected argument 'b'"));
    assert_eq!(
        refused(&["split", "--size=30"]),
        "write '--size 30', not '--size=30'"
    );
    let lone = OsString::from_wide(&[0xD800]);
    for args in [
        vec!["split".into(), lone.clone()],
        vec!["split".into(), "--name".into(), lone.clone()],
        vec!["split".into(), "--".into(), lone.clone()],
        vec!["split".into(), "--".into(), "git".into(), lone],
    ] {
        assert!(parse_with(args, &Fake::default()).is_err());
    }
}

#[test]
fn missing_and_repeated_options() {
    assert_eq!(refused(&["open"]), "'open' needs --layout");
    assert_eq!(
        refused(&["save-layout", "--force"]),
        "'save-layout' needs a name or a path"
    );
    for args in [
        &["open", "--layout"][..],
        &["save-layout", "a", "--window"],
        &["new-tab", "--tab-name"],
        &["new-tab", "--tab-color"],
        &["split", "--pane"],
        &["split", "--size"],
        &["split", "--cwd"],
        &["split", "--shell"],
        &["split", "--name"],
        &["split", "--color"],
        &["split", "--jump"],
        &["split", "--run"],
        &["focus", "--tab"],
    ] {
        assert!(refused(args).contains("needs a value"), "{args:?}");
    }
    assert!(refused(&["split", "--"]).contains("needs a program"));
    assert!(refused(&["split", "--color"]).contains("quote '#rrggbb'"));
    for args in [
        &["split", "--name", "a", "--name", "b"][..],
        &["split", "--right", "--right"],
        &["split", "--no-focus", "--no-focus"],
        &["save-layout", "a", "--force", "--force"],
        &["focus", "--jump", "1", "--jump", "2"],
    ] {
        assert!(refused(args).contains("more than once"), "{args:?}");
    }
    assert!(refused(&["split", "--right", "--down"]).contains("exclude each other"));
}

#[test]
fn a_value_that_is_an_option_is_refused() {
    // PowerShell 5.1 drops an empty argument: `--name '' --jump 2`.
    for args in [
        &["split", "--name", "--jump", "2"][..],
        &["split", "--run", "--no-focus"],
        &["split", "--cwd", "--name"],
        &["split", "--shell", "--"],
        &["new-tab", "--tab-name", "--tab-color", "red"],
        &["open", "--layout", "--x"],
    ] {
        let message = refused(args);
        assert!(
            message.contains("PowerShell drops an empty ''"),
            "{args:?}: {message}"
        );
    }
}

#[test]
fn values_out_of_range_are_refused() {
    for size in ["0", "100", "30%", "+30", "-1", "3.5", "", "half"] {
        assert!(
            refused(&["split", "--size", size]).contains("percent"),
            "{size:?}"
        );
    }
    for jump in ["0", "10", "+1", "a", ""] {
        assert!(
            refused(&["split", "--jump", jump]).contains("1 to 9"),
            "{jump:?}"
        );
        assert!(
            refused(&["focus", "--jump", jump]).contains("1 to 9"),
            "{jump:?}"
        );
    }
    for (flag, id) in [("--pane", "t1"), ("--pane", "p0"), ("--pane", "12")] {
        assert!(refused(&["split", flag, id]).contains("like p1"), "{id}");
    }
    assert!(refused(&["focus", "--window", "p1"]).contains("like w1"));
    assert!(refused(&["split", "--color", "grey"]).contains("one of: red"));
    for name in ["Red", "#abc", "none"] {
        refused(&["new-tab", "--tab-color", name]);
    }
    let long = "n".repeat(MAX_NAME_CHARS + 1);
    assert!(refused(&["split", "--name", &long]).contains("longer than 60"));
    assert!(refused(&["new-tab", "--tab-name", &long]).contains("longer than 60"));
    let fits = "ż".repeat(MAX_NAME_CHARS);
    assert_eq!(pane(&["--name", &fits]).name, Some(fits));
    for args in [
        &["split", "--name", ""][..],
        &["split", "--shell", ""],
        &["split", "--run", ""],
        &["split", "--cwd", ""],
    ] {
        assert!(refused(args).contains("is empty"), "{args:?}");
    }
    for text in ["a\nb", "a\tb", "a\u{1b}b", "a\0b"] {
        assert!(refused(&["split", "--run", text]).contains("control character"));
        assert!(refused(&["split", "--name", text]).contains("control character"));
    }
    assert!(refused(&["split", "--run", &"r".repeat(MAX_RUN_CHARS + 1)]).contains("longer"));
}

#[test]
fn the_shell_and_the_directory_have_a_length_limit() {
    let shell = "s".repeat(MAX_SHELL_CHARS);
    assert_eq!(pane(&["--shell", &shell]).shell.as_deref(), Some(&*shell));
    let longer = format!("{shell}s");
    assert!(refused(&["split", "--shell", &longer]).contains("longer than 68"));
    let cwd = format!(r"C:\{}", "d".repeat(MAX_PATH_CHARS - 3));
    assert_eq!(pane(&["--cwd", &cwd]).cwd.as_deref(), Some(&*cwd));
    let longer = format!("{cwd}d");
    assert!(refused(&["split", "--cwd", &longer]).contains("longer than 1024"));
}

#[test]
fn control_characters_are_refused_in_every_text() {
    for text in ["a\nb", "a\rb", "a\tb", "a\u{1b}b", "a\0b", "a\u{7f}b"] {
        for args in [
            ["split", "--cwd", text],
            ["split", "--shell", text],
            ["new-tab", "--tab-name", text],
        ] {
            let message = refused(&args);
            assert!(message.contains("control character"), "{args:?}: {message}");
        }
    }
}

#[test]
fn a_directory_is_kept_as_typed_or_made_absolute() {
    for kept in [
        r"C:\x",
        r"C:\a\..\b\",
        "C:/a/b",
        r"\\server\share\dir",
        "//server/share",
        "/home/user/project-a",
        "~",
    ] {
        let fake = Fake::default();
        let args = ["new-window", "--cwd", kept].map(OsString::from);
        let Ok(Command::Control(Invocation::NewWindow { pane })) = parse_with(args, &fake) else {
            panic!("{kept}");
        };
        assert_eq!(pane.cwd.as_deref(), Some(kept));
        assert_eq!(fake.asked.get(), 0, "{kept}");
    }
    for (typed, full) in [
        ("web", r"D:\work\project-a\web"),
        (".", r"D:\work\project-a"),
        (r"..\project-b", r"D:\work\project-b"),
        (r"\temp", r"D:\temp"),
        (r"a\~b", r"D:\work\project-a\a\~b"),
    ] {
        assert_eq!(
            pane(&["--cwd", typed]).cwd.as_deref(),
            Some(full),
            "{typed}"
        );
    }
    assert!(refused(&["split", "--cwd", "C:dir"]).contains("give a full path"));
    for typed in ["~/project-a", r"~\x", "~user", "~~"] {
        let message = refused(&["split", "--cwd", typed]);
        assert!(message.contains(r#"only "~" alone"#), "{typed}: {message}");
    }
    // What `--cwd 'D:\my project\' --name x` becomes in PowerShell 5.1.
    let message = refused(&["split", "--cwd", r#"D:\my project" --name x"#]);
    assert!(
        message.contains("leave out the trailing backslash"),
        "{message}"
    );
}

#[test]
fn everything_after_the_separator_is_the_program_and_its_arguments() {
    let args = [
        "--name", "x", "--", "git", "--name", "a b", "", "--", "&calc", "-x.y",
    ];
    let (program, rest) = program_of(&args);
    assert_eq!(program, Path::new(r"C:\tools\git.exe"));
    assert_eq!(rest, ["--name", "a b", "", "--", "&calc", "-x.y"]);
    assert_eq!(pane(&args).name.as_deref(), Some("x"));
}

#[test]
fn a_program_is_looked_up_on_the_path_only() {
    for (word, file) in [
        ("git", r"C:\tools\git.exe"),
        ("git.exe", r"C:\tools\git.exe"),
        ("old", r"C:\tools\old.com"),
        ("python3.11", r"C:\tools\python3.11.exe"),
        ("node", r"C:\Program Files\node\node.exe"),
    ] {
        assert_eq!(program_of(&["--", word]).0, Path::new(file), "{word}");
    }
    // In the current directory and in relative entries of `PATH`, so not found.
    let message = refused(&["split", "--", "local"]);
    assert!(message.contains(r"write .\local"), "{message}");
    for (word, full) in [
        (r".\local.exe", r"D:\work\project-a\local.exe"),
        ("sub/tool.exe", r"D:\work\project-a\sub\tool.exe"),
        (r"C:\x\tool.exe", r"C:\x\tool.exe"),
    ] {
        assert_eq!(program_of(&["--", word]).0, Path::new(full), "{word}");
    }
    assert!(refused(&["split", "--", ""]).contains("needs a program"));
    assert!(refused(&["split", "--", "C:tool.exe"]).contains("give a full path"));
    assert!(refused(&["split", "--", "nothing"]).contains("not found on PATH"));
}

#[test]
fn batch_files_are_refused_with_a_hint() {
    for word in [
        "npm",
        "npm.cmd",
        "build.BAT",
        "x.cmd.",
        r".\x.bat",
        r"C:\x.cmd",
    ] {
        let message = refused(&["split", "--", word, "a&calc"]);
        assert!(message.contains("batch file"), "{word}: {message}");
        assert!(message.contains("--run"), "{word}: {message}");
    }
}

#[test]
fn a_program_excludes_run_and_shell() {
    for args in [
        &["split", "--run", "x", "--", "git"][..],
        &["split", "--shell", "cmd", "--", "git"],
    ] {
        assert!(refused(args).contains("instead of a shell"), "{args:?}");
    }
}

#[test]
fn a_layout_is_named_or_given_by_path() {
    let current = Path::new(CURRENT);
    let data = Path::new(r"C:\data\app");
    let file = |text: &str| layout_path(text, current, data).expect(text);
    for name in [
        "project-a",
        "my layout",
        "a_b.1",
        "zażółć",
        ".hidden",
        "console",
        "com10",
    ] {
        assert_eq!(
            file(name),
            data.join("layouts").join(format!("{name}.json")),
            "{name}"
        );
    }
    for (typed, full) in [
        ("a.json", r"D:\work\project-a\a.json"),
        ("A.JSON", r"D:\work\project-a\A.JSON"),
        (r".\a", r"D:\work\project-a\a"),
        ("dir/a", r"D:\work\project-a\dir\a"),
        (r"E:\l\a.json", r"E:\l\a.json"),
        (r"\\server\share\a", r"\\server\share\a"),
        // A full path is brought to the same form as a relative one.
        ("E:/l/a.json", r"E:\l\a.json"),
        (r"E:\l\.\m\..\a.json", r"E:\l\a.json"),
        (r"..\a.json", r"D:\work\a.json"),
    ] {
        let written = file(typed);
        assert_eq!(written.as_os_str(), full, "{typed}");
    }
    // Windows would not agree with itself on what these name.
    for path in [
        r"D:\work\a.",
        r"D:\work\a ",
        r"D:\work\a.json.",
        r"D:\work\a.json ",
        r"D:\work\a.\",
        r".\a.",
        "dir/a ",
        "dir/",
        r"dir\..",
        r"\\?\D:\work\a.",
    ] {
        let why = layout_path(path, current, data).expect_err(path);
        assert!(format!("{why:?}").contains("ends in a dot"), "{why:?}");
    }
    let long = "a".repeat(MAX_LAYOUT_NAME_CHARS + 1);
    for name in [
        "",
        "a.",
        "a ",
        "..",
        "a*b",
        "a?b",
        "a&b",
        "con",
        "CON",
        "nul",
        "Com1",
        "lpt9",
        "com¹",
        "aux.old",
        "con .x",
        long.as_str(),
        "C:a.json",
        r#"D:\x\" --force"#,
        "a\n.json",
    ] {
        assert!(layout_path(name, current, data).is_err(), "{name:?}");
    }
    assert!(layout_path(&long[1..], current, data).is_ok());
    assert_eq!(
        parsed(&["open", "--layout", r"sub\a.json"]),
        Invocation::Open {
            layout: LayoutRef::File(PathBuf::from(r"D:\work\project-a\sub\a.json"))
        }
    );
}

#[test]
fn the_run_line_is_one_line_in_utf_8_or_utf_16() {
    let read = |bytes: &[u8]| read_run_line(bytes);
    let wide = |text: &str| -> Vec<u8> {
        [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect()
    };
    for bytes in [
        &b"npm test"[..],
        b"npm test\n",
        b"npm test\r\n",
        b"\xEF\xBB\xBFnpm test\r\n",
    ] {
        assert_eq!(read(bytes).as_deref(), Ok("npm test"), "{bytes:?}");
    }
    assert_eq!(
        read(&wide("echo zażółć 😀\r\n")).as_deref(),
        Ok("echo zażółć 😀")
    );
    assert_eq!(read("zażółć".as_bytes()).as_deref(), Ok("zażółć"));
    let longest = "😀".repeat(MAX_RUN_CHARS);
    assert_eq!(read(&wide(&format!("{longest}\r\n"))), Ok(longest));

    let refused = |bytes: &[u8]| read(bytes).expect_err("must be refused");
    for bytes in [&b"a\nb"[..], b"a\r\nb\r\n", b"a\n\n"] {
        assert!(refused(bytes).contains("more than one line"), "{bytes:?}");
    }
    for bytes in [&b""[..], b"\r\n", b"\xEF\xBB\xBF"] {
        assert!(refused(bytes).contains("is empty"), "{bytes:?}");
    }
    for bytes in [&b"a\tb"[..], b"a\rb", b"a\0"] {
        assert!(refused(bytes).contains("control character"), "{bytes:?}");
    }
    // An OEM code page, half a UTF-16 unit, half a surrogate pair.
    for bytes in [&b"za\xbe"[..], b"\xFF\xFEa", b"\xFF\xFE\x00\xD8"] {
        assert!(refused(bytes).contains("$OutputEncoding"), "{bytes:?}");
    }
    assert!(refused(&vec![b'a'; MAX_RUN_CHARS + 1]).contains("longer"));
    assert!(refused(&vec![b'a'; 1 << 20]).contains("longer"));
}

#[test]
fn an_endless_standard_input_is_not_read_to_its_end() {
    /// Counts what is taken from a source without an end.
    struct Endless(u64);
    impl std::io::Read for Endless {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let read = std::io::repeat(b'a').read(buffer)?;
            self.0 += read as u64;
            Ok(read)
        }
    }

    let mut input = Endless(0);
    let error = read_run_line(&mut input).expect_err("too long");
    assert!(error.contains("longer"), "{error}");
    assert!(input.0 <= MAX_RUN_CHARS as u64 * 4 + 9, "{} bytes", input.0);
}

/// The Store package of PowerShell 7 puts an app execution alias on `PATH`,
/// which cannot be opened like a file.
#[test]
fn pwsh_of_this_machine_is_found_by_its_name() {
    // Skipped only where no folder of `PATH` has the name at all: a name that
    // is there and is not found is the failure this test is for.
    let on_path = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .any(|folder| folder.join("pwsh.exe").symlink_metadata().is_ok())
    });
    if !on_path {
        eprintln!("SKIPPED: PowerShell 7 is not on PATH");
        return;
    }
    let found = program("pwsh", &System).expect("it is on PATH");
    assert!(
        found.is_absolute() && found.ends_with("pwsh.exe"),
        "{found:?}"
    );
    assert_eq!(program("pwsh.exe", &System), Ok(found.clone()));
    let written = found.to_str().expect("Unicode");
    assert_eq!(program(written, &System), Ok(found.clone()));
}

#[test]
fn replies_are_ascii() {
    assert!(print_reply("{}").is_ok());
    assert_eq!(
        ascii_json(r#"{"name":"zażółć 😀","a\"b":1}"#),
        r#"{"name":"za\u017c\u00f3\u0142\u0107 \ud83d\ude00","a\"b":1}"#
    );
    assert_eq!(
        [
            EXIT_DONE,
            EXIT_REFUSED,
            EXIT_USAGE,
            EXIT_NOT_RUNNING,
            EXIT_NO_ANSWER
        ],
        [0, 1, 2, 3, 4]
    );
}
