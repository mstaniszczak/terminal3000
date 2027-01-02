use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::read::MIGRATIONS;
use super::*;
use crate::ShellCommand;

/// Version 1 with every key used. It stays as it is: later versions have to
/// read it through their migrations.
const VERSION_1: &str = r##"{
  "version": 1,
  "windows": [{
    "size": { "columns": 200, "rows": 50 },
    "maximized": false,
    "active_tab": 1,
    "tabs": [{
      "name": "project-a", "color": "blue",
      "root": { "split": "row", "children": [
        { "size": 2, "name": "agent", "color": "orange", "jump": 1, "focus": true,
          "shell": "wsl", "cwd": "/home/user/project-a", "run": "claude --continue" },
        { "size": 1, "split": "column", "children": [
          { "cwd": "D:\\work\\project-a" },
          { "shell": "cmd", "cwd": "D:\\work\\project-a\\web", "run": "npm run dev" }
        ]}
      ]}
    }]
  }]
}"##;

/// Settings with a profile `linux` that is WSL and a profile `tool` that is not.
fn settings() -> Settings {
    let wsl = ShellCommand::new(r"C:\Windows\System32\wsl.exe", ["-d", "Debian"]);
    let tool = ShellCommand::new(r"C:\tools\sh.exe", Vec::<String>::new());
    Settings {
        profiles: BTreeMap::from([("linux".to_owned(), wsl), ("tool".to_owned(), tool)]),
        ..Settings::default()
    }
}

fn read(text: &str) -> Layout {
    match parse(text.as_bytes(), &settings()) {
        Ok(layout) => layout,
        Err(problems) => panic!("{text}\n{problems:?}"),
    }
}

fn problems(text: &str) -> Vec<Problem> {
    match parse(text.as_bytes(), &settings()) {
        Ok(layout) => panic!("taken: {text}\n{layout:?}"),
        Err(problems) => problems,
    }
}

fn shown(text: &str) -> Vec<String> {
    problems(text).iter().map(ToString::to_string).collect()
}

/// The one problem of `text` is at `at`.
#[track_caller]
fn refused_at(text: &str, at: &str) -> String {
    let problems = problems(text);
    assert_eq!(problems.len(), 1, "{text}\n{problems:?}");
    assert_eq!(problems[0].at, at, "{text}\n{problems:?}");
    problems[0].text.clone()
}

/// A layout of one window of one tab with this root.
fn with_root(root: &Value) -> String {
    json!({"version": 1, "windows": [{"tabs": [{"root": root}]}]}).to_string()
}

fn with_pane(pane: &Value) -> String {
    with_root(pane)
}

fn with_window(key: &str, value: &Value) -> String {
    let mut window = json!({"tabs": [{"root": {}}, {"root": {}}]});
    window[key] = value.clone();
    json!({"version": 1, "windows": [window]}).to_string()
}

const ROOT: &str = "windows[0].tabs[0].root";

fn pane_of(node: &Node) -> &PaneSpec {
    match node {
        Node::Pane(pane) => pane,
        Node::Split { .. } => panic!("a split: {node:?}"),
    }
}

fn split_of(node: &Node) -> (Axis, &[Child]) {
    match node {
        Node::Split { axis, children } => (*axis, children),
        Node::Pane(_) => panic!("a pane: {node:?}"),
    }
}

fn one_pane(pane: PaneSpec) -> Layout {
    Layout {
        windows: vec![WindowSpec {
            size: None,
            maximized: false,
            active_tab: 0,
            tabs: vec![TabSpec {
                name: None,
                color: None,
                root: Node::Pane(Box::new(pane)),
            }],
        }],
    }
}

/// `splits` splits inside one another, alternating, with `splits + 1` panes.
fn chain(splits: usize) -> Node {
    (0..splits).fold(Node::Pane(Box::default()), |inner, level| Node::Split {
        axis: if level % 2 == 0 {
            Axis::Row
        } else {
            Axis::Column
        },
        children: vec![
            Child {
                size: 1,
                node: Node::Pane(Box::default()),
            },
            Child {
                size: 3,
                node: inner,
            },
        ],
    })
}

fn chain_json(splits: usize) -> Value {
    (0..splits).fold(
        json!({}),
        |inner, _| json!({"split": "row", "children": [{}, inner]}),
    )
}

fn row_of(panes: usize) -> Value {
    json!({"split": "row", "children": vec![json!({}); panes]})
}

#[test]
fn a_file_of_version_1_is_read() {
    let layout = read(VERSION_1);
    let window = &layout.windows[0];
    assert_eq!(
        window.size,
        Some(CellSize {
            columns: 200,
            rows: 50
        })
    );
    assert!(!window.maximized);
    assert_eq!(window.active_tab, 0);
    let tab = &window.tabs[0];
    assert_eq!(tab.name.as_deref(), Some("project-a"));
    assert_eq!(tab.color, Some(Tint::Blue));
    let (axis, children) = split_of(&tab.root);
    assert_eq!(axis, Axis::Row);
    assert_eq!((children[0].size, children[1].size), (2, 1));
    assert_eq!(
        *pane_of(&children[0].node),
        PaneSpec {
            name: Some("agent".into()),
            color: Some(Tint::Orange),
            jump: Some(1),
            focus: true,
            shell: Some(ShellRef::Profile("wsl".into())),
            cwd: Some("/home/user/project-a".into()),
            run: Some("claude --continue".into()),
        }
    );
    let (axis, below) = split_of(&children[1].node);
    assert_eq!(axis, Axis::Column);
    assert_eq!((below[0].size, below[1].size), (1, 1));
    assert_eq!(
        pane_of(&below[0].node).cwd.as_deref(),
        Some(r"D:\work\project-a")
    );
    assert_eq!(pane_of(&below[1].node).run.as_deref(), Some("npm run dev"));
}

