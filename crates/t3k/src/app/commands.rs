//! What a command does to the workspace, and where the panes of the visible tab
//! lie. Only the model and plain values, so that all of it is tested without a
//! window or a shell; [`super::actions`] acts on the answer.

use t3k_core::command::{self, Command, Context, MoveTo};
use t3k_core::model::{
    Effects, Metrics, ModelError, PaneId, Place, Rect, Side, Solved, SplitId, Tab, TabId, WindowId,
    Workspace, can_grid, can_split, can_split_share, drag_divider, neighbour, nudge, solve,
};
use t3k_core::settings::{PaneHeader, Settings, TabBar};

use super::naming::Target;
use super::pointer::DropTarget;
use super::popups::Popup;
use super::shortcuts::Action;
use super::table::PaneTable;
use crate::frame::chrome::{Scale, pane_area, tab_bar_rect};
use crate::frame::geometry::CellMetrics;
use crate::frame::grid;

/// The smallest pane that splitting may produce, in columns and rows.
const MIN_CELLS: (u16, u16) = (10, 3);

/// The settings that decide what chrome a window has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChromeOptions {
    pub tab_bar: TabBar,
    pub pane_header: PaneHeader,
}

impl Default for ChromeOptions {
    fn default() -> Self {
        let settings = Settings::default();
        Self {
            tab_bar: settings.tab_bar,
            pane_header: settings.pane_header,
        }
    }
}

impl ChromeOptions {
    fn shows_tab_bar(self, tabs: usize) -> bool {
        match self.tab_bar {
            TabBar::Always => true,
            TabBar::Auto => tabs > 1,
        }
    }

    /// Whether the panes of a tab of `panes` panes have headers; `named` says
    /// that one of them has a name.
    pub fn shows_headers(self, panes: usize, named: bool) -> bool {
        match self.pane_header {
            PaneHeader::Auto => panes > 1 || named,
            PaneHeader::Always => true,
            PaneHeader::Never => false,
        }
    }
}

/// What of a tab and of its window decides where its panes can be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// Tabs of the window.
    pub tabs: usize,
    /// Panes of the tab.
    pub panes: usize,
    /// Whether one of them has a name.
    pub named: bool,
    /// The tab broadcasts what is typed, which its headers have to show.
    pub broadcast: bool,
}

/// The shape of a tab as the model has it.
pub fn shape_of(workspace: &Workspace, tab: &Tab) -> Shape {
    let tabs = workspace
        .windows()
        .iter()
        .find(|window| window.tabs.iter().any(|own| own.id == tab.id))
        .map_or(1, |window| window.tabs.len());
    Shape {
        tabs,
        panes: tab.tree.panes().count(),
        named: tab.tree.panes().any(|pane| is_named(workspace, pane)),
        broadcast: tab.broadcast,
    }
}

fn is_named(workspace: &Workspace, pane: PaneId) -> bool {
    workspace
        .pane(pane)
        .is_some_and(|entry| entry.name.is_some())
}

/// The room the panes of a tab are laid out in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub area: Rect,
    pub metrics: Metrics,
}

/// The client area of a window and what takes a part of it from the panes. The
/// room of a tab depends on its shape, so a question about a change is asked
/// with the shape the change leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    client: (u32, u32),
    cell: CellMetrics,
    /// `None` without any chrome.
    chrome: Option<ChromeOptions>,
    scale: Scale,
    /// A name being typed keeps its tab bar or header in place.
    naming: Option<Target>,
}

impl Geometry {
    /// The whole client area for the panes: no tab bar and no headers.
    pub fn new(client: (u32, u32), cell: CellMetrics) -> Self {
        Self {
            client,
            cell,
            chrome: None,
            scale: Scale::default(),
            naming: None,
        }
    }

    /// With the tab bar and the headers that `options` ask for, as high as they
    /// are at `dpi`.
    pub fn with_chrome(
        client: (u32, u32),
        cell: CellMetrics,
        dpi: u32,
        options: ChromeOptions,
    ) -> Self {
        Self {
            chrome: Some(options),
            scale: Scale::new(dpi),
            ..Self::new(client, cell)
        }
    }

    /// While the name of `target` is typed there is a tab bar or a header for
    /// it, also where the settings would show one only later.
    pub fn while_naming(self, target: Option<Target>) -> Self {
        Self {
            naming: target,
            ..self
        }
    }

