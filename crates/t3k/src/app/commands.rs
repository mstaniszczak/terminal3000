//! What a command does to the workspace, and where the panes of the visible tab
//! lie. Only the model and plain values, so that all of it is tested without a
//! window or a shell; [`super::actions`] acts on the answer.

use t3k_core::command::{self, Command, Context, MoveTo};
use t3k_core::model::{
    Effects, Metrics, ModelError, PaneId, Place, Rect, Side, Solved, Tab, WindowId, Workspace,
    can_grid, can_split, neighbour, nudge, solve,
};

use super::shortcuts::Action;
use super::table::PaneTable;
use crate::frame::geometry::CellMetrics;
use crate::frame::grid;

/// The smallest pane that splitting may produce, in columns and rows.
const MIN_CELLS: (u16, u16) = (10, 3);

/// The room the panes of a tab are laid out in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub area: Rect,
    pub metrics: Metrics,
}

impl Geometry {
    /// The whole client area: there is no tab bar and there are no headers yet.
    pub fn new(client: (u32, u32), cell: CellMetrics) -> Self {
        Self {
            area: Rect {
                x: 0,
                y: 0,
                width: client.0,
                height: client.1,
            },
            metrics: Metrics {
                cell: (cell.width, cell.height),
                line: grid::LINE,
                header: 0,
                min_cells: MIN_CELLS,
            },
        }
    }
}

/// What a command asks of the application.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// The model has changed, or found everything as asked already.
    Change(Change),
    /// There is nothing to do here: an edge, a free jump slot.
    Nothing,
    /// The command is not enabled here, by the answer a menu would get.
    Disabled,
    /// Work for the controller of a pane.
    Pane(PaneId, Action),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub effects: Effects,
    /// Panes the model holds now and whose shells have to be started.
    pub new: Vec<PaneId>,
    /// The pane whose shell the new ones repeat; `None` for the shell of new
    /// tabs.
    pub like: Option<PaneId>,
}

fn changed(effects: Result<Effects, ModelError>) -> Result<Step, String> {
    let effects = effects.map_err(|e| e.to_string())?;
    Ok(Step::Change(Change {
        effects,
        ..Change::default()
    }))
}

/// Opens a window of `tabs` tabs, each a grid of `columns` x `rows` panes.
/// Returns the panes tab by tab, in reading order.
pub fn open(
    workspace: &mut Workspace,
    tabs: usize,
    (columns, rows): (u8, u8),
) -> Result<(WindowId, Vec<PaneId>), ModelError> {
    let per_tab = usize::from(columns) * usize::from(rows);
    let mut all = Vec::new();
    let mut window = None;
    // A window has at least one tab.
    for _ in 0..tabs.max(1) {
        let first = workspace.new_pane_id()?;
        match window {
            None => window = Some(workspace.open_window(first)?.0),
            Some(window) => {
                workspace.open_tab(window, first, false)?;
            }
        }
        let others = (1..per_tab)
            .map(|_| workspace.new_pane_id())
            .collect::<Result<Vec<_>, _>>()?;
        if !others.is_empty() {
            workspace.grid(first, columns, rows, &others)?;
        }
        all.push(first);
        all.extend(others);
    }
    let window = window.ok_or(ModelError::NoSuchWindow)?;
    Ok((window, all))
}

/// The tab of a window that is shown.
pub fn active_tab(workspace: &Workspace, window: WindowId) -> Option<&Tab> {
    let window = workspace.window(window)?;
    window.tabs.iter().find(|tab| tab.id == window.active)
}

/// The pane a command is for: the one named, which has to exist, or the focused
/// one of the visible tab.
pub fn target(workspace: &Workspace, window: WindowId, named: Option<PaneId>) -> Option<PaneId> {
    match named {
        Some(pane) => workspace.locate(pane).map(|_| pane),
        None => active_tab(workspace, window).map(|tab| tab.focus),
    }
}

fn tab_of(workspace: &Workspace, pane: PaneId) -> Result<&Tab, String> {
    workspace
        .locate(pane)
        .and_then(|(_, tab)| workspace.tab(tab))
        .ok_or_else(|| ModelError::NoSuchPane.to_string())
}

/// What decides whether a command is enabled and checked for `pane`.
pub fn context(workspace: &Workspace, window: WindowId, pane: PaneId, alt_screen: bool) -> Context {
    let tab = tab_of(workspace, pane).ok();
    let entry = workspace.pane(pane);
    let jumps = (1..=9)
        .filter(|&slot| workspace.by_jump(slot).is_some())
        .fold(0, |bits, slot| bits | 1 << slot);
    Context {
        tabs: workspace
            .window(window)
            .map_or(0, |window| window.tabs.len()),
        panes_in_tab: tab.map_or(0, |tab| tab.tree.panes().count()),
        zoomed: tab.is_some_and(|tab| tab.zoomed.is_some()),
        alt_screen,
        jumps,
        tab_color: tab.and_then(|tab| tab.color),
        pane_color: entry.and_then(|entry| entry.color),
        jump: entry.and_then(|entry| entry.jump),
        // Neither limits nor room are told: a split or a grid that does not
        // fit is run and says why.
        panes_open: None,
        no_room: command::NoRoom::default(),
    }
}

