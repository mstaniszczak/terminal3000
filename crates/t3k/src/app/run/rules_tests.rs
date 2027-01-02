//! Rules that need the application to be tested: when a pane closes by itself,
//! when a program may copy, how big a new window opens and what zooming leaves
//! alone. The windows never take the focus and the clipboard is a private one.

use std::path::{Path, PathBuf};

use t3k_core::Palette;
use t3k_core::ShellCommand;
use t3k_core::alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
use t3k_core::command::Command;
use t3k_core::directory::Directory;
use t3k_core::foreground::Session;
use t3k_core::input::{Mods, MouseButton};
use t3k_core::settings::MIN_RUN_TO_CLOSE;

use super::*;
use crate::app::clipboard::Clipboard;
use crate::app::control::{Control, FarDrop, SendAnswer};
use crate::app::event::{InputEvent, KeyStroke, MouseInput, MouseKind};
use crate::app::keyboard::vk;
use crate::app::preferences::{Editor, Preferences};
use crate::app::{ClipboardChoice, Executed, Serve, Settings, start_tabs};
use crate::cli::send::new_window_line;
use crate::frame::chrome::FindHit;
use crate::frame::recovery::DeviceKind;
use crate::platform::types::PointerShape;
use crate::platform::types::{DragInput, DropAnswer, Point};

/// A directory of one test with its settings file, removed with it.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const SETTINGS: &str = r#"{"close_on_exit": "success", "tab_bar": "auto"}"#;

/// An application of one pane of `cells` that runs `cmd /d /c line`, not
/// launched yet.
fn open(name: &str, line: &str, cells: (u32, u32)) -> (Rc<RefCell<App>>, Scratch) {
    open_with(name, line, cells, SETTINGS, 1)
}

