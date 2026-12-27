use t3k_core::command::Command;
use t3k_core::input::{Mods, MouseButton};
use t3k_core::keys::{Bindings, Chord};
use t3k_core::model::{Rect, Side};
use t3k_core::settings::{PaneHeader, TabBar};

use super::super::commands::{self, ChromeOptions, Geometry, Shape, Step};
use super::super::dispatch::Shortcuts;
use super::super::event::{KeyStroke, MouseInput, MouseKind};
use super::super::keyboard::vk;
use super::super::keymap::Route;
use super::*;
use crate::frame::geometry::{CellMetrics, FontUnits, em_pixels};

const NONE: Mods = mods(false, false);

const fn mods(shift: bool, ctrl: bool) -> Mods {
    Mods {
        shift,
        ctrl,
        alt: false,
        win: false,
    }
}

/// A window of two tabs, the first of two panes.
struct Fixture {
    workspace: Workspace,
    window: WindowId,
    panes: Vec<PaneId>,
    naming: Option<Naming>,
    router: KeyRouter,
}

impl Fixture {
    fn new() -> Self {
        let mut workspace = Workspace::new();
        let (window, panes) = commands::open(&mut workspace, 2, (2, 1)).expect("a window");
        Self {
            workspace,
            window,
            panes,
            naming: None,
            router: KeyRouter::default(),
        }
    }

    fn tab(&self, of: usize) -> TabId {
        self.workspace.locate(self.panes[of]).expect("a pane").1
    }

    fn start(&mut self, target: Target) {
        self.naming = Naming::new(target, &self.workspace);
        assert!(self.naming.is_some());
    }

    fn take(&mut self, event: InputEvent) -> Taken {
        take(&mut self.naming, &mut self.router, &event)
    }

    fn type_text(&mut self, text: &str) {
        for unit in text.encode_utf16() {
            let taken = self.take(InputEvent::Text { unit, repeat: 1 });
            assert!(matches!(taken, Taken::Redraw | Taken::Kept), "{taken:?}");
        }
    }

    /// Does what the application does when the edit is over.
    fn end(&mut self, store: bool) {
        let naming = self.naming.take().expect("an edit");
        if store {
            naming.store(&mut self.workspace).expect("stored");
        }
    }

    fn tab_name(&self, of: usize) -> Option<&str> {
        self.workspace.tab(self.tab(of))?.name.as_deref()
    }

    fn pane_name(&self, of: usize) -> Option<&str> {
        self.workspace.pane(self.panes[of])?.name.as_deref()
    }

    /// The route of a press in the first pane, as its controller asks.
    fn route(&mut self, event: &KeyStroke) -> Route {
        let bindings = Bindings::new(&[]);
        let mut shortcuts = Shortcuts {
            router: &mut self.router,
            bindings: &bindings,
            workspace: &self.workspace,
            window: self.window,
            pane: self.panes[0],
            copying: false,
            far_end: false,
        };
        let event = t3k_core::input::KeyEvent {
            vk: event.vk,
            mods: event.mods,
            repeat: event.repeat,
            ..Default::default()
        };
        shortcuts.route(&event, false)
    }
}

fn stroke(vk: u16, mods: Mods, text: &str) -> KeyStroke {
    KeyStroke {
        vk,
        mods,
        count: 1,
        text: text.encode_utf16().collect(),
        ..KeyStroke::default()
    }
}

fn chord(text: &str) -> KeyStroke {
    let chord = Chord::parse(text).expect("a chord");
    stroke(chord.vk, mods(chord.shift, chord.ctrl), "")
}

fn key(vk: u16) -> InputEvent {
    InputEvent::Key(stroke(vk, NONE, ""))
}

#[test]
fn enter_stores_the_name_and_escape_does_not() {
    let mut fixture = Fixture::new();
    for target in [Target::Tab(fixture.tab(0)), Target::Pane(fixture.panes[0])] {
        fixture.start(target);
        fixture.type_text("build");
        assert_eq!(fixture.take(key(vk::RETURN)), Taken::End { store: true });
        fixture.end(true);
        fixture.start(target);
        // The edit starts with the name there is.
        assert_eq!(fixture.naming.as_ref().map(Naming::text), Some("build"));
        fixture.type_text("er");
        assert_eq!(fixture.take(key(vk::ESCAPE)), Taken::End { store: false });
        fixture.end(false);
    }
    assert_eq!(fixture.tab_name(0), Some("build"));
    assert_eq!(fixture.pane_name(0), Some("build"));
    assert_eq!(fixture.pane_name(1), None);
}

