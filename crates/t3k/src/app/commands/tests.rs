use t3k_core::model::{MAX_PANES, TabId, Tint};

use super::*;
use crate::app::pointer::DropTarget;
use crate::frame::geometry::{FontUnits, em_pixels};
use crate::frame::grid;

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

/// A window of `tabs` tabs, each a grid, in a client area of 1000 x 600, with
/// the table that shows what the model says. A pane of the table is its place.
struct Fixture {
    workspace: Workspace,
    window: WindowId,
    panes: Vec<PaneId>,
    geometry: Geometry,
    table: PaneTable<Rect>,
    solved: Solved,
    order: Vec<PaneId>,
}

impl Fixture {
    fn new(tabs: usize, grid: (u8, u8)) -> Self {
        let mut workspace = Workspace::new();
        let (window, panes) = open(&mut workspace, tabs, grid).expect("a window");
        let mut table = PaneTable::default();
        for &id in &panes {
            table.insert(id, Rect::default()).expect("new");
        }
        let mut fixture = Self {
            workspace,
            window,
            panes,
            geometry: Geometry::new((1000, 600), cell()),
            table,
            solved: Solved::default(),
            order: Vec::new(),
        };
        fixture.arrange();
        fixture
    }

    fn arrange(&mut self) {
        arrange(
            &self.workspace,
            self.window,
            &self.geometry,
            &mut self.solved,
            &mut self.order,
            &mut self.table,
            |rect, place| *rect = place,
        );
    }

    fn focus(&self) -> Option<PaneId> {
        target(&self.workspace, self.window, None)
    }

    /// Runs a command on the focused pane and applies what it did to the table.
    fn run(&mut self, command: Command) -> Result<Step, String> {
        let pane = self.focus().expect("a pane");
        let step = execute(
            &mut self.workspace,
            self.window,
            command,
            pane,
            &self.geometry,
            false,
        );
        if let Ok(Step::Change(change)) = &step {
            for &id in &change.new {
                self.table.insert(id, Rect::default()).expect("new");
            }
            for &id in &change.effects.closed_panes {
                self.table.remove(id).expect("there was one");
            }
            self.arrange();
        }
        step
    }

    fn change(&mut self, command: Command) -> Change {
        match self.run(command) {
            Ok(Step::Change(change)) => change,
            other => panic!("{command:?} gave {other:?}"),
        }
    }

    fn shown(&self) -> Vec<PaneId> {
        self.table.shown().iter().map(|pane| pane.id()).collect()
    }

    fn rect(&self, id: PaneId) -> Rect {
        *self.table.get(id).expect("a pane")
    }

    fn tabs(&self) -> Vec<TabId> {
        self.workspace
            .window(self.window)
            .map(|window| window.tabs.iter().map(|tab| tab.id).collect())
            .unwrap_or_default()
    }

    fn active(&self) -> usize {
        let active = active_tab(&self.workspace, self.window).expect("a tab").id;
        self.tabs()
            .iter()
            .position(|&tab| tab == active)
            .expect("in the window")
    }
}

#[test]
fn a_window_opens_with_its_tabs_and_grids() {
    let fixture = Fixture::new(2, (2, 2));
    assert_eq!(fixture.panes.len(), 8);
    assert_eq!(fixture.tabs().len(), 2);
    assert_eq!(fixture.active(), 0);
    // The panes of the visible tab, row by row; the others are hidden.
    assert_eq!(fixture.shown(), fixture.panes[..4]);
    assert_eq!(fixture.focus(), Some(fixture.panes[0]));
    let [a, b, c, d] = [0, 1, 2, 3].map(|at| fixture.rect(fixture.panes[at]));
    assert_eq!((a.y, c.x), (b.y, a.x));
    assert!(a.x < b.x && a.y < c.y);
    assert_eq!((d.x, d.y), (b.x, c.y));
    // A hidden pane was given no place.
    assert_eq!(fixture.rect(fixture.panes[4]), Rect::default());
}

/// The client area of a window whose panes hold `cells` each.
fn client_of(grid: (u8, u8), cells: (u32, u32)) -> Geometry {
    let grid = (u32::from(grid.0), u32::from(grid.1));
    Geometry::new(grid::window_size(cell(), grid, cells), cell())
}

#[test]
fn the_window_holds_the_cells_asked_of_each_pane() {
    let cell = cell();
    for grid in [(1, 1), (2, 1), (2, 2), (4, 2), (3, 3)] {
        let mut fixture = Fixture::new(1, grid);
        fixture.geometry = client_of(grid, (40, 12));
        fixture.arrange();
        for &id in &fixture.panes {
            let rect = fixture.rect(id);
            assert_eq!(cell.grid(rect.width, rect.height), (40, 12), "{grid:?}");
        }
    }
}

#[test]
fn a_hidden_pane_gets_the_new_size_only_when_shown() {
    let mut fixture = Fixture::new(2, (2, 1));
    let [first, hidden] = [0, 2].map(|at| fixture.panes[at]);
    fixture.change(Command::TabNext);
    let before = fixture.rect(hidden);
    fixture.change(Command::TabPrevious);
    // The window grows while the second tab is hidden.
    fixture.geometry = Geometry::new((1400, 800), cell());
    fixture.arrange();
    assert_eq!(fixture.rect(hidden), before);
    assert!(fixture.rect(first).width > before.width);
    fixture.change(Command::TabNext);
    assert_eq!(fixture.rect(hidden), fixture.rect(first));
    assert!(fixture.rect(hidden).width > before.width);
}

#[test]
fn a_split_names_the_shell_to_start() {
    let mut fixture = Fixture::new(1, (1, 1));
    let first = fixture.panes[0];
    let change = fixture.change(Command::PaneSplit(Side::Right));
    let new = change.new[0];
    assert_eq!(change.like, Some(first));
    assert_eq!(change.effects.focus, Some((fixture.window, new)));
    assert_eq!(fixture.shown(), [first, new]);
    assert_eq!(fixture.focus(), Some(new));
    assert!(fixture.rect(first).x < fixture.rect(new).x);

    let change = fixture.change(Command::PaneSplit(Side::Up));
    assert_eq!(change.like, Some(new));
    assert!(fixture.rect(change.new[0]).y < fixture.rect(new).y);
}