#[test]
fn the_smallest_layout_has_one_pane_with_nothing_said() {
    assert_eq!(read(&with_pane(&json!({}))), one_pane(PaneSpec::default()));
}

#[test]
fn every_version_has_its_migration() {
    assert_eq!(MIGRATIONS.len(), VERSION as usize - 1);
}

#[test]
fn the_version_is_required_and_a_newer_one_is_refused_alone() {
    let windows = r#""windows": [{"tabs": [{"root": {}}]}]"#;
    refused_at(&format!("{{{windows}}}"), "version");
    for version in ["0", "-1", "\"1\"", "null", "0.5", "[1]"] {
        refused_at(&format!("{{\"version\": {version}, {windows}}}"), "version");
    }
    for version in ["2", "1.5", "1e30", "18446744073709551615"] {
        let text = format!("{{\"version\": {version}, \"new_key\": 1}}");
        assert!(refused_at(&text, "version").contains("newer"), "{version}");
    }
}

#[test]
fn only_a_json_object_in_utf_8_is_a_layout() {
    for text in ["[]", "1", "\"x\"", "null"] {
        assert!(refused_at(text, "file").contains("object"), "{text}");
    }
    for text in [
        "",
        "{",
        "{\"version\": 1,}",
        "// no\n{}",
        "{\"version\": 1e999}",
    ] {
        let problems = problems(text);
        assert_eq!(problems.len(), 1, "{text}");
        assert!(problems[0].at.starts_with("line "), "{}", problems[0]);
    }
    let utf_16: Vec<u8> = "{}".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let Err(problems) = parse(&utf_16, &settings()) else {
        panic!("UTF-16 taken");
    };
    assert!(problems[0].text.contains("UTF-16"));
    let Err(problems) = parse(b"{\n\"\xB9\": 1}", &settings()) else {
        panic!("not UTF-8 taken");
    };
    assert_eq!(problems[0].at, "line 2, column 2");
    let mut marked = b"\xEF\xBB\xBF".to_vec();
    marked.extend_from_slice(with_pane(&json!({})).as_bytes());
    assert!(parse(&marked, &settings()).is_ok());
}

#[test]
fn the_size_limit_is_256_kib() {
    let mut bytes = with_pane(&json!({})).into_bytes();
    bytes.resize(MAX_FILE_BYTES, b' ');
    assert!(parse(&bytes, &settings()).is_ok());
    bytes.push(b' ');
    let Err(problems) = parse(&bytes, &settings()) else {
        panic!("taken");
    };
    assert_eq!(
        problems[0].to_string(),
        "file: larger than 256 KiB",
        "{problems:?}"
    );
}

#[test]
fn an_unknown_key_is_refused_at_every_level() {
    let base = json!({"version": 1, "windows": [{
        "size": {"columns": 80, "rows": 24},
        "tabs": [{"root": {"split": "row", "children": [
            {"shell": {"program": "C:\\sh.exe"}},
            {}
        ]}}]
    }]});
    assert!(parse(base.to_string().as_bytes(), &settings()).is_ok());
    let split = "/windows/0/tabs/0/root";
    for (pointer, at) in [
        ("", "Cwd".to_owned()),
        ("/windows/0", "windows[0].Cwd".to_owned()),
        ("/windows/0/size", "windows[0].size.Cwd".to_owned()),
        ("/windows/0/tabs/0", "windows[0].tabs[0].Cwd".to_owned()),
        (split, format!("{ROOT}.Cwd")),
        (
            "/windows/0/tabs/0/root/children/0",
            format!("{ROOT}.children[0].Cwd"),
        ),
        (
            "/windows/0/tabs/0/root/children/0/shell",
            format!("{ROOT}.children[0].shell.Cwd"),
        ),
    ] {
        let mut layout = base.clone();
        layout.pointer_mut(pointer).expect("there")["Cwd"] = json!("D:\\x");
        assert!(refused_at(&layout.to_string(), &at).contains("unknown key"));
    }
    // A pane key on a split is as unknown there.
    let mut layout = base;
    layout.pointer_mut(split).expect("there")["cwd"] = json!("D:\\x");
    refused_at(&layout.to_string(), &format!("{ROOT}.cwd"));
}

#[test]
fn a_key_written_twice_is_refused() {
    let text = r#"{"version": 1, "windows": [{"tabs": [{"root":
        {"cwd": "D:\\a", "name": "cwd", "c\u0077d": "D:\\b"}}]}]}"#;
    assert_eq!(
        shown(text),
        [format!("{ROOT}.cwd: written twice in one object")]
    );
    let text = r#"{"version": 1, "version": 1, "windows": [{"tabs": [{"root": {}}]}]}"#;
    refused_at(text, "version");
    // The same key in two objects, and quotes and commas inside strings, are fine.
    read(
        r#"{"version": 1, "windows": [{"tabs": [
            {"name": "a\", \"name\": {", "root": {"name": "x,\\"}},
            {"name": "b", "root": {"name": "x"}}
        ]}]}"#,
    );
}

