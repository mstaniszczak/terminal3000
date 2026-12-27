//! Rules that need the application to be tested: when a pane closes by itself,
//! when a program may copy, and how big a new window opens. The windows never
//! take the focus and the clipboard is a private one.

use std::path::{Path, PathBuf};

use t3k_core::ShellCommand;
use t3k_core::command::Command;
use t3k_core::directory::Directory;
use t3k_core::settings::MIN_RUN_TO_CLOSE;

use super::*;
use crate::app::clipboard::Clipboard;
use crate::app::preferences::{Editor, Preferences};
use crate::app::{ClipboardChoice, Executed, Serve, Settings, start_tabs};
use crate::cli::send::new_window_line;
use crate::frame::recovery::DeviceKind;

/// A directory of one test with its settings file, removed with it.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An application of one pane of `cells` that runs `cmd /d /c line`, not
/// launched yet.
fn open(name: &str, line: &str, cells: (u32, u32)) -> (Rc<RefCell<App>>, Scratch) {
    let directory = format!("t3k-rules-test-{}-{name}", std::process::id());
    let scratch = Scratch(std::env::temp_dir().join(directory));
    std::fs::create_dir_all(&scratch.0).expect("a directory");
    let file = scratch.0.join("settings.json");
    let text = r#"{"close_on_exit": "success", "tab_bar": "auto"}"#;
    std::fs::write(&file, text).expect("the settings file");
    let system = crate::win32::system_directory().expect("the system");
    let shell = ShellCommand::new(system.join("cmd.exe"), ["/d", "/c", line]);
    let editor = Editor::Recorded(Vec::new());
    let settings = Settings {
        shells: vec![shell.clone()],
        cells,
        device: DeviceKind::Warp,
        activate: false,
        clipboard: ClipboardChoice::Private(Some("two\r\nlines".to_owned())),
        trace_input: false,
        preferences: Preferences::load(Some(file), editor, Path::new(&system)),
        serve: Serve::Nobody,
    };
    let app = start_tabs(settings, 1, 1, (1, 1), shell).expect("the application");
    (app, scratch)
}

const CELLS: (u32, u32) = (90, 20);

/// Takes longer than [`MIN_RUN_TO_CLOSE`] and ends with exit code 0.
const A_WHILE: &str = "ping -n 6 127.0.0.1 >nul";

fn focused(app: &App) -> PaneId {
    app.focused_pane().expect("a pane")
}

/// Whether a pane whose program ends with exit code 0 would close itself, after
/// `before` had its say while the program ran, and how long the program ran.
fn closes_after(
    name: &str,
    line: &str,
    before: impl FnOnce(&mut App, PaneId, &Path),
) -> (bool, Duration) {
    let (app, scratch) = open(name, line, CELLS);
    let mut app = app.borrow_mut();
    let id = focused(&app);
    app.slot(id).expect("the pane").pane.launch();
    before(&mut app, id, &scratch.0);
    let pane = &app.slot(id).expect("the pane").pane;
    assert!(pane.wait_finished(Duration::from_secs(60)), "no end");
    let state = pane.state();
    let ran = pane.times().ran_for().expect("both ends of the run");
    assert_eq!(state, PaneState::Exited(Some(0)));
    app.show_end(id, state);
    let closes = app.ended == [id];
    app.ended.clear();
    assert!(app.close());
    (closes, ran)
}

#[test]
fn a_pane_closes_after_its_program_ran_and_nothing_needs_it() {
    let (closes, ran) = closes_after("clear", A_WHILE, |_, _, _| {});
    assert!(closes, "after {ran:?}");
}

#[test]
fn a_pane_whose_program_ended_at_once_stays() {
    let (closes, ran) = closes_after("short", "exit 0", |_, _, _| {});
    // A loaded machine can take longer than that even for this.
    assert_eq!(closes, ran >= MIN_RUN_TO_CLOSE, "after {ran:?}");
}

#[test]
fn a_pane_that_files_are_copied_into_stays() {
    let copying = |app: &mut App, id, scratch: &Path| {
        let source = scratch.join("dropped.txt");
        std::fs::write(&source, "text").expect("a file");
        let folder = scratch.join("into");
        std::fs::create_dir(&folder).expect("a folder");
        app.start_copy(id, vec![source], &Directory::Windows(folder));
        assert!(app.transfers.busy(id), "no copy");
    };
    assert!(!closes_after("copy", A_WHILE, copying).0);
}

#[test]
fn a_pane_with_a_question_or_a_name_field_stays() {
    let cases = [
        ("close", Command::PaneClose),
        ("paste", Command::Paste),
        ("pane-name", Command::PaneRename),
        ("tab-name", Command::TabRename),
    ];
    for (name, command) in cases {
        let ask = |app: &mut App, id, _: &Path| {
            app.run_command(command).expect("the command");
            let prompt = app.slot(id).and_then(|slot| slot.control.prompt());
            let waits = app.win.closing.question().is_some()
                || app.win.naming.is_some()
                || prompt.is_some();
            assert!(waits, "{name}: nothing was asked");
        };
        assert!(!closes_after(name, A_WHILE, ask).0, "{name}");
    }
}

/// What a pane says of something that went wrong would go with the pane.
#[test]
fn a_pane_with_a_message_that_was_not_seen_stays() {
    let say = |app: &mut App, id, _: &Path| app.show_error(id, "something went wrong".to_owned());
    assert!(!closes_after("message", A_WHILE, say).0);
}

