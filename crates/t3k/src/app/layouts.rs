//! Layouts in the running application: the text of a layout file is opened, all
//! of it or nothing, and what is open is described as one. No file is read or
//! written here: that is for whoever sends the request.
//!
//! The size a layout gives a window is, in cells, the client area below the tab
//! bar, which the panes share with their headers and dividers.
//!
//! A pane of a layout is opened from no pane: it is told the folder the file
//! says, as if asked for with `--cwd`, or no folder at all. Neither the folder
//! of another pane nor that of the caller reaches it.

use std::collections::BTreeMap;
use std::rc::Rc;

use t3k_core::control::{Answer, ErrorCode, Failure};
use t3k_core::directory::Directory;
use t3k_core::layout::{
    self, COLUMNS, CellSize, Layout, Node, PaneSpec, Problem, ROWS, ShellRef, WindowSpec,
};
use t3k_core::model::{Opening, PaneFacts, PaneId, Solved, Tab, WindowFacts, WindowId, Workspace};
use t3k_core::settings::{ResolveError, Settings, is_wsl};
use t3k_core::start::{keeps_distribution, place};
use t3k_core::{ShellCommand, StartDirectory};

use super::App;
use super::commands::{self, ChromeOptions, Geometry};
use super::opening::Made;
use super::panes::{asked_for, can_start, start_of};
use super::requests::{Folder, PaneLaunch, Refused, Source, pane_launch};
use super::serving::front;
use super::windows::AppWindow;
use crate::frame::geometry::CellMetrics;
use crate::log;
use crate::platform::window::Window;

/// Problems that are listed; the rest are counted.
const MAX_PROBLEMS: usize = 100;
/// How far a window that is taken to another monitor is put from its corner, in
/// pixels, so that several do not lie on one another.
pub(super) const CASCADE: i32 = 32;

fn failure(code: ErrorCode, message: impl Into<String>, problems: Vec<Problem>) -> Failure {
    Failure {
        code,
        message: message.into(),
        problems,
    }
}

/// A failure of a layout that is not opened, with what is wrong and where.
fn not_opened(code: ErrorCode, why: &str, mut problems: Vec<Problem>) -> Failure {
    let more = problems.len().saturating_sub(MAX_PROBLEMS);
    if more > 0 {
        problems.truncate(MAX_PROBLEMS);
        problems.push(Problem {
            at: "file".to_owned(),
            text: format!("and {more} more"),
        });
    }
    failure(code, format!("nothing was opened: {why}"), problems)
}

/// Calls `visit` with the place and the content of every pane: window by window
/// and tab by tab in reading order, which is the order the model opens them in.
fn each_pane<'a>(layout: &'a Layout, visit: &mut dyn FnMut(&str, &'a PaneSpec)) {
    fn walk<'a>(node: &'a Node, at: &str, visit: &mut dyn FnMut(&str, &'a PaneSpec)) {
        match node {
            Node::Pane(pane) => visit(at, pane),
            // Not deeper than a layout may be: it was read.
            Node::Split { children, .. } => {
                for (number, child) in children.iter().enumerate() {
                    walk(&child.node, &format!("{at}.children[{number}]"), visit);
                }
            }
        }
    }
    for (w, window) in layout.windows.iter().enumerate() {
        for (t, tab) in window.tabs.iter().enumerate() {
            walk(&tab.root, &format!("windows[{w}].tabs[{t}].root"), visit);
        }
    }
}

/// What each pane of `layout` is started with, in the order of [`each_pane`].
/// Every pane that cannot be started is named. `own` says the shell of a pane
/// that asks for none.
pub(super) fn launches(
    layout: &Layout,
    own: &PaneLaunch,
    resolve: impl Fn(&ShellRef) -> Result<ShellCommand, ResolveError>,
) -> Result<Vec<PaneLaunch>, Failure> {
    let mut launches = Vec::new();
    let mut problems = Vec::new();
    // Whether everything that is wrong is a shell that cannot be had.
    let mut only_shells = true;
    each_pane(
        layout,
        &mut |at, spec| match pane_launch(spec, own, &resolve, None) {
            Ok(launch) => launches.push(launch),
            Err(Refused(code, text)) => {
                let shell = code == ErrorCode::UnknownShell;
                only_shells &= shell;
                let key = if shell { "shell" } else { "cwd" };
                problems.push(Problem {
                    at: format!("{at}.{key}"),
                    text,
                });
            }
        },
    );
    if problems.is_empty() {
        return Ok(launches);
    }
    let (code, why) = if only_shells {
        (
            ErrorCode::UnknownShell,
            "a shell of the layout is not there",
        )
    } else {
        (ErrorCode::BadLayout, "not every pane can be started")
    };
    Err(not_opened(code, why, problems))
}

