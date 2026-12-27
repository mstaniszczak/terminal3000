use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::*;
use crate::ShellCommand;
use crate::layout::{MAX_FILE_BYTES, ShellRef};
use crate::model::Workspace;

/// Settings with a profile `linux` that is WSL.
fn settings() -> Settings {
    let wsl = ShellCommand::new(r"C:\Windows\System32\wsl.exe", ["-d", "Debian"]);
    Settings {
        profiles: BTreeMap::from([("linux".to_owned(), wsl)]),
        ..Settings::default()
    }
}

fn pane_id(raw: u32) -> PaneId {
    PaneId::new(raw).expect("not zero")
}

fn tab_id(raw: u32) -> TabId {
    TabId::new(raw).expect("not zero")
}

fn window_id(raw: u32) -> WindowId {
    WindowId::new(raw).expect("not zero")
}

fn read(line: &str) -> Request {
    match Request::parse(line, &settings()) {
        Ok(request) => request,
        Err(reply) => panic!("{line}\n{}", reply.to_line()),
    }
}

/// The failure a line is answered with.
#[track_caller]
fn refused(line: &str) -> (String, Failure) {
    match Request::parse(line, &settings()) {
        Ok(request) => panic!("taken: {line}\n{request:?}"),
        Err(reply) => {
            let failure = reply.outcome.clone().expect_err("a failure");
            assert_eq!(Reply::parse(&reply.to_line()), Ok(reply.clone()), "{line}");
            (reply.id, failure)
        }
    }
}

#[track_caller]
fn refused_as(line: &str, code: ErrorCode, message_has: &str) {
    let (id, failure) = refused(line);
    assert_eq!(failure.code, code, "{line}\n{failure:?}");
    assert!(failure.message.contains(message_has), "{line}\n{failure:?}");
    assert_eq!(id, "c1", "{line}");
}

fn command_line(command: &str, args: &Value) -> String {
    json!({"v": 1, "id": "c1", "cmd": command, "args": args}).to_string()
}

fn plain() -> PaneSpec {
    PaneSpec {
        focus: true,
        ..PaneSpec::default()
    }
}

fn full() -> PaneSpec {
    PaneSpec {
        name: Some("zażółć 🚀 \"x\"".into()),
        color: Some(Tint::Custom(0, 0xAB, 9)),
        jump: Some(3),
        focus: false,
        shell: Some(ShellRef::Command(ShellCommand::new(
            r"C:\a b\sh.exe",
            ["-c", "日本 \\ \""],
        ))),
        cwd: Some(r"D:\work\project-a".into()),
        run: Some("npm test".into()),
    }
}

fn request(action: Action) -> Request {
    Request {
        id: "c1".into(),
        from: None,
        cwd: None,
        action,
    }
}

const LAYOUT: &str = "{\"version\":1,\"windows\":[{\"tabs\":[{\"name\":\"zażółć\",\
                      \"root\":{}}]}]}";

fn every_action() -> Vec<Action> {
    let layout = crate::layout::parse(LAYOUT.as_bytes(), &settings()).expect("a layout");
    let mut actions = vec![
        Action::Open {
            text: LAYOUT.into(),
            layout: Some(Box::new(layout)),
            title: Some("project-a.json".into()),
        },
        Action::NewWindow {
            pane: Box::new(plain()),
        },
        Action::NewWindow {
            pane: Box::new(full()),
        },
        Action::NewTab {
            window: None,
            tab_name: None,
            tab_color: None,
            pane: Box::new(plain()),
        },
        Action::NewTab {
            window: Some(window_id(2)),
            tab_name: Some("project-a".into()),
            tab_color: Some(Tint::Blue),
            pane: Box::new(full()),
        },
        Action::Split {
            target: None,
            side: Side::Right,
            size: DEFAULT_SHARE,
            pane: Box::new(plain()),
        },
        Action::Focus(FocusTarget::Pane(pane_id(12))),
        Action::Focus(FocusTarget::Tab(tab_id(3))),
        Action::Focus(FocusTarget::Window(window_id(1))),
        Action::Focus(FocusTarget::Jump(9)),
        Action::SaveLayout { window: None },
        Action::SaveLayout {
            window: Some(window_id(u32::MAX)),
        },
    ];
    for (_, side) in SIDES {
        actions.push(Action::Split {
            target: Some(pane_id(12)),
            side: *side,
            size: 99,
            pane: Box::new(full()),
        });
    }
    actions.push(Action::NewWindow {
        pane: Box::new(PaneSpec {
            shell: Some(ShellRef::Profile("linux".into())),
            cwd: Some("/home/zażółć".into()),
            ..plain()
        }),
    });
    actions
}