/// The layout of a tab without its zoom, which the questions about it take.
fn unzoomed(tab: &Tab, geometry: &Geometry) -> Solved {
    let mut solved = Solved::default();
    solve(
        &tab.tree,
        geometry.area,
        &geometry.metrics,
        None,
        &mut solved,
    );
    solved
}

/// Where the cells of a pane lie when its tab is shown without a zoom.
pub fn body_of(workspace: &Workspace, pane: PaneId, geometry: &Geometry) -> Option<Rect> {
    let tab = tab_of(workspace, pane).ok()?;
    let solved = unzoomed(tab, geometry);
    let place = solved.panes.iter().find(|place| place.id == pane)?;
    Some(place.body)
}

/// Whether the command is one that needs what is not connected yet: an editor,
/// colours, a menu, the settings file or a second window.
fn not_yet(command: Command) -> bool {
    matches!(
        command,
        Command::TabRename
            | Command::TabColor(_)
            | Command::TabColorMenu
            | Command::PaneRename
            | Command::PaneColor(_)
            | Command::PaneColorMenu
            | Command::PaneMove(MoveTo::NewWindow)
            | Command::WindowNew
            | Command::WindowClose
            | Command::MenuOpen
            | Command::SettingsOpen
            | Command::SettingsReload
    )
}

/// The place in the tab bar `step` places after the active tab.
fn tab_after(workspace: &Workspace, window: WindowId, step: i32) -> Option<&Tab> {
    let window = workspace.window(window)?;
    let at = window.tabs.iter().position(|tab| tab.id == window.active)?;
    window.tabs.get(grid::cycle(at, window.tabs.len(), step))
}