/// The client areas a window can have on a monitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Screen {
    /// The largest one of a window that lies on the monitor with its frame.
    room: (u32, u32),
    /// That of a maximized window, which has its borders off the screen and so
    /// has more.
    full: (u32, u32),
}

/// The client area a window last had while it was not maximized, with what it
/// was measured in then: by now the window may be on a monitor of another DPI.
#[derive(Debug, Clone, Copy)]
pub(super) struct Restored {
    pub size: (u32, u32),
    pub cell: CellMetrics,
    pub dpi: u32,
}

/// How large a window of a layout is, in pixels of its client area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Extent {
    /// Its size while it is not maximized.
    normal: (u32, u32),
    /// The size it opens with: all there is room for if maximized.
    shown: (u32, u32),
    maximized: bool,
}

impl Extent {
    /// Its size while it is not maximized.
    pub(super) fn normal(&self) -> (u32, u32) {
        self.normal
    }
}

/// The extent of every window of `layout` on the monitor of `beside`, measured
/// with the cells of `dpi`; `cells` is the size of a window that gives none.
pub(super) fn extents(
    layout: &Layout,
    beside: &Window,
    (cell, dpi): (CellMetrics, u32),
    options: ChromeOptions,
    cells: (u32, u32),
    menu: bool,
) -> Result<Vec<Extent>, String> {
    let room = beside.client_room(menu)?;
    let full = if layout.windows.iter().any(|window| window.maximized) {
        beside.maximized_client(menu)?
    } else {
        room
    };
    let screen = Screen { room, full };
    let measure = Measure { cell, dpi, options };
    Ok(layout
        .windows
        .iter()
        .map(|window| measure.extent(window, cells, screen))
        .collect())
}

/// The answer to the request that a program was started for: all that was
/// opened, or else the first pane.
pub(super) fn started(opening: &Opening<'_>, whole: bool) -> Answer {
    let first = opening.windows.first().and_then(|window| {
        let tab = window.tabs.first()?;
        Some((window.window, tab.tab, tab.panes.first()?.0))
    });
    match first {
        Some((window, tab, pane)) if !whole => Answer::Pane { window, tab, pane },
        _ => Answer::opened(opening),
    }
}

/// What a window of a layout is measured with.
#[derive(Debug, Clone, Copy)]
struct Measure {
    cell: CellMetrics,
    dpi: u32,
    options: ChromeOptions,
}

impl Measure {
    fn geometry(self, client: (u32, u32)) -> Geometry {
        Geometry::with_chrome(client, self.cell, self.dpi, self.options)
    }

    /// The height of the tab bar of a window of `tabs` tabs.
    fn bar(self, client: (u32, u32), tabs: usize) -> u32 {
        self.geometry(client).tab_bar(tabs).height
    }

    /// The extent of `window` on `screen`, which has the size `default` in cells
    /// if it gives none.
    fn extent(self, window: &WindowSpec, default: (u32, u32), screen: Screen) -> Extent {
        let size = window.size.map_or(default, |size| {
            (u32::from(size.columns), u32::from(size.rows))
        });
        let normal = self.client(size, window.tabs.len(), screen.room);
        Extent {
            normal,
            shown: if window.maximized {
                screen.full
            } else {
                normal
            },
            maximized: window.maximized,
        }
    }

    /// The size a layout says of a window of `tabs` tabs whose client area is
    /// `client`.
    fn cells(self, client: (u32, u32), tabs: usize) -> CellSize {
        let within = |cells: u32, of: std::ops::RangeInclusive<u16>| {
            u16::try_from(cells)
                .unwrap_or(u16::MAX)
                .clamp(*of.start(), *of.end())
        };
        let below = client.1.saturating_sub(self.bar(client, tabs));
        CellSize {
            columns: within(client.0 / self.cell.width.max(1), COLUMNS),
            rows: within(below / self.cell.height.max(1), ROWS),
        }
    }

    /// The client area of a window of `tabs` tabs of `columns` x `rows`, which
    /// is no larger than `room`.
    fn client(self, (columns, rows): (u32, u32), tabs: usize, room: (u32, u32)) -> (u32, u32) {
        let width = columns.saturating_mul(self.cell.width);
        let bar = self.bar(room, tabs);
        let height = rows.saturating_mul(self.cell.height).saturating_add(bar);
        (width.min(room.0), height.min(room.1))
    }
}