#[test]
fn a_window_is_checked() {
    for (key, value, at) in [
        ("size", json!(1), "size"),
        ("size", json!({"columns": 80}), "size.rows"),
        ("size", json!({"rows": 24}), "size.columns"),
        ("size", json!({"columns": 19, "rows": 24}), "size.columns"),
        ("size", json!({"columns": 1001, "rows": 24}), "size.columns"),
        ("size", json!({"columns": 80.0, "rows": 24}), "size.columns"),
        ("size", json!({"columns": 80, "rows": 4}), "size.rows"),
        ("size", json!({"columns": 80, "rows": 501}), "size.rows"),
        ("size", json!({"columns": 80, "rows": "24"}), "size.rows"),
        ("maximized", json!("true"), "maximized"),
        ("maximized", json!(null), "maximized"),
        ("active_tab", json!(0), "active_tab"),
        ("active_tab", json!(3), "active_tab"),
        ("active_tab", json!("1"), "active_tab"),
        ("active_tab", json!(-1), "active_tab"),
        ("tabs", json!({}), "tabs"),
        ("tabs", json!([]), "tabs"),
    ] {
        refused_at(&with_window(key, &value), &format!("windows[0].{at}"));
    }
    for (columns, rows) in [(20, 5), (1000, 500)] {
        let size = json!({"columns": columns, "rows": rows});
        let layout = read(&with_window("size", &size));
        assert_eq!(layout.windows[0].size, Some(CellSize { columns, rows }));
    }
    assert_eq!(
        read(&with_window("active_tab", &json!(2))).windows[0].active_tab,
        1
    );
    assert!(read(&with_window("maximized", &json!(true))).windows[0].maximized);
    refused_at(r#"{"version": 1, "windows": [{}]}"#, "windows[0].tabs");
    refused_at(r#"{"version": 1, "windows": [1]}"#, "windows[0]");
    refused_at(r#"{"version": 1, "windows": []}"#, "windows");
    refused_at(r#"{"version": 1, "windows": {}}"#, "windows");
    refused_at(r#"{"version": 1}"#, "windows");
}

#[test]
fn a_tab_is_checked() {
    let tab = |tab: Value| json!({"version": 1, "windows": [{"tabs": [tab]}]}).to_string();
    for (value, at) in [
        (json!([]), ""),
        (json!({}), ".root"),
        (json!({"root": []}), ".root"),
        (json!({"root": null}), ".root"),
        (json!({"root": {}, "name": 1}), ".name"),
        (json!({"root": {}, "name": ""}), ".name"),
        (json!({"root": {}, "color": "Blue"}), ".color"),
        (json!({"root": {}, "color": 1}), ".color"),
        (json!({"root": {"size": 1}}), ".root.size"),
    ] {
        refused_at(&tab(value), &format!("windows[0].tabs[0]{at}"));
    }
    let layout = read(&tab(json!({"root": {}, "color": "#AbCdEf"})));
    assert_eq!(
        layout.windows[0].tabs[0].color,
        Some(Tint::Custom(0xAB, 0xCD, 0xEF))
    );
}

#[test]
fn a_split_is_checked() {
    for (root, at) in [
        (json!({"children": [{}, {}]}), ".split"),
        (json!({"split": "Row", "children": [{}, {}]}), ".split"),
        (json!({"split": 1, "children": [{}, {}]}), ".split"),
        (json!({"split": "row"}), ".children"),
        (json!({"split": "row", "children": {}}), ".children"),
        (json!({"split": "row", "children": []}), ".children"),
        (json!({"split": "row", "children": [{}]}), ".children"),
        (json!({"split": "row", "children": [{}, 1]}), ".children[1]"),
        (
            json!({"split": "row", "children": [{}, {"size": 0}]}),
            ".children[1].size",
        ),
        (
            json!({"split": "row", "children": [{"size": 10001}, {}]}),
            ".children[0].size",
        ),
        (
            json!({"split": "row", "children": [{"size": 1.0}, {}]}),
            ".children[0].size",
        ),
        (
            json!({"split": "row", "children": [{"size": "1"}, {}]}),
            ".children[0].size",
        ),
    ] {
        refused_at(&with_root(&root), &format!("{ROOT}{at}"));
    }
    let root = json!({"split": "column", "children": [{"size": 10000}, {"size": 1}]});
    let layout = read(&with_root(&root));
    let (axis, children) = split_of(&layout.windows[0].tabs[0].root);
    assert_eq!(axis, Axis::Column);
    assert_eq!((children[0].size, children[1].size), (10000, 1));
}

#[test]
fn a_pane_is_checked() {
    for (key, value) in [
        ("name", json!(1)),
        ("name", json!("")),
        ("color", json!("none")),
        ("color", json!(null)),
        ("jump", json!(0)),
        ("jump", json!(10)),
        ("jump", json!(257)),
        ("jump", json!("1")),
        ("jump", json!(1.5)),
        ("focus", json!(1)),
        ("shell", json!(1)),
        ("shell", json!(null)),
        ("shell", json!([])),
        ("shell", json!("Cmd")),
        ("shell", json!("")),
        ("shell", json!("wsl:")),
        ("shell", json!("wsl:a b")),
        ("shell", json!("wsl:--shutdown")),
        ("shell", json!("wsl:-u")),
        ("shell", json!("wsl:.")),
        ("shell", json!("wsl:..")),
        ("cwd", json!(1)),
        ("cwd", json!(null)),
        ("cwd", json!("")),
        ("run", json!(["ls"])),
        ("run", json!("")),
        ("run", json!("a\nb")),
    ] {
        let mut pane = json!({});
        pane[key] = value;
        refused_at(&with_pane(&pane), &format!("{ROOT}.{key}"));
    }
    for jump in 1..=9 {
        let layout = read(&with_pane(&json!({"jump": jump, "focus": false})));
        assert_eq!(pane_of(&layout.windows[0].tabs[0].root).jump, Some(jump));
    }
}

#[test]
fn a_shell_object_is_checked() {
    let long = "a".repeat(MAX_ARG_CHARS + 1);
    let long_path = format!("C:\\{}", "a".repeat(MAX_PATH_CHARS));
    for (shell, at) in [
        (json!({}), "program"),
        (json!({"program": ""}), "program"),
        (json!({"program": 1}), "program"),
        (json!({"program": "cmd.exe"}), "program"),
        (json!({"program": "C:\\a.bat"}), "program"),
        (json!({"program": "C:\\a\".exe"}), "program"),
        (json!({"program": "C:\\a\u{0}.exe"}), "program"),
        (json!({"program": "C:\\a\u{202e}.exe"}), "program"),
        (json!({"program": long_path}), "program"),
        (json!({"program": "C:\\a.exe", "args": "-l"}), "args"),
        (json!({"program": "C:\\a.exe", "args": null}), "args"),
        (json!({"program": "C:\\a.exe", "args": ["a", 1]}), "args[1]"),
        (json!({"program": "C:\\a.exe", "args": ["a\tb"]}), "args[0]"),
        (json!({"program": "C:\\a.exe", "args": [long]}), "args[0]"),
        (
            json!({"program": "C:\\a.exe", "args": vec!["a"; MAX_ARGS + 1]}),
            "args",
        ),
    ] {
        let pane = json!({ "shell": shell });
        refused_at(&with_pane(&pane), &format!("{ROOT}.shell.{at}"));
    }
    let args = vec!["ż".repeat(MAX_ARG_CHARS), String::new()];
    let pane = json!({"shell": {"program": "C:\\a.exe", "args": args}});
    let layout = read(&with_pane(&pane));
    assert_eq!(
        pane_of(&layout.windows[0].tabs[0].root).shell,
        Some(ShellRef::Command(ShellCommand::new(r"C:\a.exe", args)))
    );
    let pane = json!({"shell": {"program": "C:\\a.exe", "args": vec!["a"; MAX_ARGS]}});
    read(&with_pane(&pane));
}

#[test]
fn an_unknown_profile_names_the_known_ones() {
    let text = refused_at(
        &with_pane(&json!({"shell": "nope"})),
        &format!("{ROOT}.shell"),
    );
    assert_eq!(
        text,
        "unknown shell profile \"nope\"; known: powershell, pwsh, cmd, wsl, linux, tool, \
         wsl:<distribution>"
    );
    for name in [
        "powershell",
        "pwsh",
        "cmd",
        "wsl",
        "linux",
        "tool",
        "wsl:Ubuntu-22.04",
    ] {
        read(&with_pane(&json!({ "shell": name })));
    }
}

#[test]
fn text_limits_are_counted_in_characters() {
    for (key, most) in [
        ("name", MAX_NAME_CHARS),
        ("cwd", MAX_PATH_CHARS),
        ("run", MAX_RUN_CHARS),
    ] {
        let start = if key == "cwd" { "D:\\" } else { "" };
        let text = |length: usize| format!("{start}{}", "ż".repeat(length - start.len()));
        let pane = |length| {
            let mut pane = json!({});
            pane[key] = json!(text(length));
            with_pane(&pane)
        };
        read(&pane(most));
        let problem = refused_at(&pane(most + 1), &format!("{ROOT}.{key}"));
        assert!(problem.contains(&most.to_string()), "{problem}");
    }
}

#[test]
fn hostile_characters_are_refused() {
    for c in [
        '\u{0}',
        '\u{1b}',
        '\n',
        '\r',
        '\t',
        '\u{7f}',
        '\u{85}',
        '\u{202e}',
        '\u{2066}',
        '\u{200b}',
        '\u{200f}',
        '\u{2028}',
        '\u{feff}',
        '\u{e0041}',
    ] {
        for key in ["name", "cwd", "run"] {
            let mut pane = json!({});
            pane[key] = json!(format!("D:\\a{c}b"));
            let text = refused_at(&with_pane(&pane), &format!("{ROOT}.{key}"));
            assert!(text.contains(&format!("U+{:04X}", u32::from(c))), "{text}");
        }
    }
    // The same written as an escape, in a key too, does not reach a message.
    let found = shown(
        r#"{"version": 1, "windows": [{"tabs": [{"root": {"a\u202eb": 1, "shell": "x\u001by"}}]}]}"#,
    );
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found
            .iter()
            .all(|line| !line.chars().any(crate::json::disturbs)),
        "{found:?}"
    );
}

#[test]
fn a_lone_surrogate_is_a_syntax_error() {
    for escape in [r"\ud800", r"\udc00", r"\ud800x", r"\ud800\u0041"] {
        let text = format!(
            r#"{{"version": 1, "windows": [{{"tabs": [{{"root": {{"name": "{escape}"}}}}]}}]}}"#
        );
        let problems = problems(&text);
        assert!(
            problems[0].at.starts_with("line "),
            "{escape}: {problems:?}"
        );
    }
}

#[test]
fn very_deep_json_is_an_error() {
    for open in ["[", "{\"a\":"] {
        let text = open.repeat(MAX_FILE_BYTES / open.len());
        let problems = problems(&text);
        assert_eq!(problems.len(), 1);
    }
    let problems = problems(&format!(
        "{{\"a\": {}{}}}",
        "[".repeat(200),
        "]".repeat(200)
    ));
    assert!(problems[0].text.contains("recursion"), "{problems:?}");
}

#[test]
fn a_jump_slot_appears_once_in_the_layout() {
    let text = json!({"version": 1, "windows": [
        {"tabs": [{"root": {"jump": 3}}]},
        {"tabs": [{"root": {"split": "row", "children": [{"jump": 4}, {"jump": 3}]}}]},
    ]})
    .to_string();
    assert_eq!(
        shown(&text),
        [format!(
            "windows[1].tabs[0].root.children[1].jump: slot 3 is taken by the pane at {ROOT}"
        )]
    );
}

#[test]
fn a_tab_has_one_focused_pane_at_most() {
    let two = json!({"split": "row", "children": [{"focus": true}, {"focus": true}]});
    let text = refused_at(&with_root(&two), &format!("{ROOT}.children[1].focus"));
    assert!(text.contains(&format!("{ROOT}.children[0]")), "{text}");
    // One in each tab is fine.
    let tab = json!({"root": {"focus": true}});
    read(&json!({"version": 1, "windows": [{"tabs": [tab, tab]}, {"tabs": [tab]}]}).to_string());
}

#[test]
fn a_directory_must_be_one_wherever_it_is_started_from() {
    // Taken by every shell.
    let windows = [
        r"D:\",
        "D:/",
        r"d:\work",
        "D:/work/a b/",
        r"D:\work\\a",
        r"D:\a.b\..c\.d",
        r"\\wsl.localhost\Ubuntu",
        r"\\wsl.localhost\Ubuntu\home\user",
        r"\\WSL.LOCALHOST\Ubuntu-22.04\",
        r"\\wsl$\Debian\tmp",
        r"\\wsl$/Debian/tmp",
        r"D:\zażółć 🚀",
    ];
    // Taken by a WSL shell only.
    let linux = ["/", "/home/user", "/a b/c", "~", "/.config/..."];
    // Never.
    let never = [
        "work",
        r".\work",
        r"..\work",
        r"\work",
        "D:",
        "D:work",
        "1:\\a",
        "~/x",
        "~user",
        "~\\x",
        r"\\server\share",
        "//server/share",
        r"\\wsl\Ubuntu",
        r"\\wsl.localhost",
        r"\\wsl.localhost\",
        r"\\?\C:\a",
        r"\\.\pipe\x",
        "//?/C:/a",
        r"D:\a\..",
        r"D:\a\.\b",
        "D:/..",
        r"\\wsl$\Debian\..",
        r"\\wsl$\..\x",
        "/home/..",
        "/./a",
        r"/a\..\b",
        r"/home/a\b",
        r"/home\",
        "//wsl$/Debian/tmp",
        "//wsl.localhost/Ubuntu/home",
        r"/\wsl$\Debian",
        r"\/wsl$/Debian",
        "//home/user",
        "D:\\a\"b",
        "/a\"b",
    ];
    let at = format!("{ROOT}.cwd");
    for shell in [
        None,
        Some("cmd"),
        Some("powershell"),
        Some("tool"),
        Some("wsl"),
        Some("wsl:x"),
        Some("linux"),
    ] {
        let wsl = matches!(shell, Some("wsl" | "wsl:x" | "linux"));
        let cmd = shell == Some("cmd");
        let pane = |cwd: &str| {
            let mut pane = json!({ "cwd": cwd });
            if let Some(shell) = shell {
                pane["shell"] = json!(shell);
            }
            with_pane(&pane)
        };
        for cwd in windows {
            if cmd && cwd.starts_with(r"\\") {
                let text = refused_at(&pane(cwd), &at);
                assert_eq!(text, "cmd cannot start in a network folder");
            } else {
                read(&pane(cwd));
            }
        }
        for cwd in linux {
            if wsl {
                read(&pane(cwd));
            } else {
                refused_at(&pane(cwd), &at);
            }
        }
        for cwd in never {
            refused_at(&pane(cwd), &at);
        }
    }
    let network = refused_at(&with_pane(&json!({"cwd": r"\\server\share"})), &at);
    assert_eq!(network, "network folders are not supported");
}

#[test]
fn the_command_prompt_does_not_start_in_a_network_folder() {
    let at = format!("{ROOT}.cwd");
    let prompt = json!({"program": r"C:\Windows\System32\cmd.exe"});
    for cwd in [r"\\wsl.localhost\Ubuntu\home", r"\\wsl$\Debian"] {
        for shell in [json!("cmd"), prompt.clone()] {
            let text = refused_at(&with_pane(&json!({"cwd": cwd, "shell": shell})), &at);
            assert_eq!(text, "cmd cannot start in a network folder");
        }
        let text = with_pane(&json!({ "cwd": cwd }));
        read(&text);
        let cmd_by_default = Settings {
            shell: Some(ShellRef::Profile("cmd".into())),
            ..settings()
        };
        let Err(problems) = parse(text.as_bytes(), &cmd_by_default) else {
            panic!("taken: {text}");
        };
        assert_eq!(problems[0].at, at);
        // The shell of the pane counts, not that of the settings.
        let own = with_pane(&json!({"cwd": cwd, "shell": "powershell"}));
        assert!(parse(own.as_bytes(), &cmd_by_default).is_ok());
    }
    read(&with_pane(&json!({"cwd": r"D:\work", "shell": "cmd"})));
}

#[test]
fn a_program_on_a_network_share_is_not_started() {
    let at = format!("{ROOT}.shell.program");
    for program in [
        r"\\server\share\x.exe",
        "//server/share/x.exe",
        r"\/server/share/x.exe",
        r"/\server\share\x.exe",
        r"\\wsl.localhost\Ubuntu\x.exe",
        r"\\wsl$\Ubuntu\x.exe",
        r"\\?\UNC\server\share\x.exe",
    ] {
        let pane = json!({"shell": {"program": program}});
        let text = refused_at(&with_pane(&pane), &at);
        assert_eq!(
            text, "a program on a network share is not started",
            "{program}"
        );
    }
    // A profile of the settings is the user's own.
    let mut own = settings();
    let share = ShellCommand::new(r"\\server\share\x.exe", Vec::<String>::new());
    own.profiles.insert("shared".into(), share);
    let text = with_pane(&json!({"shell": "shared"}));
    assert!(parse(text.as_bytes(), &own).is_ok());
}

#[test]
fn a_shell_written_out_or_that_of_the_settings_decides_about_a_directory() {
    let pane = json!({"cwd": "~", "shell": {"program": "C:\\a\\wsl.exe"}});
    read(&with_pane(&pane));
    let pane = json!({"cwd": "~", "shell": {"program": "C:\\a\\sh.exe"}});
    refused_at(&with_pane(&pane), &format!("{ROOT}.cwd"));
    // A refused shell is one problem.
    refused_at(
        &with_pane(&json!({"cwd": "~", "shell": "nope"})),
        &format!("{ROOT}.shell"),
    );
    let text = with_pane(&json!({"cwd": "/home/user"}));
    refused_at(&text, &format!("{ROOT}.cwd"));
    let wsl_by_default = Settings {
        shell: Some(ShellRef::Profile("wsl".into())),
        ..settings()
    };
    assert!(parse(text.as_bytes(), &wsl_by_default).is_ok());
}

#[test]
fn splits_nest_48_deep() {
    read(&with_root(&chain_json(MAX_DEPTH)));
    let at = format!("{ROOT}{}", ".children[1]".repeat(MAX_DEPTH));
    let text = refused_at(&with_root(&chain_json(MAX_DEPTH + 1)), &at);
    assert!(text.contains("48"), "{text}");
    // What the JSON reader takes at most is still an error of the layout.
    assert!(parse(with_root(&chain_json(60)).as_bytes(), &settings()).is_err());
}

#[test]
fn the_panes_are_limited_per_tab_and_in_all() {
    read(&with_root(&row_of(MAX_PANES_PER_TAB)));
    refused_at(
        &with_root(&row_of(MAX_PANES_PER_TAB + 1)),
        &format!("{ROOT}.children"),
    );
    let nested = json!({"split": "row", "children": [row_of(32), row_of(33)]});
    refused_at(
        &with_root(&nested),
        &format!("{ROOT}.children[1].children[32]"),
    );

    let tab = json!({"root": row_of(MAX_PANES_PER_TAB)});
    let mut tabs = vec![tab; MAX_PANES / MAX_PANES_PER_TAB];
    read(&json!({"version": 1, "windows": [{"tabs": tabs}]}).to_string());
    tabs.push(json!({"root": {}}));
    let text = json!({"version": 1, "windows": [{"tabs": tabs}]}).to_string();
    let problem = refused_at(&text, "windows[0].tabs[4].root");
    assert!(problem.contains("256"), "{problem}");
}

#[test]
fn windows_and_tabs_are_limited() {
    let layout = |windows: usize, tabs: usize| {
        let window = json!({"tabs": vec![json!({"root": {}}); tabs]});
        json!({"version": 1, "windows": vec![window; windows]}).to_string()
    };
    read(&layout(MAX_WINDOWS, 1));
    refused_at(&layout(MAX_WINDOWS + 1, 1), "windows");
    read(&layout(1, MAX_TABS));
    // Tabs past the panes of the layout cannot be had, so both limits show.
    let found = problems(&layout(1, MAX_TABS + 1));
    assert_eq!(found[0].at, "windows[0].tabs", "{found:?}");
    let found = problems(&layout(2, MAX_TABS / 2 + 1));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].at, "windows[1].tabs");
}

#[test]
fn all_problems_are_listed_up_to_100() {
    let text = with_root(&json!({"split": "row", "children": [
        {"cwd": "x", "Run": 1},
        {"jump": 0},
    ]}));
    let found: Vec<String> = problems(&text).into_iter().map(|p| p.at).collect();
    assert_eq!(
        found,
        [
            format!("{ROOT}.children[0].Run"),
            format!("{ROOT}.children[0].cwd"),
            format!("{ROOT}.children[1].jump"),
        ]
    );
    let keys: Vec<String> = (0..150).map(|n| format!("\"k{n}\": 0")).collect();
    let found = shown(&format!(
        "{{\"version\": 1, \"windows\": [{{\"tabs\": [{{\"root\": {{}}}}]}}], {}}}",
        keys.join(",")
    ));
    assert_eq!(found.len(), 101);
    assert_eq!(found[100], "file: 50 more problems not listed");
    // Keys written twice count past the list too.
    let names = vec![r#""name": "a""#; 151].join(",");
    let found = shown(&format!(
        r#"{{"version": 1, "windows": [{{"tabs": [{{"root": {{{names}}}}}]}}]}}"#
    ));
    assert_eq!(found.len(), 101);
    assert_eq!(found[100], "file: 50 more problems not listed");
}

#[test]
fn defaults_are_left_out_of_what_is_written() {
    let written = write(&one_pane(PaneSpec::default()), &settings()).expect("written");
    assert_eq!(
        written,
        "{\n  \"version\": 1,\n  \"windows\": [\n    {\n      \"tabs\": [\n        {\n          \
         \"root\": {}\n        }\n      ]\n    }\n  ]\n}\n"
    );
}

#[test]
fn what_is_written_looks_like_the_example() {
    let written = write(&read(VERSION_1), &settings()).expect("written");
    let pane = "{ \"size\": 2, \"name\": \"agent\", \"color\": \"orange\", \"jump\": 1, \
                \"focus\": true, \"shell\": \"wsl\", \"cwd\": \"/home/user/project-a\", \
                \"run\": \"claude --continue\" }";
    assert!(written.contains(pane), "{written}");
    assert!(written.contains("\"size\": { \"columns\": 200, \"rows\": 50 },"));
    assert!(!written.contains("maximized") && !written.contains("active_tab"));
    assert_eq!(read(&written), read(VERSION_1));
}

/// Numbers that are the same in every run (xorshift).
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }

    fn one_in(&mut self, limit: usize) -> bool {
        self.below(limit) == 0
    }

    fn pick<T: Clone>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())].clone()
    }

    fn text(&mut self) -> String {
        const PARTS: [&str; 9] = [
            "a",
            " ",
            "zażółć",
            "🚀",
            "\"",
            "\\",
            "{}[],:",
            "%x%",
            "日本",
        ];
        (0..1 + self.below(5)).map(|_| self.pick(&PARTS)).collect()
    }

    fn name(&mut self) -> Option<String> {
        // A blank name is no name.
        self.one_in(3)
            .then(|| self.text())
            .filter(|name| !name.trim().is_empty())
    }

    fn color(&mut self) -> Option<Tint> {
        self.one_in(3).then(|| {
            self.pick(&[
                Tint::Red,
                Tint::Gray,
                Tint::Custom(0, 0xAB, 9),
                Tint::Custom(0xD1, 0x34, 0x38),
            ])
        })
    }

    fn pane(&mut self, jumps: &mut Vec<u8>, focus: &mut bool) -> PaneSpec {
        let shell = self.one_in(2).then(|| match self.below(3) {
            0 => ShellRef::Profile(self.pick(&["cmd", "wsl", "linux", "wsl:U-1.0"]).into()),
            1 => ShellRef::Profile(self.pick(&["powershell", "pwsh", "tool"]).into()),
            _ => {
                let args: Vec<String> = (0..self.below(3)).map(|_| self.text()).collect();
                ShellRef::Command(ShellCommand::new(r"C:\a b\sh.exe", args))
            }
        });
        let wsl = settings().runs_wsl(shell.as_ref());
        let cmd = settings().runs_cmd(shell.as_ref());
        let cwd = self.one_in(2).then(|| {
            if cmd {
                self.pick(&[r"D:\work", "C:/a b/🚀"]).into()
            } else if wsl && self.one_in(2) {
                self.pick(&["~", "/", "/home/zażółć"]).into()
            } else {
                self.pick(&[r"D:\work", "C:/a b/🚀", r"\\wsl$\Ubuntu\home"])
                    .into()
            }
        });
        let taken = !*focus && self.one_in(4);
        *focus |= taken;
        PaneSpec {
            name: self.name(),
            color: self.color(),
            jump: if self.one_in(4) { jumps.pop() } else { None },
            focus: taken,
            shell,
            cwd,
            run: self.name(),
        }
    }

    fn node(&mut self, depth: usize, jumps: &mut Vec<u8>, focus: &mut bool) -> Node {
        if depth >= 3 || !self.one_in(2) {
            return Node::Pane(Box::new(self.pane(jumps, focus)));
        }
        Node::Split {
            axis: self.pick(&[Axis::Row, Axis::Column]),
            children: (0..2 + self.below(2))
                .map(|_| Child {
                    size: self.pick(&[1, 1, 2, MAX_WEIGHT]),
                    node: self.node(depth + 1, jumps, focus),
                })
                .collect(),
        }
    }

    fn layout(&mut self) -> Layout {
        let mut jumps: Vec<u8> = (1..=9).collect();
        let windows = (0..1 + self.below(3))
            .map(|_| {
                let tabs: Vec<TabSpec> = (0..1 + self.below(3))
                    .map(|_| TabSpec {
                        name: self.name(),
                        color: self.color(),
                        root: self.node(0, &mut jumps, &mut false),
                    })
                    .collect();
                WindowSpec {
                    size: self.one_in(2).then(|| CellSize {
                        columns: self.pick(&[20, 80, 1000]),
                        rows: self.pick(&[5, 24, 500]),
                    }),
                    maximized: self.one_in(2),
                    active_tab: self.below(tabs.len()),
                    tabs,
                }
            })
            .collect();
        Layout { windows }
    }
}

