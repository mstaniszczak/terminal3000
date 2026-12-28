use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use t3k_core::alerts::{Status, Why};
use t3k_core::model::{Metrics, Rect, Side, Tint, solve};

use super::*;
use crate::frame::chrome::{TabHit, header_colors};
use crate::frame::damage::Tracker;
use crate::frame::pacing::TITLE_PAUSE;
use crate::frame::picture::FakeFont;

const CELL: (u32, u32) = (9, 18);
const HEADER: u32 = 22;
const BAR: PixelRect = PixelRect {
    x: 0,
    y: 0,
    width: 450,
    height: 30,
};
const PROGRAM: &str = r"C:\Windows\System32\cmd.exe";

/// One window with its chrome, and what its panes would report.
struct Fixture {
    workspace: Workspace,
    panes: Vec<PaneId>,
    titles: BTreeMap<PaneId, String>,
    unseen: Vec<PaneId>,
    alerts: BTreeMap<PaneId, Status>,
    program: PathBuf,
    view: ChromeView,
    solved: Solved,
    tab_bar: PixelRect,
}

impl Fixture {
    /// Tabs of one pane each, the first one shown.
    fn new(tabs: usize) -> Self {
        let mut workspace = Workspace::new();
        let first = workspace.new_pane_id().expect("an identifier");
        let (window, _) = workspace.open_window(first).expect("a window");
        let mut panes = vec![first];
        for _ in 1..tabs {
            let pane = workspace.new_pane_id().expect("an identifier");
            workspace.open_tab(window, pane, false).expect("a tab");
            panes.push(pane);
        }
        let mut fixture = Self {
            workspace,
            panes,
            titles: BTreeMap::new(),
            unseen: Vec::new(),
            alerts: BTreeMap::new(),
            program: PathBuf::from(PROGRAM),
            view: ChromeView::default(),
            solved: Solved::default(),
            tab_bar: BAR,
        };
        fixture.lay_out();
        fixture
    }

    fn window(&self) -> &Window {
        &self.workspace.windows()[0]
    }

    fn tab(&self, place: usize) -> TabId {
        self.window().tabs[place].id
    }

    /// Splits the pane at `at`, with headers from then on.
    fn split(&mut self, at: usize) -> PaneId {
        let new = self.workspace.new_pane_id().expect("an identifier");
        self.workspace
            .split(self.panes[at], Side::Right, new)
            .expect("split");
        self.panes.push(new);
        self.lay_out();
        new
    }

    fn lay_out(&mut self) {
        let window = &self.workspace.windows()[0];
        let tab = window
            .tabs
            .iter()
            .find(|tab| tab.id == window.active)
            .expect("an active tab");
        let metrics = Metrics {
            cell: CELL,
            line: 1,
            header: if tab.tree.panes().count() > 1 {
                HEADER
            } else {
                0
            },
            min_cells: (10, 3),
        };
        let area = Rect {
            x: 0,
            y: self.tab_bar.height,
            width: 450,
            height: 300,
        };
        solve(&tab.tree, area, &metrics, tab.zoomed, &mut self.solved);
        self.view
            .place(self.tab_bar, CELL, Scale::new(96), &self.solved);
    }

    fn draw_with(&mut self, overlay: &Overlay<'_>) {
        let window = &self.workspace.windows()[0];
        let (titles, unseen, program) = (&self.titles, &self.unseen, &self.program);
        let alerts = &self.alerts;
        let facts = |id| PaneFacts {
            title: titles.get(&id).map(String::as_str),
            program: Some(program.as_path()),
            unseen: unseen.contains(&id),
            alert: alerts.get(&id).copied().unwrap_or_default(),
        };
        self.view
            .draw(window, &self.workspace, facts, overlay, &mut FakeFont(96));
    }

    fn draw(&mut self) {
        self.view.mark();
        self.draw_with(&Overlay::default());
    }

    fn bar(&self) -> String {
        self.view.tab_bar_text().expect("a tab bar")
    }

    fn header(&self, place: usize) -> Option<String> {
        self.view.header_text(self.panes[place])
    }

