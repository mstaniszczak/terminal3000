use t3k_core::model::{MAX_PANES, TabId};

use super::*;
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
    assert_eq!(fixture.rect(panes[0]), fixture.geometry.area);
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
fn what_is_not_connected_yet_says_so_and_changes_nothing() {
    let mut fixture = Fixture::new(2, (2, 1));
    for command in [
        Command::TabRename,
        Command::TabColorMenu,
        Command::PaneRename,
        Command::PaneColorMenu,
        Command::PaneMove(MoveTo::NewWindow),
        Command::WindowNew,
        Command::WindowClose,
        Command::MenuOpen,
        Command::SettingsOpen,
        Command::SettingsReload,
    ] {
        let error = fixture.run(command).expect_err("not yet");
        assert_eq!(error, format!("'{}' is not available yet", command.id()));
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