#[test]
fn an_empty_or_invisible_name_clears_it() {
    let mut fixture = Fixture::new();
    let pane = fixture.panes[0];
    // Nothing, blanks, a mark that has no letter and half a flag.
    for typed in ["", "   ", "\u{301}", "\u{1F1F5}"] {
        fixture
            .workspace
            .set_pane_name(pane, Some("old".to_owned()))
            .expect("a pane");
        fixture.start(Target::Pane(pane));
        for _ in 0..3 {
            fixture.take(key(vk::BACK));
        }
        fixture.type_text(typed);
        fixture.end(true);
        assert_eq!(fixture.pane_name(0), None, "{typed:?}");
    }
    // An automatic title is not a name: the edit of it starts empty.
    fixture.start(Target::Tab(fixture.tab(0)));
    assert_eq!(fixture.naming.as_ref().map(Naming::text), Some(""));
}

#[test]
fn an_edit_of_what_is_gone_is_dropped() {
    let mut fixture = Fixture::new();
    let pane = fixture.panes[0];
    let tab = fixture.tab(0);
    fixture.start(Target::Pane(pane));
    let fate = |fixture: &Fixture, placed| {
        let naming = fixture.naming.as_ref().expect("an edit");
        naming.fate(&fixture.workspace, fixture.window, placed)
    };
    assert_eq!(fate(&fixture, true), Fate::Keep);
    // No header to type in.
    assert_eq!(fate(&fixture, false), Fate::Store);
    fixture.workspace.close_pane(pane).expect("closed");
    assert_eq!(fate(&fixture, true), Fate::Drop);
    assert!(Naming::new(Target::Pane(pane), &fixture.workspace).is_none());

    fixture.start(Target::Tab(tab));
    assert_eq!(fate(&fixture, true), Fate::Keep);
    fixture.workspace.close_tab(tab).expect("closed");
    assert_eq!(fate(&fixture, true), Fate::Drop);
}

#[test]
fn an_edit_does_not_stay_when_another_tab_is_shown() {
    let mut fixture = Fixture::new();
    let (first, second) = (fixture.tab(0), fixture.tab(2));
    for target in [Target::Tab(first), Target::Pane(fixture.panes[1])] {
        fixture.workspace.activate(first).expect("a tab");
        fixture.start(target);
        fixture.type_text("kept");
        fixture.workspace.activate(second).expect("a tab");
        let naming = fixture.naming.as_ref().expect("an edit");
        let fate = naming.fate(&fixture.workspace, fixture.window, true);
        assert_eq!(fate, Fate::Store, "{target:?}");
        fixture.end(true);
    }
    assert_eq!(fixture.tab_name(0), Some("kept"));
    assert_eq!(fixture.pane_name(1), Some("kept"));
}

#[test]
fn losing_the_keyboard_focus_stores_and_is_passed_on() {
    let mut fixture = Fixture::new();
    fixture.start(Target::Pane(fixture.panes[0]));
    fixture.type_text("away");
    assert_eq!(fixture.take(InputEvent::FocusLost), Taken::StoreAndPass);
    // The mouse is not the edit's to take here.
    assert_eq!(fixture.take(InputEvent::CaptureLost), Taken::No);
    let mouse = InputEvent::Mouse(MouseInput {
        kind: MouseKind::Down(MouseButton::Left),
        x: 0,
        y: 0,
        mods: NONE,
        time: 0,
    });
    assert_eq!(fixture.take(mouse), Taken::No);
    fixture.end(true);
    assert_eq!(fixture.pane_name(0), Some("away"));
    // Without an edit nothing is taken.
    assert_eq!(fixture.take(key(vk::RETURN)), Taken::No);
}