    /// The frames of the window with no pane screens.
    fn frames(&mut self) -> Shown<'_, PaneFrame> {
        self.view.with(&mut [])
    }

    /// Which of the frames have something to draw, and marks all as drawn.
    fn take_damaged(&mut self) -> Vec<usize> {
        let mut frames = self.frames();
        let damaged = (0..frames.len())
            .filter(|&index| !frames.frame(index).damage.is_empty())
            .collect();
        for index in 0..frames.len() {
            frames.frame_mut(index).damage.clear();
        }
        damaged
    }
}

#[test]
fn a_tab_is_called_by_its_name_its_title_or_its_program() {
    let path = PathBuf::from(PROGRAM);
    let shown = |name, title| {
        label(
            name,
            &PaneFacts {
                title,
                program: Some(&path),
                unseen: false,
                alert: Default::default(),
            },
        )
    };
    assert_eq!(shown(Some("build"), Some("title")), "build");
    assert_eq!(shown(None, Some(" \u{7} a title\r\n")), "a title");
    // Nothing that can be seen.
    for title in [
        None,
        Some(""),
        Some("  \u{1b}\u{202E} "),
        Some("\u{200B}\u{FEFF}"),
    ] {
        assert_eq!(shown(None, title), "cmd", "{title:?}");
        assert_eq!(shown(Some(""), title), "cmd", "{title:?}");
    }
    // What a console calls itself until the program names itself.
    assert_eq!(shown(None, Some(PROGRAM)), "cmd");
    let capitals = PROGRAM.to_uppercase();
    assert_eq!(shown(None, Some(&capitals)), "cmd");
    let busy = format!("{PROGRAM} - ping");
    assert_eq!(shown(None, Some(&busy)), busy);
    // A command that is given a path which ends as that of the program does.
    let given = format!(r"{PROGRAM} - type C:\backup\cmd.exe");
    assert_eq!(shown(None, Some(&given)), given);
    // The same file by another path, as behind an app execution alias.
    assert_eq!(shown(None, Some(r"D:\Apps\Shell_1.2\CMD.EXE")), "cmd");
    // Not a full path, and not that file.
    assert_eq!(shown(None, Some("cmd.exe")), "cmd.exe");
    let other = r"C:\Windows\System32\more.com";
    assert_eq!(shown(None, Some(other)), other);
    assert_eq!(label(None, &PaneFacts::default()), FALLBACK_LABEL);
}

#[test]
fn a_program_named_without_its_extension_is_known_by_its_path() {
    let named = PathBuf::from("pwsh");
    let facts = |title| PaneFacts {
        title: Some(title),
        program: Some(&named),
        unseen: false,
        alert: Default::default(),
    };
    assert_eq!(label(None, &facts(r"C:\Tools\pwsh.exe")), "pwsh");
    let other = r"C:\Tools\pwsh.cmd";
    assert_eq!(label(None, &facts(other)), other);
}

#[test]
fn a_window_is_called_by_the_title_or_the_program_of_its_pane() {
    let path = PathBuf::from(PROGRAM);
    assert_eq!(window_words(Some("a title"), &path), Some("a title"));
    for title in [None, Some(""), Some(" \u{7} "), Some(PROGRAM)] {
        assert_eq!(window_words(title, &path), Some("cmd"), "{title:?}");
    }
    let alias = r"D:\Apps\Shell_1.2\cmd.exe";
    assert_eq!(window_words(Some(alias), &path), Some("cmd"));
    let busy = format!("{PROGRAM} - ping");
    assert_eq!(window_words(Some(&busy), &path), Some(busy.as_str()));
}

#[test]
fn the_bar_names_the_tabs_by_their_focused_panes() {
    let mut fixture = Fixture::new(2);
    fixture.titles.insert(fixture.panes[0], "one".to_owned());
    fixture.draw();
    assert_eq!(fixture.bar(), "▎ one × cmd +");
    let tab = fixture.tab(1);
    fixture
        .workspace
        .set_tab_name(tab, Some("logs".to_owned()))
        .expect("a tab");
    fixture.draw();
    assert!(fixture.bar().contains("× logs +"), "{}", fixture.bar());
    // One pane needs no header.
    assert_eq!(fixture.header(0), None);
    assert_eq!(fixture.view.frames_before_panes(), 1);
}