/// Changes the model as `command` says for `pane` of `window`, and tells what
/// else is to be done. `alt_screen` is that of the pane. A failed command
/// changes nothing and its error is for the user.
pub fn execute(
    workspace: &mut Workspace,
    window: WindowId,
    command: Command,
    pane: PaneId,
    geometry: &Geometry,
    alt_screen: bool,
) -> Result<Step, String> {
    if not_yet(command) {
        return Err(format!("'{}' is not available yet", command.id()));
    }
    let context = context(workspace, window, pane, alt_screen);
    if !command::state(command, &context).enabled {
        return Ok(Step::Disabled);
    }
    let metrics = geometry.metrics;
    let text = |e: ModelError| e.to_string();
    let beside = |workspace: &Workspace, side: Side| -> Result<Option<PaneId>, String> {
        let tab = tab_of(workspace, pane)?;
        let solved = unzoomed(tab, geometry);
        Ok(neighbour(&solved, pane, side, tab.recent()))
    };
    match command {
        Command::TabNew => {
            let new = workspace.new_pane_id().map_err(text)?;
            workspace.open_tab(window, new, true).map_err(text)?;
            Ok(Step::Change(Change {
                effects: Effects {
                    relayout: vec![window],
                    focus: Some((window, new)),
                    ..Effects::default()
                },
                new: vec![new],
                like: None,
            }))
        }
        Command::TabClose => {
            let tab = tab_of(workspace, pane)?.id;
            changed(workspace.close_tab(tab))
        }
        Command::TabNext | Command::TabPrevious => {
            let step = if command == Command::TabNext { 1 } else { -1 };
            let tab = tab_after(workspace, window, step).map(|tab| tab.id);
            match tab {
                Some(tab) => changed(workspace.activate(tab)),
                None => Ok(Step::Nothing),
            }
        }
        Command::TabGo(place) => {
            let tab = workspace.window(window).and_then(|window| {
                let at = usize::from(place).checked_sub(1)?;
                window.tabs.get(at).map(|tab| tab.id)
            });
            match tab {
                Some(tab) => changed(workspace.activate(tab)),
                None => Ok(Step::Nothing),
            }
        }
        Command::PaneSplit(side) => {
            let solved = unzoomed(tab_of(workspace, pane)?, geometry);
            if !can_split(&solved, pane, side, &metrics) {
                return Err("the pane is too small to split".to_owned());
            }
            let new = workspace.new_pane_id().map_err(text)?;
            let effects = workspace.split(pane, side, new).map_err(text)?;
            Ok(Step::Change(Change {
                effects,
                new: vec![new],
                like: Some(pane),
            }))
        }
        Command::PaneGrid { columns, rows } => {
            let solved = unzoomed(tab_of(workspace, pane)?, geometry);
            if !can_grid(&solved, pane, columns, rows, &metrics) {
                return Err(format!(
                    "the pane is too small for a grid of {columns} x {rows}"
                ));
            }
            let new = (1..u16::from(columns) * u16::from(rows))
                .map(|_| workspace.new_pane_id())
                .collect::<Result<Vec<_>, _>>()
                .map_err(text)?;
            let effects = workspace.grid(pane, columns, rows, &new).map_err(text)?;
            Ok(Step::Change(Change {
                effects,
                new,
                like: Some(pane),
            }))
        }
        Command::PaneClose => changed(workspace.close_pane(pane)),
        Command::PaneFocus(side) => match beside(workspace, side)? {
            Some(other) => changed(workspace.focus(other)),
            None => Ok(Step::Nothing),
        },
        Command::PaneResize(side) => {
            let tab = tab_of(workspace, pane)?;
            let solved = unzoomed(tab, geometry);
            let id = tab.id;
            match nudge(&tab.tree, &solved, pane, side, 1, &metrics) {
                Some((split, sizes)) => changed(workspace.set_sizes(id, split, &sizes)),
                None => Ok(Step::Nothing),
            }
        }
        Command::PaneSwap(side) => match beside(workspace, side)? {
            Some(other) => changed(workspace.swap(pane, other)),
            None => Ok(Step::Nothing),
        },
        Command::PaneSwapNext => {
            let order: Vec<PaneId> = tab_of(workspace, pane)?.tree.panes().collect();
            let at = order.iter().position(|&id| id == pane).unwrap_or(0);
            match order.get(grid::cycle(at, order.len(), 1)) {
                Some(&other) if other != pane => changed(workspace.swap(pane, other)),
                _ => Ok(Step::Nothing),
            }
        }
        Command::PaneMove(MoveTo::Beside(side)) => match beside(workspace, side)? {
            Some(other) => changed(workspace.move_pane(pane, Place::Beside { pane: other, side })),
            None => Ok(Step::Nothing),
        },
        Command::PaneMove(to @ (MoveTo::NextTab | MoveTo::PreviousTab)) => {
            let step = if to == MoveTo::NextTab { 1 } else { -1 };
            // From the tab the pane is in, which need not be the visible one.
            let Some((from_window, from)) = workspace.locate(pane) else {
                return Err(ModelError::NoSuchPane.to_string());
            };
            let tabs = workspace.window(from_window).map(|window| &window.tabs);
            let tab = tabs.and_then(|tabs| {
                let at = tabs.iter().position(|tab| tab.id == from)?;
                tabs.get(grid::cycle(at, tabs.len(), step))
            });
            let Some(tab) = tab.filter(|tab| tab.id != from) else {
                return Ok(Step::Nothing);
            };
            // It arrives on the right of the focused pane there.
            if !can_split(&unzoomed(tab, geometry), tab.focus, Side::Right, &metrics) {
                return Err("there is no room for the pane in that tab".to_owned());
            }
            let tab = tab.id;
            changed(workspace.move_pane(pane, Place::Tab(tab)))
        }
        Command::PaneMove(MoveTo::NewTab) => {
            changed(workspace.move_pane(pane, Place::NewTab(window)))
        }
        Command::PaneZoom => changed(workspace.toggle_zoom(pane)),
        Command::PaneEqualize => {
            let tab = tab_of(workspace, pane)?.id;
            changed(workspace.equalize(tab))
        }
        Command::PaneAssignJump(slot) => changed(workspace.set_jump(pane, slot)),
        Command::PaneJump(slot) => match workspace.by_jump(slot) {
            Some(other) => changed(workspace.focus(other)),
            None => Ok(Step::Nothing),
        },
        Command::Copy => Ok(Step::Pane(pane, Action::Copy)),
        Command::Paste => Ok(Step::Pane(pane, Action::Paste)),
        Command::ScrollPageUp => Ok(Step::Pane(pane, Action::PageUp)),
        Command::ScrollPageDown => Ok(Step::Pane(pane, Action::PageDown)),
        Command::ScrollTop => Ok(Step::Pane(pane, Action::Top)),
        Command::ScrollBottom => Ok(Step::Pane(pane, Action::Bottom)),
        // Answered above.
        Command::PaneMove(MoveTo::NewWindow)
        | Command::TabRename
        | Command::TabColor(_)
        | Command::TabColorMenu
        | Command::PaneRename
        | Command::PaneColor(_)
        | Command::PaneColorMenu
        | Command::WindowNew
        | Command::WindowClose
        | Command::MenuOpen
        | Command::SettingsOpen
        | Command::SettingsReload => Ok(Step::Nothing),
    }
}

/// Lays the visible tab of `window` out: solves its tree into `solved`, shows
/// the panes that were placed, in reading order, and gives each its place. A
/// pane that is not shown is not touched, so it keeps its size until it is.
/// `order` is scratch space.
pub fn arrange<S>(
    workspace: &Workspace,
    window: WindowId,
    geometry: &Geometry,
    solved: &mut Solved,
    order: &mut Vec<PaneId>,
    panes: &mut PaneTable<S>,
    mut place: impl FnMut(&mut S, Rect),
) {
    solved.clear();
    if let Some(tab) = active_tab(workspace, window) {
        solve(
            &tab.tree,
            geometry.area,
            &geometry.metrics,
            tab.zoomed,
            solved,
        );
    }
    order.clear();
    order.extend(solved.panes.iter().map(|spot| spot.id));
    panes.show(order);
    for spot in &solved.panes {
        if let Some(pane) = panes.get_mut(spot.id) {
            place(pane, spot.body);
        }
    }
}

#[cfg(test)]
mod tests;