/// Which pane the folder of the new ones comes from, for every command that
/// opens a pane: the one the command is for, which need not have the focus.
#[test]
fn a_command_that_opens_panes_names_the_pane_it_is_from() {
    let grid = Command::PaneGrid {
        columns: 2,
        rows: 1,
    };
    for command in [
        Command::PaneSplit(Side::Left),
        Command::PaneSplit(Side::Right),
        Command::PaneSplit(Side::Up),
        Command::PaneSplit(Side::Down),
        grid,
        Command::TabNew,
        Command::WindowNew,
    ] {
        for pane in [0, 1, 2] {
            // The first has the focus, the second is beside it, the third is
            // in a tab that is not shown.
            let mut fixture = Fixture::new(2, (2, 1));
            let pane = fixture.panes[pane];
            let window = fixture.window;
            let change = change_of(run_in(&mut fixture, window, pane, command));
            assert!(!change.new.is_empty(), "{command:?}");
            assert_eq!(change.from, Some(pane), "{command:?}");
            let repeats = matches!(command, Command::PaneSplit(_) | Command::PaneGrid { .. });
            assert_eq!(change.like, repeats.then_some(pane), "{command:?}");
        }
    }
    // What opens nothing is from nowhere.
    let mut fixture = Fixture::new(2, (2, 1));
    for command in [
        Command::PaneZoom,
        Command::PaneZoom,
        Command::PaneMove(MoveTo::NewTab),
        Command::TabNext,
        Command::PaneClose,
    ] {
        let change = fixture.change(command);
        assert_eq!((change.new.len(), change.from), (0, None), "{command:?}");
    }
}

#[test]
fn a_grid_replaces_one_pane_by_several() {
    let mut fixture = Fixture::new(1, (1, 1));
    let first = fixture.panes[0];
    let grid = Command::PaneGrid {
        columns: 3,
        rows: 2,
    };
    let change = fixture.change(grid);
    assert_eq!(change.new.len(), 5);
    assert_eq!(change.like, Some(first));
    assert_eq!(fixture.shown().len(), 6);
    assert_eq!(fixture.focus(), Some(first));
}

#[test]
fn a_pane_that_is_too_small_is_not_split() {
    let mut fixture = Fixture::new(1, (1, 1));
    // Room for 20 columns: two panes of 10 would not fit with the lines.
    fixture.geometry = Geometry::new(cell().client_size(20, 6), cell());
    let before = fixture
        .workspace
        .tab(fixture.tabs()[0])
        .expect("a tab")
        .tree
        .clone();
    let split = fixture.run(Command::PaneSplit(Side::Right));
    assert_eq!(split, Err("the pane is too small to split".to_owned()));
    let grid = fixture.run(Command::PaneGrid {
        columns: 4,
        rows: 4,
    });
    assert_eq!(
        grid,
        Err("the pane is too small for a grid of 4 x 4".to_owned())
    );
    let after = &fixture
        .workspace
        .tab(fixture.tabs()[0])
        .expect("a tab")
        .tree;
    assert_eq!(&before, after);
}

#[test]
fn focus_goes_by_direction_and_an_edge_is_nothing() {
    let mut fixture = Fixture::new(1, (2, 2));
    let panes = fixture.panes.clone();
    assert_eq!(
        fixture.run(Command::PaneFocus(Side::Left)),
        Ok(Step::Nothing)
    );
    let change = fixture.change(Command::PaneFocus(Side::Right));
    assert_eq!(change.effects.focus, Some((fixture.window, panes[1])));
    fixture.change(Command::PaneFocus(Side::Down));
    assert_eq!(fixture.focus(), Some(panes[3]));
    fixture.change(Command::PaneFocus(Side::Left));
    assert_eq!(fixture.focus(), Some(panes[2]));
}

#[test]
fn zoom_shows_one_pane_and_leaving_it_ends_the_zoom() {
    let mut fixture = Fixture::new(1, (2, 2));
    let panes = fixture.panes.clone();
    fixture.change(Command::PaneZoom);
    assert_eq!(fixture.shown(), [panes[0]]);
    let whole = Rect {
        x: 0,
        y: 0,
        width: 1000,
        height: 600,
    };
    assert_eq!(fixture.rect(panes[0]), whole);
    // The neighbour is that of the layout without the zoom.
    fixture.change(Command::PaneFocus(Side::Right));
    assert_eq!(fixture.focus(), Some(panes[1]));
    assert_eq!(fixture.shown(), panes);
}

#[test]
fn resize_moves_a_divider_and_equalize_takes_it_back() {
    let mut fixture = Fixture::new(1, (2, 1));
    let left = fixture.panes[0];
    let before = fixture.rect(left);
    fixture.change(Command::PaneResize(Side::Right));
    let after = fixture.rect(left);
    assert_eq!(after.width, before.width + cell().width);
    fixture.change(Command::PaneEqualize);
    assert_eq!(fixture.rect(left), before);
}

#[test]
fn panes_swap_by_direction_and_with_the_next_one() {
    let mut fixture = Fixture::new(1, (2, 2));
    let [a, b, c, d] = [0, 1, 2, 3].map(|at| fixture.panes[at]);
    fixture.change(Command::PaneSwap(Side::Right));
    assert_eq!(fixture.shown(), [b, a, c, d]);
    assert_eq!(fixture.focus(), Some(a));
    fixture.change(Command::PaneSwapNext);
    assert_eq!(fixture.shown(), [b, c, a, d]);
    assert_eq!(fixture.focus(), Some(a));
    fixture.change(Command::PaneMove(MoveTo::Beside(Side::Right)));
    assert_eq!(fixture.focus(), Some(a));
    assert!(fixture.rect(d).x < fixture.rect(a).x);
}

#[test]
fn tabs_are_switched_by_step_and_by_place() {
    let mut fixture = Fixture::new(3, (2, 1));
    let panes = fixture.panes.clone();
    fixture.change(Command::TabNext);
    assert_eq!(
        (fixture.active(), fixture.shown()),
        (1, panes[2..4].to_vec())
    );
    fixture.change(Command::TabPrevious);
    fixture.change(Command::TabPrevious);
    assert_eq!(fixture.active(), 2, "it goes round");
    fixture.change(Command::TabGo(2));
    assert_eq!(fixture.active(), 1);
    assert_eq!(fixture.run(Command::TabGo(9)), Ok(Step::Disabled));
}

#[test]
fn a_new_tab_has_the_shell_of_new_tabs_and_is_shown() {
    let mut fixture = Fixture::new(1, (2, 1));
    let change = fixture.change(Command::TabNew);
    assert_eq!(change.like, None);
    assert_eq!(fixture.shown(), change.new);
    assert_eq!((fixture.tabs().len(), fixture.active()), (2, 1));
    assert_eq!(fixture.focus(), Some(change.new[0]));
}