    /// Why `command` cannot name anything: there is no place to type the name.
    /// `None` for other commands.
    pub fn nowhere_to_name(&self, command: Command) -> Option<&'static str> {
        if !matches!(command, Command::TabRename | Command::PaneRename) {
            return None;
        }
        match self.chrome {
            None => Some("this window has no place to type a name"),
            Some(options)
                if command == Command::PaneRename && options.pane_header == PaneHeader::Never =>
            {
                Some("pane headers are off (pane_header: never): nowhere to type a name")
            }
            Some(_) => None,
        }
    }

    /// Where the tab bar of a window of `tabs` tabs is; empty without one.
    pub fn tab_bar(&self, tabs: usize) -> Rect {
        let naming = matches!(self.naming, Some(Target::Tab(_)));
        match self.chrome {
            Some(options) if naming || options.shows_tab_bar(tabs) => {
                tab_bar_rect(self.client, self.scale)
            }
            _ => Rect::default(),
        }
    }

    /// The area and the sizes to solve a tab of this shape with.
    pub fn room(&self, shape: Shape) -> Room {
        let named = shape.named || matches!(self.naming, Some(Target::Pane(_)));
        // A tab that broadcasts has headers whatever the settings say: nothing
        // else marks its panes.
        let header = match self.chrome {
            Some(options) if shape.broadcast || options.shows_headers(shape.panes, named) => {
                self.scale.header()
            }
            _ => 0,
        };
        Room {
            area: pane_area(self.client, self.tab_bar(shape.tabs)),
            metrics: Metrics {
                cell: (self.cell.width, self.cell.height),
                line: grid::LINE,
                header,
                min_cells: MIN_CELLS,
            },
        }
    }
}

/// Whether every pane of `tab`, laid out in a window of `geometry`, is as wide
/// and as high as the smallest that splitting may make. `solved` is scratch
/// space.
pub fn tab_room(
    workspace: &Workspace,
    tab: &Tab,
    geometry: &Geometry,
    solved: &mut Solved,
) -> (bool, bool) {
    let room = geometry.room(shape_of(workspace, tab));
    solve(&tab.tree, room.area, &room.metrics, None, solved);
    let (width, height) = room.metrics.cell;
    let enough = |length: u32, cell: u32, cells: u16| length / cell.max(1) >= u32::from(cells);
    solved
        .panes
        .iter()
        .fold((true, true), |(wide, high), pane| {
            (
                wide && enough(pane.body.width, width, MIN_CELLS.0),
                high && enough(pane.body.height, height, MIN_CELLS.1),
            )
        })
}

/// The client size in which every pane of the tabs a window opens with, each a
/// grid of `columns` x `rows`, holds `cells` columns and rows. `named` says that
/// one of them has a name, which may give it a header.
pub fn client_size(
    (cell, dpi): (CellMetrics, u32),
    (columns, rows): (u32, u32),
    cells: (u32, u32),
    tabs: usize,
    named: bool,
    options: ChromeOptions,
) -> (u32, u32) {
    let (width, mut height) = grid::window_size(cell, (columns, rows), cells);
    let panes = columns.saturating_mul(rows);
    let scale = Scale::new(dpi);
    if options.shows_tab_bar(tabs) {
        height += scale.tab_bar();
    }
    if options.shows_headers(panes as usize, named) {
        height += rows * scale.header();
    }
    (width, height)
}

