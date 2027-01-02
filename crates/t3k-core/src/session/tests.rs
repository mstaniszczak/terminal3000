use super::*;
use crate::command::MoveTo;
use crate::model::{PaneFacts, Side, Tint, WindowFacts};
use crate::settings::ShellRef;

/// Two windows with names that are not ASCII, colours, weights, a second tab
/// and lines to run.
const OPEN: &str = r##"{
  "version": 1,
  "windows": [
    {
      "size": { "columns": 100, "rows": 30 },
      "active_tab": 2,
      "tabs": [
        { "root": { "cwd": "D:\\work\\project-a", "run": "del /q *" } },
        {
          "name": "zażółć gęślą jaźń",
          "color": "#12ab0f",
          "root": { "split": "row", "children": [
            { "size": 7, "name": "łąka", "color": "teal", "jump": 3, "cwd": "D:\\Łódź" },
            { "size": 3, "focus": true, "shell": "cmd", "run": "shutdown /s" }
          ] }
        }
      ]
    },
    { "maximized": true, "tabs": [ { "root": { "shell": "wsl", "cwd": "/home/user" } } ] }
  ]
}"##;

fn open() -> Layout {
    layout::parse(OPEN.as_bytes(), &Settings::default()).expect("a layout")
}

#[test]
fn what_is_written_is_read_back_but_for_the_lines_to_run() {
    let settings = Settings::default();
    let layout = open();
    let text = write(&layout, &settings).expect("written");
    assert!(!text.contains("run"), "{text}");
    assert!(!text.contains("shutdown"), "{text}");
    let again = read(text.as_bytes(), &settings).expect("read");
    assert_eq!(again, without_run(layout));
    assert_eq!(again.windows.len(), 2);
    let tab = &again.windows[0].tabs[1];
    assert_eq!(tab.name.as_deref(), Some("zażółć gęślą jaźń"));
    assert_eq!(tab.color, Some(Tint::Custom(0x12, 0xab, 0x0f)));
    let Node::Split { children, .. } = &tab.root else {
        panic!("a split");
    };
    assert_eq!(
        children.iter().map(|child| child.size).collect::<Vec<_>>(),
        [7, 3]
    );
}

/// A file that was written by hand, or saved as a layout, carries nothing out
/// either.
#[test]
fn a_line_to_run_in_the_file_is_not_taken() {
    let layout = read(OPEN.as_bytes(), &Settings::default()).expect("read");
    let mut panes = 0;
    fn each(node: &Node, panes: &mut usize) {
        match node {
            Node::Pane(pane) => {
                assert_eq!(pane.run, None);
                *panes += 1;
            }
            Node::Split { children, .. } => {
                children.iter().for_each(|child| each(&child.node, panes));
            }
        }
    }
    for tab in layout.windows.iter().flat_map(|window| &window.tabs) {
        each(&tab.root, &mut panes);
    }
    assert_eq!(panes, 4);
}

#[test]
fn a_damaged_or_newer_file_is_not_taken() {
    let settings = Settings::default();
    for (bytes, said) in [
        (&b""[..], ""),
        (&b"{ \"version\": 1, \"windows\": ["[..], ""),
        (&b"\x00\x00\x00"[..], ""),
        (
            &br#"{"version": 2, "windows": []}"#[..],
            "newer version of the program",
        ),
        (
            &br#"{"version": 1, "windows": [{"tabs": [{"root": {"shell": 7}}]}]}"#[..],
            "expected a profile name",
        ),
    ] {
        let problems = read(bytes, &settings).expect_err("refused");
        assert!(problems[0].text.contains(said), "{problems:?}");
    }
}

/// One window with a tab of `panes` panes; returns them.
fn window(workspace: &mut Workspace, panes: usize) -> Vec<PaneId> {
    let first = workspace.new_pane_id().expect("an id");
    workspace.open_window(first).expect("a window");
    let mut all = vec![first];
    for _ in 1..panes {
        let new = workspace.new_pane_id().expect("an id");
        workspace.split(first, Side::Right, new).expect("split");
        all.push(new);
    }
    all
}

#[test]
fn closing_the_only_pane_leaves_nothing_and_closing_the_window_keeps_it() {
    let mut workspace = Workspace::new();
    let [pane] = window(&mut workspace, 1)[..] else {
        panic!("one pane");
    };
    let left = |command| leaving(&workspace, pane, command);
    assert_eq!(left(Command::PaneClose), Some(Leaving::Forget));
    assert_eq!(left(Command::TabClose), Some(Leaving::Forget));
    assert_eq!(left(Command::WindowClose), Some(Leaving::Keep));
    for command in [
        Command::TabNew,
        Command::PaneZoom,
        Command::PaneMove(MoveTo::NewWindow),
        Command::WindowNew,
    ] {
        assert_eq!(left(command), None, "{command:?}");
    }
}