/// The colour of the first shape of a picture: all of a header, or the line
/// below the tabs.
fn background(frame: &PaneFrame) -> u32 {
    match frame.picture.first() {
        Some(Item::Rect { color, .. }) => *color,
        other => panic!("no background: {other:?}"),
    }
}

#[test]
fn headers_name_the_shown_panes() {
    let mut fixture = Fixture::new(1);
    let new = fixture.split(0);
    fixture.titles.insert(fixture.panes[0], "left".to_owned());
    fixture.titles.insert(new, "right".to_owned());
    fixture.workspace.set_jump(new, Some(4)).expect("a pane");
    fixture.draw();
    assert_eq!(fixture.header(0).as_deref(), Some("left"));
    assert_eq!(fixture.header(1).as_deref(), Some("▎ 4 right"));
    // The label of the tab is that of the focused pane, the new one.
    assert!(fixture.bar().starts_with("▎ right "), "{}", fixture.bar());
    assert_eq!(fixture.view.frames_before_panes(), 3);

    // The focused one stands out.
    let backgrounds = |fixture: &mut Fixture| {
        let frames = fixture.frames();
        [1, 2].map(|index| background(frames.frame(index)))
    };
    let full = header_colors(None, true).0;
    let idle = header_colors(None, false).0;
    assert_eq!(backgrounds(&mut fixture), [idle, full]);
    fixture.workspace.focus(fixture.panes[0]).expect("a pane");
    fixture.draw();
    assert_eq!(backgrounds(&mut fixture), [full, idle]);
}

#[test]
fn colours_of_the_model_reach_the_header_and_the_tab() {
    let mut fixture = Fixture::new(1);
    fixture.split(0);
    let (pane, tab) = (fixture.panes[0], fixture.tab(0));
    fixture
        .workspace
        .set_pane_color(pane, Some(Tint::Green))
        .expect("a pane");
    fixture
        .workspace
        .set_tab_color(tab, Some(Tint::Red))
        .expect("a tab");
    fixture.draw();
    let frames = fixture.frames();
    let line = background(frames.frame(0));
    // The shown tab has the colour as strongly as a focused header does.
    assert_eq!(line, header_colors(Some(tint_rgb(Tint::Red)), true).0);
    let green = header_colors(Some(tint_rgb(Tint::Green)), false).0;
    assert_eq!(background(frames.frame(1)), green);
}

#[test]
fn a_tab_that_printed_while_hidden_is_marked() {
    let mut fixture = Fixture::new(2);
    fixture.unseen = fixture.panes.clone();
    fixture.draw();
    // Not the one that is shown.
    let bar = fixture.bar();
    assert_eq!(bar.matches('•').count(), 1, "{bar}");
    assert!(bar.find('•') > bar.find('×'), "{bar}");
}

#[test]
fn a_zoomed_pane_is_marked_on_its_tab_and_header() {
    let mut fixture = Fixture::new(1);
    let new = fixture.split(0);
    fixture.workspace.toggle_zoom(new).expect("a pane");
    fixture.lay_out();
    fixture.draw();
    assert_eq!(fixture.header(1).as_deref(), Some("▎ cmd [Z]"));
    assert_eq!(fixture.header(0), None);
    assert!(fixture.bar().contains("[Z]"), "{}", fixture.bar());
}