/// A question can come up between the end and the closing.
#[test]
fn a_question_asked_after_the_end_was_seen_keeps_the_pane() {
    let (app, _scratch) = open("late", A_WHILE, CELLS);
    let mut app = app.borrow_mut();
    let id = focused(&app);
    app.ended.push(id);
    app.run_command(Command::PaneRename).expect("the command");
    assert!(app.close_ended());
    assert!(app.slot(id).is_some(), "the pane was closed");
    assert!(app.close());
}

#[test]
fn a_program_copies_only_while_its_window_is_active() {
    let (app, _scratch) = open("copy-focus", A_WHILE, CELLS);
    let mut app = app.borrow_mut();
    let id = focused(&app);
    let copied = |app: &App| match &app.clipboard {
        Clipboard::Private { copied, .. } => copied.clone(),
        Clipboard::System(_) => panic!("the clipboard of the user"),
    };
    app.win.focused = false;
    assert_eq!(
        app.copy_from_program(id, "one"),
        Err("clipboard copy ignored: the window is not active".to_owned())
    );
    assert_eq!(copied(&app), None);
    app.win.focused = true;
    assert_eq!(app.copy_from_program(id, "two"), Ok(()));
    assert_eq!(copied(&app).as_deref(), Some("two"));
    assert!(app.close());
}

/// The panes of every window.
fn panes(app: &App) -> Vec<PaneId> {
    let windows = app.win.iter();
    let slots = windows.flat_map(|window| window.panes.all().iter());
    slots.map(|slot| slot.id()).collect()
}

/// The columns and rows of the one pane that is not in `before`.
fn new_grid(app: &App, before: &[PaneId]) -> (u16, u16) {
    let new: Vec<PaneId> = panes(app)
        .into_iter()
        .filter(|id| !before.contains(id))
        .collect();
    assert_eq!(new.len(), 1, "one new pane");
    let grid = app.record(new[0]).expect("the pane").grid;
    (grid.columns, grid.rows)
}

#[test]
fn a_new_window_has_the_cells_of_its_source_and_a_request_those_of_the_start() {
    let (app, _scratch) = open("cells", A_WHILE, CELLS);
    let mut app = app.borrow_mut();
    let source = app.win.id;
    let before = panes(&app);
    app.run_command(Command::TabNew).expect("a tab");
    // The tab bar takes rows of the window, which keeps its size.
    let (columns, rows) = new_grid(&app, &before);
    assert_eq!(columns, 90);
    assert!(rows < 20, "{rows}");

    let before = panes(&app);
    app.run_command(Command::WindowNew).expect("a window");
    assert_eq!(new_grid(&app, &before), (90, rows));

    let before = panes(&app);
    let reply = app.in_window(source, |app| app.answer(&new_window_line()));
    let outcome = reply.expect("the window").outcome;
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(new_grid(&app, &before), (90, 20));
    assert!(app.close());
}

/// The window it is opened from reaches past the free part of its monitor.
#[test]
fn a_new_window_is_no_larger_than_the_room_on_the_monitor() {
    let (app, _scratch) = open("room", A_WHILE, (90, 500));
    let mut app = app.borrow_mut();
    let menu = app.prefs.menu_bar();
    let room = app.win.window.client_room(menu).expect("the room");
    let source = app.win.surface.size();
    assert!(source.1 > room.1, "{source:?} fits into {room:?}");
    let before = panes(&app);
    app.run_command(Command::WindowNew).expect("a window");
    let new = panes(&app).into_iter().find(|id| !before.contains(id));
    let window = new.and_then(|id| app.window_of(id)).expect("a window");
    let size = app.in_window(window, |app| app.win.surface.size());
    let size = size.expect("the window");
    assert!(size.0 <= room.0 && size.1 <= room.1, "{size:?} in {room:?}");
    assert!(app.close());
}

#[test]
fn there_is_one_about_window_and_it_goes_with_the_window_that_owns_it() {
    let (app, _scratch) = open("about", A_WHILE, CELLS);
    let mut app = app.borrow_mut();
    let first = app.win.id;
    assert_eq!(app.about_view(), None);
    assert_eq!(app.run_command(Command::HelpAbout), Ok(Executed::Done));
    let (owner, view) = app.about_view().expect("open");
    assert_eq!((owner, view.raise_requests), (Some(first), 0));
    assert!(view.logo && !view.foreground);
    app.run_command(Command::HelpAbout).expect("again");
    let (_, view) = app.about_view().expect("open");
    assert_eq!(view.raise_requests, 1);

    app.run_command(Command::WindowNew).expect("a window");
    let mut ids = app.win.iter().map(|window| window.id);
    let other = ids.find(|&id| id != first);
    drop(ids);
    let second = other.expect("another window");
    app.in_window(second, |app| app.run_command(Command::HelpAbout))
        .expect("the window")
        .expect("asked there");
    let (owner, view) = app.about_view().expect("open");
    assert_eq!((owner, view.raise_requests), (Some(second), 2));

    // Its owner closes; the other window is left as it is.
    let effects = app.workspace.close_window(second).expect("closed");
    let change = crate::app::commands::Change {
        effects,
        ..Default::default()
    };
    app.apply_change(change).expect("applied");
    assert_eq!(app.about_view(), None);

    // Open again, and the program closes.
    app.in_window(first, |app| app.run_command(Command::HelpAbout))
        .expect("the window")
        .expect("opened");
    assert_eq!(app.about_view().map(|(owner, _)| owner), Some(Some(first)));
    assert!(app.close());
    assert_eq!(app.about_view(), None);
}