#[test]
fn every_key_goes_to_the_name_and_the_router_stays_sound() {
    let mut fixture = Fixture::new();
    let split = chord("Ctrl+Shift+E");
    assert_eq!(
        fixture.route(&split),
        Route::Run(Command::PaneSplit(Side::Right))
    );
    fixture.start(Target::Pane(fixture.panes[0]));
    // Shortcuts, keys of the program and text are all the edit's.
    for event in [
        InputEvent::Key(split.clone()),
        InputEvent::Key(chord("Ctrl+Shift+W")),
        InputEvent::Key(stroke(u16::from(b'C'), mods(false, true), "\x03")),
        key(vk::TAB),
        key(vk::UP),
    ] {
        assert_eq!(fixture.take(event.clone()), Taken::Kept, "{event:?}");
    }
    assert_eq!(
        fixture.take(InputEvent::Key(chord("Shift+Insert"))),
        Taken::Paste
    );
    let held = KeyStroke {
        repeat: true,
        ..split.clone()
    };
    // Its repeat after the edit counts for nothing: the press was forgotten.
    assert_eq!(fixture.route(&held), Route::Swallow);
    assert_eq!(fixture.take(key(vk::RETURN)), Taken::End { store: true });
    fixture.end(true);
    let enter = KeyStroke {
        repeat: true,
        ..stroke(vk::RETURN, NONE, "\r")
    };
    assert_eq!(fixture.route(&enter), Route::Swallow);
    // The next press of a shortcut works at once.
    assert_eq!(
        fixture.route(&split),
        Route::Run(Command::PaneSplit(Side::Right))
    );
}

#[test]
fn a_key_held_since_before_the_edit_types_nothing() {
    let mut fixture = Fixture::new();
    fixture.start(Target::Pane(fixture.panes[0]));
    let held = |key: u8| KeyStroke {
        repeat: true,
        ..stroke(u16::from(key), NONE, &char::from(key).to_string())
    };
    // The key of the shortcut, still down after Ctrl and Shift were let go.
    assert_eq!(fixture.take(InputEvent::Key(held(b'r'))), Taken::Kept);
    // A key first pressed in the edit repeats in it.
    let press = stroke(u16::from(b'x'), NONE, "x");
    assert_eq!(fixture.take(InputEvent::Key(press)), Taken::Redraw);
    assert_eq!(fixture.take(InputEvent::Key(held(b'x'))), Taken::Redraw);
    assert_eq!(fixture.naming.as_ref().map(Naming::text), Some("xx"));
}

#[test]
fn what_is_in_a_tab_that_is_not_shown_has_its_tab_shown_first() {
    let mut fixture = Fixture::new();
    let (first, second) = (fixture.tab(0), fixture.tab(2));
    let window = fixture.window;
    fixture.workspace.activate(first).expect("a tab");
    let shown = [Target::Tab(first), Target::Pane(fixture.panes[1])];
    let hidden = [Target::Tab(second), Target::Pane(fixture.panes[2])];
    for target in shown {
        assert_eq!(hidden_tab(target, &fixture.workspace, window), None);
    }
    for target in hidden {
        assert_eq!(hidden_tab(target, &fixture.workspace, window), Some(second));
    }
    // With its tab shown the edit of a tab that was not stays.
    let options = ChromeOptions {
        tab_bar: TabBar::Always,
        pane_header: PaneHeader::Auto,
    };
    let geometry = Geometry::with_chrome((1000, 600), cell(), 96, options);
    let step = commands::execute(
        &mut fixture.workspace,
        window,
        Command::TabRename,
        fixture.panes[2],
        &geometry,
        false,
    );
    assert_eq!(step, Ok(Step::Name(Target::Tab(second))));
    fixture.workspace.activate(second).expect("a tab");
    fixture.start(Target::Tab(second));
    let naming = fixture.naming.as_ref().expect("an edit");
    assert_eq!(naming.fate(&fixture.workspace, window, true), Fate::Keep);
}

#[test]
fn an_edit_that_is_over_keeps_no_place_and_says_whether_to_store() {
    assert_eq!(Fate::Keep.ends(), None);
    assert_eq!(Fate::Store.ends(), Some(true));
    assert_eq!(Fate::Drop.ends(), Some(false));

    let mut fixture = Fixture::new();
    let (window, pane) = (fixture.window, fixture.panes[0]);
    let (first, second) = (fixture.tab(0), fixture.tab(2));
    fixture.workspace.activate(first).expect("a tab");
    fixture.start(Target::Pane(pane));
    let held = |fixture: &Fixture| {
        let naming = fixture.naming.as_ref().expect("an edit");
        naming.holds_place(&fixture.workspace, window)
    };
    assert_eq!(held(&fixture), Some(Target::Pane(pane)));
    // Another tab must not be laid out with a header for it.
    fixture.workspace.activate(second).expect("a tab");
    assert_eq!(held(&fixture), None);
    fixture.workspace.close_tab(first).expect("closed");
    assert_eq!(held(&fixture), None);
}