#[test]
fn any_layout_is_written_and_read_back() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    for _ in 0..500 {
        let layout = random.layout();
        let written = write(&layout, &settings()).unwrap_or_else(|e| panic!("{e}\n{layout:?}"));
        assert_eq!(read(&written), layout, "{written}");
    }
}

#[test]
fn the_largest_shapes_are_written() {
    let mut layout = one_pane(PaneSpec::default());
    layout.windows[0].tabs[0].root = chain(MAX_DEPTH);
    let written = write(&layout, &settings()).expect("48 deep");
    assert_eq!(read(&written), layout);
    // Four tabs of 64 panes, each as deep as allowed.
    let mut root = chain(MAX_DEPTH);
    let Node::Split { children, .. } = &mut root else {
        panic!("a split");
    };
    let wide = MAX_PANES_PER_TAB - MAX_DEPTH - 1;
    children.extend((0..wide).map(|_| Child {
        size: MAX_WEIGHT,
        node: Node::Pane(Box::default()),
    }));
    let tab = TabSpec {
        name: None,
        color: None,
        root,
    };
    layout.windows[0].tabs = vec![tab; MAX_PANES / MAX_PANES_PER_TAB];
    let written = write(&layout, &settings()).expect("256 panes");
    assert_eq!(read(&written), layout);
}