/// What a layout says of a window of `tabs` tabs on `screen`, so that `open`
/// takes it there. `own` is the size it has while it is not maximized, `fits`
/// says whether every pane is wide and high enough in a client area. The flag
/// is false if the panes do not fit on the screen however it is written.
fn saved_facts(
    measure: Measure,
    screen: Screen,
    own: CellSize,
    tabs: usize,
    maximized: bool,
    mut fits: impl FnMut((u32, u32)) -> (bool, bool),
) -> (WindowFacts, bool) {
    // A window stretched past the screen is written as `open` would make it.
    let room = measure.cells(screen.room, tabs);
    let size = CellSize {
        columns: own.columns.min(room.columns),
        rows: own.rows.min(room.rows),
    };
    let facts = |size, maximized| WindowFacts {
        size: Some(size),
        maximized,
    };
    if !maximized {
        let mut opened = |size: CellSize| {
            let cells = (u32::from(size.columns), u32::from(size.rows));
            fits(measure.client(cells, tabs, screen.room))
        };
        // One cell past the whole ones: it takes the pixels that are left over.
        let most = CellSize {
            columns: room.columns.saturating_add(1).min(*COLUMNS.end()),
            rows: room.rows.saturating_add(1).min(*ROWS.end()),
        };
        // It may have been made smaller than its panes need after a split.
        let larger = grown(size, most, &mut opened);
        if opened(larger) == (true, true) {
            return (facts(larger, false), true);
        }
    }
    let opens = fits(screen.full) == (true, true);
    // Panes that need all of the screen are written with a maximized window.
    (facts(size, maximized || opens), opens)
}

/// `size`, or the next larger one, up to `most`, for which `fits` says that the
/// panes are wide and high enough.
fn grown(
    size: CellSize,
    most: CellSize,
    mut fits: impl FnMut(CellSize) -> (bool, bool),
) -> CellSize {
    let mut size = size;
    loop {
        let (wide, high) = fits(size);
        let step = |value: u16, enough: bool, most: u16| {
            if enough {
                value
            } else {
                value.saturating_add(value / 16 + 1).min(most)
            }
        };
        let next = CellSize {
            columns: step(size.columns, wide, most.columns),
            rows: step(size.rows, high, most.rows),
        };
        if next == size {
            return size;
        }
        size = next;
    }
}

/// Refuses the layout if a pane of it would be smaller than a split may make
/// one. `next` is the model with the layout in it.
fn check_room(
    next: &Workspace,
    opening: &Opening<'_>,
    extents: &[Extent],
    measure: Measure,
) -> Result<(), Failure> {
    let mut solved = Solved::default();
    let mut problems = Vec::new();
    for (w, (window, extent)) in opening.windows.iter().zip(extents).enumerate() {
        let geometry = measure.geometry(extent.shown);
        for (t, opened) in window.tabs.iter().enumerate() {
            let Some(tab) = next.tab(opened.tab) else {
                continue;
            };
            if commands::tab_room(next, tab, &geometry, &mut solved) != (true, true) {
                let size = measure.cells(extent.shown, window.tabs.len());
                problems.push(Problem {
                    at: format!("windows[{w}].tabs[{t}]"),
                    text: format!(
                        "{} panes do not fit into a window of {} x {} cells",
                        opened.panes.len(),
                        size.columns,
                        size.rows
                    ),
                });
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(not_opened(
            ErrorCode::NoRoom,
            "the panes do not fit",
            problems,
        ))
    }
}

/// What makes the windows of a layout.
trait Maker {
    type Made;

    fn workspace(&mut self) -> &mut Workspace;

    /// Makes the window number `at` of the layout, which the model will know as
    /// `id`, without showing it.
    fn make(&mut self, at: usize, id: WindowId) -> Result<Self::Made, String>;

    /// Lets go of a window that will not be shown.
    fn release(&mut self, made: Self::Made);
}

/// Puts every window of `layout` into the model and makes a window for each, or
/// does nothing: the model changes only when `check` takes the layout and all
/// the windows could be made.
fn open_all<'a, M: Maker>(
    maker: &mut M,
    layout: &'a Layout,
    check: impl FnOnce(&Workspace, &Opening<'a>) -> Result<(), Failure>,
) -> Result<(Opening<'a>, Vec<M::Made>), Failure> {
    let mut next = maker.workspace().clone();
    let opening = next.open_layout(layout).map_err(|error| {
        let code = ErrorCode::from(error);
        failure(code, format!("nothing was opened: {error}"), Vec::new())
    })?;
    check(&next, &opening)?;
    let mut made = Vec::with_capacity(opening.windows.len());
    for (at, window) in opening.windows.iter().enumerate() {
        match maker.make(at, window.window) {
            Ok(one) => made.push(one),
            Err(why) => {
                for one in made {
                    maker.release(one);
                }
                let why = format!("nothing was opened: {why}");
                return Err(failure(ErrorCode::Internal, why, Vec::new()));
            }
        }
    }
    *maker.workspace() = next;
    Ok((opening, made))
}

/// The windows of the application, hidden until all of them are there.
struct Builder<'a> {
    app: &'a mut App,
    /// The window on whose monitor they open.
    beside: Rc<Window>,
    extents: &'a [Extent],
}

impl Maker for Builder<'_> {
    type Made = Made;

    fn workspace(&mut self) -> &mut Workspace {
        &mut self.app.workspace
    }

    fn make(&mut self, at: usize, id: WindowId) -> Result<Made, String> {
        let extent = *self
            .extents
            .get(at)
            .ok_or_else(|| "a window without a size".to_owned())?;
        // One that may not be activated cannot be maximized by the system.
        let size = if self.app.options.activate {
            extent.normal
        } else {
            extent.shown
        };
        let step = i32::try_from(at + 1).unwrap_or(1).saturating_mul(CASCADE);
        self.app
            .build_window(id, Some((&self.beside, step)), |_, _, _| Ok(size))
    }

    fn release(&mut self, made: Made) {
        self.app.discard_window(made);
    }
}