#[test]
fn closing_a_part_of_what_is_open_leaves_nothing_to_say() {
    let mut workspace = Workspace::new();
    let panes = window(&mut workspace, 3);
    let pane = panes[0];
    assert_eq!(leaving(&workspace, pane, Command::PaneClose), None);
    // The tab is all there is, and it holds several panes.
    assert_eq!(
        leaving(&workspace, pane, Command::TabClose),
        Some(Leaving::Keep)
    );
    assert_eq!(
        leaving(&workspace, pane, Command::WindowClose),
        Some(Leaving::Keep)
    );
    // Beside another tab, only the window takes all.
    let other = workspace.new_pane_id().expect("an id");
    let first_window = workspace.windows()[0].id;
    workspace
        .open_tab(first_window, other, true)
        .expect("a tab");
    assert_eq!(leaving(&workspace, other, Command::PaneClose), None);
    assert_eq!(leaving(&workspace, other, Command::TabClose), None);
    assert_eq!(
        leaving(&workspace, other, Command::WindowClose),
        Some(Leaving::Keep)
    );
    // Beside another window, nothing does.
    window(&mut workspace, 1);
    for command in [Command::PaneClose, Command::TabClose, Command::WindowClose] {
        assert_eq!(leaving(&workspace, other, command), None, "{command:?}");
    }
}

#[test]
fn the_end_of_the_session_writes_once_and_holds_the_file() {
    use SessionEnd::{Asked, Ends, Stays};
    let mut held = Held::default();
    // Every window is asked, then told.
    assert!(held.hear(Asked));
    assert!(held.is_held());
    assert!(!held.hear(Asked));
    assert!(!held.hear(Ends));
    assert!(held.is_held());
    // Told without having been asked.
    let mut held = Held::default();
    assert!(held.hear(Ends));
    assert!(held.is_held());
    // Called off: the next one writes again.
    assert!(!held.hear(Stays));
    assert!(!held.is_held());
    assert!(held.hear(Asked));
    held.release();
    assert!(!held.is_held());
}

#[test]
fn a_write_is_due_a_while_after_something_happened_and_not_without() {
    let wait = Duration::from_secs(30);
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    let mut later = Later::default();
    assert!(!later.take_due(start, wait));
    assert_eq!(later.deadline(), None);
    later.stir();
    assert!(!later.take_due(at(0), wait));
    assert_eq!(later.deadline(), Some(at(30)));
    // More of it does not put it off.
    later.stir();
    assert!(!later.take_due(at(29), wait));
    assert_eq!(later.deadline(), Some(at(30)));
    assert!(later.take_due(at(30), wait));
    assert_eq!(later.deadline(), None);
    // Quiet from here on: nothing to wake for.
    assert!(!later.take_due(at(90), wait));
    assert_eq!(later.deadline(), None);
}

/// The model's own description of what is open is what is written.
#[test]
fn what_the_model_holds_is_written_as_a_session() {
    let settings = Settings::default();
    let mut workspace = Workspace::new();
    let panes = window(&mut workspace, 2);
    workspace
        .set_pane_name(panes[1], Some("żuraw".to_owned()))
        .expect("named");
    let layout = workspace
        .to_layout(None, &|_| WindowFacts::default(), &|_| PaneFacts {
            run: Some("format c:".to_owned()),
            ..PaneFacts::default()
        })
        .expect("described");
    let text = write(&layout, &settings).expect("written");
    assert!(
        text.contains("żuraw") && !text.contains("format c:"),
        "{text}"
    );
}

/// A profile that was removed since the session was written does not take the
/// session with it, whatever folder its pane names. A layout is still refused.
#[test]
fn a_profile_the_settings_do_not_have_is_left_as_named() {
    let settings = Settings::default();
    let text = br#"{"version":1,"windows":[{"tabs":[{"root":{"split":"row","children":[
        {"shell":"gone","cwd":"/home/user"},
        {"shell":"gone","cwd":"\\\\wsl.localhost\\Ubuntu"},
        {"shell":"cmd"}
    ]}}]}]}"#;
    let read = read(text, &settings).expect("read");
    let Node::Split { children, .. } = &read.windows[0].tabs[0].root else {
        panic!("a split");
    };
    let shells: Vec<_> = children
        .iter()
        .map(|child| match &child.node {
            Node::Pane(pane) => pane.shell.clone(),
            Node::Split { .. } => None,
        })
        .collect();
    let named = |name: &str| Some(ShellRef::Profile(name.to_owned()));
    assert_eq!(shells, [named("gone"), named("gone"), named("cmd")]);

    let problems = layout::parse(text, &settings).expect_err("a layout is refused");
    assert!(
        problems[0].to_string().contains("unknown shell profile"),
        "{problems:?}"
    );
}