#[test]
fn what_would_not_be_read_is_not_written() {
    let refused = |layout: &Layout| match write(layout, &settings()) {
        Ok(written) => panic!("written: {written}"),
        Err(error) => error,
    };
    let changed = |change: fn(&mut Layout)| {
        let mut layout = one_pane(PaneSpec::default());
        change(&mut layout);
        refused(&layout).problems[0].at.clone()
    };
    let mut layout = one_pane(PaneSpec::default());
    for depth in [MAX_DEPTH + 1, 2000] {
        layout.windows[0].tabs[0].root = chain(depth);
        let error = refused(&layout);
        assert!(error.to_string().contains("48 deep"), "{error}");
    }
    assert_eq!(changed(|l| l.windows.clear()), "windows");
    assert_eq!(changed(|l| l.windows[0].tabs.clear()), "windows[0].tabs");
    assert_eq!(
        changed(|l| l.windows[0].active_tab = usize::MAX),
        "windows[0].active_tab"
    );
    assert_eq!(
        changed(|l| l.windows[0].size = Some(CellSize {
            columns: 1,
            rows: 24
        })),
        "windows[0].size.columns"
    );
    assert_eq!(
        changed(|l| l.windows[0].tabs[0].name = Some(String::new())),
        "windows[0].tabs[0].name"
    );
    assert_eq!(
        changed(|l| l.windows[0].tabs[0].root = Node::Split {
            axis: Axis::Row,
            children: Vec::new()
        }),
        format!("{ROOT}.children")
    );
    for (pane, key) in [
        (
            PaneSpec {
                jump: Some(0),
                ..PaneSpec::default()
            },
            "jump",
        ),
        (
            PaneSpec {
                run: Some("a\nb".into()),
                ..PaneSpec::default()
            },
            "run",
        ),
        (
            PaneSpec {
                cwd: Some("work".into()),
                ..PaneSpec::default()
            },
            "cwd",
        ),
        (
            PaneSpec {
                shell: Some(ShellRef::Profile("nope".into())),
                ..PaneSpec::default()
            },
            "shell",
        ),
    ] {
        assert_eq!(
            refused(&one_pane(pane)).problems[0].at,
            format!("{ROOT}.{key}")
        );
    }
    // Within every other limit, and too much text.
    let pane = PaneSpec {
        run: Some("ż".repeat(MAX_RUN_CHARS)),
        ..PaneSpec::default()
    };
    let mut layout = one_pane(pane);
    let tab = layout.windows[0].tabs[0].clone();
    layout.windows[0].tabs = vec![tab; 40];
    let error = refused(&layout);
    assert_eq!(
        error.to_string(),
        "the layout cannot be written: file: larger than 256 KiB"
    );
}