#[test]
fn closing_the_last_pane_closes_the_tab_and_the_last_tab_the_window() {
    let mut fixture = Fixture::new(2, (2, 1));
    let panes = fixture.panes.clone();
    let change = fixture.change(Command::PaneClose);
    assert_eq!(change.effects.closed_panes, [panes[0]]);
    assert_eq!(fixture.shown(), [panes[1]]);
    assert_eq!(fixture.focus(), Some(panes[1]));

    let change = fixture.change(Command::PaneClose);
    assert!(change.effects.closed_windows.is_empty());
    assert_eq!(fixture.tabs().len(), 1);
    assert_eq!(fixture.shown(), panes[2..]);

    let change = fixture.change(Command::TabClose);
    assert_eq!(change.effects.closed_windows, [fixture.window]);
    assert_eq!(change.effects.closed_panes.len(), 2);
    assert_eq!(fixture.focus(), None);
    assert!(fixture.shown().is_empty());
    assert_eq!(fixture.table.len(), 0);
}

#[test]
fn a_pane_moves_to_another_tab() {
    let mut fixture = Fixture::new(2, (2, 1));
    let panes = fixture.panes.clone();
    fixture.change(Command::PaneMove(MoveTo::NextTab));
    let tabs = fixture.tabs();
    let there = fixture.workspace.locate(panes[0]).map(|(_, tab)| tab);
    assert_eq!(there, Some(tabs[1]));
    let change = fixture.change(Command::PaneMove(MoveTo::NewTab));
    assert!(change.new.is_empty());

    // No room beside the focused pane there.
    let mut fixture = Fixture::new(2, (2, 1));
    fixture.geometry = client_of((2, 1), (12, 6));
    fixture.arrange();
    assert_eq!(
        fixture.run(Command::PaneMove(MoveTo::NextTab)),
        Err("there is no room for the pane in that tab".to_owned())
    );
}

#[test]
fn a_jump_slot_leads_to_its_pane_in_another_tab() {
    let mut fixture = Fixture::new(2, (1, 1));
    let first = fixture.panes[0];
    assert_eq!(fixture.run(Command::PaneJump(3)), Ok(Step::Disabled));
    fixture.change(Command::PaneAssignJump(Some(3)));
    fixture.change(Command::TabNext);
    fixture.change(Command::PaneJump(3));
    assert_eq!(fixture.focus(), Some(first));
    assert_eq!(fixture.active(), 0);
}

#[test]
fn what_the_window_does_itself_leaves_the_model_alone() {
    let mut fixture = Fixture::new(2, (2, 1));
    for command in [
        Command::MenuOpen,
        Command::SettingsOpen,
        Command::SettingsReload,
        Command::ZoomIn,
        Command::ZoomOut,
        Command::ZoomReset,
    ] {
        assert_eq!(fixture.run(command), Ok(Step::Window), "{command:?}");
    }
    assert_eq!(fixture.shown(), fixture.panes[..2]);
}

#[test]
fn a_disabled_command_does_nothing() {
    let mut fixture = Fixture::new(1, (1, 1));
    for command in [
        Command::TabNext,
        Command::PaneFocus(Side::Left),
        Command::PaneZoom,
        Command::PaneSwapNext,
        Command::PaneMove(MoveTo::NewTab),
    ] {
        assert_eq!(fixture.run(command), Ok(Step::Disabled), "{command:?}");
    }
}

#[test]
fn what_a_pane_does_itself_is_handed_to_its_controller() {
    let mut fixture = Fixture::new(1, (1, 1));
    let pane = fixture.panes[0];
    for (command, action) in [
        (Command::Copy, Action::Copy),
        (Command::Paste, Action::Paste),
        (Command::ScrollPageUp, Action::PageUp),
        (Command::ScrollPageDown, Action::PageDown),
        (Command::ScrollTop, Action::Top),
        (Command::ScrollBottom, Action::Bottom),
    ] {
        assert_eq!(fixture.run(command), Ok(Step::Pane(pane, action)));
    }
    // A full-screen program keeps its own scrolling.
    let geometry = fixture.geometry;
    let step = execute(
        &mut fixture.workspace,
        fixture.window,
        Command::ScrollTop,
        pane,
        &geometry,
        true,
    );
    assert_eq!(step, Ok(Step::Disabled));
}

#[test]
fn the_context_of_a_pane_tells_what_a_menu_needs() {
    let mut fixture = Fixture::new(2, (2, 2));
    fixture.change(Command::PaneAssignJump(Some(2)));
    fixture.change(Command::PaneZoom);
    let pane = fixture.focus().expect("a pane");
    let context = context(&fixture.workspace, fixture.window, pane, true);
    assert_eq!((context.tabs, context.panes_in_tab), (2, 4));
    assert!(context.zoomed && context.alt_screen);
    assert_eq!((context.jumps, context.jump), (1 << 2, Some(2)));
}

#[test]
fn the_named_pane_has_to_exist() {
    let fixture = Fixture::new(1, (2, 1));
    let second = fixture.panes[1];
    let target_of = |named| target(&fixture.workspace, fixture.window, named);
    assert_eq!(target_of(Some(second)), Some(second));
    let beyond = PaneId::new(u32::try_from(MAX_PANES).unwrap_or(u32::MAX) + 1);
    assert_eq!(target_of(beyond), None);
}

/// Nothing but the headers says which panes get what is typed.
#[test]
fn a_tab_that_broadcasts_has_headers_whatever_the_settings_say() {
    for options in ALL_OPTIONS {
        let geometry = Geometry::with_chrome((1000, 600), cell(), 96, options);
        for broadcast in [false, true] {
            let shape = Shape {
                tabs: 1,
                panes: 2,
                named: false,
                broadcast,
            };
            let header = geometry.room(shape).metrics.header;
            let wanted = broadcast || options.pane_header != PaneHeader::Never;
            assert_eq!(header > 0, wanted, "{options:?} {broadcast}");
        }
    }
}