/// What is to be said over the panes of a restored session.
#[derive(Debug, Default)]
pub(super) struct Told {
    /// The panes that got the default shell in place of what the file said,
    /// and what is to be said over each.
    pub(super) replaced: Vec<(PaneId, String)>,
    /// What could not be opened.
    pub(super) lost: Option<String>,
}

/// The panes of `opening` in reading order.
fn panes_of<'a>(opening: &'a Opening<'_>) -> impl Iterator<Item = PaneId> + 'a {
    let windows = opening.windows.iter();
    windows
        .flat_map(|window| &window.tabs)
        .flat_map(|tab| &tab.panes)
        .map(|&(pane, _)| pane)
}

/// Says which panes of a session could not be opened, and why the first; `None`
/// if `failed`, with their numbers in reading order, is empty.
fn lost_panes(opening: &Opening<'_>, failed: &[(usize, String)]) -> Option<String> {
    let why = &failed.first()?.1;
    let mut places = Vec::new();
    let mut number = 0;
    for (w, window) in (1..).zip(&opening.windows) {
        for (t, tab) in (1..).zip(&window.tabs) {
            for p in 1..=tab.panes.len() {
                if failed.iter().any(|&(lost, _)| lost == number) {
                    places.push(format!("window {w} tab {t} pane {p}"));
                }
                number += 1;
            }
        }
    }
    Some(format!(
        "the session was restored without {}, which could not be opened: {why}",
        places.join(", ")
    ))
}

/// Makes what cannot be brought about otherwise fail, on the thread of a test.
#[cfg(test)]
pub(super) mod fault {
    use std::cell::Cell;

    thread_local! {
        /// Showing a restored session fails.
        pub(crate) static RESTORE: Cell<bool> = const { Cell::new(false) };
        /// The pane of this number, in reading order, cannot be made.
        pub(crate) static PANE: Cell<Option<usize>> = const { Cell::new(None) };
    }
}

/// How a shell of an open pane is written; `None` is the shell that a pane
/// which asks for none gets.
pub(super) fn written_shell(
    launch: &PaneLaunch,
    default: &ShellCommand,
    settings: &Settings,
) -> Option<ShellRef> {
    if launch.program {
        return Some(ShellRef::Command(launch.shell.clone()));
    }
    match &launch.profile {
        Some(name) if settings.check_profile(name).is_ok() => Some(ShellRef::Profile(name.clone())),
        _ if launch.shell == *default => None,
        _ => Some(ShellRef::Command(launch.shell.clone())),
    }
}

/// How `directory` is written for a pane of `shell`, which was told to start as
/// `told` says.
///
/// A `wsl.exe` shell gets a folder of its distribution in the form it has
/// inside, `/home/user`, which names no distribution: so only where the command
/// names that one, or names none and the pane was not told a folder of a
/// distribution by name, which may be another than the default.
fn folder_text(directory: &Directory, shell: &ShellCommand, told: &StartDirectory) -> String {
    let windows = || {
        let path = directory.to_windows()?;
        path.into_os_string().into_string().ok()
    };
    let Directory::Wsl { distro, path } = directory else {
        return windows().unwrap_or_else(|| directory.as_text());
    };
    if !is_wsl(shell) {
        return windows().unwrap_or_else(|| directory.as_text());
    }
    // A folder on a Windows drive stays one, unless one inside was asked for.
    if !matches!(
        told,
        StartDirectory::Linux(_) | StartDirectory::PreferredLinux(_)
    ) && let Some(drive) = windows().filter(|path| !path.starts_with('\\'))
    {
        return drive;
    }
    let told_a_distribution = matches!(
        told,
        StartDirectory::Preferred(Directory::Wsl { .. })
            | StartDirectory::Required(Directory::Wsl { .. })
    );
    // A command that names another distribution cannot be told this folder.
    let default = !told_a_distribution && place(shell, directory).is_ok();
    if keeps_distribution(shell, distro) || default {
        path.clone()
    } else {
        directory.as_text()
    }
}