#[test]
fn only_what_changed_is_damaged() {
    let mut fixture = Fixture::new(2);
    let new = fixture.split(0);
    fixture.draw();
    assert_eq!(fixture.take_damaged(), [0, 1, 2]);
    // The same again.
    fixture.draw();
    assert_eq!(fixture.take_damaged(), [0_usize; 0]);
    // The title of the focused pane is on its header and its tab.
    fixture.titles.insert(new, "right".to_owned());
    fixture.draw();
    assert_eq!(fixture.take_damaged(), [0, 2]);
    // That of the other pane on its header only.
    fixture.titles.insert(fixture.panes[0], "left".to_owned());
    fixture.draw();
    assert_eq!(fixture.take_damaged(), [1]);
    // Unmarked, nothing is looked at.
    fixture.titles.insert(new, "later".to_owned());
    fixture.draw_with(&Overlay::default());
    assert_eq!(fixture.take_damaged(), [0_usize; 0]);
    assert!(!fixture.view.is_dirty());
}

/// Two tabs of the same shape and the same names: the frames of the headers say
/// the same after the switch, and are still drawn anew for the other panes.
#[test]
fn the_headers_of_another_tab_are_other_frames() {
    let mut fixture = Fixture::new(2);
    fixture.split(0);
    fixture.split(1);
    let second = fixture.tab(1);
    // The pane on the left of both has the focus, and the first tab is shown.
    for pane in [fixture.panes[1], fixture.panes[0]] {
        fixture.workspace.focus(pane).expect("a pane");
    }
    fixture.lay_out();
    fixture.draw();
    let mut tracker = Tracker::new();
    for _ in 0..2 {
        let mut frames = fixture.frames();
        tracker.plan(&frames, false);
        tracker.presented(&mut frames);
    }
    assert!(!tracker.needs_frame(&fixture.frames()));

    let said = [fixture.header(0), fixture.header(2)];
    fixture.workspace.activate(second).expect("a tab");
    fixture.lay_out();
    fixture.draw();
    assert_eq!([fixture.header(1), fixture.header(3)], said);
    let frames = fixture.frames();
    tracker.plan(&frames, false);
    // The layout is the same, so nothing but the keys asks for it.
    assert!(!tracker.full());
    for header in [1, 2] {
        assert!(tracker.fill(header), "{header}");
    }
    let keys: Vec<u32> = (0..frames.len())
        .map(|index| frames.frame(index).key)
        .collect();
    assert_eq!(keys[0], BAR_KEY);
    let ids: Vec<u32> = fixture.panes.iter().map(|pane| pane.get()).collect();
    assert!(keys[1..].iter().all(|key| !ids.contains(key)), "{keys:?}");
    assert_ne!(keys[1], keys[2]);
}

#[test]
fn a_name_being_typed_and_a_pane_that_wants_the_user_can_be_shown() {
    let mut fixture = Fixture::new(1);
    let new = fixture.split(0);
    let edit = EditLook {
        text: "typed",
        caret: 5,
    };
    fixture.view.mark();
    let wanting = Status::Waiting {
        why: Why::Question,
        since: 1,
    };
    fixture.alerts.insert(fixture.panes[0], wanting);
    fixture.draw_with(&Overlay {
        tab_edit: Some(edit),
        header_edit: Some((new, edit)),
        ..Overlay::default()
    });
    assert!(fixture.bar().starts_with("▎ ! typed"), "{}", fixture.bar());
    assert_eq!(fixture.header(1).as_deref(), Some("▎ typed"));
    assert_eq!(fixture.header(0).as_deref(), Some("cmd !"));
    // Each has a field to type in, and the header of the other pane has none.
    let frames = fixture.frames();
    let fields = [0, 1, 2].map(|index| {
        let items = frames.frame(index).picture.iter();
        items
            .filter(|item| matches!(item, Item::Rect { color: 0, .. }))
            .count()
    });
    assert_eq!(fields, [1, 0, 1]);
}

#[test]
fn the_active_tab_is_brought_into_view_when_it_changes() {
    let mut fixture = Fixture::new(12);
    fixture.tab_bar.width = 270;
    fixture.lay_out();
    fixture.draw();
    let last = fixture.tab(11);
    let shows = |fixture: &Fixture, tab| {
        let hits = &fixture.view.layout.tabs;
        hits.iter().any(|&(_, hit)| hit == TabHit::Tab(tab))
    };
    assert!(!shows(&fixture, last));
    fixture.workspace.activate(last).expect("a tab");
    fixture.lay_out();
    fixture.draw();
    assert!(shows(&fixture, last));
    // Scrolled away by hand, it stays there while nothing else changes.
    fixture.view.layout.first = 0;
    fixture.lay_out();
    fixture.draw();
    assert!(!shows(&fixture, last));
    // A narrower bar brings it back.
    fixture.tab_bar.width = 250;
    fixture.lay_out();
    fixture.draw();
    assert!(shows(&fixture, last));
}