const ALL_OPTIONS: [ChromeOptions; 6] = {
    const fn options(tab_bar: TabBar, pane_header: PaneHeader) -> ChromeOptions {
        ChromeOptions {
            tab_bar,
            pane_header,
        }
    }
    [
        options(TabBar::Always, PaneHeader::Auto),
        options(TabBar::Always, PaneHeader::Always),
        options(TabBar::Always, PaneHeader::Never),
        options(TabBar::Auto, PaneHeader::Auto),
        options(TabBar::Auto, PaneHeader::Always),
        options(TabBar::Auto, PaneHeader::Never),
    ]
};

const AUTO: ChromeOptions = ALL_OPTIONS[0];
const NO_HEADERS: ChromeOptions = ALL_OPTIONS[2];

/// A fixture whose window has chrome and a client area of `client`.
fn with_chrome(tabs: usize, grid: (u8, u8), client: (u32, u32), options: ChromeOptions) -> Fixture {
    let mut fixture = Fixture::new(tabs, grid);
    fixture.geometry = Geometry::with_chrome(client, cell(), 96, options);
    fixture.arrange();
    fixture
}

fn headers(fixture: &Fixture) -> Vec<Option<Rect>> {
    fixture
        .solved
        .panes
        .iter()
        .map(|spot| spot.header)
        .collect()
}

/// The height of a header at 96 DPI.
const HEADER: u32 = 22;

#[test]
fn the_defaults_are_those_of_the_settings() {
    assert_eq!(ChromeOptions::default(), AUTO);
}

#[test]
fn the_window_holds_the_asked_cells_beside_its_chrome() {
    let cell = cell();
    for options in ALL_OPTIONS {
        for tabs in [1, 3] {
            for grid in [(1, 1), (2, 1), (1, 2), (2, 2), (4, 2), (3, 3), (8, 8)] {
                let across_and_down = (u32::from(grid.0), u32::from(grid.1));
                let size = client_size((cell, 96), across_and_down, (40, 12), tabs, false, options);
                let fixture = with_chrome(tabs, grid, size, options);
                let said = format!("{options:?} {tabs} {grid:?}");
                for spot in &fixture.solved.panes {
                    let body = spot.body;
                    assert_eq!(cell.grid(body.width, body.height), (40, 12), "{said}");
                    assert_eq!(body.height, 12 * cell.height, "{said}");
                    assert!(body.y + body.height <= size.1, "{said}");
                }
                // The tab bar, then the panes, with a line around several.
                let bar = fixture.geometry.tab_bar(tabs);
                let top = &fixture.solved.panes[0];
                let top = top.header.unwrap_or(top.body);
                let line = u32::from(fixture.solved.panes.len() > 1);
                assert_eq!(top.y, bar.height + line, "{said}");
            }
        }
    }
}

#[test]
fn a_window_made_for_one_pane_has_room_for_what_the_pane_shows() {
    const MOVE: Command = Command::PaneMove(MoveTo::NewWindow);
    let cell = cell();
    for options in ALL_OPTIONS {
        for (command, name) in [
            (MOVE, None),
            (MOVE, Some("logs")),
            (Command::WindowNew, Some("logs")),
        ] {
            let said = format!("{options:?} {command:?} {name:?}");
            let mut fixture = Fixture::new(1, (2, 1));
            let goes = fixture.focus().expect("a pane");
            if let Some(name) = name {
                let named = Some(name.to_owned());
                fixture.workspace.set_pane_name(goes, named).expect("named");
            }
            // As the application does: the window is sized before the command.
            let named = opens_named(&fixture.workspace, command, goes);
            let size = client_size((cell, 96), (1, 1), (40, 12), 1, named, options);
            let change = fixture.change(command);
            let alone = change.new.first().copied().unwrap_or(goes);
            let geometry = Geometry::with_chrome(size, cell, 96, options);
            let body = body_of(&fixture.workspace, alone, &geometry).expect("laid out");
            assert_eq!(cell.grid(body.width, body.height), (40, 12), "{said}");
            assert_eq!(body.height, 12 * cell.height, "{said}");
            // Without a header the window is no taller than it was asked to be.
            let header = match options.pane_header {
                PaneHeader::Always => true,
                PaneHeader::Never => false,
                PaneHeader::Auto => command == MOVE && name.is_some(),
            };
            let unnamed = client_size((cell, 96), (1, 1), (40, 12), 1, false, options);
            let taller = header && options.pane_header == PaneHeader::Auto;
            let extra = if taller { HEADER } else { 0 };
            assert_eq!(size, (unnamed.0, unnamed.1 + extra), "{said}");
            assert!(body.y + body.height <= size.1, "{said}");
        }
    }
}

#[test]
fn the_chrome_follows_the_settings() {
    let shown = |options: ChromeOptions, tabs, grid| {
        let fixture = with_chrome(tabs, grid, (1000, 600), options);
        let bar = fixture.geometry.tab_bar(tabs).height > 0;
        (bar, headers(&fixture).iter().all(Option::is_some))
    };
    for (options, one, two_tabs, two_panes) in [
        (0, (true, false), (true, false), (true, true)),
        (1, (true, true), (true, true), (true, true)),
        (2, (true, false), (true, false), (true, false)),
        (3, (false, false), (true, false), (false, true)),
        (4, (false, true), (true, true), (false, true)),
        (5, (false, false), (true, false), (false, false)),
    ] {
        let options = ALL_OPTIONS[options];
        assert_eq!(shown(options, 1, (1, 1)), one, "{options:?}");
        assert_eq!(shown(options, 2, (1, 1)), two_tabs, "{options:?}");
        assert_eq!(shown(options, 1, (2, 1)), two_panes, "{options:?}");
    }
}

#[test]
fn headers_come_with_the_second_pane_or_a_name_and_go_again() {
    let mut fixture = with_chrome(1, (1, 1), (1000, 600), AUTO);
    let first = fixture.panes[0];
    let alone = fixture.rect(first);
    assert_eq!(headers(&fixture), [None]);

    fixture.change(Command::PaneSplit(Side::Right));
    let header = headers(&fixture)[0].expect("a header");
    assert_eq!(header.height, HEADER);
    assert_eq!(header.y + header.height, fixture.rect(first).y);
    assert_eq!(header.width, fixture.rect(first).width);
    // A zoomed pane keeps its header: the tab still holds two.
    fixture.change(Command::PaneZoom);
    assert!(headers(&fixture)[0].is_some());
    fixture.change(Command::PaneZoom);

    fixture.change(Command::PaneClose);
    assert_eq!(headers(&fixture), [None]);
    assert_eq!(fixture.rect(first), alone);

    let effects = fixture
        .workspace
        .set_pane_name(first, Some("build".to_owned()))
        .expect("a pane");
    assert_eq!(effects.relayout, [fixture.window]);
    fixture.arrange();
    assert!(headers(&fixture)[0].is_some());
    assert_eq!(fixture.rect(first).y, alone.y + HEADER);
}