/// [`open`] with these settings and `windows` windows of one such pane.
fn open_with(
    name: &str,
    line: &str,
    cells: (u32, u32),
    text: &str,
    windows: usize,
) -> (Rc<RefCell<App>>, Scratch) {
    let directory = format!("t3k-rules-test-{}-{name}", std::process::id());
    let scratch = Scratch(std::env::temp_dir().join(directory));
    std::fs::create_dir_all(&scratch.0).expect("a directory");
    let file = scratch.0.join("settings.json");
    std::fs::write(&file, text).expect("the settings file");
    let system = crate::platform::system_directory().expect("the system");
    let shell = ShellCommand::new(system.join("cmd.exe"), ["/d", "/c", line]);
    let editor = Editor::Recorded(Vec::new());
    let settings = Settings {
        shells: vec![shell.clone(); windows],
        cells,
        device: DeviceKind::Warp,
        activate: false,
        clipboard: ClipboardChoice::Private(Some("two\r\nlines".to_owned())),
        trace_input: false,
        preferences: Preferences::load(Some(file), editor, Path::new(&system)),
        serve: Serve::Nobody,
    };
    let app = start_tabs(settings, windows, 1, (1, 1), shell).expect("the application");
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

/// The client area of every window and the room there is on the monitor of the
/// first.
fn sizes_and_room(app: &App) -> (Vec<(u32, u32)>, (u32, u32)) {
    let menu = app.prefs.menu_bar();
    let room = app.win.window.client_room(menu).expect("the room");
    let sizes = app.win.iter().map(|window| window.surface.size());
    (sizes.collect(), room)
}

fn fits((width, height): (u32, u32), room: (u32, u32)) -> bool {
    width <= room.0 && height <= room.1
}

/// The system alone would let a window be larger than the free part of the
/// screen.
#[test]
fn a_window_asked_for_is_no_larger_than_the_room_on_the_monitor() {
    let (app, _scratch) = open("asked", A_WHILE, (90, 500));
    let mut app = app.borrow_mut();
    let reply = app.answer(&new_window_line());
    assert!(reply.outcome.is_ok(), "{:?}", reply.outcome);
    let (sizes, room) = sizes_and_room(&app);
    let [_, asked] = sizes[..] else {
        panic!("two windows: {sizes:?}");
    };
    assert!(fits(asked, room), "{asked:?} in {room:?}");
    assert!(app.close());
}

#[test]
fn the_other_windows_of_a_start_are_no_larger_than_the_room_either() {
    let (app, _scratch) = open_with("others", A_WHILE, (90, 500), SETTINGS, 2);
    let mut app = app.borrow_mut();
    let (sizes, room) = sizes_and_room(&app);
    let [_, second] = sizes[..] else {
        panic!("two windows: {sizes:?}");
    };
    assert!(fits(second, room), "{second:?} in {room:?}");
    assert!(app.close());
}

/// Only text larger than usual cuts the first window of a start: at the usual
/// size it is left to the system, see
/// [`a_new_window_is_no_larger_than_the_room_on_the_monitor`].
#[test]
fn a_start_with_large_text_is_cut_to_the_screen() {
    let large = r#"{"font_size": 72}"#;
    let (app, _scratch) = open_with("large", A_WHILE, (500, 500), large, 2);
    let mut app = app.borrow_mut();
    let (sizes, room) = sizes_and_room(&app);
    assert_eq!(sizes.len(), 2);
    for size in sizes {
        assert!(fits(size, room), "{size:?} in {room:?}");
    }
    let id = focused(&app);
    let grid = app.record(id).expect("the pane").grid;
    assert!(grid.columns < 500 && grid.rows < 500, "{grid:?}");
    assert!(app.close());
}

/// The colours of a pane, those it draws with and those it answers its
/// program with.
fn palettes(app: &mut App, id: PaneId) -> (Palette, Palette) {
    let slot = app.slot(id).expect("the pane");
    (*slot.screen.palette(), slot.pane.palette())
}

/// The font and the colours of the settings reach every window when the file is
/// read again, and leave with it.
#[test]
fn a_reload_gives_every_window_the_font_and_the_colours() {
    let (app, scratch) = open_with("looks", A_WHILE, CELLS, "{}", 2);
    let mut app = app.borrow_mut();
    let reload = |app: &mut App, text: &str| {
        std::fs::write(scratch.0.join("settings.json"), text).expect("the settings file");
        app.run_command(Command::SettingsReload).expect("reloaded");
        app.settle_text_size(Instant::now());
        app.in_each_window(|app| app.frame(Instant::now()));
    };
    let looks = |app: &mut App| {
        let mut windows = Vec::new();
        app.in_each_window(|app| {
            let frame = app.win.focused_screen().frame();
            windows.push((
                app.font_family().to_owned(),
                app.palette(),
                app.win.surface.metrics(),
                frame.background,
            ));
        });
        assert_eq!(windows.len(), 2);
        windows
    };
    // A second tab, so that the first pane of this window is not seen.
    let hidden = focused(&app);
    app.in_each_window(|app| app.frame(Instant::now()));
    app.run_command(Command::TabNew).expect("a tab");
    app.in_each_window(|app| app.frame(Instant::now()));
    let before = looks(&mut app);
    let (_, palette, cell, background) = before[0].clone();
    assert_eq!(palette, Palette::BUILT_IN);
    assert_eq!(app.engine.font_sets(), 1);

    let text = r##"{"font_family": "Courier New", "colors": {"background": "#fdf6e3"}}"##;
    reload(&mut app, text);
    let chosen = app.prefs.palette();
    assert_ne!(chosen, Palette::BUILT_IN);
    for (name, palette, other_cell, background) in looks(&mut app) {
        assert_eq!(name, "Courier New");
        assert_eq!(palette, chosen);
        assert_ne!(other_cell, cell);
        assert_eq!(background, 0xFDF6E3);
    }
    for id in panes(&app) {
        let window = app.window_of(id).expect("its window");
        let both = app.in_window(window, |app| palettes(app, id));
        assert_eq!(both, Some((chosen, chosen)), "{id}");
    }
    assert_eq!(app.prefs.summary(), None);
    // The fonts of the family before are gone.
    assert_eq!(app.engine.font_sets(), 1);

    // The hidden tab has its old picture until it is shown.
    let of_hidden = |app: &mut App| app.slot(hidden).expect("kept").screen.frame().background;
    assert_eq!(of_hidden(&mut app), background);
    app.run_command(Command::TabPrevious)
        .expect("the first tab");
    assert_eq!(focused(&app), hidden);
    app.frame(Instant::now());
    assert_eq!(of_hidden(&mut app), 0xFDF6E3);

    // A pane made now has the colours from the start.
    let others = panes(&app);
    app.run_command(Command::TabNew).expect("another tab");
    let new = panes(&app).into_iter().find(|id| !others.contains(id));
    let new = new.expect("a new pane");
    assert_eq!(palettes(&mut app, new), (chosen, chosen));

    reload(&mut app, "{}");
    for (look, was) in looks(&mut app).into_iter().zip(before) {
        assert_eq!((look.0, look.1, look.3), (was.0, was.1, was.3));
    }
    for id in panes(&app) {
        let window = app.window_of(id).expect("its window");
        let both = app.in_window(window, |app| palettes(app, id));
        assert_eq!(both, Some((Palette::BUILT_IN, Palette::BUILT_IN)), "{id}");
    }
    assert_eq!(app.engine.font_sets(), 1);
    assert!(app.close());
}

/// A family that is gone when fonts are made again is said over the focused
/// pane, once, and the built-in one is drawn.
#[test]
fn a_font_that_is_lost_while_running_is_said_once_over_a_pane() {
    let (app, _scratch) = open("lost-font", A_WHILE, CELLS);
    let mut app = app.borrow_mut();
    let app = &mut *app;
    let id = focused(app);
    let built_in = app.font_family().to_owned();
    // As if the family of the settings had been removed: the fonts made from
    // now on cannot have it.
    assert!(app.engine.set_font_family(Some("No Such Font")));
    app.win.surface.refit(&mut app.engine).expect("other fonts");
    assert_eq!(app.font_family(), built_in);
    app.report_font_failure();
    let said = |app: &mut App| app.slot(id).expect("the pane").error.clone();
    let failure = said(app).expect("said");
    assert_eq!(
        failure,
        r#"the font of the panes cannot be used: "No Such Font" is not installed"#
    );
    let overlay = app.win.focused_screen().overlay().map(str::to_owned);
    assert_eq!(overlay, Some(failure));

    // Other sizes make other fonts, which lack it just as much.
    app.win.panes.get_mut(id).expect("the pane").error = None;
    assert!(app.engine.set_text_size(20));
    app.win
        .surface
        .refit(&mut app.engine)
        .expect("larger fonts");
    app.report_font_failure();
    assert_eq!(said(app), None);
    assert!(app.close());
}

/// A maximized window gets no message with the size it goes back to, so the
/// cells that size is counted in are taken over when they change.
#[test]
fn zooming_counts_the_size_behind_a_maximized_window_in_the_new_cells() {
    let (app, _scratch) = open("restored", A_WHILE, CELLS);
    let mut app = app.borrow_mut();
    let (cell, dpi) = (app.win.surface.metrics(), app.win.surface.dpi());
    let size = (640, 480);
    app.win.maximized = true;
    app.win.restored = Some(Restored { size, cell, dpi });
    app.run_command(Command::ZoomIn).expect("zoomed");
    app.run_command(Command::ZoomIn).expect("zoomed");
    app.settle_text_size(Instant::now());
    let larger = app.win.surface.metrics();
    assert_ne!(larger, cell);
    let restored = app.win.restored.expect("kept");
    assert_eq!(
        (restored.size, restored.cell, restored.dpi),
        (size, larger, dpi)
    );
    // Measured on a monitor of another DPI: its cells are not those of this
    // one, and stay.
    let other = Restored {
        size,
        cell: larger,
        dpi: dpi * 2,
    };
    app.win.restored = Some(other);
    app.run_command(Command::ZoomReset).expect("reset");
    app.settle_text_size(Instant::now());
    assert_eq!(app.win.surface.metrics(), cell);
    assert_eq!(app.win.restored.expect("kept").cell, larger);
    assert!(app.close());
}

/// One notch of the wheel away from the user with Ctrl, over the pane.
fn ctrl_wheel(app: &mut App, id: PaneId) {
    let body = app.slot(id).expect("the pane").screen.frame().rect;
    let mouse = MouseInput {
        kind: MouseKind::Wheel {
            delta: 120,
            lines: 3,
        },
        x: i32::try_from(body.x + body.width / 2).expect("in the window"),
        y: i32::try_from(body.y + body.height / 2).expect("in the window"),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
        time: 1000,
    };
    app.control_pane(id, Some(InputEvent::Mouse(mouse)), Instant::now());
}

/// A turn of the wheel by accident changes the size of the text and nothing
/// else.
#[test]
fn the_wheel_zooms_and_leaves_a_question_a_name_and_the_window_used_last() {
    let (app, _scratch) = open("wheel", A_WHILE, CELLS);
    let mut app = app.borrow_mut();
    let id = focused(&app);
    app.slot(id).expect("the pane").pane.launch();
    let first = app.win.id;
    let reply = app.answer(&new_window_line());
    assert!(reply.outcome.is_ok(), "{:?}", reply.outcome);
    let mut ids = app.win.iter().map(|window| window.id);
    let second = ids.find(|&other| other != first).expect("another window");
    drop(ids);
    let zoomed = |app: &App, notches: u32| {
        assert_eq!(app.text_size.points(), 11 + notches);
    };

    app.run_command(Command::PaneClose).expect("asked");
    assert!(app.win.closing.question().is_some(), "no question");
    app.front = second;
    ctrl_wheel(&mut app, id);
    assert!(app.win.closing.question().is_some(), "the question went");
    assert_eq!(app.front, second);
    zoomed(&app, 1);
    app.drop_question();

    app.run_command(Command::PaneRename).expect("naming");
    assert!(app.win.naming.is_some(), "no name field");
    app.front = second;
    ctrl_wheel(&mut app, id);
    assert!(app.win.naming.is_some(), "the name was stored");
    assert_eq!(app.front, second);
    zoomed(&app, 2);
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

/// A pane with a running program and its search bar open.
fn searching(name: &str) -> (Rc<RefCell<App>>, Scratch, PaneId) {
    let (app, scratch) = open(name, A_WHILE, CELLS);
    let id = {
        let mut app = app.borrow_mut();
        let id = focused(&app);
        app.slot(id).expect("the pane").pane.launch();
        app.run_command(Command::Search).expect("the bar");
        id
    };
    (app, scratch, id)
}

/// Where the pointer is over a part of the bar.
fn over(app: &mut App, part: FindHit, kind: MouseKind) {
    let area = app.find_area(part).expect("a bar");
    let middle = |from: u32, size: u32| i32::try_from(from + size / 2).expect("small");
    let mouse = MouseInput {
        kind,
        x: middle(area.x, area.width),
        y: middle(area.y, area.height),
        mods: Mods::default(),
        time: 0,
    };
    app.route(InputEvent::Mouse(mouse), Instant::now());
}

fn click_bar(app: &mut App) {
    over(app, FindHit::Field, MouseKind::Down(MouseButton::Left));
    over(app, FindHit::Field, MouseKind::Up(MouseButton::Left));
}

fn press(app: &mut App, vk: u16, mods: Mods, text: &str) {
    let stroke = KeyStroke {
        vk,
        mods,
        count: 1,
        text: text.encode_utf16().collect(),
        unshifted: u32::from(vk),
        // Long after any question was seen.
        time: 1_000_000,
        ..KeyStroke::default()
    };
    app.route(InputEvent::Key(stroke), Instant::now());
}

/// Ctrl+Shift+F, the shortcut of the search.
fn shortcut(app: &mut App) {
    let mods = Mods {
        ctrl: true,
        shift: true,
        ..Mods::default()
    };
    press(app, u16::from(b'F'), mods, "\x06");
}

/// The controller of a pane of the window.
fn control(app: &mut App, id: PaneId) -> &mut Control {
    &mut app.win.panes.get_mut(id).expect("the pane").control
}

fn asks(app: &mut App, id: PaneId) -> bool {
    app.slot(id).expect("the pane").control.prompt().is_some()
}

/// Whether the bar is drawn with a caret and keys go to it.
fn bar_has_keys(app: &mut App, id: PaneId) -> bool {
    app.refresh_chrome();
    let drawn = app.search_view(id).expect("a bar").has_keys;
    assert_eq!(drawn, app.search_has_keys(id), "drawn and routed differ");
    drawn
}

type Ask = fn(&mut App, PaneId);

/// Regression: a click on the bar gave it a caret while a question about a
/// paste went on waiting, and the Enter meant for the search confirmed it.
#[test]
fn a_question_that_can_be_dropped_is_dropped_when_the_bar_takes_the_keys() {
    let (app, _scratch, id) = searching("find-drops");
    let mut app = app.borrow_mut();
    let questions: [(&str, Ask); 4] = [
        ("paste", |app, _| {
            app.run_command(Command::Paste).expect("a paste");
        }),
        ("paste into all", |app, id| {
            let control = control(app, id);
            assert!(control.ask_paste_all("two\r\nlines".to_owned(), vec![id]));
        }),
        ("far end", |app, id| {
            let drop = FarDrop {
                paths: Vec::new(),
                session: Session { id: 1, created: 1 },
                note: None,
            };
            assert!(control(app, id).ask_far_end(drop));
        }),
        ("send", |app, id| {
            let (yes, _) = std::sync::mpsc::sync_channel(1);
            let control = control(app, id);
            assert!(control.ask_send(vec!["Send?".to_owned()], yes, true, false));
        }),
    ];
    for (name, ask) in questions {
        for take in [click_bar as fn(&mut App), shortcut] {
            app.leave_search(id);
            ask(&mut app, id);
            app.show_overlay(id);
            assert!(asks(&mut app, id), "{name}: nothing was asked");
            take(&mut app);
            assert!(!asks(&mut app, id), "{name}: the question stays");
            assert!(bar_has_keys(&mut app, id), "{name}");
        }
    }
    assert!(app.close());
}

/// Regression: a question that stays took the Enter typed at a bar that looked
/// focused.
#[test]
fn a_question_that_stays_has_the_keys_until_it_is_answered() {
    let (app, _scratch, id) = searching("find-stays");
    let mut app = app.borrow_mut();
    for overwrite in [true, false] {
        app.leave_search(id);
        let (yes, answer) = std::sync::mpsc::sync_channel(1);
        let (sent, send_answer) = std::sync::mpsc::sync_channel(1);
        let held = control(&mut app, id);
        let asked = if overwrite {
            held.ask_overwrite(vec!["Overwrite?".to_owned()], yes)
        } else {
            held.ask_send(vec!["Send?".to_owned()], sent, false, false)
        };
        assert!(asked);
        app.show_overlay(id);
        control(&mut app, id).presented(1);

        for take in [click_bar as fn(&mut App), shortcut] {
            take(&mut app);
            assert!(asks(&mut app, id), "the question went");
            assert!(!bar_has_keys(&mut app, id));
        }

        press(&mut app, vk::RETURN, Mods::default(), "\r");
        if overwrite {
            assert_eq!(answer.try_recv(), Ok(true));
        } else {
            assert_eq!(send_answer.try_recv(), Ok(SendAnswer::Send));
        }
        assert!(!asks(&mut app, id));
        // What was asked for by the click or the shortcut holds from now on.
        assert!(bar_has_keys(&mut app, id));
    }
    assert!(app.close());
}

#[test]
fn a_question_about_closing_and_a_name_field_keep_the_keys_from_the_bar() {
    let (app, _scratch, id) = searching("find-closing");
    let mut app = app.borrow_mut();
    for take in [click_bar as fn(&mut App), shortcut] {
        app.leave_search(id);
        app.run_command(Command::PaneClose).expect("the command");
        assert!(app.win.closing.question().is_some(), "nothing was asked");
        assert!(!bar_has_keys(&mut app, id));
        take(&mut app);
        assert!(app.win.closing.question().is_none());
        assert!(bar_has_keys(&mut app, id));
    }

    app.run_command(Command::PaneRename).expect("the command");
    assert!(app.win.naming.is_some());
    assert!(!bar_has_keys(&mut app, id));
    // Any command ends the edit, this one too.
    app.run_command(Command::Search).expect("the bar");
    assert!(app.win.naming.is_none());
    assert!(bar_has_keys(&mut app, id));
    assert!(app.close());
}

/// Regression: a message that appeared while the bar stood at the bottom was
/// drawn under it.
#[test]
fn a_bar_at_the_bottom_makes_room_for_a_message() {
    let (app, _scratch, id) = searching("find-message");
    let mut app = app.borrow_mut();
    // With the cursor on the first row the bar stands at the bottom.
    app.consume(id, true, Instant::now());
    app.refresh_chrome();
    let pane = app.slot(id).expect("the pane").screen.frame().rect;
    let cell = app.win.surface.metrics().height;
    let bar = |app: &App| app.search_view(id).expect("a bar").bar.expect("placed").0;
    let bottom_of = |area: t3k_core::model::Rect| i64::from(area.y) + i64::from(area.height);
    let low = bottom_of(bar(&app));
    assert!(low > i64::from(pane.y + pane.height / 2), "at the top");

    app.show_error(id, "paste failed: a test".to_owned());
    app.refresh_chrome();
    let message = i64::from(pane.y + (pane.height / cell - 1) * cell);
    assert!(bottom_of(bar(&app)) <= message, "over the message");
    assert!(app.close());
}

#[test]
fn the_pointer_is_one_for_text_only_over_the_field_of_the_bar() {
    let (app, _scratch, _) = searching("find-pointer");
    let mut app = app.borrow_mut();
    for (part, shape) in [
        (FindHit::Field, PointerShape::Text),
        (FindHit::Status, PointerShape::Arrow),
        (FindHit::Older, PointerShape::Arrow),
        (FindHit::Field, PointerShape::Text),
        (FindHit::Close, PointerShape::Arrow),
    ] {
        over(&mut app, part, MouseKind::Move);
        assert_eq!(app.cursor(), shape, "{part:?}");
    }
    assert!(app.close());
}

/// Prints into a pane as its program would.
fn print(app: &mut App, id: PaneId, text: &str) {
    let pane = &app.slot(id).expect("the pane").pane;
    let printed = pane.update_term(|term| {
        Processor::<StdSyncHandler>::new().advance(term, text.as_bytes());
    });
    assert!(printed.is_some());
}

/// Regression: an Enter that was held after it had answered a question moved
/// among the matches, as the bar had seen an earlier press of it.
#[test]
fn a_key_that_answered_a_question_does_not_repeat_into_the_bar() {
    let (app, _scratch) = open("find-held", A_WHILE, CELLS);
    let mut app = app.borrow_mut();
    let id = focused(&app);
    app.slot(id).expect("the pane").pane.launch();
    print(&mut app, id, &"here\r\n".repeat(5));
    app.run_command(Command::Search).expect("the bar");
    for unit in "here".encode_utf16() {
        app.route(InputEvent::Text { unit, repeat: 1 }, Instant::now());
    }
    let current = |app: &App| app.search_view(id).expect("a bar").current;
    press(&mut app, vk::RETURN, Mods::default(), "\r");
    assert_eq!(current(&app), Some(2));

    let (yes, _answer) = std::sync::mpsc::sync_channel(1);
    assert!(control(&mut app, id).ask_overwrite(vec!["Overwrite?".to_owned()], yes));
    app.show_overlay(id);
    control(&mut app, id).presented(1);
    app.refresh_chrome();
    press(&mut app, vk::RETURN, Mods::default(), "\r");
    assert!(!asks(&mut app, id));
    let held = KeyStroke {
        vk: vk::RETURN,
        count: 1,
        repeat: true,
        ..KeyStroke::default()
    };
    // Before and after the bar is drawn with the keys again.
    app.route(InputEvent::Key(held.clone()), Instant::now());
    app.refresh_chrome();
    app.route(InputEvent::Key(held), Instant::now());
    assert_eq!(current(&app), Some(2));
    assert!(app.close());
}

/// Regression: with the keys in the bar, the path of a drop was typed at the
/// prompt and the Enter after it went to the bar.
#[test]
fn a_drop_of_files_takes_the_keys_from_the_bar() {
    let (app, scratch, id) = searching("find-drop");
    let mut app = app.borrow_mut();
    assert!(bar_has_keys(&mut app, id));
    let file = scratch.0.join("dropped.txt");
    std::fs::write(&file, "text").expect("a file");
    let pane = app.slot(id).expect("the pane").screen.frame().rect;
    let at = Point {
        x: i32::try_from(pane.x + pane.width / 2).expect("small"),
        y: i32::try_from(pane.y + pane.height / 2).expect("small"),
    };
    // Only a pane whose program runs takes files.
    let started = Instant::now();
    while !matches!(
        app.slot(id).expect("the pane").pane.state(),
        PaneState::Running
    ) {
        assert!(started.elapsed() < Duration::from_secs(60), "not running");
        std::thread::sleep(Duration::from_millis(10));
    }
    app.drag_input(DragInput::Enter { files: true, at });
    let answer = app.drag_input(DragInput::Drop {
        paths: vec![file],
        at,
    });
    assert_eq!(answer, DropAnswer::Copy);
    assert!(!bar_has_keys(&mut app, id));
    assert!(app.close());
}