#[cfg(windows)]
#[test]
fn a_program_that_is_not_unicode_is_not_written() {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    let mut wide: Vec<u16> = r"C:\a".encode_utf16().collect();
    wide.push(0xD800);
    let shell = ShellRef::Command(ShellCommand::new(
        OsString::from_wide(&wide),
        Vec::<String>::new(),
    ));
    let layout = one_pane(PaneSpec {
        shell: Some(shell),
        ..PaneSpec::default()
    });
    let Err(error) = write(&layout, &settings()) else {
        panic!("written");
    };
    assert_eq!(error.problems[0].at, format!("{ROOT}.shell.program"));
}

#[test]
fn a_name_is_what_the_editor_keeps() {
    for name in [
        "a",
        " a ",
        "za\u{17C}\u{F3}\u{142}\u{107} \u{65E5}\u{672C}",
        "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
        "\u{1F469}\u{1F3FD}\u{200D}\u{1F4BB}",
        "\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}",
        "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}",
        "1\u{FE0F}\u{20E3}",
        "\u{845B}\u{E0100}",
        "\u{1F1F5}",
    ] {
        assert_eq!(check_name(name), Ok(()), "{name:?}");
    }
    let long = "a".repeat(MAX_NAME_CHARS + 1);
    for name in [
        "",
        " ",
        "\u{3000}\u{A0}",
        &long,
        "a\nb",
        "a\tb",
        "a\u{202E}b",
        "a\u{200B}b",
        "a\u{200C}b",
        "a\u{FEFF}",
        "a\u{3164}",
        "a\u{2028}",
        "a\u{200D}b",
        "\u{200D}\u{1F469}",
        "\u{1F468}\u{200D}",
        "\u{1F468}\u{200D}\u{200D}\u{1F469}",
        "a\u{FE0F}",
        "\u{FE0F}",
        "a\u{E0067}\u{E007F}",
        "\u{1F3F4}\u{E007F}",
        "\u{1F3F4}\u{E0067}",
        "\u{1F3F4}\u{E0067}a",
        "\u{1F3F4}\u{E0067}\u{E007F}\u{E0067}\u{E007F}",
    ] {
        assert!(check_name(name).is_err(), "{name:?}");
    }
    assert_eq!(check_name(&"a".repeat(MAX_NAME_CHARS)), Ok(()));
}