#[test]
fn a_tab_bar_that_comes_with_the_second_tab_takes_its_height() {
    let mut fixture = with_chrome(1, (1, 1), (1000, 600), ALL_OPTIONS[3]);
    let first = fixture.panes[0];
    assert_eq!(fixture.rect(first).height, 600);
    fixture.change(Command::TabNew);
    let new = fixture.focus().expect("a pane");
    assert_eq!(fixture.rect(new).y, 30);
    fixture.change(Command::TabClose);
    assert_eq!(fixture.rect(first).height, 600);
}

/// The room a change needs is that of the layout it leads to: with the second
/// pane come two headers.
#[test]
fn a_split_counts_the_headers_it_brings() {
    // Three rows for each half fit without headers, not with them.
    let client = (1000, 150);
    let grid = Command::PaneGrid {
        columns: 1,
        rows: 2,
    };
    for command in [Command::PaneSplit(Side::Down), grid] {
        let mut fixture = with_chrome(1, (1, 1), client, NO_HEADERS);
        fixture.change(command);
        assert!(fixture.rect(fixture.panes[0]).height >= 3 * cell().height);

        let mut fixture = with_chrome(1, (1, 1), client, AUTO);
        let refused = fixture.run(command).expect_err("no room");
        assert!(refused.contains("too small"), "{refused}");
    }
    // With the height of the headers more there is room for them too.
    let mut fixture = with_chrome(1, (1, 1), (1000, 186), AUTO);
    fixture.change(Command::PaneSplit(Side::Down));
    for spot in &fixture.solved.panes {
        assert!(spot.header.is_some());
        assert!(spot.body.height >= 3 * cell().height, "{spot:?}");
    }
}

/// Regression: a move by direction did not look at the sizes it led to and
/// made panes of two rows.
#[test]
fn a_move_that_would_make_a_pane_too_small_is_refused() {
    let mut fixture = Fixture::new(1, (2, 2));
    fixture.geometry = client_of((2, 2), (20, 5));
    fixture.arrange();
    let before = fixture
        .workspace
        .tab(fixture.tabs()[0])
        .expect("a tab")
        .tree
        .clone();
    assert_eq!(
        fixture.run(Command::PaneMove(MoveTo::Beside(Side::Down))),
        Err("there is no room for the pane there".to_owned())
    );
    let tab = fixture.workspace.tab(fixture.tabs()[0]).expect("a tab");
    assert_eq!(tab.tree, before);
    // One that keeps every size is done.
    fixture.change(Command::PaneMove(MoveTo::Beside(Side::Right)));
    for &id in &fixture.panes {
        let rect = fixture.rect(id);
        assert_eq!(cell().grid(rect.width, rect.height), (20, 5));
    }
}

#[test]
fn a_move_to_a_tab_counts_the_headers_it_brings_there() {
    // Room for two panes side by side, but not for a header above each.
    let height = 6 * cell().height - 1;
    let mut fixture = with_chrome(2, (1, 1), (1000, height), NO_HEADERS);
    fixture.change(Command::PaneSplit(Side::Right));
    let change = fixture.change(Command::PaneMove(MoveTo::NextTab));
    assert!(change.new.is_empty());

    // The tab bar is one row, a header one more: two rows are left.
    let height = 5 * cell().height;
    let mut fixture = with_chrome(2, (1, 1), (1000, height), AUTO);
    assert_eq!(
        fixture.run(Command::PaneMove(MoveTo::NextTab)),
        Err("there is no room for the pane in that tab".to_owned())
    );
}
fn drop_on(fixture: &mut Fixture, pane: PaneId, onto: DropTarget) -> Result<Step, String> {
    let step = drop_pane(&mut fixture.workspace, pane, onto, &fixture.geometry);
    fixture.arrange();
    step
}

#[test]
fn a_dropped_header_swaps_or_moves_its_pane() {
    let mut fixture = with_chrome(1, (2, 1), (1000, 600), AUTO);
    let [left, right] = [fixture.panes[0], fixture.panes[1]];
    let swap = DropTarget::Swap(left);
    assert!(can_drop(&fixture.workspace, right, swap, &fixture.geometry));
    assert!(matches!(
        drop_on(&mut fixture, right, swap),
        Ok(Step::Change(_))
    ));
    assert_eq!(fixture.shown(), [right, left]);
    // The pane that was dragged has the focus.
    assert_eq!(fixture.focus(), Some(right));
    let below = DropTarget::Beside(left, Side::Down);
    assert!(matches!(
        drop_on(&mut fixture, right, below),
        Ok(Step::Change(_))
    ));
    assert_eq!(fixture.shown(), [left, right]);
    assert!(fixture.rect(left).y < fixture.rect(right).y);
}

#[test]
fn a_drop_without_room_is_refused_and_changes_nothing() {
    let mut fixture = Fixture::new(2, (2, 2));
    fixture.geometry = client_of((2, 2), (12, 6));
    fixture.arrange();
    let (from, onto) = (fixture.panes[0], fixture.panes[2]);
    let tabs = fixture.tabs();
    let trees = |fixture: &Fixture| -> Vec<_> {
        tabs.iter()
            .map(|&tab| fixture.workspace.tab(tab).expect("a tab").tree.clone())
            .collect()
    };
    let before = trees(&fixture);
    for (target, said) in [
        (
            DropTarget::Beside(onto, Side::Down),
            "there is no room for the pane there",
        ),
        (
            DropTarget::Tab(tabs[1]),
            "there is no room for the pane in that tab",
        ),
    ] {
        assert!(!can_drop(
            &fixture.workspace,
            from,
            target,
            &fixture.geometry
        ));
        assert_eq!(drop_on(&mut fixture, from, target), Err(said.to_owned()));
        assert_eq!(trees(&fixture), before);
    }
    // A swap changes no size.
    assert!(drop_on(&mut fixture, from, DropTarget::Swap(onto)).is_ok());
}