/// The folder of an open pane: where its shell last said it is, else what the
/// pane was told to start in.
fn folder_of(launch: &PaneLaunch, current: Option<&Directory>) -> Option<String> {
    let told = start_of(launch);
    if let Some(current) = current {
        return Some(folder_text(current, &launch.shell, &told));
    }
    match (&told, &launch.folder) {
        (StartDirectory::Inherit, _) => None,
        // As it was written.
        (_, Folder::Asked(cwd) | Folder::TypedIn(cwd)) => Some(cwd.clone()),
        (StartDirectory::Linux(path) | StartDirectory::PreferredLinux(path), _) => {
            Some(path.clone())
        }
        (StartDirectory::Preferred(directory) | StartDirectory::Required(directory), _) => {
            Some(folder_text(directory, &launch.shell, &told))
        }
    }
}

/// Why a pane of `shell`, written as `written`, could not be opened in `cwd`.
fn cannot_open(
    cwd: &str,
    shell: &ShellCommand,
    written: Option<&ShellRef>,
    settings: &Settings,
) -> Option<String> {
    if let Err(why) = layout::check_written_cwd(cwd, written, settings) {
        return Some(why);
    }
    let Some(asked) = asked_for(cwd) else {
        return Some("not a full path".to_owned());
    };
    // What `open` asks of it.
    can_start(shell, &asked).err().map(|why| why.message(cwd))
}

/// What a layout says of an open pane, and what it cannot say of it. `current`
/// is the folder its shell last said it is in.
fn pane_facts(
    launch: &PaneLaunch,
    current: Option<&Directory>,
    default: &ShellCommand,
    settings: &Settings,
) -> (PaneFacts, Option<String>) {
    let shell = written_shell(launch, default, settings);
    facts_as(launch, current, shell, settings)
}

/// [`pane_facts`] for a pane whose shell is written as `shell`.
pub(super) fn facts_as(
    launch: &PaneLaunch,
    current: Option<&Directory>,
    shell: Option<ShellRef>,
    settings: &Settings,
) -> (PaneFacts, Option<String>) {
    let mut cwd = folder_of(launch, current);
    let mut warning = None;
    if let Some(folder) = &cwd
        && let Some(why) = cannot_open(folder, &launch.shell, shell.as_ref(), settings)
    {
        warning = Some(format!("the folder {folder} is not saved: {why}"));
        cwd = None;
    }
    let facts = PaneFacts {
        shell,
        cwd,
        run: launch.run.clone(),
    };
    (facts, warning)
}

/// The layout of `window`, or of all windows.
fn describe(
    workspace: &Workspace,
    window: Option<WindowId>,
    windows: &dyn Fn(WindowId) -> WindowFacts,
    panes: &BTreeMap<PaneId, PaneFacts>,
) -> Result<Layout, Failure> {
    let panes = |pane| panes.get(&pane).cloned().unwrap_or_default();
    workspace
        .to_layout(window, windows, &panes)
        .map_err(|error| {
            let code = ErrorCode::from(error);
            failure(code, format!("nothing was saved: {error}"), Vec::new())
        })
}

impl App {
    /// The window used last, if one is open.
    fn used_window(&self) -> Option<WindowId> {
        let open = self.win.iter().filter(|window| !window.closed);
        front(open.map(|window| window.id), self.front)
    }

    /// Opens every window of `layout`, or nothing. The new windows come to the
    /// front, the last one on top.
    pub(super) fn open_layout(&mut self, layout: &Layout) -> Result<Answer, Failure> {
        let own = PaneLaunch::shell(self.shell.clone());
        let launches = launches(layout, &own, |shell| self.prefs.resolve_shell(shell))?;
        let used = self.used_window();
        let beside = used.and_then(|used| {
            let window = self.win.iter().find(|window| window.id == used)?;
            Some(Rc::clone(&window.window))
        });
        let beside = beside.unwrap_or_else(|| Rc::clone(&self.win.window));
        let internal = |why: String| {
            let why = format!("nothing was opened: {why}");
            failure(ErrorCode::Internal, why, Vec::new())
        };
        let dpi = beside.dpi().map_err(internal)?;
        let cell = self
            .engine
            .cell_at(dpi)
            .map_err(|error| internal(error.to_string()))?;
        let extents = extents(
            layout,
            &beside,
            (cell, dpi),
            self.chrome_options,
            self.cells,
            self.prefs.menu_bar(),
        )
        .map_err(internal)?;
        let measure = Measure {
            cell,
            dpi,
            options: self.chrome_options,
        };
        let mut builder = Builder {
            app: self,
            beside,
            extents: &extents,
        };
        let (opening, made) = open_all(&mut builder, layout, |next, opening| {
            check_room(next, opening, &extents, measure)
        })?;
        for (made, extent) in made.into_iter().zip(&extents) {
            self.show_layout_window(made, *extent, true);
        }
        self.start_layout(&opening, launches, true)?;
        Ok(Answer::opened(&opening))
    }