#[test]
fn the_bar_and_the_headers_are_hit() {
    let mut fixture = Fixture::new(1);
    let new = fixture.split(0);
    fixture.draw();
    let hit = |x, y| fixture.view.hit(&fixture.solved, x, y, 96);
    let tab = fixture.tab(0);
    assert_eq!(hit(5, 5), Hit::Tabs(TabHit::Tab(tab)));
    let header = fixture.solved.panes[1].header.expect("a header");
    let (x, y) = (header.x as i32 + 20, header.y as i32 + 3);
    assert_eq!(hit(x, y), Hit::Header(new));
    assert_eq!(hit(x, y + HEADER as i32), Hit::Pane(new));
    assert!(matches!(
        hit(header.x as i32 - 1, y + 40),
        Hit::Divider { .. }
    ));
}

#[test]
fn a_window_without_chrome_has_no_frames_of_its_own() {
    let mut fixture = Fixture::new(2);
    fixture.tab_bar = PixelRect::default();
    fixture.lay_out();
    fixture.draw();
    assert_eq!(fixture.view.frames_before_panes(), 0);
    assert_eq!(
        (fixture.view.tab_bar(), fixture.view.tab_bar_text()),
        (None, None)
    );
    let mut panes = [PaneFrame::new(PixelRect::default(), 2, 1, 7)];
    let frames = fixture.view.with(&mut panes);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames.frame(0).background, 7);
    // And a title there changes nothing and wakes nobody.
    let now = Instant::now();
    fixture.view.title_changed(now);
    fixture.view.title_changed(now);
    assert!(!fixture.view.is_dirty());
    assert_eq!(fixture.view.title_deadline(), None);
}

#[test]
fn titles_reach_the_chrome_no_faster_than_twice_a_second() {
    let mut fixture = Fixture::new(1);
    fixture.draw();
    let start = Instant::now();
    fixture.view.title_changed(start);
    assert!(fixture.view.is_dirty());
    fixture.draw_with(&Overlay::default());
    let soon = start + Duration::from_millis(100);
    fixture.view.title_changed(soon);
    assert!(!fixture.view.is_dirty());
    assert_eq!(fixture.view.title_deadline(), Some(start + TITLE_PAUSE));
    fixture.view.take_due_titles(soon);
    assert!(!fixture.view.is_dirty());
    fixture.view.take_due_titles(start + TITLE_PAUSE);
    assert!(fixture.view.is_dirty());
    assert_eq!(fixture.view.title_deadline(), None);
}

#[test]
fn the_bar_scrolls_by_tabs_and_stops_at_its_ends() {
    let mut fixture = Fixture::new(12);
    fixture.tab_bar.width = 270;
    fixture.lay_out();
    fixture.draw();
    let tabs: Vec<TabId> = fixture.window().tabs.iter().map(|tab| tab.id).collect();
    let shown = |fixture: &Fixture| -> Vec<usize> {
        let area = |at: &usize| fixture.view.bar_area(&[TabHit::Tab(tabs[*at])]);
        (0..12).filter(|at| area(at).is_some()).collect()
    };
    let scroll = |fixture: &mut Fixture, by| {
        fixture.view.scroll(by);
        fixture.draw_with(&Overlay::default());
        fixture.take_damaged()
    };
    fixture.take_damaged();
    let start = shown(&fixture);
    assert_eq!(start[0], 0);
    assert_eq!(scroll(&mut fixture, 2), [0]);
    assert_eq!(shown(&fixture)[0], 2);
    // Past the end it stops, and then there is nothing to draw.
    assert_eq!(scroll(&mut fixture, 100), [0]);
    assert_eq!(shown(&fixture).last(), Some(&11));
    assert_eq!(scroll(&mut fixture, 1), [0_usize; 0]);
    assert_eq!(scroll(&mut fixture, -1), [0]);
    assert_eq!(scroll(&mut fixture, -100), [0]);
    assert_eq!(shown(&fixture), start);
    // At the start nothing is even marked.
    fixture.view.scroll(-1);
    assert!(!fixture.view.is_dirty());
}