#[test]
fn a_header_dropped_on_a_tab_moves_its_pane_there() {
    let mut fixture = with_chrome(2, (2, 1), (1000, 600), AUTO);
    let pane = fixture.panes[0];
    let there = fixture.tabs()[1];
    let target = DropTarget::Tab(there);
    assert!(can_drop(
        &fixture.workspace,
        pane,
        target,
        &fixture.geometry
    ));
    assert!(drop_on(&mut fixture, pane, target).is_ok());
    assert_eq!(
        fixture.workspace.locate(pane).map(|(_, tab)| tab),
        Some(there)
    );
    assert_eq!(fixture.active(), 1);
    assert_eq!(fixture.shown().len(), 3);
}

/// With a bar only for several tabs, a move that closes a tab takes the bar
/// away, and the room it took is there for the panes.
#[test]
fn a_move_that_closes_a_tab_takes_the_bar_with_it() {
    let auto_bar = ALL_OPTIONS[3];
    // Room for a header and three rows only without the tab bar.
    let height = 80;
    let mut fixture = with_chrome(2, (1, 1), (1000, height), auto_bar);
    assert!(fixture.geometry.tab_bar(2).height > 0);
    let pane = fixture.panes[0];
    let there = fixture.tabs()[1];
    let target = DropTarget::Tab(there);
    assert!(can_drop(
        &fixture.workspace,
        pane,
        target,
        &fixture.geometry
    ));
    fixture.change(Command::PaneMove(MoveTo::NextTab));
    assert_eq!(fixture.tabs(), [there]);
    assert_eq!(fixture.geometry.tab_bar(1), Rect::default());
    for spot in &fixture.solved.panes {
        let header = spot.header.expect("a header");
        assert_eq!(header.y, grid::LINE);
        assert!(spot.body.height >= 3 * cell().height, "{spot:?}");
    }

    // Where the bar stays there is not that room.
    let mut fixture = with_chrome(2, (1, 1), (1000, height), AUTO);
    assert_eq!(
        fixture.run(Command::PaneMove(MoveTo::NextTab)),
        Err("there is no room for the pane in that tab".to_owned())
    );
}

/// The room is that of the window the pane goes to, and the tab it leaves
/// empty in another window takes nothing off the bar there.
#[test]
fn a_pane_dropped_into_another_window_is_checked_against_that_window() {
    // Room for a header and three rows only without the tab bar.
    let auto_bar = ALL_OPTIONS[3];
    let mut fixture = with_chrome(2, (1, 1), (1000, 80), auto_bar);
    let new = fixture.workspace.new_pane_id().expect("room");
    fixture.workspace.open_window(new).expect("opens");
    let [first, second] = fixture.tabs()[..] else {
        panic!("two tabs");
    };
    let target = fixture.panes[1];
    // Beside a pane of the second tab, and onto that tab.
    let drops = [
        (
            DropTarget::Beside(target, Side::Down),
            "there is no room for the pane there",
        ),
        (
            DropTarget::Tab(second),
            "there is no room for the pane in that tab",
        ),
    ];
    for (onto, said) in drops {
        assert!(!can_drop(&fixture.workspace, new, onto, &fixture.geometry));
        let step = drop_pane(&mut fixture.workspace, new, onto, &fixture.geometry);
        assert_eq!(step, Err(said.to_owned()));
    }
    // With room there, its window closes and the other keeps its two tabs.
    fixture.geometry = Geometry::with_chrome((1000, 600), cell(), 96, auto_bar);
    let onto = DropTarget::Beside(target, Side::Left);
    assert!(can_drop(&fixture.workspace, new, onto, &fixture.geometry));
    let Ok(Step::Change(change)) = drop_pane(&mut fixture.workspace, new, onto, &fixture.geometry)
    else {
        panic!("a change");
    };
    assert_eq!(change.effects.closed_windows.len(), 1);
    assert_eq!(fixture.tabs(), [first, second]);
    assert_eq!(
        fixture.workspace.locate(new),
        Some((fixture.window, second))
    );
}

#[test]
fn a_pane_dropped_onto_the_bar_of_another_window_gets_a_tab_of_its_own() {
    let mut fixture = with_chrome(1, (2, 1), (1000, 600), AUTO);
    let new = fixture.workspace.new_pane_id().expect("room");
    let (other, _) = fixture.workspace.open_window(new).expect("opens");
    let [left, _] = [fixture.panes[0], fixture.panes[1]];
    let onto = DropTarget::NewTab(other);
    assert!(can_drop(&fixture.workspace, left, onto, &fixture.geometry));
    assert!(matches!(
        drop_on(&mut fixture, left, onto),
        Ok(Step::Change(_))
    ));
    let (window, tab) = fixture.workspace.locate(left).expect("there");
    assert_eq!(window, other);
    let window = fixture.workspace.window(other).expect("open");
    assert_eq!((window.tabs.len(), window.active), (2, tab));
}

/// The layout as the window has it, dragged and applied.
fn drag_to(fixture: &mut Fixture, divider: usize, to: u32) -> bool {
    let tab = active_tab(&fixture.workspace, fixture.window)
        .expect("a tab")
        .id;
    let line = fixture.solved.dividers[divider];
    let dragged = drag(
        &mut fixture.workspace,
        &fixture.geometry,
        &fixture.solved,
        tab,
        line.split,
        line.index,
        to,
    )
    .expect("no error");
    fixture.arrange();
    dragged
}

#[test]
fn a_dragged_divider_stops_at_the_smallest_pane() {
    let mut fixture = with_chrome(1, (2, 2), (1000, 600), AUTO);
    let cell = cell();
    // Both ways along both axes, far past the edges of the window.
    for number in 0..fixture.solved.dividers.len() {
        for to in [0, 100_000] {
            drag_to(&mut fixture, number, to);
            for spot in &fixture.solved.panes {
                let (cols, rows) = cell.grid(spot.body.width, spot.body.height);
                assert!(cols >= 10 && rows >= 3, "{number} {to}: {spot:?}");
            }
        }
    }
    // Something did stop there.
    assert!(fixture.solved.panes.iter().any(|spot| {
        let (cols, rows) = cell.grid(spot.body.width, spot.body.height);
        cols == 10 || rows == 3
    }));
    // The same again is no change.
    let line = fixture.solved.dividers[0].rect;
    let at = match fixture.solved.dividers[0].axis {
        t3k_core::model::Axis::Row => line.x,
        t3k_core::model::Axis::Column => line.y,
    };
    assert!(!drag_to(&mut fixture, 0, at));
}