    /// Shows the windows of a program that a command started, whose model has
    /// them already and whose first window is made, or nothing: the panes must
    /// fit.
    pub(super) fn show_start(
        &mut self,
        opening: &Opening<'_>,
        extents: &[Extent],
        launches: &[PaneLaunch],
        activate: bool,
    ) -> Result<(), Failure> {
        let internal = |why: String| failure(ErrorCode::Internal, why, Vec::new());
        let measure = Measure {
            cell: self.win.surface.metrics(),
            dpi: self.win.surface.dpi(),
            options: self.chrome_options,
        };
        check_room(&self.workspace, opening, extents, measure)?;
        let made = self.make_others(opening, extents).map_err(internal)?;
        self.show_all(made, extents, activate);
        self.start_layout(opening, launches.to_vec(), activate)
    }

    /// [`App::show_start`] for the session of the last run. Panes that no
    /// longer fit on the screen are opened smaller than a split would make
    /// them, as those of a window that is made smaller. What opened stays and
    /// is then the session; what is to be said of the rest is returned, with
    /// what is to be said of the panes `replaced`, which it counts in reading
    /// order. The error
    /// is that of a session of which a window, or every pane, could not be
    /// made.
    pub(super) fn show_restored(
        &mut self,
        opening: &Opening<'_>,
        extents: &[Extent],
        launches: &[PaneLaunch],
        activate: bool,
        replaced: &[(usize, String)],
    ) -> Result<Told, String> {
        #[cfg(test)]
        if fault::RESTORE.get() {
            return Err("a window cannot be made".to_owned());
        }
        let made = self.make_others(opening, extents)?;
        self.show_all(made, extents, activate);
        let panes: Vec<PaneId> = panes_of(opening).collect();
        let (failed, applied) = self.start_panes(opening, launches.to_vec(), activate);
        if failed.len() >= panes.len() {
            let why = failed.into_iter().next().map(|(_, why)| why);
            return Err(why.unwrap_or_else(|| "there is no pane to show".to_owned()));
        }
        let replaced = replaced
            .iter()
            .filter(|(number, _)| failed.iter().all(|(lost, _)| lost != number))
            .filter_map(|(number, why)| Some((*panes.get(*number)?, why.clone())))
            .collect();
        let mut lost = lost_panes(opening, &failed);
        if let Err(why) = applied {
            let why = format!("restoring the session: {why}");
            lost = Some(lost.map_or(why.clone(), |lost| format!("{lost}; {why}")));
        }
        Ok(Told { replaced, lost })
    }

    /// The windows of `opening` beside the first one, which is made already;
    /// none of them is shown yet.
    fn make_others(
        &mut self,
        opening: &Opening<'_>,
        extents: &[Extent],
    ) -> Result<Vec<(Made, Extent)>, String> {
        let beside = Rc::clone(&self.win.window);
        let mut made = Vec::new();
        let others = opening.windows.iter().zip(extents).skip(1);
        for (step, (window, extent)) in (1..).zip(others) {
            let size = extent.shown;
            let beside = Some((&*beside, CASCADE.saturating_mul(step)));
            let window = self.build_window(window.window, beside, |_, _, _| Ok(size));
            made.push((window?, *extent));
        }
        Ok(made)
    }

    /// Shows the first window and `others`.
    fn show_all(&mut self, others: Vec<(Made, Extent)>, extents: &[Extent], activate: bool) {
        if activate {
            self.win.window.show();
        } else {
            self.win.window.show_in_background();
        }
        let (id, first) = (self.win.id, extents.first().copied());
        if let Some(extent) = first {
            self.place_layout_window(id, extent);
        }
        for (window, extent) in others {
            self.show_layout_window(window, extent, activate);
        }
    }

    fn show_layout_window(&mut self, made: Made, extent: Extent, activate: bool) {
        let id = made.id();
        self.add_window(made, activate);
        self.place_layout_window(id, extent);
    }

    /// Gives a window that is shown the state its layout asks for.
    fn place_layout_window(&mut self, id: WindowId, extent: Extent) {
        self.in_window(id, |app| {
            app.win.restored = Some(Restored {
                size: extent.normal,
                cell: app.win.surface.metrics(),
                dpi: app.win.surface.dpi(),
            });
            if extent.maximized {
                app.win.maximized = true;
                app.win.window.show_maximized();
                // The panes that are about to start get the size it has now.
                app.apply_size(std::time::Instant::now());
            }
        });
    }