#[test]
fn the_area_of_a_tab_is_its_label_and_its_close_mark() {
    let mut fixture = Fixture::new(2);
    fixture.draw();
    // Every tab as wide as these has a close mark.
    let other = fixture.tab(1);
    assert!(fixture.view.bar_area(&[TabHit::Close(other)]).is_some());
    let tab = fixture.tab(0);
    let label = fixture.view.bar_area(&[TabHit::Tab(tab)]).expect("shown");
    let close = fixture.view.bar_area(&[TabHit::Close(tab)]).expect("shown");
    let both = fixture
        .view
        .bar_area(&[TabHit::Tab(tab), TabHit::Close(tab)])
        .expect("shown");
    assert_eq!(label.x + label.width, close.x);
    assert_eq!(close.width, 26);
    assert_eq!(
        (both.x, both.width, both.height),
        (label.x, label.width + close.width, BAR.height)
    );
    // What is hit there is what was asked for.
    let hit = |x: u32| fixture.view.hit(&fixture.solved, x as i32, 3, 96);
    assert_eq!(hit(label.x), Hit::Tabs(TabHit::Tab(tab)));
    assert_eq!(
        hit(close.x + close.width - 1),
        Hit::Tabs(TabHit::Close(tab))
    );
    assert_eq!(fixture.view.bar_area(&[TabHit::Menu]), None);
}

/// A bar that goes, as with one tab left when it shows only for several, takes
/// its columns with it.
#[test]
fn a_bar_that_goes_is_not_hit_any_more() {
    let mut fixture = Fixture::new(2);
    fixture.draw();
    let tab = fixture.tab(0);
    assert_eq!(
        fixture.view.hit(&fixture.solved, 5, 5, 96),
        Hit::Tabs(TabHit::Tab(tab))
    );
    fixture.tab_bar = PixelRect::default();
    fixture.lay_out();
    fixture.draw();
    assert_eq!(fixture.view.bar_area(&[TabHit::Tab(tab)]), None);
    assert!(!matches!(
        fixture.view.hit(&fixture.solved, 5, 25, 96),
        Hit::Tabs(_)
    ));
    fixture.view.scroll(1);
    assert!(!fixture.view.is_dirty());
}

#[test]
fn the_bar_has_a_menu_button_only_when_asked_for() {
    let mut fixture = Fixture::new(2);
    fixture.draw();
    assert_eq!(fixture.view.bar_area(&[TabHit::Menu]), None);
    fixture.view.set_menu_button(true);
    assert!(fixture.view.is_dirty());
    fixture.draw();
    let button = fixture.view.bar_area(&[TabHit::Menu]).expect("shown");
    assert_eq!(
        fixture.view.hit(&fixture.solved, button.x as i32, 3, 96),
        Hit::Tabs(TabHit::Menu)
    );
    // Asked for again, nothing is to be drawn.
    fixture.view.set_menu_button(true);
    assert!(!fixture.view.is_dirty());
    fixture.view.set_menu_button(false);
    fixture.draw();
    assert_eq!(fixture.view.bar_area(&[TabHit::Menu]), None);
}

#[test]
fn a_covering_frame_stands_in_for_that_of_its_pane() {
    let frame = |key| {
        let mut frame = PaneFrame::new(PixelRect::default(), 0, 0, 0);
        frame.key = key;
        frame
    };
    let mut fixture = Fixture::new(1);
    let mut panes = [frame(1), frame(2)];
    let mut cover = frame(DROP_KEY | 2);
    let mut frames = fixture.view.with(&mut panes).covered(Some((1, &mut cover)));
    // The other frames are what they were, after the tab bar.
    let keys: Vec<_> = (0..frames.len())
        .map(|index| frames.frame(index).key)
        .collect();
    assert_eq!(keys, [BAR_KEY, 1, DROP_KEY | 2]);
    // What is written through the list reaches the cover, not the pane.
    frames.frame_mut(2).key = 7;
    assert_eq!((cover.key, panes[1].key), (7, 2));
}