#[test]
fn a_zoomed_tab_has_no_divider_to_drag() {
    let mut fixture = with_chrome(1, (2, 1), (1000, 600), AUTO);
    let line = fixture.solved.dividers[0];
    let tab = fixture.tabs()[0];
    fixture.change(Command::PaneZoom);
    assert!(fixture.solved.dividers.is_empty());
    let dragged = drag(
        &mut fixture.workspace,
        &fixture.geometry,
        &fixture.solved,
        tab,
        line.split,
        line.index,
        300,
    );
    assert_eq!(dragged, Ok(false));
    assert!(fixture.workspace.tab(tab).expect("a tab").zoomed.is_some());
}

#[test]
fn a_colour_is_set_and_taken_away() {
    let mut fixture = Fixture::new(1, (2, 1));
    let pane = fixture.focus().expect("a pane");
    let tab = fixture.workspace.locate(pane).expect("there is the pane").1;
    let red = Some(Tint::Red);
    for color in [red, None] {
        let change = fixture.change(Command::PaneColor(color));
        assert_eq!(change.effects.relayout, [fixture.window]);
        assert_eq!(fixture.workspace.pane(pane).and_then(|p| p.color), color);
        let change = fixture.change(Command::TabColor(color));
        assert_eq!(change.effects.relayout, [fixture.window]);
        assert_eq!(fixture.workspace.tab(tab).and_then(|t| t.color), color);
    }
    // The colour there is changes nothing, so nothing is drawn.
    for command in [Command::PaneColor(None), Command::TabColor(None)] {
        assert_eq!(fixture.change(command).effects, Effects::default());
    }
}

#[test]
fn a_colour_command_opens_its_menu_for_the_tab_or_pane_it_is_for() {
    let mut fixture = Fixture::new(1, (2, 1));
    let pane = fixture.focus().expect("a pane");
    let tab = fixture.workspace.locate(pane).expect("there is the pane").1;
    assert_eq!(
        fixture.run(Command::PaneColorMenu),
        Ok(Step::Menu(Popup::PaneColors(pane)))
    );
    assert_eq!(
        fixture.run(Command::TabColorMenu),
        Ok(Step::Menu(Popup::TabColors(tab)))
    );
}

#[test]
fn a_colour_for_a_pane_that_is_not_there_is_refused() {
    let mut fixture = Fixture::new(1, (1, 1));
    let gone = PaneId::new(99).expect("not zero");
    for command in [
        Command::PaneColor(Some(Tint::Red)),
        Command::TabColor(Some(Tint::Red)),
        Command::PaneColorMenu,
        Command::TabColorMenu,
    ] {
        let step = execute(
            &mut fixture.workspace,
            fixture.window,
            command,
            gone,
            &fixture.geometry,
            false,
        );
        assert!(step.is_err(), "{command:?}: {step:?}");
    }
}

/// Runs `command` for `pane` of `window`.
fn run_in(
    fixture: &mut Fixture,
    window: WindowId,
    pane: PaneId,
    command: Command,
) -> Result<Step, String> {
    let geometry = fixture.geometry;
    execute(
        &mut fixture.workspace,
        window,
        command,
        pane,
        &geometry,
        false,
    )
}

fn change_of(step: Result<Step, String>) -> Change {
    match step {
        Ok(Step::Change(change)) => change,
        other => panic!("not a change: {other:?}"),
    }
}

#[test]
fn a_new_window_has_one_new_pane_and_comes_to_the_front() {
    let mut fixture = Fixture::new(1, (2, 1));
    let (first, pane) = (fixture.window, fixture.panes[0]);
    let announced = fixture.workspace.next_window_id();
    assert!(opens_window(
        &fixture.workspace,
        first,
        Command::WindowNew,
        pane
    ));
    let change = change_of(run_in(&mut fixture, first, pane, Command::WindowNew));
    let opened = change.raise.expect("a window to raise");
    assert_eq!(Some(opened), announced);
    assert_ne!(opened, first);
    assert_eq!(change.effects.relayout, [opened]);
    assert_eq!(change.effects.focus, Some((opened, change.new[0])));
    // It runs what a new tab runs, not what the pane does.
    assert_eq!((change.new.len(), change.like), (1, None));
    assert_eq!(
        target(&fixture.workspace, opened, None),
        Some(change.new[0])
    );
}

#[test]
fn closing_a_window_ends_its_panes_and_no_others() {
    let mut fixture = Fixture::new(2, (2, 1));
    let (first, pane) = (fixture.window, fixture.panes[0]);
    let change = change_of(run_in(&mut fixture, first, pane, Command::WindowNew));
    let (second, other) = (change.raise.expect("a window"), change.new[0]);
    let change = change_of(run_in(&mut fixture, first, pane, Command::WindowClose));
    assert_eq!(change.effects.closed_windows, [first]);
    assert_eq!(change.effects.closed_panes, fixture.panes);
    assert_eq!(target(&fixture.workspace, second, None), Some(other));
    let change = change_of(run_in(&mut fixture, second, other, Command::WindowClose));
    assert_eq!(change.effects.closed_panes, [other]);
    assert!(fixture.workspace.windows().is_empty());
}

#[test]
fn a_pane_moves_to_a_new_window_unless_it_is_alone() {
    const MOVE: Command = Command::PaneMove(MoveTo::NewWindow);
    let mut fixture = Fixture::new(1, (2, 1));
    let (first, stays, goes) = (fixture.window, fixture.panes[0], fixture.panes[1]);
    assert!(opens_window(&fixture.workspace, first, MOVE, goes));
    assert!(!opens_window(
        &fixture.workspace,
        first,
        Command::TabNew,
        goes
    ));
    let change = change_of(run_in(&mut fixture, first, goes, MOVE));
    let second = change.raise.expect("a window to raise");
    // Nothing ends and nothing is started.
    assert_eq!(
        (&change.new[..], &change.effects.closed_panes[..]),
        (&[][..], &[][..])
    );
    assert_eq!(change.effects.relayout, [first, second]);
    // The table of the first window still holds both.
    let held = [(first, stays), (first, goes)];
    let moves = moved(&fixture.workspace, held.into_iter());
    assert_eq!(moves, [(goes, first, second)]);
    // Each is alone in its window now.
    for (window, pane) in [(first, stays), (second, goes)] {
        assert!(!opens_window(&fixture.workspace, window, MOVE, pane));
        assert_eq!(run_in(&mut fixture, window, pane, MOVE), Ok(Step::Disabled));
    }
}

const TO_NEXT: Command = Command::PaneMove(MoveTo::NextWindow);
const TO_PREVIOUS: Command = Command::PaneMove(MoveTo::PreviousWindow);