    /// Makes the panes of the windows that `opening` added. The shell of the
    /// pane that has the focus starts at once, the others once their window has
    /// shown a frame.
    fn start_layout(
        &mut self,
        opening: &Opening<'_>,
        launches: Vec<PaneLaunch>,
        activate: bool,
    ) -> Result<(), Failure> {
        let (mut failed, applied) = self.start_panes(opening, launches, activate);
        let failed = failed.pop().map(|(_, why)| why);
        match failed.or_else(|| applied.err()) {
            Some(why) => Err(failure(ErrorCode::Internal, why, Vec::new())),
            None => Ok(()),
        }
    }

    /// [`App::start_layout`], with every pane that could not be made, by its
    /// number in reading order, and why, and then whether showing them worked.
    fn start_panes(
        &mut self,
        opening: &Opening<'_>,
        launches: Vec<PaneLaunch>,
        activate: bool,
    ) -> (Vec<(usize, String)>, Result<(), String>) {
        for warning in &opening.warnings {
            log::record(&warning.to_string());
        }
        let panes: Vec<PaneId> = panes_of(opening).collect();
        let mut failed = Vec::new();
        // The windows that lost every pane they were to have.
        let mut emptied = Vec::new();
        for (number, (&pane, launch)) in panes.iter().zip(launches).enumerate() {
            #[cfg(test)]
            let made = match fault::PANE.get() {
                Some(broken) if broken == number => Err("no console".to_owned()),
                _ => self.prepare_typed(pane, launch),
            };
            #[cfg(not(test))]
            let made = self.prepare_typed(pane, launch);
            if let Err(error) = made {
                // The model must not hold a pane that does not exist.
                match self.workspace.close_pane(pane) {
                    Ok(effects) => emptied.extend(effects.closed_windows),
                    Err(e) => {
                        log::record(&format!("removing pane {pane} from the model failed: {e}"));
                    }
                }
                failed.push((number, error));
            }
        }
        // A window of which nothing is left goes, and is not the one raised.
        let mut effects = opening.effects.clone();
        effects.relayout.retain(|window| !emptied.contains(window));
        effects
            .focus
            .take_if(|(window, _)| emptied.contains(window));
        effects.closed_windows.extend(emptied);
        let focus = effects.focus;
        let raise = focus.filter(|_| activate).map(|(window, _)| window);
        let applied = self.apply_launches(effects, Vec::new(), raise, Source::Client);
        let focused = focus.map(|(_, pane)| pane);
        if let Some(slot) = focused.and_then(|pane| self.slot(pane)) {
            slot.pane.launch();
        }
        for pane in panes.into_iter().filter(|&pane| Some(pane) != focused) {
            self.launches.add(pane);
        }
        (failed, applied)
    }

    /// Opens what the text of a layout file says, as `open` does; for the
    /// developer command.
    pub fn open_layout_text(&mut self, text: &str) -> Result<(), String> {
        let lines = |problems: &[Problem]| {
            let problems: Vec<String> = problems.iter().map(ToString::to_string).collect();
            problems.join("; ")
        };
        let layout = layout::parse(text.as_bytes(), self.prefs.settings())
            .map_err(|problems| lines(&problems))?;
        match self.open_layout(&layout) {
            Ok(_) => Ok(()),
            Err(failure) if failure.problems.is_empty() => Err(failure.message),
            Err(failure) => Err(format!("{}: {}", failure.message, lines(&failure.problems))),
        }
    }

    /// The layout of `window`, or of all windows, as the text of its file.
    pub(super) fn save_layout(&mut self, window: Option<WindowId>) -> Result<Answer, Failure> {
        let settings = self.prefs.settings();
        let (layout, warnings) = self.describe_open(
            window,
            |launch, directory| pane_facts(launch, directory, &self.shell, settings),
            |own| self.window_facts(own),
        )?;
        let text = layout::write(&layout, settings).map_err(|error| {
            let why = format!("nothing was saved: {error}");
            failure(ErrorCode::BadLayout, why, error.problems)
        })?;
        Ok(Answer::saved(&layout, text, warnings))
    }