#[test]
fn every_command_round_trips() {
    for action in every_action() {
        let mut sent = request(action);
        sent.from = Some(Origin {
            pane: "p12".into(),
            instance: "5f3a-1d9c".into(),
        });
        sent.cwd = Some(r"\\wsl.localhost\Debian\home\zażółć".into());
        let line = sent.to_line();
        assert!(!line.contains('\n'), "{line}");
        assert_eq!(read(&line), sent, "{line}");
    }
}

#[test]
fn a_request_made_to_be_sent_needs_no_parsed_layout() {
    let sent = request(Action::Open {
        text: LAYOUT.into(),
        layout: None,
        title: None,
    });
    let Action::Open { text, layout, .. } = read(&sent.to_line()).action else {
        panic!("not open");
    };
    assert_eq!(text, LAYOUT);
    assert!(layout.is_some());
}

#[test]
fn the_example_and_the_defaults_are_read() {
    let line = r#"{"v":1,"id":"c1","cmd":"split","from":{"pane":"p12","instance":"5f3a-1d9c"},"cwd":"D:\\work\\project-a","args":{"side":"right","size":30,"name":"tests","run":"npm test"}}"#;
    let request = read(line);
    assert_eq!(request.from.as_ref().map(|from| &*from.pane), Some("p12"));
    assert_eq!(request.cwd.as_deref(), Some(r"D:\work\project-a"));
    let expected = PaneSpec {
        name: Some("tests".into()),
        run: Some("npm test".into()),
        ..plain()
    };
    assert_eq!(
        request.action,
        Action::Split {
            target: None,
            side: Side::Right,
            size: 30,
            pane: Box::new(expected),
        }
    );
    // `args` may be left out, and a line may end in a line break.
    let bare = read("{\"v\":1,\"id\":\"\",\"cmd\":\"split\"}\r\n");
    assert_eq!(
        bare.action,
        Action::Split {
            target: None,
            side: Side::Right,
            size: 50,
            pane: Box::new(plain()),
        }
    );
}