#[test]
fn only_a_new_thing_under_the_pointer_is_drawn() {
    let mut fixture = Fixture::new(2);
    fixture.split(0);
    fixture.draw();
    fixture.take_damaged();
    let [first, second] = [fixture.tab(0), fixture.tab(1)];
    let hover = |fixture: &mut Fixture, hit| {
        fixture.view.set_hover(hit);
        fixture.draw_with(&Overlay::default());
        fixture.take_damaged()
    };
    let nothing: [usize; 0] = [];
    // Only the bar, and only when it is another thing.
    assert_eq!(hover(&mut fixture, Some(TabHit::Tab(second))), [0]);
    assert_eq!(fixture.view.hover(), Some(TabHit::Tab(second)));
    assert_eq!(hover(&mut fixture, Some(TabHit::Tab(second))), nothing);
    assert_eq!(hover(&mut fixture, Some(TabHit::Close(second))), [0]);
    // The label of the active tab has no look of its own under the pointer.
    assert_eq!(hover(&mut fixture, Some(TabHit::Tab(first))), [0]);
    assert_eq!(hover(&mut fixture, None), nothing);
    assert_eq!(hover(&mut fixture, Some(TabHit::New)), [0]);
    // The bar beside everything counts as nothing.
    assert_eq!(hover(&mut fixture, Some(TabHit::Empty)), [0]);
    assert_eq!(fixture.view.hover(), None);
    fixture.view.set_hover(Some(TabHit::Empty));
    assert!(!fixture.view.is_dirty());
    // Without a bar there is nothing to highlight.
    fixture.tab_bar = PixelRect::default();
    fixture.lay_out();
    fixture.view.set_hover(Some(TabHit::Tab(second)));
    assert_eq!(fixture.view.hover(), None);
}

#[test]
fn only_a_tab_in_view_that_is_not_looked_at_blinks_and_a_phase_writes_the_bar_alone() {
    let mut fixture = Fixture::new(2);
    let split = fixture.split(0);
    let waiting = Status::Waiting {
        why: Why::Permission,
        since: 1,
    };
    let hidden_tab = fixture.panes[1];
    fixture.alerts.insert(hidden_tab, waiting);
    fixture.alerts.insert(split, waiting);
    let lit = Overlay {
        watched: Some(split),
        blink: true,
        ..Overlay::default()
    };
    fixture.view.mark();
    fixture.draw_with(&lit);
    assert!(fixture.view.blinks());
    assert_eq!(fixture.header(2).as_deref(), Some("▎ cmd !"));

    // The next phase writes the bar, whatever has become of a header since.
    fixture.alerts.remove(&split);
    assert!(!fixture.view.follow_blink(false), "written in this phase");
    assert!(fixture.view.follow_blink(true));
    assert!(!fixture.view.follow_blink(true), "marked already");
    assert!(fixture.view.is_dirty());
    fixture.draw_with(&Overlay {
        dimmed: true,
        ..lit
    });
    assert_eq!(fixture.header(2).as_deref(), Some("▎ cmd !"));

    // With the waiting pane of the other tab gone, and the one here looked at,
    // or with blinking off, nothing blinks.
    fixture.alerts.remove(&hidden_tab);
    fixture.alerts.insert(split, waiting);
    fixture.view.mark();
    fixture.draw_with(&lit);
    assert!(!fixture.view.blinks());
    assert!(!fixture.view.follow_blink(true));
    assert!(!fixture.view.is_dirty());
    fixture.alerts.insert(hidden_tab, waiting);
    fixture.view.mark();
    fixture.draw_with(&Overlay {
        blink: false,
        ..lit
    });
    assert!(!fixture.view.blinks());
}