/// Opens windows of one pane until there are `count`; returns every window in
/// the order of the workspace with its focused pane.
fn windows_up_to(fixture: &mut Fixture, count: usize) -> Vec<(WindowId, PaneId)> {
    let (first, pane) = (fixture.window, fixture.panes[0]);
    while fixture.workspace.windows().len() < count {
        change_of(run_in(fixture, first, pane, Command::WindowNew));
    }
    let workspace = &fixture.workspace;
    workspace
        .windows()
        .iter()
        .map(|window| {
            let pane = target(workspace, window.id, None).expect("a focus");
            (window.id, pane)
        })
        .collect()
}

#[test]
fn a_pane_moves_to_the_next_or_previous_window_around_the_ends() {
    for count in [2, 3] {
        for (command, step) in [(TO_NEXT, 1), (TO_PREVIOUS, -1)] {
            for from in 0..count {
                let said = format!("{command:?} from window {from} of {count}");
                let mut fixture = Fixture::new(1, (2, 1));
                let windows = windows_up_to(&mut fixture, count);
                let (source, focused) = windows[from];
                // The first window has a second pane that stays.
                let goes = focused;
                let (there, theirs) = windows[grid::cycle(from, count, step)];
                let change = change_of(run_in(&mut fixture, source, goes, command));
                assert_eq!(change.raise, Some(there), "{said}");
                assert_eq!(change.effects.focus, Some((there, goes)), "{said}");
                // Nothing ends and nothing is started.
                assert_eq!(change.new, [], "{said}");
                assert_eq!(change.effects.closed_panes, [], "{said}");
                let workspace = &fixture.workspace;
                let tabs = &workspace.window(there).expect("the target").tabs;
                assert_eq!(tabs.len(), 2, "{said}");
                let active = active_tab(workspace, there).expect("a tab");
                assert_eq!(active.id, tabs[1].id, "{said}");
                assert_eq!(active.focus, goes, "{said}");
                assert_eq!(active.tree.panes().collect::<Vec<_>>(), [goes], "{said}");
                let old: Vec<_> = tabs[0].tree.panes().collect();
                assert!(old.contains(&theirs), "{said}");
                // The first window keeps the other pane, any other one closes.
                let closed: &[WindowId] = if from == 0 { &[] } else { &[source] };
                assert_eq!(change.effects.closed_windows, closed, "{said}");
                assert_eq!(workspace.window(source).is_some(), from == 0, "{said}");
            }
        }
    }
}

#[test]
fn a_pane_takes_what_is_remembered_of_it_to_another_window() {
    let mut fixture = Fixture::new(2, (2, 1));
    let (first, goes) = (fixture.window, fixture.panes[1]);
    let windows = windows_up_to(&mut fixture, 2);
    let second = windows[1].0;
    fixture
        .workspace
        .set_pane_name(goes, Some("logs".to_owned()))
        .expect("named");
    for command in [
        Command::PaneColor(Some(Tint::Red)),
        Command::PaneAssignJump(Some(3)),
        Command::PaneZoom,
    ] {
        change_of(run_in(&mut fixture, first, goes, command));
    }
    let change = change_of(run_in(&mut fixture, first, goes, TO_NEXT));
    // A move is no new window, and nothing to ask about.
    assert_eq!(change.effects.closed_panes, []);
    assert!(!opens_window(&fixture.workspace, second, TO_NEXT, goes));
    let entry = fixture.workspace.pane(goes).expect("the pane");
    assert_eq!(entry.name.as_deref(), Some("logs"));
    assert_eq!(entry.color, Some(Tint::Red));
    assert_eq!(fixture.workspace.by_jump(3), Some(goes));
    let zoomed = |window| active_tab(&fixture.workspace, window).and_then(|tab| tab.zoomed);
    assert_eq!(zoomed(first), None);
    assert_eq!(zoomed(second), None);
}

#[test]
fn the_only_pane_of_a_window_takes_the_window_with_it() {
    let mut fixture = Fixture::new(1, (1, 1));
    let (first, goes) = (fixture.window, fixture.panes[0]);
    let second = windows_up_to(&mut fixture, 2)[1].0;
    let change = change_of(run_in(&mut fixture, first, goes, TO_PREVIOUS));
    assert_eq!(change.raise, Some(second));
    assert_eq!(change.effects.closed_windows, [first]);
    assert_eq!(change.effects.closed_panes, []);
    assert_eq!(fixture.workspace.windows().len(), 1);
    assert_eq!(target(&fixture.workspace, second, None), Some(goes));
    let held = [(first, goes)];
    let moves = moved(&fixture.workspace, held.into_iter());
    assert_eq!(moves, [(goes, first, second)]);
}

#[test]
fn with_one_window_there_is_no_other_to_move_to() {
    let mut fixture = Fixture::new(2, (2, 1));
    let before = fixture.tabs();
    for command in [TO_NEXT, TO_PREVIOUS] {
        assert_eq!(fixture.run(command), Ok(Step::Disabled), "{command:?}");
    }
    assert_eq!(fixture.tabs(), before);
    assert_eq!(fixture.workspace.windows().len(), 1);
}

#[test]
fn a_jump_raises_the_window_of_its_pane_only_from_another() {
    let mut fixture = Fixture::new(1, (2, 1));
    let (first, stays, goes) = (fixture.window, fixture.panes[0], fixture.panes[1]);
    let assign = Command::PaneAssignJump(Some(4));
    change_of(run_in(&mut fixture, first, goes, assign));
    let moving = Command::PaneMove(MoveTo::NewWindow);
    let second = change_of(run_in(&mut fixture, first, goes, moving)).raise;
    let second = second.expect("a window");
    let jump = Command::PaneJump(4);
    // It has the focus of its window already: only the window comes.
    let change = change_of(run_in(&mut fixture, first, stays, jump));
    assert_eq!(change.raise, Some(second));
    assert_eq!(change.effects, Effects::default());
    let change = change_of(run_in(&mut fixture, second, goes, jump));
    assert_eq!(change.raise, None);
    // From another tab of its window the jump shows it.
    let tab = change_of(run_in(&mut fixture, second, goes, Command::TabNew)).new[0];
    assert_eq!(target(&fixture.workspace, second, None), Some(tab));
    let change = change_of(run_in(&mut fixture, first, stays, jump));
    assert_eq!(change.effects.focus, Some((second, goes)));
    assert_eq!(change.effects.relayout, [second]);
}