#[test]
fn the_envelope_is_strict() {
    let bad = ErrorCode::BadRequest;
    for (line, has) in [
        (
            r#"{"v":1,"id":"c1","cmd":"focus","args":{"jump":1},"x":0}"#,
            "x",
        ),
        (r#"{"v":1,"id":"c1","cmd":"split","cmd":"split"}"#, "twice"),
        (
            r#"{"v":1,"id":"c1","cmd":"split","args":{"run":"a","run":"b"}}"#,
            "args.run",
        ),
        (r#"{"v":1,"id":"c1"}"#, "cmd"),
        (r#"{"v":1,"id":"c1","cmd":"close"}"#, "cmd"),
        (r#"{"v":1,"id":"c1","cmd":7}"#, "cmd"),
        (r#"{"v":1,"id":"c1","cmd":"split","args":[]}"#, "args"),
        (r#"{"v":1,"id":"c1","cmd":"split","args":null}"#, "args"),
        (r#"{"v":1,"id":"c1","cmd":"split","from":"p1"}"#, "from"),
        (
            r#"{"v":1,"id":"c1","cmd":"split","from":{"pane":"p1"}}"#,
            "from.instance",
        ),
        (
            r#"{"v":1,"id":"c1","cmd":"split","from":{"instance":"a"}}"#,
            "from.pane",
        ),
        (
            r#"{"v":1,"id":"c1","cmd":"split","from":{"pane":1,"instance":"a"}}"#,
            "from.pane",
        ),
        (
            r#"{"v":1,"id":"c1","cmd":"split","from":{"pane":"p1","instance":"a","x":1}}"#,
            "from.x",
        ),
        (r#"{"v":1,"id":"c1","cmd":"split","cwd":"work"}"#, "cwd"),
        (
            r#"{"v":1,"id":"c1","cmd":"split","cwd":"/home/user"}"#,
            "cwd",
        ),
        (r#"{"v":1,"id":"c1","cmd":"split","cwd":"~"}"#, "cwd"),
        (
            r#"{"v":1,"id":"c1","cmd":"split","cwd":"\\\\server\\share"}"#,
            "cwd",
        ),
        (r#"{"v":1,"id":"c1","cmd":"split","cwd":""}"#, "cwd"),
        (r#"{"v":1,"id":"c1","cmd":"split","cwd":5}"#, "cwd"),
    ] {
        refused_as(line, bad, has);
    }
}

#[test]
fn a_request_reads_the_folder_that_can_be_named_in_it() {
    use crate::layout::is_request_cwd;
    let settings = Settings::default();
    for (cwd, named) in [
        (r"D:\work\project-a", true),
        (r"\\wsl.localhost\Ubuntu\home\user", true),
        (r"\\server\share", false),
        (r"\\?\D:\work", false),
        ("work", false),
        ("~", false),
        ("/home/user", false),
        ("", false),
        ("D:\\a\u{7}b", false),
    ] {
        assert_eq!(is_request_cwd(cwd), named, "{cwd:?}");
        let line = json!({"v": 1, "id": "c1", "cmd": "split", "cwd": cwd}).to_string();
        assert_eq!(Request::parse(&line, &settings).is_ok(), named, "{cwd:?}");
    }
    let long = format!("D:\\{}", "a".repeat(crate::layout::MAX_PATH_CHARS));
    assert!(!is_request_cwd(&long));
}

#[test]
fn what_has_no_readable_id_is_answered_without_one() {
    let long = "i".repeat(MAX_ID_CHARS + 1);
    for line in [
        String::new(),
        "not json".into(),
        "[1]".into(),
        "{\"v\":1".into(),
        r#"{"v":1,"cmd":"split"}"#.into(),
        r#"{"v":1,"id":7,"cmd":"split"}"#.into(),
        json!({"v": 1, "id": long, "cmd": "split"}).to_string(),
        "\u{0}a".into(),
        "[".repeat(100_000),
        format!("{{\"v\":1,\"id\":\"c1\",\"x\":{}", "[".repeat(100_000)),
    ] {
        let (id, failure) = refused(&line);
        assert_eq!((id.as_str(), failure.code), ("", ErrorCode::BadRequest));
    }
    let longest = "ż".repeat(MAX_ID_CHARS);
    let line = json!({"v": 1, "id": longest, "cmd": "split"}).to_string();
    assert_eq!(read(&line).id, longest);
}

#[test]
fn another_version_is_refused_before_anything_else() {
    for line in [
        r#"{"id":"c1","cmd":"split"}"#,
        r#"{"v":2,"id":"c1","cmd":"new thing","more":1}"#,
        r#"{"v":0,"id":"c1","cmd":"split"}"#,
        r#"{"v":"1","id":"c1","cmd":"split"}"#,
        r#"{"v":1.5,"id":"c1","cmd":"split"}"#,
    ] {
        refused_as(line, ErrorCode::Version, "version 1");
    }
}

#[test]
fn identifiers_are_checked() {
    for bad in [
        json!("p0"),
        json!("p-1"),
        json!("p12x"),
        json!("P12"),
        json!("t1"),
        json!("12"),
        json!(""),
        json!("p99999999999999999999"),
        json!(12),
        json!(null),
    ] {
        for (command, key) in [("split", "target"), ("focus", "pane")] {
            let line = command_line(command, &json!({ key: bad }));
            refused_as(&line, ErrorCode::BadRequest, &format!("args.{key}"));
        }
    }
    for (command, key) in [
        ("focus", "tab"),
        ("focus", "window"),
        ("new-tab", "window"),
        ("save-layout", "window"),
    ] {
        let line = command_line(command, &json!({ key: "p1" }));
        refused_as(&line, ErrorCode::BadRequest, &format!("args.{key}"));
    }
}

#[test]
fn arguments_are_checked() {
    let bad = ErrorCode::BadRequest;
    for (command, args, has) in [
        ("split", json!({"size": 0}), "args.size"),
        ("split", json!({"size": 100}), "args.size"),
        ("split", json!({"size": -1}), "args.size"),
        ("split", json!({"size": 30.5}), "args.size"),
        ("split", json!({"size": "30"}), "args.size"),
        ("split", json!({"size": 4_000_000_000_u64}), "args.size"),
        ("split", json!({"side": "Right"}), "args.side"),
        ("split", json!({"side": 1}), "args.side"),
        ("split", json!({"window": "w1"}), "args.window"),
        ("split", json!({"name": ""}), "args.name"),
        ("split", json!({"name": "a".repeat(61)}), "args.name"),
        ("split", json!({"name": "a\u{202e}b"}), "args.name"),
        ("split", json!({"color": "mauve"}), "args.color"),
        ("split", json!({"jump": 0}), "args.jump"),
        ("split", json!({"jump": 10}), "args.jump"),
        ("split", json!({"focus": "yes"}), "args.focus"),
        ("split", json!({"run": "a\nb"}), "args.run"),
        ("split", json!({"run": "a".repeat(4097)}), "args.run"),
        ("split", json!({"cwd": "relative"}), "args.cwd"),
        ("split", json!({"shell": 1}), "args.shell"),
        (
            "split",
            json!({"shell": {"args": []}}),
            "args.shell.program",
        ),
        (
            "split",
            json!({"shell": {"program": r"\\h\s\a.exe"}}),
            "network share",
        ),
        ("new-window", json!({"target": "p1"}), "args.target"),
        ("new-window", json!({"size": 30}), "args.size"),
        ("new-tab", json!({"tab_name": 3}), "args.tab_name"),
        ("new-tab", json!({"tab_color": "mauve"}), "args.tab_color"),
        ("focus", json!({}), "exactly one"),
        ("focus", json!({"pane": "p1", "tab": "t1"}), "exactly one"),
        ("focus", json!({"jump": 1, "window": "w1"}), "exactly one"),
        ("focus", json!({"jump": 10}), "args.jump"),
        ("focus", json!({"name": "a"}), "args.name"),
        ("save-layout", json!({"run": "a"}), "args.run"),
        ("open", json!({}), "args.layout"),
        ("open", json!({"layout": {}}), "args.layout"),
        ("open", json!({"layout": LAYOUT, "title": ""}), "args.title"),
        ("open", json!({"layout": LAYOUT, "run": "a"}), "args.run"),
        (
            "split",
            json!({"shell": "cmd", "cwd": "/home/user"}),
            "args.cwd",
        ),
        (
            "split",
            json!({"shell": "powershell", "cwd": "~"}),
            "args.cwd",
        ),
    ] {
        refused_as(&command_line(command, &args), bad, has);
    }
}

#[test]
fn an_unknown_profile_has_its_own_code() {
    let line = command_line("split", &json!({"shell": "zsh"}));
    refused_as(&line, ErrorCode::UnknownShell, "zsh");
    // With something else wrong as well it is a bad request.
    let line = command_line("split", &json!({"shell": "zsh", "size": 0}));
    refused_as(&line, ErrorCode::BadRequest, "more");
}

#[test]
fn a_bad_layout_lists_its_problems() {
    let text = r#"{"version":1,"windows":[{"tabs":[{"root":{"shel":"cmd","jump":0}}]}]}"#;
    let line = command_line("open", &json!({"layout": text}));
    let (id, failure) = refused(&line);
    assert_eq!((id.as_str(), failure.code), ("c1", ErrorCode::BadLayout));
    let places: Vec<&str> = failure.problems.iter().map(|p| &*p.at).collect();
    assert_eq!(
        places,
        [
            "windows[0].tabs[0].root.shel",
            "windows[0].tabs[0].root.jump"
        ]
    );
    let large = " ".repeat(MAX_FILE_BYTES + 1);
    let line = command_line("open", &json!({ "layout": large }));
    assert_eq!(refused(&line).1.code, ErrorCode::BadLayout);
}

#[test]
fn debug_shows_nothing_of_the_caller() {
    let mut sent = request(Action::SaveLayout { window: None });
    sent.from = Some(Origin {
        pane: "secret-pane".into(),
        instance: "secret-stamp".into(),
    });
    for shown in [
        format!("{sent:?}"),
        format!("{sent:#?}"),
        format!("{:?}", sent.from),
    ] {
        assert!(!shown.contains("secret"), "{shown}");
        assert!(shown.contains("Origin(..)"), "{shown}");
    }
}

#[test]
fn a_line_has_a_longest_length() {
    let mut line = command_line("split", &json!({}));
    line.push_str(&" ".repeat(MAX_LINE_BYTES - line.len()));
    assert!(Request::parse(&line, &settings()).is_ok());
    // The line break is not part of the line.
    assert!(Request::parse(&format!("{line}\r\n"), &settings()).is_ok());
    line.push(' ');
    let (id, failure) = refused(&line);
    assert_eq!((id.as_str(), failure.code), ("", ErrorCode::TooLarge));
    assert!(Reply::parse(&line).is_err());

    // A megabyte of hostile content in one line.
    let keys = "\"a\":0,".repeat(170_000);
    let line = format!("{{\"v\":1,\"id\":\"c1\",{keys}\"cmd\":\"split\"}}");
    assert!(line.len() <= MAX_LINE_BYTES);
    refused_as(&line, ErrorCode::BadRequest, "twice");
}

#[test]
fn hostile_input_is_only_refused() {
    let base = request(Action::Split {
        target: Some(pane_id(1)),
        side: Side::Down,
        size: 30,
        pane: Box::new(full()),
    })
    .to_line();
    let reply = Reply::ok(
        "c1",
        Answer::Pane {
            window: window_id(1),
            tab: tab_id(1),
            pane: pane_id(1),
        },
    )
    .to_line();
    for line in [base, reply] {
        let chars: Vec<char> = line.chars().collect();
        for at in 0..chars.len() {
            for with in ["", "\"", "{", "}", "[", ",", ":", "0", "\\", "\u{0}", "ż"] {
                let mut changed: String = chars[..at].iter().collect();
                changed.push_str(with);
                changed.extend(&chars[at + 1..]);
                drop(Request::parse(&changed, &settings()));
                drop(Reply::parse(&changed));
            }
            let cut: String = chars[..at].iter().collect();
            assert!(Request::parse(&cut, &settings()).is_err());
            assert!(Reply::parse(&cut).is_err());
        }
    }
}

fn every_reply() -> Vec<Reply> {
    let mut replies = vec![
        Reply::ok(
            "c1",
            Answer::Pane {
                window: window_id(1),
                tab: tab_id(3),
                pane: pane_id(13),
            },
        ),
        Reply::ok(
            "zażółć 🚀 \u{7f}\n",
            Answer::Opened {
                windows: vec![WindowPanes {
                    window: window_id(1),
                    tabs: vec![TabPanes {
                        tab: tab_id(1),
                        panes: vec![pane_id(1), pane_id(2)],
                    }],
                }],
                warnings: vec!["日本".into()],
            },
        ),
        Reply::ok(
            "",
            Answer::Opened {
                windows: Vec::new(),
                warnings: Vec::new(),
            },
        ),
        Reply::ok(
            "c1",
            Answer::Saved {
                layout: LAYOUT.into(),
                windows: 1,
                tabs: 2,
                panes: 3,
                warnings: vec!["pane p1: left out".into()],
            },
        ),
        Reply {
            id: "c1".into(),
            outcome: Err(Failure {
                code: ErrorCode::BadLayout,
                message: "the layout is not valid".into(),
                problems: vec![Problem {
                    at: "file".into(),
                    text: "zażółć".into(),
                }],
            }),
        },
    ];
    replies.extend(
        CODES
            .iter()
            .map(|&(_, code)| Reply::failure("c1", code, "why")),
    );
    replies
}

#[test]
fn every_reply_round_trips_as_one_line_of_ascii() {
    for reply in every_reply() {
        let line = reply.to_line();
        assert!(line.is_ascii(), "{line}");
        assert!(!line.contains(['\n', '\r', '\u{7f}']), "{line}");
        assert_eq!(Reply::parse(&line), Ok(reply), "{line}");
    }
}

#[test]
fn replies_look_as_described() {
    let pane = Answer::Pane {
        window: window_id(1),
        tab: tab_id(3),
        pane: pane_id(13),
    };
    assert_eq!(
        Reply::ok("c1", pane).to_line(),
        r#"{"v":1,"id":"c1","ok":true,"window":"w1","tab":"t3","pane":"p13"}"#
    );
    assert_eq!(
        Reply::failure("c1", ErrorCode::NoSuchPane, "there is no pane p99").to_line(),
        r#"{"v":1,"id":"c1","ok":false,"error":{"code":"no_such_pane","message":"there is no pane p99"}}"#
    );
    assert_eq!(
        Reply::failure("ż🚀", ErrorCode::Busy, "b").to_line(),
        "{\"v\":1,\"id\":\"\\u017c\\ud83d\\ude80\",\"ok\":false,\
         \"error\":{\"code\":\"busy\",\"message\":\"b\"}}"
    );
}

#[test]
fn the_fixed_lines_are_what_is_written() {
    for (line, code, message) in [
        (
            TOO_LARGE_LINE,
            ErrorCode::TooLarge,
            "the request is larger than 1 MiB",
        ),
        (
            NOT_TEXT_LINE,
            ErrorCode::BadRequest,
            "the request is not text (UTF-8)",
        ),
        (BUSY_LINE, ErrorCode::Busy, "the program is busy; try again"),
        (
            INTERNAL_LINE,
            ErrorCode::Internal,
            "the program failed to carry the request out",
        ),
    ] {
        assert_eq!(Reply::failure("", code, message).to_line(), line);
    }
}

#[test]
fn a_reply_that_is_too_long_becomes_a_failure() {
    let saved = |layout: String| {
        Reply::ok(
            "c1",
            Answer::Saved {
                layout,
                windows: 1,
                tabs: 1,
                panes: 1,
                warnings: Vec::new(),
            },
        )
    };
    // The most a written layout can grow: two bytes of UTF-8 become six.
    let fits = saved("ż".repeat(MAX_FILE_BYTES / 2)).to_line();
    assert!(fits.len() <= MAX_LINE_BYTES);
    assert!(Reply::parse(&fits).is_ok_and(|reply| reply.outcome.is_ok()));

    let line = saved("ż".repeat(MAX_LINE_BYTES / 6 + 1)).to_line();
    let reply = Reply::parse(&line).expect("a reply");
    assert_eq!(reply.id, "c1");
    assert_eq!(
        reply.outcome.map_err(|failure| failure.code),
        Err(ErrorCode::TooLarge)
    );
}

#[test]
fn replies_are_read_strictly() {
    for line in [
        r#"{"v":2,"id":"","ok":true,"window":"w1","tab":"t1","pane":"p1"}"#,
        r#"{"v":1,"ok":true,"window":"w1","tab":"t1","pane":"p1"}"#,
        r#"{"v":1,"id":"","window":"w1","tab":"t1","pane":"p1"}"#,
        r#"{"v":1,"id":"","ok":true,"window":"w1","tab":"t1"}"#,
        r#"{"v":1,"id":"","ok":true,"window":"w1","tab":"t1","pane":"p0"}"#,
        r#"{"v":1,"id":"","ok":true,"window":"w1","tab":"t1","pane":"p1","x":1}"#,
        r#"{"v":1,"id":"","id":"","ok":true,"window":"w1","tab":"t1","pane":"p1"}"#,
        r#"{"v":1,"id":"","ok":false}"#,
        r#"{"v":1,"id":"","ok":false,"error":{"code":"not_running","message":""}}"#,
        r#"{"v":1,"id":"","ok":false,"error":{"code":"busy","message":"","x":1}}"#,
        r#"{"v":1,"id":"","ok":true,"windows":[{"window":"w1"}],"warnings":[]}"#,
        r#"{"v":1,"id":"","ok":true,"layout":"","windows":-1,"tabs":1,"panes":1,"warnings":[]}"#,
        r#"{"v":1,"id":"","ok":true,"layout":"","windows":1,"tabs":1,"panes":1}"#,
        r#"{"v":1,"id":"","ok":true,"layout":"","windows":1,"tabs":1,"panes":1,"warnings":[1]}"#,
    ] {
        assert!(Reply::parse(line).is_err(), "{line}");
    }
}

#[test]
fn answers_are_made_from_what_the_model_did() {
    let text = r#"{"version":1,"windows":[{"tabs":[{"root":{"split":"row","children":[{},{}]}},{"root":{}}]}]}"#;
    let layout = crate::layout::parse(text.as_bytes(), &settings()).expect("a layout");
    let mut workspace = Workspace::new();
    let opening = workspace.open_layout(&layout).expect("opens");
    assert_eq!(
        Answer::opened(&opening),
        Answer::Opened {
            windows: vec![WindowPanes {
                window: window_id(1),
                tabs: vec![
                    TabPanes {
                        tab: tab_id(1),
                        panes: vec![pane_id(1), pane_id(2)],
                    },
                    TabPanes {
                        tab: tab_id(2),
                        panes: vec![pane_id(3)],
                    },
                ],
            }],
            warnings: Vec::new(),
        }
    );
    assert_eq!(
        Answer::saved(&layout, String::new(), vec!["why".into()]),
        Answer::Saved {
            layout: String::new(),
            windows: 1,
            tabs: 2,
            panes: 3,
            warnings: vec!["why".into()],
        }
    );
}

#[test]
fn a_saved_layout_is_told_by_its_file_and_not_by_its_text() {
    let saved = Reply::ok(
        "c1",
        Answer::Saved {
            layout: LAYOUT.into(),
            windows: 1,
            tabs: 2,
            panes: 3,
            warnings: vec!["ż".into()],
        },
    );
    assert_eq!(
        saved.saved_line(r"D:\work\ż.json"),
        "{\"v\":1,\"id\":\"c1\",\"ok\":true,\"file\":\"D:\\\\work\\\\\\u017c.json\",\
         \"windows\":1,\"tabs\":2,\"panes\":3,\"warnings\":[\"\\u017c\"]}"
    );
    let refused = Reply::failure("c1", ErrorCode::Limit, "why");
    assert_eq!(refused.saved_line("x.json"), refused.to_line());
}

#[test]
fn model_errors_have_codes() {
    for (error, code) in [
        (ModelError::NoSuchPane, "no_such_pane"),
        (ModelError::NoSuchTab, "no_such_tab"),
        (ModelError::NoSuchWindow, "no_such_window"),
        (ModelError::TooManyPanes, "limit"),
        (ModelError::Tree(TreeError::TooMany), "limit"),
        (ModelError::Tree(TreeError::TooSmall), "no_room"),
        (ModelError::InvalidShare, "bad_request"),
        (ModelError::InvalidLayout, "bad_layout"),
        (ModelError::TooManyWindowsForLayout { open: 65 }, "limit"),
        (ModelError::TooDeepForLayout { tab: tab_id(1) }, "limit"),
        (ModelError::DuplicatePane, "internal"),
    ] {
        assert_eq!(ErrorCode::from(error).as_str(), code, "{error:?}");
    }
}

#[test]
fn every_command_refuses_an_argument_it_does_not_have() {
    for (command, args, key) in [
        ("open", json!({"layout": LAYOUT, "side": "right"}), "side"),
        ("new-window", json!({"target": "p1"}), "target"),
        ("new-tab", json!({"size": 30}), "size"),
        ("split", json!({"window": "w1"}), "window"),
        ("focus", json!({"jump": 1, "name": "a"}), "name"),
        ("focus", json!({"jump": 1, "shell": "cmd"}), "shell"),
        ("focus", json!({"jump": 1, "shell": "zsh"}), "shell"),
        ("save-layout", json!({"cwd": "D:\\work"}), "cwd"),
        ("save-layout", json!({"shell": "cmd"}), "shell"),
    ] {
        let line = command_line(command, &args);
        refused_as(
            &line,
            ErrorCode::BadRequest,
            &format!("args.{key}: unknown key"),
        );
    }
}

#[test]
fn a_pane_without_shell_takes_every_form_of_cwd() {
    let default_wsl = Settings {
        shell: Some(ShellRef::Profile("wsl".into())),
        ..settings()
    };
    let cwds = [
        r"D:\work",
        r"\\wsl.localhost\Debian\home",
        "/home/user/src",
        "~",
    ];
    for settings in [settings(), default_wsl] {
        for command in ["new-window", "new-tab", "split"] {
            for cwd in cwds {
                let line = command_line(command, &json!({ "cwd": cwd }));
                assert!(Request::parse(&line, &settings).is_ok(), "{line}");
            }
        }
        // A layout file is checked against the shell of the settings, as ever.
        let text = r#"{"version":1,"windows":[{"tabs":[{"root":{"cwd":"/home/user"}}]}]}"#;
        let line = command_line("open", &json!({ "layout": text }));
        let wsl = settings.runs_wsl(None);
        assert_eq!(Request::parse(&line, &settings).is_ok(), wsl, "{line}");
    }
    for cwd in [
        "work",
        "D:work",
        "~/src",
        "/home/../etc",
        "/a\\b",
        "\"",
        "/a\nb",
        r"\\server\share",
        "//server/share",
        "//wsl.localhost/Debian",
        r"\\?\D:\work",
        "",
    ] {
        let line = command_line("split", &json!({ "cwd": cwd }));
        refused_as(&line, ErrorCode::BadRequest, "args.cwd");
    }
}

/// A family of three, joined, and the flag of Scotland, spelt in tags.
const EMOJI: [&str; 2] = [
    "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
    "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
];

#[test]
fn a_name_may_be_an_emoji_that_is_joined_or_spelt_in_tags() {
    for name in EMOJI {
        let args = json!({"name": name, "tab_name": name});
        let request = read(&command_line("new-tab", &args));
        let Action::NewTab { tab_name, pane, .. } = &request.action else {
            panic!("{request:?}");
        };
        assert_eq!(tab_name.as_deref(), Some(name));
        assert_eq!(pane.name.as_deref(), Some(name));
        assert_eq!(read(&request.to_line()), request);

        let text = json!({"version": 1, "windows": [{"tabs": [
            {"name": name, "root": {"name": name}}
        ]}]});
        let settings = settings();
        let layout = crate::layout::parse(text.to_string().as_bytes(), &settings).expect("read");
        let written = crate::layout::write(&layout, &settings).expect("written");
        assert_eq!(
            crate::layout::parse(written.as_bytes(), &settings),
            Ok(layout)
        );
        // Only names; everything else stays one line of visible text.
        for key in ["run", "cwd"] {
            let line = command_line("split", &json!({ key: format!("D:\\{name}") }));
            refused_as(&line, ErrorCode::BadRequest, &format!("args.{key}"));
        }
    }
    for name in ["a\u{202E}b", "a\u{200B}b", "a\u{200D}b", "a\u{E0067}"] {
        for key in ["name", "tab_name"] {
            let line = command_line("new-tab", &json!({ key: name }));
            refused_as(&line, ErrorCode::BadRequest, &format!("args.{key}"));
        }
    }
}

#[test]
fn the_line_break_of_a_reply_does_not_count() {
    let reply = Reply::failure("c1", ErrorCode::Busy, "b");
    let mut line = reply.to_line();
    line.push_str(&" ".repeat(MAX_LINE_BYTES - line.len()));
    for end in ["", "\n", "\r\n"] {
        assert_eq!(Reply::parse(&format!("{line}{end}")), Ok(reply.clone()));
    }
    line.push(' ');
    assert!(Reply::parse(&line).is_err());
}

/// A sender marks its request line with a tab, which a program that knows
/// nothing of the mark must read past.
#[test]
fn a_tab_after_a_request_is_white_space() {
    let line = r#"{"v":1,"id":"c1","verb":"split"}"#;
    let plain = Request::parse(line, &Settings::default());
    let marked = Request::parse(&format!("{line}\t"), &Settings::default());
    assert_eq!(marked, plain);
}