#[test]
fn only_what_the_edit_took_is_used_up() {
    for taken in [Taken::No, Taken::StoreAndPass] {
        assert!(!taken.used_up(), "{taken:?}");
    }
    for taken in [
        Taken::Kept,
        Taken::Redraw,
        Taken::Paste,
        Taken::End { store: true },
        Taken::End { store: false },
    ] {
        assert!(taken.used_up(), "{taken:?}");
    }
}

#[test]
fn only_the_field_itself_is_inside_the_edit() {
    let mut fixture = Fixture::new();
    let (tab, pane) = (fixture.tab(0), fixture.panes[0]);
    fixture.start(Target::Tab(tab));
    let naming = fixture.naming.as_ref().expect("an edit");
    assert!(naming.covers(Hit::Tabs(TabHit::Tab(tab))));
    assert!(!naming.covers(Hit::Tabs(TabHit::Close(tab))));
    assert!(!naming.covers(Hit::Tabs(TabHit::Tab(fixture.tab(2)))));
    assert!(!naming.covers(Hit::Header(pane)));
    fixture.start(Target::Pane(pane));
    let naming = fixture.naming.as_ref().expect("an edit");
    assert!(naming.covers(Hit::Header(pane)));
    assert!(!naming.covers(Hit::Header(fixture.panes[1])));
    assert!(!naming.covers(Hit::Pane(pane)));
}

/// 9 x 18 pixels.
fn cell() -> CellMetrics {
    let units = FontUnits {
        units_per_em: 2048,
        advance: 1200,
        ascent: 1900,
        descent: 480,
        line_gap: 0,
        underline_position: -200,
        underline_thickness: 100,
        strikeout_position: 600,
        strikeout_thickness: 100,
    };
    CellMetrics::new(units, em_pixels(11.0, 96), 96)
}

/// What naming the pane or the tab of a window of one tab and one pane gets
/// with these settings: whether it is refused, and whether the tab bar and the
/// header are there before and during the edit.
fn with_settings(
    tab_bar: TabBar,
    pane_header: PaneHeader,
    command: Command,
) -> (bool, [bool; 2], [bool; 2]) {
    let mut workspace = Workspace::new();
    let (window, panes) = commands::open(&mut workspace, 1, (1, 1)).expect("a window");
    let options = ChromeOptions {
        tab_bar,
        pane_header,
    };
    let geometry = Geometry::with_chrome((1000, 600), cell(), 96, options);
    let step = commands::execute(&mut workspace, window, command, panes[0], &geometry, false);
    let target = match step {
        Ok(Step::Name(target)) => Some(target),
        Ok(other) => panic!("unexpected {other:?}"),
        Err(why) => {
            assert!(why.contains("pane_header: never"), "{why}");
            None
        }
    };
    let shape = Shape {
        tabs: 1,
        panes: 1,
        named: false,
        broadcast: false,
    };
    let there = |geometry: Geometry| {
        (
            geometry.tab_bar(1) != Rect::default(),
            geometry.room(shape).metrics.header > 0,
        )
    };
    let (bar, header) = there(geometry);
    let (bar_then, header_then) = there(geometry.while_naming(target));
    (target.is_none(), [bar, bar_then], [header, header_then])
}

#[test]
fn each_visibility_setting_has_a_place_for_the_name_or_says_why() {
    use PaneHeader::{Always as Every, Auto as Some_, Never};
    let pane = Command::PaneRename;
    // A header appears for the edit, is there already, or is refused.
    assert_eq!(
        with_settings(TabBar::Always, Some_, pane),
        (false, [true, true], [false, true])
    );
    assert_eq!(
        with_settings(TabBar::Always, Every, pane),
        (false, [true, true], [true, true])
    );
    assert_eq!(
        with_settings(TabBar::Always, Never, pane),
        (true, [true, true], [false, false])
    );
    // The tab bar appears for the edit or is there already; headers do not
    // decide about tabs.
    let tab = Command::TabRename;
    assert_eq!(
        with_settings(TabBar::Auto, Never, tab),
        (false, [false, true], [false, false])
    );
    assert_eq!(
        with_settings(TabBar::Always, Never, tab),
        (false, [true, true], [false, false])
    );
}

#[test]
fn a_window_without_chrome_names_nothing() {
    let geometry = Geometry::new((1000, 600), cell());
    assert!(geometry.nowhere_to_name(Command::TabRename).is_some());
    assert!(geometry.nowhere_to_name(Command::PaneRename).is_some());
    assert_eq!(geometry.nowhere_to_name(Command::TabNew), None);
}