/// The columns and rows that a client area of `size` holds below the tab bar of
/// its `tabs` tabs and, if `header` says that it has one, below a pane header.
/// A window of one pane that [`client_size`] makes of them has as many.
pub fn cells_in(
    size: (u32, u32),
    (cell, dpi): (CellMetrics, u32),
    tabs: usize,
    header: bool,
    options: ChromeOptions,
) -> (u32, u32) {
    let scale = Scale::new(dpi);
    let mut below = size.1;
    if options.shows_tab_bar(tabs) {
        below = below.saturating_sub(scale.tab_bar());
    }
    if header {
        below = below.saturating_sub(scale.header());
    }
    let (columns, rows) = cell.grid(size.0, below);
    (u32::from(columns).max(1), u32::from(rows).max(1))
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
    /// Work for the window itself: its menu, the settings file and the About
    /// window.
    Window,
    /// A popup menu is to open.
    Menu(Popup),
    /// The name of a tab or pane is to be typed.
    Name(Target),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub effects: Effects,
    /// Panes the model holds now and whose shells have to be started.
    pub new: Vec<PaneId>,
    /// The pane whose shell the new ones repeat; `None` for the shell of new
    /// tabs.
    pub like: Option<PaneId>,
    /// The pane the command was given for, whose folder the new ones start in.
    pub from: Option<PaneId>,
    /// The window to bring to the user: another one than the command was given
    /// in.
    pub raise: Option<WindowId>,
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
        windows: workspace.windows().len(),
        zoomed: tab.is_some_and(|tab| tab.zoomed.is_some()),
        broadcast: tab.is_some_and(|tab| tab.broadcast),
        alt_screen,
        copying: false,
        far_end: false,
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

/// The room of a tab as it is, zoomed or not.
fn room_of(workspace: &Workspace, tab: &Tab, geometry: &Geometry) -> Room {
    geometry.room(shape_of(workspace, tab))
}

/// The layout of a tab in `room`, without its zoom.
fn unzoomed(tab: &Tab, room: &Room) -> Solved {
    let mut solved = Solved::default();
    solve(&tab.tree, room.area, &room.metrics, None, &mut solved);
    solved
}

/// Where the cells of a pane lie when its tab is shown without a zoom.
pub fn body_of(workspace: &Workspace, pane: PaneId, geometry: &Geometry) -> Option<Rect> {
    let tab = tab_of(workspace, pane).ok()?;
    let solved = unzoomed(tab, &room_of(workspace, tab, geometry));
    let place = solved.panes.iter().find(|place| place.id == pane)?;
    Some(place.body)
}

/// Whether `command`, run for `pane` of `window`, puts a new window into the
/// model, which is made before that.
pub fn opens_window(
    workspace: &Workspace,
    window: WindowId,
    command: Command,
    pane: PaneId,
) -> bool {
    matches!(
        command,
        Command::WindowNew | Command::PaneMove(MoveTo::NewWindow)
    ) && command::state(command, &context(workspace, window, pane, false)).enabled
}

/// Whether the one pane of the window that `command`, run for `pane`, opens has
/// a name there: a pane that moves keeps its own, a new one has none.
pub fn opens_named(workspace: &Workspace, command: Command, pane: PaneId) -> bool {
    command == Command::PaneMove(MoveTo::NewWindow) && is_named(workspace, pane)
}

/// The panes of `held`, each with the window that holds it, which the model has
/// in another window by now, with that one: `(pane, from, to)`.
pub fn moved(
    workspace: &Workspace,
    held: impl Iterator<Item = (WindowId, PaneId)>,
) -> Vec<(PaneId, WindowId, WindowId)> {
    held.filter_map(|(from, pane)| {
        let (to, _) = workspace.locate(pane)?;
        (to != from).then_some((pane, from, to))
    })
    .collect()
}

/// The tab a move to the next or the previous one takes `pane` to: from the tab
/// it is in, which need not be the visible one. `None` if there is no other.
fn tab_for_move(workspace: &Workspace, pane: PaneId, to: MoveTo) -> Option<&Tab> {
    let step = if to == MoveTo::NextTab { 1 } else { -1 };
    let (window, from) = workspace.locate(pane)?;
    let tabs = &workspace.window(window)?.tabs;
    let at = tabs.iter().position(|tab| tab.id == from)?;
    tabs.get(grid::cycle(at, tabs.len(), step))
        .filter(|tab| tab.id != from)
}

/// The window a move to the next or the previous one takes `pane` to: from the
/// window it is in, in the order of the workspace, around its ends. `None` if
/// there is no other.
fn window_for_move(workspace: &Workspace, pane: PaneId, to: MoveTo) -> Option<WindowId> {
    let step = if to == MoveTo::NextWindow { 1 } else { -1 };
    let (from, _) = workspace.locate(pane)?;
    let windows = workspace.windows();
    let at = windows.iter().position(|window| window.id == from)?;
    windows
        .get(grid::cycle(at, windows.len(), step))
        .map(|window| window.id)
        .filter(|&window| window != from)
}

/// Why there is no room for what `command` would make of `pane`; `None` if it
/// fits, takes no room or has nothing to do. Running a command and greying it
/// in a menu ask here.
pub fn lack_of_room(
    workspace: &Workspace,
    command: Command,
    pane: PaneId,
    geometry: &Geometry,
) -> Option<String> {
    let tab = tab_of(workspace, pane).ok()?;
    // The room the tab of the pane has once it holds `added` panes more:
    // headers appear with the second pane, and the frame line around them.
    let grown = |added: usize| {
        let now = shape_of(workspace, tab);
        geometry.room(Shape {
            panes: now.panes + added,
            ..now
        })
    };
    match command {
        Command::PaneSplit(side) => {
            let room = grown(1);
            let fits = can_split(&unzoomed(tab, &room), pane, side, &room.metrics);
            (!fits).then(|| "the pane is too small to split".to_owned())
        }
        Command::PaneGrid { columns, rows } => {
            let cells = usize::from(columns) * usize::from(rows);
            let room = grown(cells.saturating_sub(1));
            let fits = can_grid(&unzoomed(tab, &room), pane, columns, rows, &room.metrics);
            (!fits).then(|| format!("the pane is too small for a grid of {columns} x {rows}"))
        }
        Command::PaneMove(MoveTo::Beside(side)) => {
            let solved = unzoomed(tab, &room_of(workspace, tab, geometry));
            let other = neighbour(&solved, pane, side, tab.recent())?;
            let to = Place::Beside { pane: other, side };
            lack_of_room_at(workspace, pane, to, geometry)
        }
        Command::PaneMove(to @ (MoveTo::NextTab | MoveTo::PreviousTab)) => {
            let there = tab_for_move(workspace, pane, to)?;
            lack_of_room_at(workspace, pane, Place::Tab(there.id), geometry)
        }
        _ => None,
    }
}

/// Whether `pane` can be split at `side` with `percent` of it for the new pane;
/// `named` says that the new one has a name.
pub fn split_fits(
    workspace: &Workspace,
    pane: PaneId,
    (side, percent): (Side, u8),
    named: bool,
    geometry: &Geometry,
) -> bool {
    let Ok(tab) = tab_of(workspace, pane) else {
        return false;
    };
    let now = shape_of(workspace, tab);
    let room = geometry.room(Shape {
        panes: now.panes + 1,
        named: now.named || named,
        ..now
    });
    let solved = unzoomed(tab, &room);
    if percent == 50 {
        can_split(&solved, pane, side, &room.metrics)
    } else {
        can_split_share(&solved, pane, side, percent, &room.metrics)
    }
}

/// The room of `tab` once `pane`, a pane of the tab `from`, has arrived there
/// with its name. A tab it leaves empty goes, which gives its window one tab
/// less.
fn room_with(
    workspace: &Workspace,
    tab: &Tab,
    pane: PaneId,
    from: &Tab,
    geometry: &Geometry,
) -> Room {
    let source = shape_of(workspace, from);
    let there = shape_of(workspace, tab);
    let window = workspace.locate(pane).map(|(window, _)| window);
    let same_window = window
        .and_then(|window| workspace.window(window))
        .is_some_and(|window| window.tabs.iter().any(|own| own.id == tab.id));
    geometry.room(Shape {
        tabs: there.tabs - usize::from(same_window && source.panes == 1),
        panes: there.panes + 1,
        named: there.named || is_named(workspace, pane),
        broadcast: there.broadcast,
    })
}

/// Why the panes where `pane` would arrive at `to` have no room for it; `None`
/// if they have. `to` is beside a pane, or a tab; a move anywhere else always
/// has room. `geometry` is that of the window of `to`. The commands and a
/// dropped header ask here.
fn lack_of_room_at(
    workspace: &Workspace,
    pane: PaneId,
    to: Place,
    geometry: &Geometry,
) -> Option<String> {
    let from = tab_of(workspace, pane).ok()?;
    let (tab, room, lack) = match to {
        Place::Beside { pane: target, .. } => {
            let tab = tab_of(workspace, target).ok()?;
            let room = if tab.id == from.id {
                room_of(workspace, tab, geometry)
            } else {
                room_with(workspace, tab, pane, from, geometry)
            };
            (tab, room, "there is no room for the pane there")
        }
        // It arrives on the right of the focused pane there.
        Place::Tab(to) => {
            let tab = workspace.tab(to)?;
            let room = room_with(workspace, tab, pane, from, geometry);
            (tab, room, "there is no room for the pane in that tab")
        }
        Place::NewTab(_) | Place::NewWindow => return None,
    };
    let fits = workspace.can_move(pane, to, &unzoomed(tab, &room), &room.metrics);
    (!fits).then(|| lack.to_owned())
}

/// The place a drop beside a pane or onto a tab moves the pane to.
fn place_of(onto: DropTarget) -> Option<Place> {
    match onto {
        DropTarget::Swap(_) => None,
        DropTarget::Beside(pane, side) => Some(Place::Beside { pane, side }),
        DropTarget::Tab(tab) => Some(Place::Tab(tab)),
        DropTarget::NewTab(window) => Some(Place::NewTab(window)),
    }
}

/// Whether [`drop_pane`] would not be refused.
pub fn can_drop(
    workspace: &Workspace,
    pane: PaneId,
    onto: DropTarget,
    geometry: &Geometry,
) -> bool {
    place_of(onto).is_none_or(|to| lack_of_room_at(workspace, pane, to, geometry).is_none())
}

/// Changes the model as dropping the header of `pane` onto `onto` says. A
/// refused drop changes nothing and its error is for the user.
pub fn drop_pane(
    workspace: &mut Workspace,
    pane: PaneId,
    onto: DropTarget,
    geometry: &Geometry,
) -> Result<Step, String> {
    let to = match onto {
        DropTarget::Swap(other) => return changed(workspace.swap(pane, other)),
        DropTarget::Beside(other, side) => Place::Beside { pane: other, side },
        DropTarget::Tab(tab) => Place::Tab(tab),
        DropTarget::NewTab(window) => Place::NewTab(window),
    };
    if let Some(lack) = lack_of_room_at(workspace, pane, to, geometry) {
        return Err(lack);
    }
    changed(workspace.move_pane(pane, to))
}

/// Moves the divider of a split of `tab` to `to`, as far as every pane keeps
/// its room. `solved` is the layout of the tab without zoom. Returns whether
/// anything changed.
pub fn drag(
    workspace: &mut Workspace,
    geometry: &Geometry,
    solved: &Solved,
    tab: TabId,
    split: SplitId,
    index: usize,
    to: u32,
) -> Result<bool, String> {
    let Some(entry) = workspace.tab(tab) else {
        return Ok(false);
    };
    let metrics = room_of(workspace, entry, geometry).metrics;
    let Some(sizes) = drag_divider(&entry.tree, solved, split, index, to, &metrics) else {
        return Ok(false);
    };
    changed(workspace.set_sizes(tab, split, &sizes))?;
    Ok(true)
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
    let context = context(workspace, window, pane, alt_screen);
    if !command::state(command, &context).enabled {
        return Ok(Step::Disabled);
    }
    let text = |e: ModelError| e.to_string();
    let beside = |workspace: &Workspace, side: Side| -> Result<Option<PaneId>, String> {
        let tab = tab_of(workspace, pane)?;
        let solved = unzoomed(tab, &room_of(workspace, tab, geometry));
        Ok(neighbour(&solved, pane, side, tab.recent()))
    };
    if let Some(lack) = lack_of_room(workspace, command, pane, geometry) {
        return Err(lack);
    }
    if let Some(why) = geometry.nowhere_to_name(command) {
        return Err(why.to_owned());
    }
    match command {
        Command::TabRename => Ok(Step::Name(Target::Tab(tab_of(workspace, pane)?.id))),
        Command::PaneRename => {
            tab_of(workspace, pane)?;
            Ok(Step::Name(Target::Pane(pane)))
        }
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
                from: Some(pane),
                ..Change::default()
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
            let new = workspace.new_pane_id().map_err(text)?;
            let effects = workspace.split(pane, side, new).map_err(text)?;
            Ok(Step::Change(Change {
                effects,
                new: vec![new],
                like: Some(pane),
                from: Some(pane),
                raise: None,
            }))
        }
        Command::PaneGrid { columns, rows } => {
            let new = (1..u16::from(columns) * u16::from(rows))
                .map(|_| workspace.new_pane_id())
                .collect::<Result<Vec<_>, _>>()
                .map_err(text)?;
            let effects = workspace.grid(pane, columns, rows, &new).map_err(text)?;
            Ok(Step::Change(Change {
                effects,
                new,
                like: Some(pane),
                from: Some(pane),
                raise: None,
            }))
        }
        Command::PaneClose => changed(workspace.close_pane(pane)),
        Command::PaneFocus(side) => match beside(workspace, side)? {
            Some(other) => changed(workspace.focus(other)),
            None => Ok(Step::Nothing),
        },
        Command::PaneResize(side) => {
            let tab = tab_of(workspace, pane)?;
            let room = room_of(workspace, tab, geometry);
            let solved = unzoomed(tab, &room);
            let id = tab.id;
            match nudge(&tab.tree, &solved, pane, side, 1, &room.metrics) {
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
            if workspace.locate(pane).is_none() {
                return Err(ModelError::NoSuchPane.to_string());
            }
            match tab_for_move(workspace, pane, to).map(|tab| tab.id) {
                Some(tab) => changed(workspace.move_pane(pane, Place::Tab(tab))),
                None => Ok(Step::Nothing),
            }
        }
        Command::PaneMove(MoveTo::NewTab) => {
            changed(workspace.move_pane(pane, Place::NewTab(window)))
        }
        Command::PaneMove(to @ (MoveTo::NextWindow | MoveTo::PreviousWindow)) => {
            if workspace.locate(pane).is_none() {
                return Err(ModelError::NoSuchPane.to_string());
            }
            let Some(there) = window_for_move(workspace, pane, to) else {
                return Ok(Step::Nothing);
            };
            let effects = workspace
                .move_pane(pane, Place::NewTab(there))
                .map_err(text)?;
            Ok(Step::Change(Change {
                effects,
                raise: Some(there),
                ..Change::default()
            }))
        }
        Command::PaneZoom => changed(workspace.toggle_zoom(pane)),
        Command::TabBroadcast => {
            let tab = tab_of(workspace, pane)?.id;
            changed(workspace.toggle_broadcast(tab))
        }
        Command::PaneEqualize => {
            let tab = tab_of(workspace, pane)?.id;
            changed(workspace.equalize(tab))
        }
        Command::PaneAssignJump(slot) => changed(workspace.set_jump(pane, slot)),
        Command::PaneJump(slot) => match workspace.by_jump(slot) {
            Some(other) => {
                let there = workspace.locate(other).map(|(window, _)| window);
                let effects = workspace.focus(other).map_err(text)?;
                Ok(Step::Change(Change {
                    effects,
                    raise: there.filter(|&there| there != window),
                    ..Change::default()
                }))
            }
            None => Ok(Step::Nothing),
        },
        Command::Copy => Ok(Step::Pane(pane, Action::Copy)),
        Command::Paste => Ok(Step::Pane(pane, Action::Paste)),
        Command::ScrollPageUp => Ok(Step::Pane(pane, Action::PageUp)),
        Command::ScrollPageDown => Ok(Step::Pane(pane, Action::PageDown)),
        Command::ScrollTop => Ok(Step::Pane(pane, Action::Top)),
        Command::ScrollBottom => Ok(Step::Pane(pane, Action::Bottom)),
        Command::TabColor(color) => {
            let tab = tab_of(workspace, pane)?.id;
            changed(workspace.set_tab_color(tab, color))
        }
        Command::PaneColor(color) => changed(workspace.set_pane_color(pane, color)),
        Command::TabColorMenu => Ok(Step::Menu(Popup::TabColors(tab_of(workspace, pane)?.id))),
        Command::PaneColorMenu => {
            tab_of(workspace, pane)?;
            Ok(Step::Menu(Popup::PaneColors(pane)))
        }
        Command::AppExit
        | Command::MenuOpen
        | Command::SettingsOpen
        | Command::SettingsReload
        | Command::HelpAbout
        | Command::ZoomIn
        | Command::ZoomOut
        | Command::ZoomReset => Ok(Step::Window),
        // The application keeps the copies and runs this without the model,
        // by which it is never enabled.
        // And so it does with what the user said of a remote session.
        Command::TransferCancel | Command::DropForgetShell => Ok(Step::Nothing),
        // It also knows the alerts, which the model does not.
        Command::PaneNextWaiting | Command::PaneDismiss => Ok(Step::Nothing),
        // The search bar is a matter of what is on the screen only.
        Command::Search => Ok(Step::Nothing),
        Command::PaneMove(MoveTo::NewWindow) => {
            let effects = workspace.move_pane(pane, Place::NewWindow).map_err(text)?;
            let raise = effects.focus.map(|(window, _)| window);
            Ok(Step::Change(Change {
                effects,
                raise,
                ..Change::default()
            }))
        }
        Command::WindowNew => {
            let new = workspace.new_pane_id().map_err(text)?;
            let (opened, _) = workspace.open_window(new).map_err(text)?;
            Ok(Step::Change(Change {
                effects: Effects {
                    relayout: vec![opened],
                    focus: Some((opened, new)),
                    ..Effects::default()
                },
                new: vec![new],
                like: None,
                from: Some(pane),
                raise: Some(opened),
            }))
        }
        Command::WindowClose => changed(workspace.close_window(window)),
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
        let room = geometry.room(shape_of(workspace, tab));
        solve(&tab.tree, room.area, &room.metrics, tab.zoomed, solved);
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