#[test]
fn a_directory_is_checked_against_the_shell_that_will_run() {
    let command = |program: &str| ShellCommand::new(program, Vec::<String>::new());
    let powershell = command("powershell.exe");
    let cmd = command(r"C:\Windows\System32\cmd.exe");
    let wsl = command("wsl.exe");
    for (cwd, takers) in [
        (r"D:\work", [true, true, true]),
        (r"\\wsl.localhost\Debian\home", [true, false, true]),
        ("/home/user", [false, false, true]),
        ("~", [false, false, true]),
        (r"\\server\share", [false, false, false]),
        ("work", [false, false, false]),
        ("", [false, false, false]),
        ("D:\\a\u{202E}b", [false, false, false]),
        ("D:\\a\nb", [false, false, false]),
    ] {
        let taken = [&powershell, &cmd, &wsl].map(|shell| check_cwd(cwd, shell).is_ok());
        assert_eq!(taken, takers, "{cwd:?}");
    }
    let long = format!(r"D:\{}", "a".repeat(MAX_PATH_CHARS));
    assert!(check_cwd(&long, &powershell).is_err());
}

#[test]
fn the_directory_of_a_written_pane_is_judged_as_the_reader_judges_it() {
    let settings = Settings::default();
    let cmd = ShellRef::Profile("cmd".to_owned());
    let wsl = ShellRef::Profile("wsl".to_owned());
    let share = r"\\wsl.localhost\Ubuntu\home";
    let cases = [
        (r"C:\work", None, true),
        (share, None, true),
        (share, Some(&cmd), false),
        (share, Some(&wsl), true),
        ("/home/user", None, false),
        ("/home/user", Some(&wsl), true),
        (r"\\server\share", None, false),
        ("work", None, false),
        ("", None, false),
    ];
    for (cwd, shell, taken) in cases {
        let judged = check_written_cwd(cwd, shell, &settings);
        // An empty text is no member at all to the reader.
        if !cwd.is_empty() {
            assert_eq!(judged.is_ok(), taken, "{cwd} {shell:?}: {judged:?}");
        }
        let pane = PaneSpec {
            shell: shell.cloned(),
            cwd: Some(cwd.to_owned()),
            ..PaneSpec::default()
        };
        let layout = Layout {
            windows: vec![WindowSpec {
                size: None,
                maximized: false,
                active_tab: 0,
                tabs: vec![TabSpec {
                    name: None,
                    color: None,
                    root: Node::Pane(Box::new(pane)),
                }],
            }],
        };
        assert_eq!(write(&layout, &settings).is_ok(), taken, "{cwd} {shell:?}");
    }
}