    /// What is open, or one window of it, as a layout, with what the layout
    /// cannot say of it. `of_pane` says what it says of a pane, by what the
    /// pane was started with and where its shell last said it is, and
    /// `of_window` what it says of a window and whether that opens here.
    pub(super) fn describe_open(
        &self,
        window: Option<WindowId>,
        of_pane: impl Fn(&PaneLaunch, Option<&Directory>) -> (PaneFacts, Option<String>),
        of_window: impl Fn(&AppWindow) -> Result<(WindowFacts, bool), String>,
    ) -> Result<(Layout, Vec<String>), Failure> {
        let mut panes = BTreeMap::new();
        let mut warnings = Vec::new();
        let chosen = self
            .win
            .iter()
            .filter(|own| !own.closed && window.is_none_or(|window| window == own.id));
        for slot in chosen.flat_map(|window| window.panes.all()) {
            let id = slot.id();
            let (facts, warning) = of_pane(&slot.launch, slot.directory.as_ref());
            warnings.extend(warning.map(|warning| format!("pane {id}: {warning}")));
            panes.insert(id, facts);
        }
        let mut windows = BTreeMap::new();
        let chosen = self
            .win
            .iter()
            .filter(|own| !own.closed && window.is_none_or(|window| window == own.id));
        for own in chosen {
            let (facts, opens) = of_window(own).map_err(|why| {
                let why = format!("nothing was saved: {why}");
                failure(ErrorCode::Internal, why, Vec::new())
            })?;
            if !opens {
                warnings.push(format!(
                    "window {}: its panes do not fit on this screen, so the saved layout may \
                     not open",
                    own.id
                ));
            }
            windows.insert(own.id, facts);
        }
        let layout = describe(
            &self.workspace,
            window,
            &|window| windows.get(&window).copied().unwrap_or_default(),
            &panes,
        )?;
        Ok((layout, warnings))
    }

    /// What a layout says of the window `own`, see [`saved_facts`].
    fn window_facts(&self, own: &AppWindow) -> Result<(WindowFacts, bool), String> {
        let Some(model) = self.workspace.window(own.id) else {
            return Ok((WindowFacts::default(), true));
        };
        let menu = self.prefs.menu_bar();
        let screen = Screen {
            room: own.window.client_room(menu)?,
            full: own.window.maximized_client(menu)?,
        };
        let tabs = model.tabs.len();
        let (measure, size) = self.size_of(own, tabs);
        let mut solved = Solved::default();
        let fits = |client| {
            let geometry = measure.geometry(client);
            tabs_room(&self.workspace, &model.tabs, &geometry, &mut solved)
        };
        Ok(saved_facts(
            measure,
            screen,
            size,
            tabs,
            own.maximized,
            fits,
        ))
    }

    /// What a session says of the window `own`: the size it has and whether it
    /// is maximized, whatever its panes need. Unlike [`App::window_facts`] it
    /// makes no window to measure with, for it runs while the user works.
    pub(super) fn window_as_is(&self, own: &AppWindow) -> Result<(WindowFacts, bool), String> {
        let Some(model) = self.workspace.window(own.id) else {
            return Ok((WindowFacts::default(), true));
        };
        let tabs = model.tabs.len();
        let (measure, size) = self.size_of(own, tabs);
        // A window stretched past the screen is written as large as it.
        let room = own.window.client_room(self.prefs.menu_bar())?;
        let room = measure.cells(room, tabs);
        let facts = WindowFacts {
            size: Some(CellSize {
                columns: size.columns.min(room.columns),
                rows: size.rows.min(room.rows),
            }),
            maximized: own.maximized,
        };
        Ok((facts, true))
    }

    /// The size in cells of the window `own` of `tabs` tabs, see [`own_size`],
    /// and what it was counted with.
    fn size_of(&self, own: &AppWindow, tabs: usize) -> (Measure, CellSize) {
        let measure = Measure {
            cell: own.surface.metrics(),
            dpi: own.surface.dpi(),
            options: self.chrome_options,
        };
        let size = own_size(
            measure,
            own.surface.size(),
            own.restored.filter(|_| own.maximized),
            tabs,
        );
        (measure, size)
    }
}

/// The size in cells that a window of `tabs` tabs has while it is not
/// maximized: that of the client area it has `now`, or of the one it had before
/// it was maximized, counted with the cells of that time.
fn own_size(
    measure: Measure,
    now: (u32, u32),
    restored: Option<Restored>,
    tabs: usize,
) -> CellSize {
    let (measure, client) = restored.map_or((measure, now), |then| {
        let measure = Measure {
            cell: then.cell,
            dpi: then.dpi,
            ..measure
        };
        (measure, then.size)
    });
    measure.cells(client, tabs)
}

/// Whether every pane of `tabs` is wide and high enough in `geometry`.
fn tabs_room(
    workspace: &Workspace,
    tabs: &[Tab],
    geometry: &Geometry,
    solved: &mut Solved,
) -> (bool, bool) {
    tabs.iter().fold((true, true), |all, tab| {
        let one = commands::tab_room(workspace, tab, geometry, solved);
        (all.0 && one.0, all.1 && one.1)
    })
}

#[cfg(test)]
mod tests;
