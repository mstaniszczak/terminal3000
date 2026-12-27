//! Windows, their tabs, and what the model remembers about each pane. Every
//! change goes through [`Workspace`], which answers with the [`Effects`] the
//! application has to act on.
//!
//! What always holds: the focus of a tab is a pane of its tree, `zoomed` names
//! a pane of the tree or nothing, the active tab of a window is one of its
//! tabs, a window has at least one tab, and a jump slot belongs to at most one
//! pane. A failed operation changes nothing.
//!
//! In addition: [`Tab::recent`] starts with the focus of the tab, a zoomed pane
//! is the focused one, and a tab of one pane is never zoomed and never
//! broadcasts.
//!
//! An operation that finds everything as asked already changes nothing and
//! answers with empty [`Effects`]. What an operation asks for includes what it
//! says about the focus and the zoom: one that ends a zoom has something to do
//! even where the panes are in place already.

use std::collections::BTreeMap;
use std::fmt;

use super::tree::HALF;
use super::{
    BuiltPanes, Ids, Metrics, PaneId, Side, Solved, SplitId, TabId, Tint, Tree, TreeError,
    WindowId, can_move,
};
use crate::layout::{self, CellSize, Layout, PaneSpec, ShellRef, TabSpec, WindowSpec};

/// Most panes of the whole process.
pub const MAX_PANES: usize = 256;

/// The side of the focused pane of a tab that a pane moved into the tab goes to.
const ARRIVAL: Side = Side::Right;

/// What the model remembers about a pane.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pane {
    /// The name the user gave; without one the title of the program is shown.
    pub name: Option<String>,
    pub color: Option<Tint>,
    /// The quick jump slot, 1 to 9.
    pub jump: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub id: TabId,
    pub name: Option<String>,
    pub color: Option<Tint>,
    pub tree: Tree,
    pub focus: PaneId,
    /// The pane that alone fills the tab for now.
    pub zoomed: Option<PaneId>,
    /// What is typed into one pane of the tab goes to all of them. Like the
    /// zoom, not part of a layout.
    pub broadcast: bool,
    /// See [`Tab::recent`].
    recent: Vec<PaneId>,
}

impl Tab {
    /// The panes of the tab in the order they were focused in, the most recent
    /// first, for [`neighbour`](super::neighbour) and for choosing the focus
    /// when a pane closes.
    pub fn recent(&self) -> &[PaneId] {
        &self.recent
    }

    fn new(id: TabId, pane: PaneId) -> Self {
        Self {
            id,
            name: None,
            color: None,
            tree: Tree::new(pane),
            focus: pane,
            zoomed: None,
            broadcast: false,
            recent: vec![pane],
        }
    }

    /// Focuses `pane`, which the tree holds; a zoom on another pane ends.
    fn take_focus(&mut self, pane: PaneId) {
        self.recent.retain(|&own| own != pane);
        self.recent.insert(0, pane);
        self.focus = pane;
        if self.zoomed != Some(pane) {
            self.zoomed = None;
        }
    }

    /// Gives `new` what `old` had here besides the place in the tree.
    fn hand_over(&mut self, old: PaneId, new: PaneId) {
        for own in &mut self.recent {
            if *own == old {
                *own = new;
            }
        }
        if self.focus == old {
            self.focus = new;
        }
        self.zoomed = None;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub id: WindowId,
    /// In the order of the tab bar.
    pub tabs: Vec<Tab>,
    pub active: TabId,
}

/// Where a pane is moved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// On the `side` of another pane, in whatever tab that one is.
    Beside { pane: PaneId, side: Side },
    /// Into a tab, beside its focused pane (on its right).
    Tab(TabId),
    /// Into a new tab of a window.
    NewTab(WindowId),
    /// Into a new window.
    NewWindow,
}

/// What a change means for the application.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effects {
    /// Windows whose layout or chrome has to be solved and drawn again, each
    /// once. Never a window that is in `closed_windows`. A change in a tab that
    /// is not the active one of its window still names the window (the tab bar
    /// may show it).
    pub relayout: Vec<WindowId>,
    /// Panes that are gone; their shells have to be closed.
    pub closed_panes: Vec<PaneId>,
    pub closed_windows: Vec<WindowId>,
    /// Set only when the pane that takes the keyboard in a window changed:
    /// the focused pane of the window's **active** tab is another one than
    /// before, also because another tab became active. A change of the focus
    /// inside a tab that is not active is not reported; the application reads
    /// [`Tab::focus`] when the tab is shown. For a change that touches two
    /// windows it names the window the user is taken to.
    pub focus: Option<(WindowId, PaneId)>,
}

/// Why the workspace was not changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelError {
    NoSuchPane,
    NoSuchTab,
    NoSuchWindow,
    /// The identifier given for a new pane is in use.
    DuplicatePane,
    /// Past [`MAX_PANES`].
    TooManyPanes,
    /// A quick jump slot outside 1 to 9.
    InvalidSlot,
    /// No identifiers of a kind are left.
    OutOfIds,
    /// A share of a split outside 1 to 99 percent.
    InvalidShare,
    /// More windows open than a layout file holds.
    TooManyWindowsForLayout {
        open: usize,
    },
    /// The splits of a tab are nested deeper than a layout file holds.
    TooDeepForLayout {
        tab: TabId,
    },
    /// A layout without a window, a tab or a pane where one has to be, or with
    /// an active tab that is not there. A layout that was read has none of
    /// this.
    InvalidLayout,
    Tree(TreeError),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoSuchPane => "no such pane",
            Self::NoSuchTab => "no such tab",
            Self::NoSuchWindow => "no such window",
            Self::DuplicatePane => "the pane is there already",
            Self::TooManyPanes => "too many panes",
            Self::InvalidSlot => "a quick jump slot is 1 to 9",
            Self::OutOfIds => "no identifiers are left",
            Self::InvalidShare => "the share of a split is 1 to 99 percent",
            Self::InvalidLayout => "the layout is not complete",
            Self::TooManyWindowsForLayout { open } => {
                return write!(
                    f,
                    "a layout file holds at most {} windows and {open} are open; close some, or \
                     save one window",
                    layout::MAX_WINDOWS
                );
            }
            Self::TooDeepForLayout { tab } => {
                return write!(
                    f,
                    "a layout file holds splits nested at most {} deep and tab {tab} has more; \
                     close or move some of its panes",
                    layout::MAX_DEPTH
                );
            }
            Self::Tree(error) => return error.fmt(f),
        })
    }
}

impl std::error::Error for ModelError {}

impl From<TreeError> for ModelError {
    fn from(error: TreeError) -> Self {
        Self::Tree(error)
    }
}

/// A tab opened from a layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedTab<'a> {
    pub tab: TabId,
    /// In reading order, each with what the layout says to run there.
    pub panes: BuiltPanes<'a>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedWindow<'a> {
    pub window: WindowId,
    pub tabs: Vec<OpenedTab<'a>>,
}

/// A pane that did not get the quick jump slot of its layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JumpTaken {
    pub slot: u8,
    pub pane: PaneId,
    /// The pane that keeps the slot.
    pub holder: PaneId,
}

impl fmt::Display for JumpTaken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { slot, pane, holder } = self;
        write!(
            f,
            "jump slot {slot} stays with {holder}; {pane} does not get it"
        )
    }
}

/// What opening a layout, or a part of one, did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Opening<'a> {
    /// The windows that got something, in the order of the layout.
    pub windows: Vec<OpenedWindow<'a>>,
    pub warnings: Vec<JumpTaken>,
    /// Of several new windows, `focus` names the last one.
    pub effects: Effects,
}

/// What the model does not know about a pane and a layout says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneFacts {
    pub shell: Option<ShellRef>,
    pub cwd: Option<String>,
    pub run: Option<String>,
}

/// What the model does not know about a window and a layout says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WindowFacts {
    pub size: Option<CellSize>,
    pub maximized: bool,
}

/// Everything that is open. It starts empty. A clone hands out the same
/// identifiers as the original does, so only one of the two may go on.
#[derive(Debug, Clone, Default)]
pub struct Workspace {
    /// Oldest first.
    windows: Vec<Window>,
    /// What is remembered about each pane that is in a tab, and about no
    /// other.
    panes: BTreeMap<PaneId, Pane>,
    window_ids: Ids<WindowId>,
    tab_ids: Ids<TabId>,
    pane_ids: Ids<PaneId>,
}

/// The effects of a change that only shows in one window.
fn redraw(window: WindowId) -> Effects {
    Effects {
        relayout: vec![window],
        ..Effects::default()
    }
}

impl Workspace {
    pub fn new() -> Self {
        Self::default()
    }

    /// An identifier for a pane that is about to be opened, taken before its
    /// shell starts. It is not part of the workspace until it is put there.
    ///
    /// `TooManyPanes` when [`MAX_PANES`] are open already. Identifiers taken
    /// and not yet placed do not count, so placing them can still fail with
    /// that error.
    pub fn new_pane_id(&mut self) -> Result<PaneId, ModelError> {
        if self.panes.len() >= MAX_PANES {
            return Err(ModelError::TooManyPanes);
        }
        loop {
            let pane = self.pane_ids.allocate().ok_or(ModelError::OutOfIds)?;
            // Only an identifier that did not come from here can be in use.
            if !self.panes.contains_key(&pane) {
                return Ok(pane);
            }
        }
    }

    /// A new window with one tab holding `first`.
    pub fn open_window(&mut self, first: PaneId) -> Result<(WindowId, TabId), ModelError> {
        self.room_for(&[first])?;
        let mut window_ids = self.window_ids.clone();
        let mut tab_ids = self.tab_ids.clone();
        let window = window_ids.allocate().ok_or(ModelError::OutOfIds)?;
        let tab = tab_ids.allocate().ok_or(ModelError::OutOfIds)?;
        self.window_ids = window_ids;
        self.tab_ids = tab_ids;
        self.windows.push(Window {
            id: window,
            tabs: vec![Tab::new(tab, first)],
            active: tab,
        });
        self.panes.insert(first, Pane::default());
        Ok((window, tab))
    }

    /// The identifier the next window to be opened gets, so that the window can
    /// be made before the model changes. `None` when they are used up.
    pub fn next_window_id(&self) -> Option<WindowId> {
        self.window_ids.clone().allocate()
    }

    /// A new tab holding `first`, at the end of the tab bar of `window`.
    pub fn open_tab(
        &mut self,
        window: WindowId,
        first: PaneId,
        activate: bool,
    ) -> Result<TabId, ModelError> {
        let at = self.window_position(window)?;
        self.room_for(&[first])?;
        let tab = self.tab_ids.allocate().ok_or(ModelError::OutOfIds)?;
        let window = &mut self.windows[at];
        window.tabs.push(Tab::new(tab, first));
        if activate {
            window.active = tab;
        }
        self.panes.insert(first, Pane::default());
        Ok(tab)
    }

    /// [`Tree::split`] in the tab of `at`. Ends a zoom; `new` gets the focus.
    /// The tab is not activated by this.
    pub fn split(&mut self, at: PaneId, side: Side, new: PaneId) -> Result<Effects, ModelError> {
        self.split_with(at, side, new, HALF, true)
    }

    /// [`split`](Self::split) with `new` getting `percent` of what `at` had,
    /// see [`Tree::split_with`]. Without `focus` the focus of the tab stays
    /// where it is and `new` counts as focused longest ago. A zoom ends either
    /// way. The tab is not activated by this.
    pub fn split_with(
        &mut self,
        at: PaneId,
        side: Side,
        new: PaneId,
        percent: u8,
        focus: bool,
    ) -> Result<Effects, ModelError> {
        if !(1..=99).contains(&percent) {
            return Err(ModelError::InvalidShare);
        }
        let (w, t) = self.position(at)?;
        self.room_for(&[new])?;
        let window = self.windows[w].id;
        let before = self.keyboard(window);
        let tab = &mut self.windows[w].tabs[t];
        tab.tree.split_with(at, side, new, percent)?;
        tab.zoomed = None;
        if focus {
            tab.take_focus(new);
        } else {
            tab.recent.push(new);
        }
        self.panes.insert(new, Pane::default());
        Ok(self.effects(&[window], window, before))
    }

    /// A new tab as `spec` says, at the end of the tab bar of `window`.
    ///
    /// The panes get their names, colours and jump slots; a slot that an open
    /// pane has stays with it, which is a warning. The focus of the tab is the
    /// pane that says so, else the first in reading order.
    ///
    /// Nothing is opened unless all of it can be: `TooManyPanes` past
    /// [`MAX_PANES`], `Tree(TooMany)` past the panes of a tab.
    pub fn open_tab_with<'a>(
        &mut self,
        window: WindowId,
        spec: &'a TabSpec,
        activate: bool,
    ) -> Result<Opening<'a>, ModelError> {
        let at = self.window_position(window)?;
        let before = self.keyboard(window);
        // Built on a copy, which replaces this only when all of it succeeded.
        let mut next = self.clone();
        let mut warnings = Vec::new();
        let (tab, opened) = next.build_tab(spec, &mut warnings)?;
        if activate {
            next.windows[at].active = tab.id;
        }
        next.windows[at].tabs.push(tab);
        *self = next;
        Ok(Opening {
            windows: vec![OpenedWindow {
                window,
                tabs: vec![opened],
            }],
            warnings,
            effects: self.effects(&[window], window, before),
        })
    }

    /// A new window as `spec` says, see [`open_tab_with`](Self::open_tab_with).
    /// Its size and whether it is maximized are for the application.
    pub fn open_window_with<'a>(
        &mut self,
        spec: &'a WindowSpec,
    ) -> Result<Opening<'a>, ModelError> {
        self.open_windows(std::slice::from_ref(spec))
    }

    /// Every window of `layout`, in its order; all of them or none.
    pub fn open_layout<'a>(&mut self, layout: &'a Layout) -> Result<Opening<'a>, ModelError> {
        self.open_windows(&layout.windows)
    }

    /// What is open, or one window of it, as a layout. `windows` and `panes`
    /// tell what the model does not know.
    ///
    /// A zoom is not part of a layout: a tab is described by its whole tree.
    /// `focus` is left out where it is the first pane in reading order.
    /// Weights beyond what a layout file takes are scaled down. With nothing
    /// open the layout has no window, which cannot be written.
    ///
    /// Errors: `NoSuchWindow`; `TooManyWindowsForLayout` and `TooDeepForLayout`
    /// where a layout file cannot hold what is open. What `panes` and
    /// `windows` say is not checked; [`layout::write`] does that.
    pub fn to_layout(
        &self,
        window: Option<WindowId>,
        windows: &dyn Fn(WindowId) -> WindowFacts,
        panes: &dyn Fn(PaneId) -> PaneFacts,
    ) -> Result<Layout, ModelError> {
        let chosen = match window {
            Some(window) => std::slice::from_ref(&self.windows[self.window_position(window)?]),
            None => self.windows.as_slice(),
        };
        if chosen.len() > layout::MAX_WINDOWS {
            return Err(ModelError::TooManyWindowsForLayout { open: chosen.len() });
        }
        let deep = chosen
            .iter()
            .flat_map(|window| &window.tabs)
            .find(|tab| tab.tree.depth() > layout::MAX_DEPTH);
        if let Some(tab) = deep {
            return Err(ModelError::TooDeepForLayout { tab: tab.id });
        }
        let describe_tab = |tab: &Tab| {
            let first = tab.tree.panes().next();
            let root = tab.tree.describe(&mut |id| {
                let known = self.panes.get(&id).cloned().unwrap_or_default();
                let facts = panes(id);
                PaneSpec {
                    name: known.name,
                    color: known.color,
                    jump: known.jump,
                    focus: id == tab.focus && first != Some(id),
                    shell: facts.shell,
                    cwd: facts.cwd,
                    run: facts.run,
                }
            });
            TabSpec {
                name: tab.name.clone(),
                color: tab.color,
                root,
            }
        };
        let windows = chosen
            .iter()
            .map(|window| {
                let facts = windows(window.id);
                let active = window.tabs.iter().position(|tab| tab.id == window.active);
                WindowSpec {
                    size: facts.size,
                    maximized: facts.maximized,
                    active_tab: active.unwrap_or(0),
                    tabs: window.tabs.iter().map(describe_tab).collect(),
                }
            })
            .collect();
        Ok(Layout { windows })
    }

    /// [`Tree::grid`] in the tab of `at`. Ends a zoom; `at` keeps the focus,
    /// and gets it if another pane of the tab had it. The new panes count as
    /// focused longest ago. The tab is not activated by this.
    pub fn grid(
        &mut self,
        at: PaneId,
        columns: u8,
        rows: u8,
        new: &[PaneId],
    ) -> Result<Effects, ModelError> {
        let (w, t) = self.position(at)?;
        if new.iter().any(|pane| self.panes.contains_key(pane)) {
            return Err(ModelError::DuplicatePane);
        }
        let window = self.windows[w].id;
        let before = self.keyboard(window);
        let tab = &self.windows[w].tabs[t];
        let mut tree = tab.tree.clone();
        tree.grid(at, columns, rows, new)?;
        self.room_for(new)?;
        if new.is_empty() && tab.focus == at && tab.zoomed.is_none() {
            return Ok(Effects::default());
        }
        let tab = &mut self.windows[w].tabs[t];
        tab.tree = tree;
        tab.zoomed = None;
        tab.take_focus(at);
        tab.recent.extend_from_slice(new);
        self.panes
            .extend(new.iter().map(|&pane| (pane, Pane::default())));
        Ok(self.effects(&[window], window, before))
    }

    /// Removes a pane. A tab without panes closes, and a window without tabs.
    /// The focus goes to the most recently focused pane of the tab, not to the
    /// neighbour on screen. A zoom ends if its pane is the one closed, or if
    /// one pane is left.
    pub fn close_pane(&mut self, pane: PaneId) -> Result<Effects, ModelError> {
        let (w, t) = self.position(pane)?;
        let window = self.windows[w].id;
        let before = self.keyboard(window);
        self.detach(w, t, pane)?;
        self.panes.remove(&pane);
        let mut effects = self.effects(&[window], window, before);
        effects.closed_panes.push(pane);
        Ok(effects)
    }

    /// Removes a tab and its panes, and the window if it was the last one.
    /// When the active tab goes, the one to its right becomes active, or the
    /// one to its left if it was the last of the bar.
    pub fn close_tab(&mut self, tab: TabId) -> Result<Effects, ModelError> {
        let (w, t) = self.tab_position(tab)?;
        let window = self.windows[w].id;
        let before = self.keyboard(window);
        let removed = self.remove_tab(w, t);
        let mut effects = self.effects(&[window], window, before);
        effects.closed_panes = removed.tree.panes().collect();
        self.forget(&effects.closed_panes);
        Ok(effects)
    }

    /// Removes a window with its tabs and panes.
    pub fn close_window(&mut self, window: WindowId) -> Result<Effects, ModelError> {
        let at = self.window_position(window)?;
        let removed = self.windows.remove(at);
        let closed: Vec<PaneId> = removed
            .tabs
            .iter()
            .flat_map(|tab| tab.tree.panes())
            .collect();
        self.forget(&closed);
        Ok(Effects {
            closed_panes: closed,
            closed_windows: vec![window],
            ..Effects::default()
        })
    }

    /// Takes a pane out of its place and puts it elsewhere; what becomes empty
    /// closes, but the pane itself is not in `closed_panes`. Ends a zoom, in
    /// the tab it goes to and, if it was the zoomed one, in the tab it leaves.
    ///
    /// Where the pane arrives it has the focus, and that tab becomes the active
    /// one of its window. A new tab goes to the end of the bar, without a name
    /// or colour.
    ///
    /// A pane moved beside a sibling that it is next to already, on that very
    /// side, stays where it is: weights and splits are not touched, only the
    /// focus and the active tab go to it and a zoom ends. Being neighbours on
    /// screen only, through a nested split, is not enough; that is a move.
    ///
    /// Nothing happens (empty effects) when the pane is moved beside itself,
    /// into the tab it is in, from a tab of its own into a new tab of the same
    /// window, or from a window of its own into a new window.
    pub fn move_pane(&mut self, pane: PaneId, to: Place) -> Result<Effects, ModelError> {
        let (w, t) = self.position(pane)?;
        let source = &self.windows[w];
        let alone = source.tabs[t].recent.len() == 1;
        match to {
            Place::Beside { pane: target, side } => {
                if target == pane {
                    return Ok(Effects::default());
                }
                if source.tabs[t].tree.is_beside(pane, target, side) {
                    return Ok(self.arrive(w, t, pane));
                }
                self.move_beside(pane, target, side)
            }
            Place::Tab(tab) => {
                let (to_w, to_t) = self.tab_position(tab)?;
                if (to_w, to_t) == (w, t) {
                    return Ok(Effects::default());
                }
                let target = self.windows[to_w].tabs[to_t].focus;
                self.move_beside(pane, target, ARRIVAL)
            }
            Place::NewTab(window) => {
                let to_w = self.window_position(window)?;
                if to_w == w && alone {
                    return Ok(Effects::default());
                }
                self.move_to_new_tab(pane, Some(window))
            }
            Place::NewWindow => {
                if alone && source.tabs.len() == 1 {
                    return Ok(Effects::default());
                }
                self.move_to_new_tab(pane, None)
            }
        }
    }

    /// Whether [`move_pane`](Self::move_pane) of `pane` to `to` leaves every
    /// pane the room it needs, by the rule of [`can_move`](super::can_move).
    ///
    /// `solved` is the layout without zoom of the tab the pane arrives in: that
    /// of the pane it is put beside, or the one named. It may be the tab the
    /// pane is in. It is solved on the area that tab has after the move, which
    /// differs from today's if the move closes a tab and with it the tab bar.
    /// `m` holds in that tab after the move, so its header is that
    /// of a tab with one pane more when the pane comes from another tab. A new
    /// tab holds the pane alone, so for [`Place::NewTab`] and
    /// [`Place::NewWindow`] neither is looked at.
    ///
    /// `true` also where the move changes nothing. `false` for what is not
    /// there, for a `solved` without the destination and for a tab that is
    /// full.
    pub fn can_move(&self, pane: PaneId, to: Place, solved: &Solved, m: &Metrics) -> bool {
        let Some((_, from)) = self.locate(pane) else {
            return false;
        };
        match to {
            Place::Beside { pane: target, side } => {
                target == pane || can_move(solved, pane, target, side, m)
            }
            Place::Tab(tab) => self
                .tab(tab)
                .is_some_and(|to| to.id == from || can_move(solved, pane, to.focus, ARRIVAL, m)),
            Place::NewTab(window) => self.window(window).is_some(),
            Place::NewWindow => true,
        }
    }

    /// Exchanges two panes, also across tabs and windows. Ends a zoom.
    ///
    /// `a` is the pane the user moves: afterwards it has the focus, and its new
    /// tab is the active one of its window. Across tabs, `b` takes over what
    /// `a` had in the tab it leaves, the focus included. Swapping a pane with
    /// itself does nothing.
    pub fn swap(&mut self, a: PaneId, b: PaneId) -> Result<Effects, ModelError> {
        let (wa, ta) = self.position(a)?;
        let (wb, tb) = self.position(b)?;
        if a == b {
            return Ok(Effects::default());
        }
        let source = self.windows[wa].id;
        let destination = self.windows[wb].id;
        let before = self.keyboard(destination);
        if (wa, ta) == (wb, tb) {
            self.windows[wa].tabs[ta].tree.swap(a, b)?;
            self.windows[wa].tabs[ta].zoomed = None;
        } else {
            let mut left = self.windows[wa].tabs[ta].tree.clone();
            let mut right = self.windows[wb].tabs[tb].tree.clone();
            left.replace(a, b)?;
            right.replace(b, a)?;
            let tab = &mut self.windows[wa].tabs[ta];
            tab.tree = left;
            tab.hand_over(a, b);
            let tab = &mut self.windows[wb].tabs[tb];
            tab.tree = right;
            tab.hand_over(b, a);
        }
        let window = &mut self.windows[wb];
        window.tabs[tb].take_focus(a);
        window.active = window.tabs[tb].id;
        Ok(self.effects(&[source, destination], destination, before))
    }

    /// Moves a tab to position `index` of the tab bar of `to`; an index past the
    /// end means the end.
    ///
    /// Within its window only the order changes: the same tab stays active. In
    /// another window the tab becomes the active one, and in the window it
    /// leaves the neighbour takes over as in [`close_tab`](Self::close_tab).
    pub fn move_tab(
        &mut self,
        tab: TabId,
        to: WindowId,
        index: usize,
    ) -> Result<Effects, ModelError> {
        let (w, t) = self.tab_position(tab)?;
        let to_w = self.window_position(to)?;
        let source = self.windows[w].id;
        if w == to_w {
            let tabs = &mut self.windows[w].tabs;
            let index = index.min(tabs.len() - 1);
            if index == t {
                return Ok(Effects::default());
            }
            let moved = tabs.remove(t);
            tabs.insert(index, moved);
            return Ok(redraw(source));
        }
        let before = self.keyboard(to);
        let moved = self.remove_tab(w, t);
        // The window left may have closed and shifted the others.
        let to_w = self.window_position(to)?;
        let window = &mut self.windows[to_w];
        let index = index.min(window.tabs.len());
        window.tabs.insert(index, moved);
        window.active = tab;
        Ok(self.effects(&[source, to], to, before))
    }

    /// Focuses a pane and activates its tab. Ends a zoom on another pane.
    pub fn focus(&mut self, pane: PaneId) -> Result<Effects, ModelError> {
        let (w, t) = self.position(pane)?;
        let window = self.windows[w].id;
        let before = self.keyboard(window);
        let target = &mut self.windows[w];
        let tab = &mut target.tabs[t];
        if target.active == tab.id && tab.focus == pane {
            return Ok(Effects::default());
        }
        tab.take_focus(pane);
        target.active = tab.id;
        Ok(self.effects(&[window], window, before))
    }

    /// Makes `tab` the active one of its window.
    pub fn activate(&mut self, tab: TabId) -> Result<Effects, ModelError> {
        let (w, _) = self.tab_position(tab)?;
        let window = self.windows[w].id;
        if self.windows[w].active == tab {
            return Ok(Effects::default());
        }
        let before = self.keyboard(window);
        self.windows[w].active = tab;
        Ok(self.effects(&[window], window, before))
    }

    /// Zooms `pane`, or ends the zoom if it is zoomed already. Zooming focuses
    /// the pane but does not activate its tab. The only pane of a tab fills it
    /// anyway and is not zoomed.
    pub fn toggle_zoom(&mut self, pane: PaneId) -> Result<Effects, ModelError> {
        let (w, t) = self.position(pane)?;
        let window = self.windows[w].id;
        let before = self.keyboard(window);
        let tab = &mut self.windows[w].tabs[t];
        if tab.zoomed == Some(pane) {
            tab.zoomed = None;
        } else if tab.recent.len() > 1 {
            tab.take_focus(pane);
            tab.zoomed = Some(pane);
        } else {
            return Ok(Effects::default());
        }
        Ok(self.effects(&[window], window, before))
    }

    /// Turns typing into all panes of `tab` on or off. A tab of one pane has
    /// nothing to turn on. It turns off by itself when one pane is left.
    pub fn toggle_broadcast(&mut self, tab: TabId) -> Result<Effects, ModelError> {
        let (w, t) = self.tab_position(tab)?;
        let window = self.windows[w].id;
        let tab = &mut self.windows[w].tabs[t];
        if !tab.broadcast && tab.recent.len() < 2 {
            return Ok(Effects::default());
        }
        tab.broadcast = !tab.broadcast;
        Ok(redraw(window))
    }

    /// [`Tree::equalize`] of a tab. Ends a zoom, so that what changes can be
    /// seen.
    pub fn equalize(&mut self, tab: TabId) -> Result<Effects, ModelError> {
        let (w, t) = self.tab_position(tab)?;
        let window = self.windows[w].id;
        let tab = &mut self.windows[w].tabs[t];
        let before = tab.tree.clone();
        tab.tree.equalize();
        let unzoomed = tab.zoomed.take().is_some();
        Ok(if unzoomed || tab.tree != before {
            redraw(window)
        } else {
            Effects::default()
        })
    }

    /// [`Tree::set_sizes`] of a tab, for a dragged or nudged divider. Ends a
    /// zoom, also when the sizes are those the tree has.
    pub fn set_sizes(
        &mut self,
        tab: TabId,
        split: SplitId,
        sizes: &[u32],
    ) -> Result<Effects, ModelError> {
        let (w, t) = self.tab_position(tab)?;
        let window = self.windows[w].id;
        let tab = &mut self.windows[w].tabs[t];
        let before = tab.tree.clone();
        tab.tree.set_sizes(split, sizes)?;
        let unzoomed = tab.zoomed.take().is_some();
        Ok(if unzoomed || tab.tree != before {
            redraw(window)
        } else {
            Effects::default()
        })
    }

    /// The window and tab a pane is in.
    pub fn locate(&self, pane: PaneId) -> Option<(WindowId, TabId)> {
        let (w, t) = self.position(pane).ok()?;
        Some((self.windows[w].id, self.windows[w].tabs[t].id))
    }

    /// The pane that has the quick jump slot.
    pub fn by_jump(&self, slot: u8) -> Option<PaneId> {
        self.panes
            .iter()
            .find(|(_, pane)| pane.jump == Some(slot))
            .map(|(&id, _)| id)
    }

    /// The windows, oldest first.
    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    pub fn window(&self, window: WindowId) -> Option<&Window> {
        self.windows.iter().find(|own| own.id == window)
    }

    pub fn tab(&self, tab: TabId) -> Option<&Tab> {
        let (w, t) = self.tab_position(tab).ok()?;
        Some(&self.windows[w].tabs[t])
    }

    /// The panes of the whole process, at most [`MAX_PANES`].
    pub fn pane_count(&self) -> usize {
        self.panes.len()
    }

    /// What is remembered about a pane of the workspace.
    pub fn pane(&self, pane: PaneId) -> Option<&Pane> {
        self.panes.get(&pane)
    }

    /// The effects name the window: a header may appear or go with the name.
    pub fn set_pane_name(
        &mut self,
        pane: PaneId,
        name: Option<String>,
    ) -> Result<Effects, ModelError> {
        self.change_pane(pane, |entry| {
            let changed = entry.name != name;
            entry.name = name;
            changed
        })
    }

    pub fn set_pane_color(
        &mut self,
        pane: PaneId,
        color: Option<Tint>,
    ) -> Result<Effects, ModelError> {
        self.change_pane(pane, |entry| {
            let changed = entry.color != color;
            entry.color = color;
            changed
        })
    }

    /// Gives the pane a quick jump slot, taking it from the pane that had it,
    /// or takes the pane's slot away. The effects name the windows of both
    /// panes.
    pub fn set_jump(&mut self, pane: PaneId, slot: Option<u8>) -> Result<Effects, ModelError> {
        if slot.is_some_and(|slot| !(1..=9).contains(&slot)) {
            return Err(ModelError::InvalidSlot);
        }
        let (window, _) = self.locate(pane).ok_or(ModelError::NoSuchPane)?;
        if self.pane(pane).is_some_and(|entry| entry.jump == slot) {
            return Ok(Effects::default());
        }
        let mut effects = redraw(window);
        if let Some(holder) = slot.and_then(|slot| self.by_jump(slot)) {
            if let Some(entry) = self.panes.get_mut(&holder) {
                entry.jump = None;
            }
            if let Some((other, _)) = self.locate(holder)
                && other != window
            {
                effects.relayout.push(other);
            }
        }
        if let Some(entry) = self.panes.get_mut(&pane) {
            entry.jump = slot;
        }
        Ok(effects)
    }

    pub fn set_tab_name(
        &mut self,
        tab: TabId,
        name: Option<String>,
    ) -> Result<Effects, ModelError> {
        let (w, t) = self.tab_position(tab)?;
        let window = self.windows[w].id;
        let tab = &mut self.windows[w].tabs[t];
        if tab.name == name {
            return Ok(Effects::default());
        }
        tab.name = name;
        Ok(redraw(window))
    }

    pub fn set_tab_color(
        &mut self,
        tab: TabId,
        color: Option<Tint>,
    ) -> Result<Effects, ModelError> {
        let (w, t) = self.tab_position(tab)?;
        let window = self.windows[w].id;
        let tab = &mut self.windows[w].tabs[t];
        if tab.color == color {
            return Ok(Effects::default());
        }
        tab.color = color;
        Ok(redraw(window))
    }

    fn open_windows<'a>(&mut self, specs: &'a [WindowSpec]) -> Result<Opening<'a>, ModelError> {
        if specs.is_empty() {
            return Err(ModelError::InvalidLayout);
        }
        // Built on a copy, which replaces this only when all of it succeeded.
        let mut next = self.clone();
        let mut opening = Opening::default();
        for spec in specs {
            let id = next.window_ids.allocate().ok_or(ModelError::OutOfIds)?;
            let mut tabs = Vec::new();
            let mut opened = Vec::new();
            for tab in &spec.tabs {
                let (tab, panes) = next.build_tab(tab, &mut opening.warnings)?;
                tabs.push(tab);
                opened.push(panes);
            }
            let shown = tabs.get(spec.active_tab).ok_or(ModelError::InvalidLayout)?;
            let (active, focus) = (shown.id, shown.focus);
            next.windows.push(Window { id, tabs, active });
            opening.windows.push(OpenedWindow {
                window: id,
                tabs: opened,
            });
            opening.effects.relayout.push(id);
            opening.effects.focus = Some((id, focus));
        }
        *self = next;
        Ok(opening)
    }

    /// The tab of `spec`, not yet in a window; what is remembered about its
    /// panes is stored here already. A failure leaves this half done, so it is
    /// only called on a copy.
    fn build_tab<'a>(
        &mut self,
        spec: &'a TabSpec,
        warnings: &mut Vec<JumpTaken>,
    ) -> Result<(Tab, OpenedTab<'a>), ModelError> {
        let (ids, open) = (&mut self.pane_ids, &self.panes);
        let mut next_id =
            || std::iter::from_fn(|| ids.allocate()).find(|pane| !open.contains_key(pane));
        let (tree, panes) = Tree::build(&spec.root, &mut next_id).map_err(|error| match error {
            TreeError::TooSmall => ModelError::InvalidLayout,
            other => other.into(),
        })?;
        if self.panes.len() + panes.len() > MAX_PANES {
            return Err(ModelError::TooManyPanes);
        }
        let id = self.tab_ids.allocate().ok_or(ModelError::OutOfIds)?;
        let focus = panes
            .iter()
            .find(|(_, pane)| pane.focus)
            .or_else(|| panes.first())
            .map(|&(pane, _)| pane)
            .ok_or(ModelError::InvalidLayout)?;
        for &(pane, spec) in &panes {
            let mut jump = spec.jump;
            if let Some(slot) = jump {
                if !(1..=9).contains(&slot) {
                    return Err(ModelError::InvalidSlot);
                }
                if let Some(holder) = self.by_jump(slot) {
                    warnings.push(JumpTaken { slot, pane, holder });
                    jump = None;
                }
            }
            let entry = Pane {
                name: spec.name.clone(),
                color: spec.color,
                jump,
            };
            self.panes.insert(pane, entry);
        }
        let others = panes.iter().map(|&(pane, _)| pane);
        let recent = std::iter::once(focus)
            .chain(others.filter(|&pane| pane != focus))
            .collect();
        let tab = Tab {
            id,
            name: spec.name.clone(),
            color: spec.color,
            tree,
            focus,
            zoomed: None,
            broadcast: false,
            recent,
        };
        Ok((tab, OpenedTab { tab: id, panes }))
    }

    /// The indices of the window and tab of a pane.
    fn position(&self, pane: PaneId) -> Result<(usize, usize), ModelError> {
        self.windows
            .iter()
            .enumerate()
            .find_map(|(w, window)| {
                let t = window
                    .tabs
                    .iter()
                    .position(|tab| tab.recent.contains(&pane))?;
                Some((w, t))
            })
            .ok_or(ModelError::NoSuchPane)
    }

    /// The indices of a tab and of its window.
    fn tab_position(&self, tab: TabId) -> Result<(usize, usize), ModelError> {
        self.windows
            .iter()
            .enumerate()
            .find_map(|(w, window)| {
                let t = window.tabs.iter().position(|own| own.id == tab)?;
                Some((w, t))
            })
            .ok_or(ModelError::NoSuchTab)
    }

    fn window_position(&self, window: WindowId) -> Result<usize, ModelError> {
        self.windows
            .iter()
            .position(|own| own.id == window)
            .ok_or(ModelError::NoSuchWindow)
    }

    /// The pane that takes the keyboard in a window.
    fn keyboard(&self, window: WindowId) -> Option<PaneId> {
        let window = self.window(window)?;
        let active = window.tabs.iter().find(|tab| tab.id == window.active)?;
        Some(active.focus)
    }

    /// Whether panes with these identifiers can be added.
    fn room_for(&self, new: &[PaneId]) -> Result<(), ModelError> {
        if new.iter().any(|pane| self.panes.contains_key(pane)) {
            return Err(ModelError::DuplicatePane);
        }
        if self.panes.len() + new.len() > MAX_PANES {
            return Err(ModelError::TooManyPanes);
        }
        Ok(())
    }

    /// The effects of a change to the `touched` windows, with the user now at
    /// `destination`, where `before` had the keyboard.
    fn effects(
        &self,
        touched: &[WindowId],
        destination: WindowId,
        before: Option<PaneId>,
    ) -> Effects {
        let mut effects = Effects::default();
        for &window in touched {
            let list = if self.window(window).is_some() {
                &mut effects.relayout
            } else {
                &mut effects.closed_windows
            };
            if !list.contains(&window) {
                list.push(window);
            }
        }
        effects.focus = self
            .keyboard(destination)
            .filter(|&now| Some(now) != before)
            .map(|now| (destination, now));
        effects
    }

    /// Takes a tab out of its window; a window left without tabs goes.
    fn remove_tab(&mut self, w: usize, t: usize) -> Tab {
        let window = &mut self.windows[w];
        let removed = window.tabs.remove(t);
        // The neighbour on the right has moved into the place; else the left one.
        let neighbour = window.tabs.get(t).or_else(|| window.tabs.last());
        match neighbour.map(|tab| tab.id) {
            Some(neighbour) => {
                if window.active == removed.id {
                    window.active = neighbour;
                }
            }
            None => {
                self.windows.remove(w);
            }
        }
        removed
    }

    /// Takes a pane out of its tab, which goes if that was its only pane. What
    /// is remembered about the pane stays.
    fn detach(&mut self, w: usize, t: usize, pane: PaneId) -> Result<(), ModelError> {
        let tab = &mut self.windows[w].tabs[t];
        if !tab.tree.remove(pane)? {
            self.remove_tab(w, t);
            return Ok(());
        }
        tab.recent.retain(|&own| own != pane);
        if let Some(&latest) = tab.recent.first() {
            tab.focus = latest;
        }
        if tab.zoomed == Some(pane) || tab.recent.len() == 1 {
            tab.zoomed = None;
        }
        if tab.recent.len() == 1 {
            tab.broadcast = false;
        }
        Ok(())
    }

    fn forget(&mut self, panes: &[PaneId]) {
        for pane in panes {
            self.panes.remove(pane);
        }
    }

    /// [`Self::move_pane`] of a pane that is in its place already: it gets the
    /// focus, its tab becomes active and a zoom ends.
    fn arrive(&mut self, w: usize, t: usize, pane: PaneId) -> Effects {
        let window = self.windows[w].id;
        let before = self.keyboard(window);
        let target = &mut self.windows[w];
        let tab = &mut target.tabs[t];
        if target.active == tab.id && tab.focus == pane && tab.zoomed.is_none() {
            return Effects::default();
        }
        tab.zoomed = None;
        tab.take_focus(pane);
        target.active = tab.id;
        self.effects(&[window], window, before)
    }

    /// [`Self::move_pane`] beside `target`, which is another pane.
    fn move_beside(
        &mut self,
        pane: PaneId,
        target: PaneId,
        side: Side,
    ) -> Result<Effects, ModelError> {
        let (w, t) = self.position(pane)?;
        let (to_w, to_t) = self.position(target)?;
        let source = self.windows[w].id;
        let destination = self.windows[to_w].id;
        let before = self.keyboard(destination);
        let arrival = self.windows[to_w].tabs[to_t].id;
        let same_tab = (w, t) == (to_w, to_t);
        // Built aside first, so that a full tab refuses with nothing changed.
        let mut tree = self.windows[to_w].tabs[to_t].tree.clone();
        if same_tab {
            tree.remove(pane)?;
        }
        tree.split(target, side, pane)?;
        if !same_tab {
            self.detach(w, t, pane)?;
        }
        // Detaching may have shifted the tabs and windows.
        let (to_w, to_t) = self.tab_position(arrival)?;
        let window = &mut self.windows[to_w];
        let tab = &mut window.tabs[to_t];
        tab.tree = tree;
        tab.zoomed = None;
        tab.take_focus(pane);
        window.active = arrival;
        Ok(self.effects(&[source, destination], destination, before))
    }

    /// [`Self::move_pane`] into a new tab of `window`, or of a new window. The
    /// caller has made sure that `window` survives the pane leaving its place.
    fn move_to_new_tab(
        &mut self,
        pane: PaneId,
        window: Option<WindowId>,
    ) -> Result<Effects, ModelError> {
        let (w, t) = self.position(pane)?;
        let source = self.windows[w].id;
        let before = window.and_then(|window| self.keyboard(window));
        let mut tab_ids = self.tab_ids.clone();
        let mut window_ids = self.window_ids.clone();
        let tab = tab_ids.allocate().ok_or(ModelError::OutOfIds)?;
        let destination = match window {
            Some(window) => window,
            None => window_ids.allocate().ok_or(ModelError::OutOfIds)?,
        };
        self.detach(w, t, pane)?;
        self.tab_ids = tab_ids;
        self.window_ids = window_ids;
        if window.is_some() {
            let at = self.window_position(destination)?;
            let target = &mut self.windows[at];
            target.tabs.push(Tab::new(tab, pane));
            target.active = tab;
        } else {
            self.windows.push(Window {
                id: destination,
                tabs: vec![Tab::new(tab, pane)],
                active: tab,
            });
        }
        Ok(self.effects(&[source, destination], destination, before))
    }

    /// Changes what is remembered about a pane; `change` says whether it did.
    fn change_pane(
        &mut self,
        pane: PaneId,
        change: impl FnOnce(&mut Pane) -> bool,
    ) -> Result<Effects, ModelError> {
        let (window, _) = self.locate(pane).ok_or(ModelError::NoSuchPane)?;
        let entry = self.panes.get_mut(&pane).ok_or(ModelError::NoSuchPane)?;
        Ok(if change(entry) {
            redraw(window)
        } else {
            Effects::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tree::{Rng, assert_normal_form};
    use super::super::{Axis, MAX_PANES_PER_TAB, Node, Rect, solve};
    use super::*;
    use crate::settings::Settings;

    const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Up, Side::Down];

    fn unused_pane() -> PaneId {
        PaneId::new(1_000_000).expect("not zero")
    }

    fn unused_tab() -> TabId {
        TabId::new(1_000_000).expect("not zero")
    }

    fn unused_window() -> WindowId {
        WindowId::new(1_000_000).expect("not zero")
    }

    fn id(ws: &mut Workspace) -> PaneId {
        ws.new_pane_id().expect("room")
    }

    fn window(ws: &mut Workspace) -> (WindowId, TabId, PaneId) {
        let pane = id(ws);
        let (window, tab) = ws.open_window(pane).expect("opens");
        (window, tab, pane)
    }

    fn tab(ws: &mut Workspace, window: WindowId) -> (TabId, PaneId) {
        let pane = id(ws);
        let tab = ws.open_tab(window, pane, true).expect("opens");
        (tab, pane)
    }

    fn split(ws: &mut Workspace, at: PaneId, side: Side) -> PaneId {
        let pane = id(ws);
        ws.split(at, side, pane).expect("splits");
        pane
    }

    fn order(ws: &Workspace, tab: TabId) -> Vec<PaneId> {
        ws.tab(tab).expect("there").tree.panes().collect()
    }

    fn state(ws: &Workspace, tab: TabId) -> &Tab {
        ws.tab(tab).expect("there")
    }

    fn tabs(ws: &Workspace, window: WindowId) -> Vec<TabId> {
        let window = ws.window(window).expect("there");
        window.tabs.iter().map(|tab| tab.id).collect()
    }

    fn active(ws: &Workspace, window: WindowId) -> TabId {
        ws.window(window).expect("there").active
    }

    /// Everything a failed operation must not touch.
    fn snapshot(ws: &Workspace) -> (Vec<Window>, BTreeMap<PaneId, Pane>, String) {
        let ids = format!("{:?}{:?}{:?}", ws.window_ids, ws.tab_ids, ws.pane_ids);
        (ws.windows.clone(), ws.panes.clone(), ids)
    }

    fn refused<T: fmt::Debug>(
        ws: &mut Workspace,
        error: ModelError,
        operation: impl FnOnce(&mut Workspace) -> Result<T, ModelError>,
    ) {
        let before = snapshot(ws);
        assert_eq!(operation(ws).expect_err("has to fail"), error);
        assert_eq!(snapshot(ws), before);
    }

    /// The invariants of the module, and those of every tree.
    fn check(ws: &Workspace) {
        let mut windows: Vec<WindowId> = ws.windows.iter().map(|w| w.id).collect();
        assert!(windows.is_sorted(), "oldest first: {windows:?}");
        windows.dedup();
        assert_eq!(windows.len(), ws.windows.len());

        let mut tab_ids = Vec::new();
        let mut panes = Vec::new();
        for window in &ws.windows {
            assert!(!window.tabs.is_empty(), "{window:?}");
            assert!(window.tabs.iter().any(|tab| tab.id == window.active));
            for tab in &window.tabs {
                tab_ids.push(tab.id);
                assert_normal_form(&tab.tree);
                let mut own: Vec<PaneId> = tab.tree.panes().collect();
                // `locate` searches `recent`, compared with the tree below;
                // asking for every pane of every state would take too long.
                for &pane in [own.first(), own.last()].into_iter().flatten() {
                    assert_eq!(ws.locate(pane), Some((window.id, tab.id)));
                }
                panes.extend_from_slice(&own);
                assert_eq!(tab.recent.first(), Some(&tab.focus), "{tab:?}");
                if let Some(zoomed) = tab.zoomed {
                    assert_eq!(zoomed, tab.focus, "{tab:?}");
                    assert!(own.len() > 1, "{tab:?}");
                }
                assert!(!tab.broadcast || own.len() > 1, "{tab:?}");
                let mut recent = tab.recent.clone();
                recent.sort_unstable();
                own.sort_unstable();
                assert_eq!(recent, own, "{tab:?}");
            }
        }
        let total = tab_ids.len();
        tab_ids.sort_unstable();
        tab_ids.dedup();
        assert_eq!(tab_ids.len(), total, "a tab identifier twice");
        panes.sort_unstable();
        // The keys are sorted and distinct: each pane is in one tab.
        assert_eq!(panes, ws.panes.keys().copied().collect::<Vec<_>>());
        assert!(panes.len() <= MAX_PANES);
        let mut holders = [None; 10];
        for (&id, pane) in &ws.panes {
            if let Some(slot) = pane.jump {
                assert!((1..=9).contains(&slot), "{id}: slot {slot}");
                let other = holders[usize::from(slot)].replace(id);
                assert_eq!(other, None, "slot {slot} twice: {id}");
            }
        }
        for slot in 1..=9 {
            assert_eq!(ws.by_jump(slot), holders[usize::from(slot)]);
        }
        assert_eq!(ws.locate(unused_pane()), None);
    }

    /// That `effects` says what happened since `before`.
    fn check_effects(
        ws: &Workspace,
        before: &(Vec<Window>, BTreeMap<PaneId, Pane>, String),
        keyboards: &[(WindowId, Option<PaneId>)],
        effects: &Effects,
    ) {
        let (old_windows, old_panes, _) = before;
        let gone: Vec<PaneId> = old_panes
            .keys()
            .filter(|pane| !ws.panes.contains_key(pane))
            .copied()
            .collect();
        let mut closed = effects.closed_panes.clone();
        closed.sort_unstable();
        assert_eq!(closed, gone, "{effects:?}");

        let gone: Vec<WindowId> = old_windows
            .iter()
            .map(|window| window.id)
            .filter(|&window| ws.window(window).is_none())
            .collect();
        assert_eq!(effects.closed_windows, gone, "{effects:?}");

        let mut named = effects.relayout.clone();
        named.sort_unstable();
        named.dedup();
        assert_eq!(named.len(), effects.relayout.len(), "{effects:?}");
        let changed: Vec<WindowId> = ws
            .windows
            .iter()
            .filter(|window| {
                let same_window = old_windows.iter().any(|old| old == *window);
                let same_panes = window
                    .tabs
                    .iter()
                    .flat_map(|tab| tab.tree.panes())
                    .all(|pane| ws.panes.get(&pane) == old_panes.get(&pane));
                !same_window || !same_panes
            })
            .map(|window| window.id)
            .collect();
        assert_eq!(named, changed, "{effects:?}");

        let old_keyboard = |window| {
            keyboards
                .iter()
                .find(|(own, _)| *own == window)
                .and_then(|(_, pane)| *pane)
        };
        match effects.focus {
            Some((window, pane)) => {
                assert_eq!(ws.keyboard(window), Some(pane), "{effects:?}");
                assert_ne!(old_keyboard(window), Some(pane), "{effects:?}");
            }
            None => {
                for window in &ws.windows {
                    assert_eq!(ws.keyboard(window.id), old_keyboard(window.id));
                }
            }
        }
    }

    /// Runs an operation that has to succeed and checks all that follows.
    fn applied(
        ws: &mut Workspace,
        operation: impl FnOnce(&mut Workspace) -> Result<Effects, ModelError>,
    ) -> Effects {
        let before = snapshot(ws);
        let keyboards: Vec<_> = ws
            .windows
            .iter()
            .map(|w| (w.id, ws.keyboard(w.id)))
            .collect();
        let effects = operation(ws).expect("succeeds");
        check(ws);
        check_effects(ws, &before, &keyboards, &effects);
        effects
    }

    /// Effects of a change seen in `relayout`, moving the keyboard or not.
    fn seen(relayout: &[WindowId], focus: Option<(WindowId, PaneId)>) -> Effects {
        Effects {
            relayout: relayout.to_vec(),
            focus,
            ..Effects::default()
        }
    }

    #[test]
    fn opening_windows_and_tabs() {
        let mut ws = Workspace::new();
        assert!(ws.windows().is_empty());
        let (w1, t1, p1) = window(&mut ws);
        let (w2, _, _) = window(&mut ws);
        let p3 = id(&mut ws);
        let t3 = ws.open_tab(w1, p3, false).expect("opens");
        check(&ws);
        assert_eq!(
            ws.windows().iter().map(|w| w.id).collect::<Vec<_>>(),
            [w1, w2]
        );
        assert_eq!(tabs(&ws, w1), [t1, t3]);
        assert_eq!(active(&ws, w1), t1);
        assert_eq!(ws.locate(p1), Some((w1, t1)));
        assert_eq!(ws.pane(p1), Some(&Pane::default()));
        let p4 = id(&mut ws);
        let t4 = ws.open_tab(w1, p4, true).expect("opens");
        assert_eq!(active(&ws, w1), t4);
        assert_eq!(tabs(&ws, w1), [t1, t3, t4]);

        refused(&mut ws, ModelError::DuplicatePane, |ws| ws.open_window(p1));
        refused(&mut ws, ModelError::DuplicatePane, |ws| {
            ws.open_tab(w1, p3, true)
        });
        refused(&mut ws, ModelError::NoSuchWindow, |ws| {
            ws.open_tab(unused_window(), unused_pane(), true)
        });
    }

    #[test]
    fn identifiers_that_are_never_placed_do_no_harm() {
        let mut ws = Workspace::new();
        let unused = id(&mut ws);
        let (w, _, p) = window(&mut ws);
        assert_ne!(p, unused);
        assert_eq!(ws.locate(unused), None);
        assert_eq!(ws.pane(unused), None);
        refused(&mut ws, ModelError::NoSuchPane, |ws| ws.close_pane(unused));
        // One that did not come from the workspace is not handed out again.
        let next = PaneId::new(p.get() + 1).expect("not zero");
        ws.open_tab(w, next, false).expect("not in use");
        assert_ne!(id(&mut ws), next);
    }

    #[test]
    fn identifiers_run_out_with_an_error_and_nothing_changed() {
        let mut ws = Workspace::new();
        let (w, _, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        ws.tab_ids = Ids::starting_after(u32::MAX);
        let new = id(&mut ws);
        refused(&mut ws, ModelError::OutOfIds, |ws| ws.open_window(new));
        refused(&mut ws, ModelError::OutOfIds, |ws| {
            ws.open_tab(w, new, true)
        });
        for place in [Place::NewTab(w), Place::NewWindow] {
            refused(&mut ws, ModelError::OutOfIds, |ws| ws.move_pane(p2, place));
        }
        ws.tab_ids = Ids::new();
        ws.window_ids = Ids::starting_after(u32::MAX);
        refused(&mut ws, ModelError::OutOfIds, |ws| ws.open_window(new));
        refused(&mut ws, ModelError::OutOfIds, |ws| {
            ws.move_pane(p2, Place::NewWindow)
        });
        ws.pane_ids = Ids::starting_after(u32::MAX);
        refused(&mut ws, ModelError::OutOfIds, Workspace::new_pane_id);
    }

    #[test]
    fn splitting_focuses_the_new_pane_and_ends_the_zoom() {
        let mut ws = Workspace::new();
        let (w, t, p1) = window(&mut ws);
        let p2 = id(&mut ws);
        let effects = applied(&mut ws, |ws| ws.split(p1, Side::Right, p2));
        assert_eq!(effects, seen(&[w], Some((w, p2))));
        applied(&mut ws, |ws| ws.toggle_zoom(p2));
        let p3 = id(&mut ws);
        applied(&mut ws, |ws| ws.split(p1, Side::Down, p3));
        assert_eq!(state(&ws, t).zoomed, None);
        assert_eq!(state(&ws, t).focus, p3);
        assert_eq!(state(&ws, t).recent(), [p3, p2, p1]);
        assert_eq!(order(&ws, t), [p1, p3, p2]);

        refused(&mut ws, ModelError::NoSuchPane, |ws| {
            ws.split(unused_pane(), Side::Up, unused_pane())
        });
        refused(&mut ws, ModelError::DuplicatePane, |ws| {
            ws.split(p1, Side::Up, p2)
        });

        // In a tab that is not active nothing takes the keyboard.
        tab(&mut ws, w);
        let p5 = id(&mut ws);
        let effects = applied(&mut ws, |ws| ws.split(p1, Side::Up, p5));
        assert_eq!(effects, seen(&[w], None));
        assert_eq!(state(&ws, t).focus, p5);
        assert_ne!(active(&ws, w), t);
    }

    #[test]
    fn a_grid_keeps_the_focus_on_its_first_cell() {
        let mut ws = Workspace::new();
        let (w, t, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let new: Vec<PaneId> = (0..3).map(|_| id(&mut ws)).collect();
        let effects = applied(&mut ws, |ws| ws.grid(p2, 2, 2, &new));
        assert_eq!(effects, seen(&[w], None));
        assert_eq!(order(&ws, t), [p1, p2, new[0], new[1], new[2]]);
        assert_eq!(state(&ws, t).recent(), [p2, p1, new[0], new[1], new[2]]);
        // Gridding a pane without the focus moves it there.
        let more = [id(&mut ws)];
        let effects = applied(&mut ws, |ws| ws.grid(p1, 2, 1, &more));
        assert_eq!(effects, seen(&[w], Some((w, p1))));
        applied(&mut ws, |ws| ws.toggle_zoom(p1));
        applied(&mut ws, |ws| ws.grid(p1, 1, 1, &[]));
        assert_eq!(state(&ws, t).zoomed, None);
        assert_eq!(
            applied(&mut ws, |ws| ws.grid(p1, 1, 1, &[])),
            Effects::default()
        );

        let free = [id(&mut ws), id(&mut ws), id(&mut ws)];
        refused(&mut ws, ModelError::NoSuchPane, |ws| {
            ws.grid(unused_pane(), 2, 2, &free)
        });
        refused(&mut ws, ModelError::DuplicatePane, |ws| {
            ws.grid(p1, 2, 2, &[free[0], p2, free[1]])
        });
        refused(&mut ws, ModelError::Tree(TreeError::Duplicate), |ws| {
            ws.grid(p1, 2, 2, &[free[0], free[1], free[0]])
        });
        refused(&mut ws, ModelError::Tree(TreeError::TooSmall), |ws| {
            ws.grid(p1, 3, 2, &free)
        });
        refused(&mut ws, ModelError::Tree(TreeError::TooMany), |ws| {
            ws.grid(p1, 9, 1, &free)
        });
    }

    #[test]
    fn closing_a_pane_focuses_the_one_used_before() {
        let mut ws = Workspace::new();
        let (w, t, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let p3 = split(&mut ws, p2, Side::Right);
        applied(&mut ws, |ws| ws.focus(p1));
        // p3 was used before p2, though p2 is the neighbour of p1.
        let effects = applied(&mut ws, |ws| ws.close_pane(p1));
        assert_eq!(state(&ws, t).focus, p3);
        assert_eq!(effects.closed_panes, [p1]);
        assert_eq!(effects.focus, Some((w, p3)));
        assert_eq!(effects.relayout, [w]);
        // Closing another pane than the focused one leaves the keyboard.
        let effects = applied(&mut ws, |ws| ws.close_pane(p2));
        assert_eq!(effects.focus, None);
        assert_eq!(ws.pane(p2), None);
        refused(&mut ws, ModelError::NoSuchPane, |ws| ws.close_pane(p2));
    }

    #[test]
    fn closing_and_the_zoom() {
        let mut ws = Workspace::new();
        let (_, t, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let p3 = split(&mut ws, p2, Side::Right);
        applied(&mut ws, |ws| ws.toggle_zoom(p2));
        // A hidden pane that goes leaves the zoom.
        applied(&mut ws, |ws| ws.close_pane(p1));
        assert_eq!(state(&ws, t).zoomed, Some(p2));
        // The zoomed pane takes the zoom with it.
        let p4 = split(&mut ws, p3, Side::Down);
        applied(&mut ws, |ws| ws.toggle_zoom(p4));
        applied(&mut ws, |ws| ws.close_pane(p4));
        assert_eq!(state(&ws, t).zoomed, None);
        // One pane left is not zoomed.
        applied(&mut ws, |ws| ws.toggle_zoom(p2));
        applied(&mut ws, |ws| ws.close_pane(p3));
        assert_eq!(state(&ws, t).zoomed, None);
    }

    #[test]
    fn closing_the_last_pane_closes_the_tab_and_then_the_window() {
        let mut ws = Workspace::new();
        let (w1, t1, p1) = window(&mut ws);
        let (t2, p2) = tab(&mut ws, w1);
        let (w2, _, p3) = window(&mut ws);
        let effects = applied(&mut ws, |ws| ws.close_pane(p2));
        assert_eq!(tabs(&ws, w1), [t1]);
        assert_eq!(effects.focus, Some((w1, p1)));
        assert_eq!(ws.tab(t2), None);
        let effects = applied(&mut ws, |ws| ws.close_pane(p1));
        assert_eq!(
            effects,
            Effects {
                closed_panes: vec![p1],
                closed_windows: vec![w1],
                ..Effects::default()
            }
        );
        assert_eq!(ws.window(w1), None);
        applied(&mut ws, |ws| ws.close_pane(p3));
        assert_eq!(ws.window(w2), None);
        assert!(ws.windows().is_empty());
    }

    #[test]
    fn closing_the_active_tab_activates_the_right_neighbour_or_the_left() {
        let mut ws = Workspace::new();
        let (w, t1, p1) = window(&mut ws);
        let (t2, _) = tab(&mut ws, w);
        let (t3, p3) = tab(&mut ws, w);
        let (t4, _) = tab(&mut ws, w);
        applied(&mut ws, |ws| ws.activate(t2));
        let effects = applied(&mut ws, |ws| ws.close_tab(t2));
        assert_eq!(active(&ws, w), t3);
        assert_eq!(effects.focus, Some((w, p3)));
        // An inactive tab leaves the active one.
        let effects = applied(&mut ws, |ws| ws.close_tab(t4));
        assert_eq!(active(&ws, w), t3);
        assert_eq!(effects.focus, None);
        assert_eq!(effects.relayout, [w]);
        // The last of the bar: the left one.
        let effects = applied(&mut ws, |ws| ws.close_tab(t3));
        assert_eq!(active(&ws, w), t1);
        assert_eq!(effects.focus, Some((w, p1)));
        assert_eq!(effects.closed_panes, [p3]);
        let effects = applied(&mut ws, |ws| ws.close_tab(t1));
        assert_eq!(effects.closed_windows, [w]);
        refused(&mut ws, ModelError::NoSuchTab, |ws| ws.close_tab(t1));
    }

    #[test]
    fn closing_a_window_closes_all_of_it() {
        let mut ws = Workspace::new();
        let (w1, _, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Down);
        let (_, p3) = tab(&mut ws, w1);
        let (w2, _, p4) = window(&mut ws);
        applied(&mut ws, |ws| ws.set_jump(p3, Some(1)));
        let effects = applied(&mut ws, |ws| ws.close_window(w1));
        assert_eq!(
            effects,
            Effects {
                closed_panes: vec![p1, p2, p3],
                closed_windows: vec![w1],
                ..Effects::default()
            }
        );
        assert_eq!(ws.by_jump(1), None);
        assert_eq!(ws.locate(p4).map(|(w, _)| w), Some(w2));
        refused(&mut ws, ModelError::NoSuchWindow, |ws| ws.close_window(w1));
    }

    #[test]
    fn moving_beside_a_pane_of_the_same_tab() {
        let mut ws = Workspace::new();
        let (w, t, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let p3 = split(&mut ws, p2, Side::Right);
        applied(&mut ws, |ws| ws.toggle_zoom(p3));
        let place = Place::Beside {
            pane: p1,
            side: Side::Left,
        };
        let effects = applied(&mut ws, |ws| ws.move_pane(p3, place));
        assert_eq!(effects, seen(&[w], None));
        assert_eq!(order(&ws, t), [p3, p1, p2]);
        assert_eq!(state(&ws, t).zoomed, None);
        // Moving a pane without the focus takes the focus along.
        let effects = applied(&mut ws, |ws| {
            ws.move_pane(
                p2,
                Place::Beside {
                    pane: p3,
                    side: Side::Down,
                },
            )
        });
        assert_eq!(effects, seen(&[w], Some((w, p2))));
        assert_eq!(order(&ws, t), [p3, p2, p1]);
        assert_eq!(state(&ws, t).recent(), [p2, p3, p1]);

        let itself = Place::Beside {
            pane: p1,
            side: Side::Up,
        };
        let before = snapshot(&ws);
        assert_eq!(ws.move_pane(p1, itself), Ok(Effects::default()));
        assert_eq!(ws.move_pane(p1, Place::Tab(t)), Ok(Effects::default()));
        assert_eq!(snapshot(&ws), before);
    }

    fn beside(pane: PaneId, side: Side) -> Place {
        Place::Beside { pane, side }
    }

    #[test]
    fn moving_a_pane_to_where_it_is_keeps_the_sizes() {
        for (towards, back) in [(Side::Right, Side::Left), (Side::Down, Side::Up)] {
            let mut ws = Workspace::new();
            let (w, t, a) = window(&mut ws);
            let b = split(&mut ws, a, towards);
            let Node::Split(line) = state(&ws, t).tree.root() else {
                panic!("a split");
            };
            let line = line.id;
            applied(&mut ws, |ws| ws.set_sizes(t, line, &[3, 1]));
            let tree = state(&ws, t).tree.clone();

            // `b` has the focus: there is nothing at all to do.
            let effects = applied(&mut ws, |ws| ws.move_pane(b, beside(a, towards)));
            assert_eq!(effects, Effects::default(), "{towards:?}");
            // `a` has not: the focus is all that moves.
            let effects = applied(&mut ws, |ws| ws.move_pane(a, beside(b, back)));
            assert_eq!(effects, seen(&[w], Some((w, a))), "{back:?}");
            assert_eq!(state(&ws, t).tree, tree);

            applied(&mut ws, |ws| ws.toggle_zoom(a));
            let effects = applied(&mut ws, |ws| ws.move_pane(a, beside(b, back)));
            assert_eq!(effects, seen(&[w], None), "{back:?}");
            assert_eq!(state(&ws, t).zoomed, None);
            assert_eq!(state(&ws, t).tree, tree);

            // In a tab that is not shown, the tab comes forward.
            tab(&mut ws, w);
            let effects = applied(&mut ws, |ws| ws.move_pane(a, beside(b, back)));
            assert_eq!(effects, seen(&[w], Some((w, a))), "{back:?}");
            assert_eq!(active(&ws, w), t);
            assert_eq!(state(&ws, t).tree, tree);
        }
    }

    #[test]
    fn moving_beside_a_sibling_that_is_not_next_on_that_side_is_a_move() {
        let mut ws = Workspace::new();
        let (_, t, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let p3 = split(&mut ws, p2, Side::Right);
        // Between them in the middle of a row: in place.
        let tree = state(&ws, t).tree.clone();
        applied(&mut ws, |ws| ws.move_pane(p2, beside(p3, Side::Left)));
        assert_eq!(state(&ws, t).tree, tree);
        // Not next to it.
        applied(&mut ws, |ws| ws.move_pane(p3, beside(p1, Side::Right)));
        assert_eq!(order(&ws, t), [p1, p3, p2]);
        // Next to it, but on the other side.
        applied(&mut ws, |ws| ws.move_pane(p3, beside(p1, Side::Left)));
        assert_eq!(order(&ws, t), [p3, p1, p2]);
        // Next to it, but across the axis of the split.
        applied(&mut ws, |ws| ws.move_pane(p1, beside(p3, Side::Down)));
        assert_eq!(order(&ws, t), [p3, p1, p2]);
        assert_ne!(state(&ws, t).tree, tree);
    }

    #[test]
    fn neighbours_on_screen_that_are_not_siblings_are_moved() {
        // p1 over p3, both left of p2.
        let mut ws = Workspace::new();
        let (_, t, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let p3 = split(&mut ws, p1, Side::Down);
        let tree = state(&ws, t).tree.clone();
        applied(&mut ws, |ws| ws.move_pane(p2, beside(p1, Side::Right)));
        assert_ne!(state(&ws, t).tree, tree);
        // Now p1 and p2 share the upper row, over p3.
        assert_eq!(order(&ws, t), [p1, p2, p3]);
        let Node::Split(column) = state(&ws, t).tree.root() else {
            panic!("a split");
        };
        assert_eq!(column.axis, Axis::Column);
        // Inside that nested row they are siblings.
        let tree = state(&ws, t).tree.clone();
        applied(&mut ws, |ws| ws.move_pane(p2, beside(p1, Side::Right)));
        assert_eq!(state(&ws, t).tree, tree);
    }

    #[test]
    fn changing_sizes_ends_the_zoom() {
        let mut ws = Workspace::new();
        let (w, t, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let Node::Split(row) = state(&ws, t).tree.root() else {
            panic!("a split");
        };
        let row = row.id;
        // New sizes, and then the same ones again: the zoom ends either way.
        for sizes in [[3, 1], [3, 1]] {
            applied(&mut ws, |ws| ws.toggle_zoom(p2));
            let effects = applied(&mut ws, |ws| ws.set_sizes(t, row, &sizes));
            assert_eq!(effects, seen(&[w], None), "{sizes:?}");
            assert_eq!(state(&ws, t).zoomed, None);
        }
        for _ in 0..2 {
            applied(&mut ws, |ws| ws.toggle_zoom(p2));
            let effects = applied(&mut ws, |ws| ws.equalize(t));
            assert_eq!(effects, seen(&[w], None));
            assert_eq!(state(&ws, t).zoomed, None);
        }
        // Without a zoom and with the sizes there are: nothing.
        assert_eq!(applied(&mut ws, |ws| ws.equalize(t)), Effects::default());
        assert_eq!(
            applied(&mut ws, |ws| ws.set_sizes(t, row, &[1, 1])),
            Effects::default()
        );
        // A refused change leaves the zoom.
        applied(&mut ws, |ws| ws.toggle_zoom(p2));
        refused(&mut ws, ModelError::Tree(TreeError::TooSmall), |ws| {
            ws.set_sizes(t, row, &[1])
        });
        assert_eq!(state(&ws, t).zoomed, Some(p2));
    }

    #[test]
    fn moving_beside_a_pane_of_another_tab_or_window() {
        let mut ws = Workspace::new();
        let (w1, t1, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let (w2, t2, p3) = window(&mut ws);
        applied(&mut ws, |ws| ws.toggle_zoom(p2));
        let effects = applied(&mut ws, |ws| {
            ws.move_pane(
                p2,
                Place::Beside {
                    pane: p3,
                    side: Side::Up,
                },
            )
        });
        assert_eq!(effects, seen(&[w1, w2], Some((w2, p2))));
        assert_eq!(order(&ws, t1), [p1]);
        assert_eq!(state(&ws, t1).focus, p1);
        assert_eq!(state(&ws, t1).zoomed, None);
        assert_eq!(order(&ws, t2), [p2, p3]);
        assert_eq!(ws.locate(p2), Some((w2, t2)));

        // Its last pane takes the tab and the window along.
        let effects = applied(&mut ws, |ws| {
            ws.move_pane(
                p1,
                Place::Beside {
                    pane: p3,
                    side: Side::Right,
                },
            )
        });
        assert_eq!(
            effects,
            Effects {
                relayout: vec![w2],
                closed_windows: vec![w1],
                focus: Some((w2, p1)),
                ..Effects::default()
            }
        );
        refused(&mut ws, ModelError::NoSuchPane, |ws| {
            ws.move_pane(
                p1,
                Place::Beside {
                    pane: unused_pane(),
                    side: Side::Up,
                },
            )
        });
        refused(&mut ws, ModelError::NoSuchPane, |ws| {
            ws.move_pane(unused_pane(), Place::NewWindow)
        });
    }

    #[test]
    fn moving_into_a_tab() {
        let mut ws = Workspace::new();
        let (w, t1, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let (t2, p3) = tab(&mut ws, w);
        let p4 = split(&mut ws, p3, Side::Down);
        applied(&mut ws, |ws| ws.focus(p3));
        applied(&mut ws, |ws| ws.activate(t1));
        // Beside the focused pane of the tab, which becomes the active one.
        let effects = applied(&mut ws, |ws| ws.move_pane(p1, Place::Tab(t2)));
        assert_eq!(effects, seen(&[w], Some((w, p1))));
        assert_eq!(active(&ws, w), t2);
        assert_eq!(order(&ws, t2), [p3, p1, p4]);
        assert_eq!(order(&ws, t1), [p2]);
        // The pane with the keyboard keeps it when it changes tabs.
        let effects = applied(&mut ws, |ws| ws.move_pane(p1, Place::Tab(t1)));
        assert_eq!(effects, seen(&[w], None));
        assert_eq!(active(&ws, w), t1);
        refused(&mut ws, ModelError::NoSuchTab, |ws| {
            ws.move_pane(p1, Place::Tab(unused_tab()))
        });
    }

    /// The layout of a tab in a window `width` wide, 10 rows of 1 pixel high,
    /// and its metrics.
    fn narrow(ws: &Workspace, tab: TabId, width: u32) -> (Solved, Metrics) {
        let m = Metrics {
            cell: (1, 1),
            line: 1,
            header: 0,
            min_cells: (10, 3),
        };
        let area = Rect {
            x: 0,
            y: 0,
            width,
            height: 10,
        };
        let mut solved = Solved::default();
        solve(&state(ws, tab).tree, area, &m, None, &mut solved);
        (solved, m)
    }

    #[test]
    fn whether_a_move_has_room_follows_where_the_pane_would_go() {
        let mut ws = Workspace::new();
        let (w, t1, p1) = window(&mut ws);
        let (t2, p2) = tab(&mut ws, w);
        let p3 = split(&mut ws, p2, Side::Right);
        applied(&mut ws, |ws| ws.focus(p2));
        // The arriving pane takes half of one of the two: a quarter of the row,
        // so 40 columns besides the two dividers and the line around them.
        for (width, room) in [(44, true), (42, false)] {
            let (there, m) = narrow(&ws, t2, width);
            assert_eq!(ws.can_move(p1, Place::Tab(t2), &there, &m), room);
            let beside = Place::Beside {
                pane: p3,
                side: Side::Left,
            };
            assert_eq!(ws.can_move(p1, beside, &there, &m), room);
        }
        let (there, m) = narrow(&ws, t2, 44);
        // What it promises is what moving gives: on the right of the focus.
        let mut moved = ws.clone();
        moved.move_pane(p1, Place::Tab(t2)).expect("moves");
        assert_eq!(order(&moved, t2), [p2, p1, p3]);
        // The layout of another tab does not answer for that one.
        let (here, _) = narrow(&ws, t1, 44);
        assert!(!ws.can_move(p1, Place::Tab(t2), &here, &m));
        assert!(!ws.can_move(unused_pane(), Place::Tab(t2), &there, &m));
        assert!(!ws.can_move(p1, Place::Tab(unused_tab()), &there, &m));
        assert!(!ws.can_move(p1, Place::NewTab(unused_window()), &there, &m));
        // Where nothing changes or the pane is alone, no layout is looked at.
        let none = Solved::default();
        assert!(ws.can_move(p1, Place::Tab(t1), &none, &m));
        assert!(ws.can_move(p1, Place::NewTab(w), &none, &m));
        assert!(ws.can_move(p1, Place::NewWindow, &none, &m));
        let own = Place::Beside {
            pane: p1,
            side: Side::Up,
        };
        assert!(ws.can_move(p1, own, &none, &m));
    }

    #[test]
    fn moving_into_a_new_tab_or_window() {
        let mut ws = Workspace::new();
        let (w1, t1, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let effects = applied(&mut ws, |ws| ws.move_pane(p1, Place::NewTab(w1)));
        assert_eq!(effects, seen(&[w1], Some((w1, p1))));
        let t2 = active(&ws, w1);
        assert_eq!(tabs(&ws, w1), [t1, t2]);
        assert_eq!(order(&ws, t2), [p1]);
        // Alone in its tab already.
        let before = snapshot(&ws);
        assert_eq!(ws.move_pane(p1, Place::NewTab(w1)), Ok(Effects::default()));
        assert_eq!(snapshot(&ws), before);

        let effects = applied(&mut ws, |ws| ws.move_pane(p1, Place::NewWindow));
        let (w2, t3) = ws.locate(p1).expect("there");
        assert_eq!(effects, seen(&[w1, w2], Some((w2, p1))));
        assert_eq!(tabs(&ws, w1), [t1]);
        assert_eq!(tabs(&ws, w2), [t3]);
        // Alone in its window already.
        let before = snapshot(&ws);
        assert_eq!(ws.move_pane(p1, Place::NewWindow), Ok(Effects::default()));
        assert_eq!(snapshot(&ws), before);

        // Into a new tab of another window, leaving nothing behind.
        let effects = applied(&mut ws, |ws| ws.move_pane(p2, Place::NewTab(w2)));
        assert_eq!(
            effects,
            Effects {
                relayout: vec![w2],
                closed_windows: vec![w1],
                focus: Some((w2, p2)),
                ..Effects::default()
            }
        );
        // From a tab of its own into a new window, with another tab left.
        applied(&mut ws, |ws| ws.move_pane(p2, Place::NewWindow));
        assert_eq!(ws.windows().len(), 2);
        refused(&mut ws, ModelError::NoSuchWindow, |ws| {
            ws.move_pane(p2, Place::NewTab(unused_window()))
        });
    }

    #[test]
    fn moved_and_swapped_panes_keep_what_is_remembered() {
        let mut ws = Workspace::new();
        let (w1, _, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let (w2, _, p3) = window(&mut ws);
        applied(&mut ws, |ws| ws.set_pane_name(p1, Some("one".into())));
        applied(&mut ws, |ws| ws.set_pane_color(p1, Some(Tint::Teal)));
        applied(&mut ws, |ws| ws.set_jump(p1, Some(4)));
        applied(&mut ws, |ws| ws.set_pane_name(p3, Some("three".into())));
        applied(&mut ws, |ws| ws.set_jump(p3, Some(9)));
        let one = ws.pane(p1).expect("there").clone();
        let three = ws.pane(p3).expect("there").clone();
        let kept = |ws: &Workspace| {
            assert_eq!(ws.pane(p1), Some(&one));
            assert_eq!(ws.pane(p3), Some(&three));
            assert_eq!(ws.by_jump(4), Some(p1));
            assert_eq!(ws.by_jump(9), Some(p3));
        };

        applied(&mut ws, |ws| ws.swap(p1, p3));
        assert_eq!(ws.locate(p1).map(|at| at.0), Some(w2));
        assert_eq!(ws.locate(p3).map(|at| at.0), Some(w1));
        kept(&ws);
        for place in [
            Place::NewWindow,
            Place::NewTab(w1),
            Place::Beside {
                pane: p2,
                side: Side::Down,
            },
        ] {
            applied(&mut ws, |ws| ws.move_pane(p1, place));
            kept(&ws);
        }
        let (_, tab) = ws.locate(p1).expect("there");
        let (w3, _, _) = window(&mut ws);
        applied(&mut ws, |ws| ws.move_tab(tab, w3, 0));
        kept(&ws);
    }

    #[test]
    fn swapping_within_a_tab() {
        let mut ws = Workspace::new();
        let (w, t, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let p3 = split(&mut ws, p2, Side::Down);
        applied(&mut ws, |ws| ws.toggle_zoom(p3));
        let effects = applied(&mut ws, |ws| ws.swap(p3, p1));
        assert_eq!(effects, seen(&[w], None));
        assert_eq!(order(&ws, t), [p3, p2, p1]);
        assert_eq!(state(&ws, t).zoomed, None);
        // The first pane named takes the focus along.
        let effects = applied(&mut ws, |ws| ws.swap(p1, p2));
        assert_eq!(effects, seen(&[w], Some((w, p1))));
        assert_eq!(order(&ws, t), [p3, p1, p2]);

        let before = snapshot(&ws);
        assert_eq!(ws.swap(p2, p2), Ok(Effects::default()));
        assert_eq!(snapshot(&ws), before);
        for (a, b) in [(p1, unused_pane()), (unused_pane(), p1)] {
            refused(&mut ws, ModelError::NoSuchPane, |ws| ws.swap(a, b));
        }
        refused(&mut ws, ModelError::NoSuchPane, |ws| {
            ws.swap(unused_pane(), unused_pane())
        });
    }

    #[test]
    fn swapping_across_windows_and_tabs() {
        let mut ws = Workspace::new();
        let (w1, t1, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let (w2, t2, p3) = window(&mut ws);
        let p4 = split(&mut ws, p3, Side::Down);
        applied(&mut ws, |ws| ws.toggle_zoom(p4));
        applied(&mut ws, |ws| ws.focus(p1));
        let effects = applied(&mut ws, |ws| ws.swap(p1, p3));
        // The user follows p1; p3 takes over its focus.
        assert_eq!(effects, seen(&[w1, w2], Some((w2, p1))));
        assert_eq!(order(&ws, t1), [p3, p2]);
        assert_eq!(order(&ws, t2), [p1, p4]);
        assert_eq!(state(&ws, t1).recent(), [p3, p2]);
        assert_eq!(state(&ws, t2).recent(), [p1, p4]);
        assert_eq!(state(&ws, t2).zoomed, None);

        // Swapping back restores the trees.
        applied(&mut ws, |ws| ws.swap(p3, p1));
        assert_eq!(order(&ws, t1), [p1, p2]);
        assert_eq!(order(&ws, t2), [p3, p4]);

        // Between two tabs of one window the other one becomes active.
        let (t3, p5) = tab(&mut ws, w1);
        let effects = applied(&mut ws, |ws| ws.swap(p5, p2));
        assert_eq!(effects, seen(&[w1], None));
        assert_eq!(active(&ws, w1), t1);
        assert_eq!(order(&ws, t3), [p2]);
        assert_eq!(state(&ws, t3).focus, p2);
    }

    #[test]
    fn moving_tabs() {
        let mut ws = Workspace::new();
        let (w1, t1, p1) = window(&mut ws);
        let (t2, _) = tab(&mut ws, w1);
        let (t3, p3) = tab(&mut ws, w1);
        let (w2, t4, _) = window(&mut ws);
        let effects = applied(&mut ws, |ws| ws.move_tab(t1, w1, 2));
        assert_eq!(effects, seen(&[w1], None));
        assert_eq!(tabs(&ws, w1), [t2, t3, t1]);
        assert_eq!(active(&ws, w1), t3);
        // Past the end means the end.
        applied(&mut ws, |ws| ws.move_tab(t2, w1, usize::MAX));
        assert_eq!(tabs(&ws, w1), [t3, t1, t2]);
        assert_eq!(
            applied(&mut ws, |ws| ws.move_tab(t2, w1, 7)),
            Effects::default()
        );

        let effects = applied(&mut ws, |ws| ws.move_tab(t3, w2, 0));
        assert_eq!(effects, seen(&[w1, w2], Some((w2, p3))));
        assert_eq!(tabs(&ws, w2), [t3, t4]);
        assert_eq!(active(&ws, w2), t3);
        assert_eq!(active(&ws, w1), t1);
        // The window left empty closes.
        applied(&mut ws, |ws| ws.move_tab(t2, w2, usize::MAX));
        let effects = applied(&mut ws, |ws| ws.move_tab(t1, w2, 1));
        assert_eq!(
            effects,
            Effects {
                relayout: vec![w2],
                closed_windows: vec![w1],
                focus: Some((w2, p1)),
                ..Effects::default()
            }
        );
        assert_eq!(tabs(&ws, w2), [t3, t1, t4, t2]);

        refused(&mut ws, ModelError::NoSuchTab, |ws| {
            ws.move_tab(unused_tab(), w2, 0)
        });
        refused(&mut ws, ModelError::NoSuchWindow, |ws| {
            ws.move_tab(t1, w1, 0)
        });
    }

    #[test]
    fn focusing_and_activating() {
        let mut ws = Workspace::new();
        let (w, t1, p1) = window(&mut ws);
        let p2 = split(&mut ws, p1, Side::Right);
        let (t2, p3) = tab(&mut ws, w);
        let effects = applied(&mut ws, |ws| ws.focus(p1));
        assert_eq!(effects, seen(&[w], Some((w, p1))));
        assert_eq!(active(&ws, w), t1);
        assert_eq!(applied(&mut ws, |ws| ws.focus(p1)), Effects::default());
        let effects = applied(&mut ws, |ws| ws.activate(t2));
        assert_eq!(effects, seen(&[w], Some((w, p3))));
        assert_eq!(applied(&mut ws, |ws| ws.activate(t2)), Effects::default());
        // A tab keeps its zoom while another is shown; focusing another of its
        // panes ends it.
        applied(&mut ws, |ws| ws.activate(t1));
        applied(&mut ws, |ws| ws.toggle_zoom(p1));
        applied(&mut ws, |ws| ws.activate(t2));
        applied(&mut ws, |ws| ws.activate(t1));
        assert_eq!(state(&ws, t1).zoomed, Some(p1));
        applied(&mut ws, |ws| ws.focus(p2));
        assert_eq!(state(&ws, t1).zoomed, None);
        refused(&mut ws, ModelError::NoSuchPane, |ws| {
            ws.focus(unused_pane())
        });
        refused(&mut ws, ModelError::NoSuchTab, |ws| {
            ws.activate(unused_tab())
        });
    }

    #[test]
    fn broadcasting_belongs_to_a_tab_of_several_panes() {
        let mut ws = Workspace::new();
        let [p1, p2, p3] = [0; 3].map(|_| ws.new_pane_id().expect("an identifier"));
        let (window, t1) = ws.open_window(p1).expect("opens");
        // A new tab does not broadcast, and one pane has nothing to.
        assert!(!state(&ws, t1).broadcast);
        assert_eq!(
            applied(&mut ws, |ws| ws.toggle_broadcast(t1)),
            Effects::default()
        );
        applied(&mut ws, |ws| ws.split(p1, Side::Right, p2));
        assert_eq!(
            applied(&mut ws, |ws| ws.toggle_broadcast(t1)),
            redraw(window)
        );
        assert!(state(&ws, t1).broadcast);
        // It stays through a split, a zoom, another tab and another focus.
        let t2 = ws.open_tab(window, p3, true).expect("a tab");
        applied(&mut ws, |ws| ws.activate(t1));
        applied(&mut ws, |ws| ws.toggle_zoom(p1));
        assert!(state(&ws, t1).broadcast && !state(&ws, t2).broadcast);
        // A pane that arrives joins in; the last one left turns it off.
        applied(&mut ws, |ws| ws.move_pane(p3, Place::Tab(t1)));
        assert!(state(&ws, t1).broadcast);
        applied(&mut ws, |ws| ws.close_pane(p3));
        assert!(state(&ws, t1).broadcast);
        applied(&mut ws, |ws| ws.move_pane(p2, Place::NewTab(window)));
        assert!(!state(&ws, t1).broadcast);
        let moved = ws.locate(p2).expect("the pane").1;
        assert!(!state(&ws, moved).broadcast);
        // Toggled off by hand.
        applied(&mut ws, |ws| ws.move_pane(p2, Place::Tab(t1)));
        applied(&mut ws, |ws| ws.toggle_broadcast(t1));
        // A layout saved while it is on does not say so, and a tab opened from
        // it starts without.
        let saved = ws.to_layout(Some(window), &|_| WindowFacts::default(), &|_| {
            PaneFacts::default()
        });
        let saved = saved.expect("a layout");
        let mut other = Workspace::new();
        other.open_layout(&saved).expect("opens");
        let mut tabs = other.windows().iter().flat_map(|window| &window.tabs);
        assert!(tabs.all(|tab| !tab.broadcast && tab.tree.panes().count() > 0));
        applied(&mut ws, |ws| ws.toggle_broadcast(t1));
        assert!(!state(&ws, t1).broadcast);
        assert_eq!(
            ws.toggle_broadcast(unused_tab()),
            Err(ModelError::NoSuchTab)
        );
    }

    #[test]
    fn zooming() {
        let mut ws = Workspace::new();
        let (w, t, p1) = window(&mut ws);
        assert_eq!(
            applied(&mut ws, |ws| ws.toggle_zoom(p1)),
            Effects::default()
        );
        let p2 = split(&mut ws, p1, Side::Right);
        let effects = applied(&mut ws, |ws| ws.toggle_zoom(p1));
        assert_eq!(effects, seen(&[w], Some((w, p1))));
        assert_eq!(state(&ws, t).zoomed, Some(p1));
        let effects = applied(&mut ws, |ws| ws.toggle_zoom(p2));
        assert_eq!(effects, seen(&[w], Some((w, p2))));
        assert_eq!(state(&ws, t).zoomed, Some(p2));
        let effects = applied(&mut ws, |ws| ws.toggle_zoom(p2));
        assert_eq!(effects, seen(&[w], None));
        assert_eq!(state(&ws, t).zoomed, None);
        refused(&mut ws, ModelError::NoSuchPane, |ws| {
            ws.toggle_zoom(unused_pane())
        });
    }

    #[test]
    fn sizes_and_equalizing() {
        let mut ws = Workspace::new();
        let (w, t, p1) = window(&mut ws);
        split(&mut ws, p1, Side::Right);
        let Node::Split(row) = state(&ws, t).tree.root() else {
            panic!("a split");
        };
        assert_eq!(row.axis, Axis::Row);
        let row = row.id;
        let effects = applied(&mut ws, |ws| ws.set_sizes(t, row, &[300, 100]));
        assert_eq!(effects, seen(&[w], None));
        assert_eq!(
            applied(&mut ws, |ws| ws.set_sizes(t, row, &[3, 1])),
            Effects::default()
        );
        let effects = applied(&mut ws, |ws| ws.equalize(t));
        assert_eq!(effects, seen(&[w], None));
        assert_eq!(applied(&mut ws, |ws| ws.equalize(t)), Effects::default());

        refused(&mut ws, ModelError::NoSuchTab, |ws| {
            ws.equalize(unused_tab())
        });
        refused(&mut ws, ModelError::NoSuchTab, |ws| {
            ws.set_sizes(unused_tab(), row, &[1, 1])
        });
        refused(&mut ws, ModelError::Tree(TreeError::TooSmall), |ws| {
            ws.set_sizes(t, row, &[1])
        });
        let other = SplitId::new(99).expect("not zero");
        refused(&mut ws, ModelError::Tree(TreeError::NoSuchSplit), |ws| {
            ws.set_sizes(t, other, &[1, 1])
        });
    }

    #[test]
    fn names_colours_and_jump_slots() {
        let mut ws = Workspace::new();
        let (w1, t, p1) = window(&mut ws);
        let (w2, _, p2) = window(&mut ws);
        let effects = applied(&mut ws, |ws| ws.set_tab_name(t, Some("a".into())));
        assert_eq!(effects, seen(&[w1], None));
        applied(&mut ws, |ws| ws.set_tab_color(t, Some(Tint::Red)));
        assert_eq!(state(&ws, t).name.as_deref(), Some("a"));
        assert_eq!(state(&ws, t).color, Some(Tint::Red));
        applied(&mut ws, |ws| ws.set_pane_name(p1, Some("b".into())));
        for effects in [
            applied(&mut ws, |ws| ws.set_tab_name(t, Some("a".into()))),
            applied(&mut ws, |ws| ws.set_tab_color(t, Some(Tint::Red))),
            applied(&mut ws, |ws| ws.set_pane_name(p1, Some("b".into()))),
            applied(&mut ws, |ws| ws.set_pane_color(p1, None)),
            applied(&mut ws, |ws| ws.set_jump(p1, None)),
        ] {
            assert_eq!(effects, Effects::default());
        }

        applied(&mut ws, |ws| ws.set_jump(p1, Some(3)));
        assert_eq!(ws.by_jump(3), Some(p1));
        // The slot moves, and both windows are drawn again.
        let effects = applied(&mut ws, |ws| ws.set_jump(p2, Some(3)));
        assert_eq!(effects, seen(&[w2, w1], None));
        assert_eq!(ws.by_jump(3), Some(p2));
        assert_eq!(ws.pane(p1).and_then(|p| p.jump), None);
        applied(&mut ws, |ws| ws.set_jump(p2, Some(1)));
        assert_eq!(ws.by_jump(3), None);
        applied(&mut ws, |ws| ws.set_jump(p2, None));
        assert_eq!(ws.by_jump(1), None);
        assert_eq!(ws.by_jump(0), None);

        for slot in [0, 10, 255] {
            refused(&mut ws, ModelError::InvalidSlot, |ws| {
                ws.set_jump(p1, Some(slot))
            });
        }
        let gone = unused_pane();
        refused(&mut ws, ModelError::NoSuchPane, |ws| {
            ws.set_jump(gone, Some(1))
        });
        refused(&mut ws, ModelError::NoSuchPane, |ws| {
            ws.set_pane_name(gone, None)
        });
        refused(&mut ws, ModelError::NoSuchPane, |ws| {
            ws.set_pane_color(gone, None)
        });
        refused(&mut ws, ModelError::NoSuchTab, |ws| {
            ws.set_tab_name(unused_tab(), None)
        });
        refused(&mut ws, ModelError::NoSuchTab, |ws| {
            ws.set_tab_color(unused_tab(), None)
        });
    }

    #[test]
    fn the_limits_of_a_tab_and_of_the_process() {
        let mut ws = Workspace::new();
        let (w, t, p1) = window(&mut ws);
        let new: Vec<PaneId> = (1..MAX_PANES_PER_TAB).map(|_| id(&mut ws)).collect();
        applied(&mut ws, |ws| ws.grid(p1, 8, 8, &new));
        let (other, p) = tab(&mut ws, w);

        // A full tab takes nothing, from a split or from a move.
        let extra = id(&mut ws);
        refused(&mut ws, ModelError::Tree(TreeError::TooMany), |ws| {
            ws.split(p1, Side::Right, extra)
        });
        refused(&mut ws, ModelError::Tree(TreeError::TooMany), |ws| {
            ws.move_pane(p, Place::Tab(t))
        });
        // Within the full tab a pane still moves.
        applied(&mut ws, |ws| {
            ws.move_pane(
                new[0],
                Place::Beside {
                    pane: p1,
                    side: Side::Up,
                },
            )
        });
        assert_eq!(order(&ws, t).len(), MAX_PANES_PER_TAB);
        assert_eq!(order(&ws, other), [p]);

        while ws.panes.len() < MAX_PANES - 1 {
            tab(&mut ws, w);
        }
        let last = id(&mut ws);
        let too_many = id(&mut ws);
        refused(&mut ws, ModelError::TooManyPanes, |ws| {
            ws.grid(p, 2, 2, &[last, too_many, extra])
        });
        applied(&mut ws, |ws| ws.split(p, Side::Right, last));
        assert_eq!(ws.panes.len(), MAX_PANES);
        assert_eq!(ws.pane_count(), MAX_PANES);
        refused(&mut ws, ModelError::TooManyPanes, Workspace::new_pane_id);
        refused(&mut ws, ModelError::TooManyPanes, |ws| {
            ws.split(p, Side::Right, too_many)
        });
        refused(&mut ws, ModelError::TooManyPanes, |ws| {
            ws.open_tab(w, too_many, true)
        });
        refused(&mut ws, ModelError::TooManyPanes, |ws| {
            ws.open_window(too_many)
        });
        // Moving needs no room.
        applied(&mut ws, |ws| ws.move_pane(last, Place::NewWindow));
    }

    /// A pane, tab or window that is there, or now and then one that is not.
    struct Targets {
        panes: Vec<PaneId>,
        tabs: Vec<TabId>,
        windows: Vec<WindowId>,
    }

    impl Targets {
        fn of(ws: &Workspace) -> Self {
            Self {
                panes: ws.panes.keys().copied().collect(),
                tabs: ws
                    .windows
                    .iter()
                    .flat_map(|w| w.tabs.iter().map(|t| t.id))
                    .collect(),
                windows: ws.windows.iter().map(|w| w.id).collect(),
            }
        }

        fn pane(&self, rng: &mut Rng) -> PaneId {
            if self.panes.is_empty() || rng.below(20) == 0 {
                unused_pane()
            } else {
                rng.pick(&self.panes)
            }
        }

        fn tab(&self, rng: &mut Rng) -> TabId {
            if self.tabs.is_empty() || rng.below(20) == 0 {
                unused_tab()
            } else {
                rng.pick(&self.tabs)
            }
        }

        fn window(&self, rng: &mut Rng) -> WindowId {
            if self.windows.is_empty() || rng.below(20) == 0 {
                unused_window()
            } else {
                rng.pick(&self.windows)
            }
        }
    }

    /// A split of the tab and a fitting number of sizes, or nearly fitting.
    fn some_sizes(ws: &Workspace, tab: TabId, rng: &mut Rng) -> (SplitId, Vec<u32>) {
        let mut splits = Vec::new();
        let mut pending: Vec<&Node> = ws.tab(tab).map(|t| t.tree.root()).into_iter().collect();
        while let Some(node) = pending.pop() {
            if let Node::Split(split) = node {
                splits.push((split.id, split.children.len()));
                pending.extend(split.children.iter().map(|c| &c.node));
            }
        }
        let (split, mut count) = if splits.is_empty() || rng.below(10) == 0 {
            (SplitId::new(1_000_000).expect("not zero"), 2)
        } else {
            rng.pick(&splits)
        };
        if rng.below(10) == 0 {
            count += 1;
        }
        let sizes = (0..count).map(|_| 1 + rng.below(2000) as u32).collect();
        (split, sizes)
    }

    fn new_ids(ws: &mut Workspace, count: usize) -> Vec<PaneId> {
        // At the limit of panes there are none to be had; the operation is
        // then tried with identifiers from nowhere and has to be refused.
        (0..count)
            .map(|n| {
                ws.new_pane_id()
                    .unwrap_or_else(|_| PaneId::new(2_000_000 + n as u32).expect("not zero"))
            })
            .collect()
    }

    fn random_step(ws: &mut Workspace, rng: &mut Rng) -> Result<Option<Effects>, ModelError> {
        let some = Targets::of(ws);
        let side = rng.pick(&SIDES);
        let flag = rng.below(2) == 0;
        let name = flag.then(|| "n".to_owned());
        let color = flag.then_some(Tint::Blue);
        // Keeps the number of panes going up and down.
        let choice = if some.windows.is_empty() {
            0
        } else {
            rng.below(46)
        };
        let effects = match choice {
            0 => {
                let pane = new_ids(ws, 1)[0];
                ws.open_window(pane)?;
                return Ok(None);
            }
            1 | 2 => {
                let window = some.window(rng);
                let pane = new_ids(ws, 1)[0];
                ws.open_tab(window, pane, flag)?;
                return Ok(None);
            }
            3..=7 => {
                let at = some.pane(rng);
                let pane = new_ids(ws, 1)[0];
                ws.split(at, side, pane)?
            }
            8 => {
                let at = some.pane(rng);
                let most = if rng.below(8) == 0 { 10 } else { 4 };
                let columns = rng.below(most) as u8;
                let rows = rng.below(most) as u8;
                let count = (usize::from(columns) * usize::from(rows)).saturating_sub(1);
                let new = new_ids(ws, count);
                ws.grid(at, columns, rows, &new)?
            }
            9..=12 => ws.close_pane(some.pane(rng))?,
            13 if rng.below(2) == 0 => ws.close_tab(some.tab(rng))?,
            14 if rng.below(4) == 0 => ws.close_window(some.window(rng))?,
            13..=19 => {
                let pane = some.pane(rng);
                let place = match rng.below(6) {
                    0..=2 => Place::Beside {
                        pane: some.pane(rng),
                        side,
                    },
                    3 => Place::Tab(some.tab(rng)),
                    4 => Place::NewTab(some.window(rng)),
                    _ => Place::NewWindow,
                };
                ws.move_pane(pane, place)?
            }
            20..=22 => {
                let (a, b) = (some.pane(rng), some.pane(rng));
                ws.swap(a, b)?
            }
            23..=25 => {
                let (tab, window) = (some.tab(rng), some.window(rng));
                ws.move_tab(tab, window, rng.below(5))?
            }
            26..=28 => ws.focus(some.pane(rng))?,
            29 => ws.activate(some.tab(rng))?,
            30..=32 => ws.toggle_zoom(some.pane(rng))?,
            33 => ws.equalize(some.tab(rng))?,
            34 => {
                let tab = some.tab(rng);
                let (split, sizes) = some_sizes(ws, tab, rng);
                ws.set_sizes(tab, split, &sizes)?
            }
            35 => ws.set_pane_name(some.pane(rng), name)?,
            36 => ws.set_pane_color(some.pane(rng), color)?,
            37 | 38 => {
                let slot = (rng.below(4) != 0).then(|| rng.below(11) as u8);
                ws.set_jump(some.pane(rng), slot)?
            }
            39 if flag => ws.set_tab_name(some.tab(rng), name)?,
            40 => {
                let at = some.pane(rng);
                let pane = new_ids(ws, 1)[0];
                let percent = rng.below(102) as u8;
                ws.split_with(at, side, pane, percent, flag)?
            }
            41 => {
                let spec = small_tab(rng);
                ws.open_tab_with(some.window(rng), &spec, flag)?.effects
            }
            42 => {
                let spec = window_spec(vec![small_tab(rng)], 0);
                ws.open_window_with(&spec)?.effects
            }
            43 => {
                let windows = (0..1 + rng.below(2))
                    .map(|_| {
                        let tabs = vec![small_tab(rng), small_tab(rng)];
                        window_spec(tabs, rng.below(2))
                    })
                    .collect();
                ws.open_layout(&Layout { windows })?.effects
            }
            44 | 45 => ws.toggle_broadcast(some.tab(rng))?,
            _ => ws.set_tab_color(some.tab(rng), color)?,
        };
        Ok(Some(effects))
    }

    /// One to three panes in a row, which may ask for a jump slot and the focus.
    fn small_tab(rng: &mut Rng) -> TabSpec {
        let panes = (0..1 + rng.below(3))
            .map(|_| PaneSpec {
                jump: (rng.below(4) == 0).then(|| 1 + rng.below(9) as u8),
                focus: rng.below(3) == 0,
                ..PaneSpec::default()
            })
            .collect();
        row_spec(panes)
    }

    /// [`applied`] for an operation that opens what a layout says.
    fn opened<'a>(
        ws: &mut Workspace,
        operation: impl FnOnce(&mut Workspace) -> Result<Opening<'a>, ModelError>,
    ) -> Opening<'a> {
        let mut out = None;
        applied(ws, |ws| {
            let opening = operation(ws)?;
            let effects = opening.effects.clone();
            out = Some(opening);
            Ok(effects)
        });
        out.expect("opened")
    }

    fn exported_bare(ws: &Workspace, window: Option<WindowId>) -> Result<Layout, ModelError> {
        ws.to_layout(window, &|_| WindowFacts::default(), &|_| {
            PaneFacts::default()
        })
    }

    #[test]
    fn what_was_changed_is_exported_and_opened_the_same() {
        let mut compared = 0;
        for seed in 0..200 {
            let mut rng = Rng(seed);
            let mut ws = Workspace::new();
            // Splits, moves and dragged dividers among all the rest.
            for _ in 0..rng.below(100) {
                drop(random_step(&mut ws, &mut rng));
            }
            let windows = ws.windows().len();
            if windows == 0 || windows > layout::MAX_WINDOWS {
                continue;
            }
            let first = exported_bare(&ws, None).expect("exports");
            let mut fresh = Workspace::new();
            let opening = opened(&mut fresh, |ws| ws.open_layout(&first));
            assert!(opening.warnings.is_empty(), "seed {seed}");
            assert_eq!(fresh.pane_count(), ws.pane_count(), "seed {seed}");
            assert_eq!(
                exported_bare(&fresh, None).as_ref(),
                Ok(&first),
                "seed {seed}"
            );
            layout::write(&first, &Settings::default()).expect("written");
            compared += 1;
        }
        assert!(compared > 150, "{compared}");
    }

    #[test]
    fn an_export_names_the_limit_of_a_layout_file_that_is_passed() {
        let mut ws = Workspace::new();
        let (first, ..) = window(&mut ws);
        for _ in 1..layout::MAX_WINDOWS {
            window(&mut ws);
        }
        let out = exported_bare(&ws, None).expect("exports");
        layout::write(&out, &Settings::default()).expect("written");
        window(&mut ws);
        let error = ModelError::TooManyWindowsForLayout { open: 65 };
        assert_eq!(exported_bare(&ws, None), Err(error));
        assert!(error.to_string().contains("at most 64 windows and 65"));
        assert!(exported_bare(&ws, Some(first)).is_ok());

        let mut ws = Workspace::new();
        let (window, tab, mut pane) = window(&mut ws);
        for level in 0..layout::MAX_DEPTH {
            pane = split(&mut ws, pane, [Side::Right, Side::Down][level % 2]);
        }
        let out = exported_bare(&ws, None).expect("exports");
        layout::write(&out, &Settings::default()).expect("written");
        split(&mut ws, pane, Side::Right);
        let error = ModelError::TooDeepForLayout { tab };
        assert_eq!(exported_bare(&ws, None), Err(error));
        assert_eq!(exported_bare(&ws, Some(window)), Err(error));
        assert!(error.to_string().contains("48 deep and tab t1"));
    }

    #[test]
    fn random_operations_keep_the_workspace_whole() {
        // Several short runs: each starts small and grows, the longest ones to
        // a hundred panes and more. The limit of panes has its own test.
        for seed in 1..=8 {
            let mut rng = Rng(seed);
            let mut ws = Workspace::new();
            let (mut done, mut failed, mut most) = (0, 0, 0);
            for step in 0..1400 {
                let before = snapshot(&ws);
                let keyboards: Vec<_> = ws
                    .windows
                    .iter()
                    .map(|w| (w.id, ws.keyboard(w.id)))
                    .collect();
                match random_step(&mut ws, &mut rng) {
                    Ok(effects) => {
                        done += 1;
                        if let Some(effects) = effects {
                            check_effects(&ws, &before, &keyboards, &effects);
                        }
                    }
                    Err(error) => {
                        failed += 1;
                        // Taking identifiers for the attempt is all it did.
                        let after = snapshot(&ws);
                        assert_eq!(after.0, before.0, "seed {seed} step {step}: {error}");
                        assert_eq!(after.1, before.1, "seed {seed} step {step}: {error}");
                    }
                }
                check(&ws);
                most = most.max(ws.panes.len());
            }
            assert!(done > 900, "seed {seed}: {done} done, {failed} failed");
            assert!(failed > 50, "seed {seed}: {done} done, {failed} failed");
            assert!(most > 30, "seed {seed}: at most {most} panes");
        }
    }

    fn spec(name: &str) -> PaneSpec {
        PaneSpec {
            name: Some(name.to_owned()),
            ..PaneSpec::default()
        }
    }

    fn leaf_spec(pane: PaneSpec) -> layout::Node {
        layout::Node::Pane(Box::new(pane))
    }

    fn row_spec(panes: Vec<PaneSpec>) -> TabSpec {
        TabSpec {
            name: None,
            color: None,
            root: layout::Node::Split {
                axis: Axis::Row,
                children: panes
                    .into_iter()
                    .map(|pane| layout::Child {
                        size: 1,
                        node: leaf_spec(pane),
                    })
                    .collect(),
            },
        }
    }

    fn window_spec(tabs: Vec<TabSpec>, active_tab: usize) -> WindowSpec {
        WindowSpec {
            size: None,
            maximized: false,
            active_tab,
            tabs,
        }
    }

    fn opened_panes(opening: &Opening<'_>, window: usize, tab: usize) -> Vec<PaneId> {
        let panes = &opening.windows[window].tabs[tab].panes;
        panes.iter().map(|&(pane, _)| pane).collect()
    }

    #[test]
    fn a_split_takes_its_share_and_can_leave_the_focus() {
        let mut ws = Workspace::new();
        let (window, tab, first) = window(&mut ws);
        let new = id(&mut ws);
        let effects = applied(&mut ws, |ws| {
            ws.split_with(first, Side::Right, new, 30, false)
        });
        assert_eq!(effects, redraw(window));
        assert_eq!(state(&ws, tab).focus, first);
        assert_eq!(state(&ws, tab).recent(), [first, new]);
        let Node::Split(split) = state(&ws, tab).tree.root() else {
            panic!("no split");
        };
        let weights: Vec<u32> = split.children.iter().map(|c| c.weight).collect();
        assert_eq!(weights, [7, 3]);

        let other = id(&mut ws);
        let effects = applied(&mut ws, |ws| ws.split_with(new, Side::Up, other, 99, true));
        assert_eq!(effects.focus, Some((window, other)));
        assert_eq!(order(&ws, tab), [first, other, new]);

        let before = format!("{ws:?}");
        for percent in [0, 100] {
            assert_eq!(
                ws.split_with(first, Side::Up, unused_pane(), percent, true),
                Err(ModelError::InvalidShare)
            );
        }
        assert_eq!(format!("{ws:?}"), before);
    }

    #[test]
    fn a_tab_is_opened_as_its_spec_says() {
        let mut ws = Workspace::new();
        let (window, first_tab, held) = window(&mut ws);
        ws.set_jump(held, Some(2)).expect("sets");
        let mut tab_spec = row_spec(vec![spec("a"), spec("b"), spec("c")]);
        tab_spec.name = Some("project-a".into());
        tab_spec.color = Some(Tint::Blue);
        let layout::Node::Split { children, .. } = &mut tab_spec.root else {
            panic!("no split");
        };
        for (child, (jump, focus)) in
            children
                .iter_mut()
                .zip([(Some(1), false), (Some(2), true), (Some(1), true)])
        {
            let layout::Node::Pane(pane) = &mut child.node else {
                panic!("no pane");
            };
            (pane.jump, pane.focus) = (jump, focus);
        }

        let quiet = opened(&mut ws, |ws| ws.open_tab_with(window, &tab_spec, false));
        assert_eq!(quiet.effects, redraw(window));
        assert_eq!(active(&ws, window), first_tab);
        let panes = opened_panes(&quiet, 0, 0);
        let new = quiet.windows[0].tabs[0].tab;
        assert_eq!(order(&ws, new), panes);
        assert_eq!(state(&ws, new).name.as_deref(), Some("project-a"));
        assert_eq!(state(&ws, new).color, Some(Tint::Blue));
        assert_eq!(state(&ws, new).focus, panes[1]);
        assert_eq!(state(&ws, new).recent(), [panes[1], panes[0], panes[2]]);
        assert_eq!(ws.pane(panes[2]).and_then(|p| p.name.as_deref()), Some("c"));
        // Slot 2 stays where it was, slot 1 goes to the first that asks.
        assert_eq!(ws.by_jump(2), Some(held));
        assert_eq!(ws.by_jump(1), Some(panes[0]));
        assert_eq!(
            quiet.warnings,
            [
                JumpTaken {
                    slot: 2,
                    pane: panes[1],
                    holder: held
                },
                JumpTaken {
                    slot: 1,
                    pane: panes[2],
                    holder: panes[0]
                },
            ]
        );

        let single = TabSpec {
            name: None,
            color: None,
            root: leaf_spec(PaneSpec::default()),
        };
        let shown = opened(&mut ws, |ws| ws.open_tab_with(window, &single, true));
        let pane = opened_panes(&shown, 0, 0)[0];
        assert_eq!(shown.effects.focus, Some((window, pane)));
        assert_eq!(active(&ws, window), shown.windows[0].tabs[0].tab);
    }

    #[test]
    fn a_layout_opens_window_by_window() {
        let mut ws = Workspace::new();
        let layout = Layout {
            windows: vec![
                window_spec(vec![row_spec(vec![spec("a"), spec("b")])], 0),
                window_spec(
                    vec![
                        row_spec(vec![spec("c"), spec("d")]),
                        row_spec(vec![spec("e"), spec("f")]),
                    ],
                    1,
                ),
            ],
        };
        let opening = opened(&mut ws, |ws| ws.open_layout(&layout));
        let ids: Vec<WindowId> = opening.windows.iter().map(|w| w.window).collect();
        assert_eq!(opening.effects.relayout, ids);
        assert_eq!(active(&ws, ids[1]), opening.windows[1].tabs[1].tab);
        let focused = opened_panes(&opening, 1, 1)[0];
        assert_eq!(opening.effects.focus, Some((ids[1], focused)));
        assert_eq!(ws.pane_count(), 6);
        assert_eq!(ws.windows().len(), 2);

        let third = opened(&mut ws, |ws| ws.open_window_with(&layout.windows[0]));
        assert_eq!(third.windows.len(), 1);
        assert_eq!(ws.windows().len(), 3);
        assert_eq!(ws.pane_count(), 8);
    }

    #[test]
    fn a_layout_that_does_not_fit_opens_nothing() {
        let full = row_spec(vec![PaneSpec::default(); MAX_PANES_PER_TAB]);
        let mut ws = Workspace::new();
        for _ in 0..MAX_PANES / MAX_PANES_PER_TAB - 1 {
            ws.open_window_with(&window_spec(vec![full.clone()], 0))
                .expect("room");
        }
        let (window, ..) = window(&mut ws);
        let before = format!("{ws:?}");

        // The first window fits, the second does not.
        let layout = Layout {
            windows: vec![
                window_spec(vec![row_spec(vec![spec("a"), spec("b")])], 0),
                window_spec(vec![full.clone()], 0),
            ],
        };
        assert_eq!(ws.open_layout(&layout), Err(ModelError::TooManyPanes));
        assert_eq!(
            ws.open_tab_with(window, &full, true),
            Err(ModelError::TooManyPanes)
        );
        let over = row_spec(vec![PaneSpec::default(); MAX_PANES_PER_TAB + 1]);
        assert_eq!(
            ws.open_tab_with(window, &over, true),
            Err(ModelError::Tree(TreeError::TooMany))
        );
        assert_eq!(
            ws.open_tab_with(unused_window(), &full, true),
            Err(ModelError::NoSuchWindow)
        );
        for broken in [
            window_spec(Vec::new(), 0),
            window_spec(vec![row_spec(vec![spec("a")])], 1),
            window_spec(vec![row_spec(Vec::new())], 0),
        ] {
            assert_eq!(
                ws.open_window_with(&broken),
                Err(ModelError::InvalidLayout),
                "{broken:?}"
            );
        }
        let empty = Layout {
            windows: Vec::new(),
        };
        assert_eq!(ws.open_layout(&empty), Err(ModelError::InvalidLayout));
        assert_eq!(format!("{ws:?}"), before);
        check(&ws);
    }

    /// A layout as an export makes it: in normal form, `focus` only past the
    /// first pane, sizes without a common divisor, jump slots used once.
    struct Generator {
        rng: Rng,
        jumps: Vec<u8>,
        names: u32,
    }

    impl Generator {
        fn pane(&mut self) -> PaneSpec {
            self.names += 1;
            let jump = (self.rng.below(3) == 0).then(|| self.jumps.pop()).flatten();
            PaneSpec {
                name: (self.rng.below(2) == 0).then(|| format!("pane {}", self.names)),
                color: (self.rng.below(3) == 0).then_some(Tint::Teal),
                jump,
                focus: false,
                shell: (self.rng.below(3) == 0).then(|| ShellRef::Profile("cmd".into())),
                cwd: (self.rng.below(3) == 0).then(|| format!(r"D:\work\{}", self.names)),
                run: (self.rng.below(3) == 0).then(|| format!("echo {}", self.names)),
            }
        }

        fn node(&mut self, depth: usize, not: Option<Axis>) -> layout::Node {
            if depth == 3 || self.rng.below(5) < 2 {
                return leaf_spec(self.pane());
            }
            let axis = match not {
                Some(Axis::Row) => Axis::Column,
                Some(Axis::Column) => Axis::Row,
                None => self.rng.pick(&[Axis::Row, Axis::Column]),
            };
            let count = 2 + self.rng.below(2);
            let mut children: Vec<layout::Child> = (0..count)
                .map(|_| layout::Child {
                    size: self.rng.pick(&[1, 2, 3, 7, 10_000]),
                    node: self.node(depth + 1, Some(axis)),
                })
                .collect();
            let gcd = children.iter().fold(0, |mut a, child| {
                let mut b = child.size;
                while b != 0 {
                    (a, b) = (b, a % b);
                }
                a
            });
            for child in &mut children {
                child.size /= gcd;
            }
            layout::Node::Split { axis, children }
        }

        fn tab(&mut self) -> TabSpec {
            let mut root = self.node(0, None);
            let panes = root.pane_count();
            let focus = self.rng.below(panes);
            if focus > 0 {
                set_focus(&mut root, &mut 0, focus);
            }
            TabSpec {
                name: (self.rng.below(2) == 0).then(|| "project-a".to_owned()),
                color: (self.rng.below(3) == 0).then_some(Tint::Red),
                root,
            }
        }

        fn layout(&mut self) -> Layout {
            let windows = (0..1 + self.rng.below(3))
                .map(|_| {
                    let tabs: Vec<TabSpec> =
                        (0..1 + self.rng.below(3)).map(|_| self.tab()).collect();
                    let active_tab = self.rng.below(tabs.len());
                    let size = (self.rng.below(2) == 0).then_some(CellSize {
                        columns: 120,
                        rows: 40,
                    });
                    WindowSpec {
                        size,
                        maximized: self.rng.below(3) == 0,
                        active_tab,
                        tabs,
                    }
                })
                .collect();
            Layout { windows }
        }
    }

    fn set_focus(node: &mut layout::Node, at: &mut usize, wanted: usize) {
        match node {
            layout::Node::Pane(pane) => {
                pane.focus = *at == wanted;
                *at += 1;
            }
            layout::Node::Split { children, .. } => {
                for child in children {
                    set_focus(&mut child.node, at, wanted);
                }
            }
        }
    }

    /// What the application knows about the windows and panes it opened from
    /// `layout`.
    fn exported(ws: &Workspace, opening: &Opening<'_>, layout: &Layout) -> Layout {
        let windows = |window: WindowId| {
            let at = opening.windows.iter().position(|w| w.window == window);
            let spec = &layout.windows[at.expect("opened")];
            WindowFacts {
                size: spec.size,
                maximized: spec.maximized,
            }
        };
        let panes: BTreeMap<PaneId, &PaneSpec> = opening
            .windows
            .iter()
            .flat_map(|window| &window.tabs)
            .flat_map(|tab| tab.panes.iter().copied())
            .collect();
        let panes = |pane: PaneId| {
            let spec = panes[&pane];
            PaneFacts {
                shell: spec.shell.clone(),
                cwd: spec.cwd.clone(),
                run: spec.run.clone(),
            }
        };
        ws.to_layout(None, &windows, &panes).expect("exports")
    }

    /// Opening a layout and exporting what is open gives an equal layout: every
    /// field of every window, tab and pane, sizes included. The layouts are
    /// such as an export makes them; others come back in that form.
    #[test]
    fn what_is_built_from_a_layout_is_exported_as_it_was() {
        let settings = Settings::default();
        for seed in 0..300 {
            let mut generator = Generator {
                rng: Rng(seed),
                jumps: (1..=9).collect(),
                names: 0,
            };
            let layout = generator.layout();
            let mut ws = Workspace::new();
            let opening = opened(&mut ws, |ws| ws.open_layout(&layout));
            for window in ws.windows() {
                for tab in &window.tabs {
                    assert_normal_form(&tab.tree);
                }
            }
            let out = exported(&ws, &opening, &layout);
            assert_eq!(out, layout, "seed {seed}");
            let text = layout::write(&out, &settings).expect("written");
            assert_eq!(layout::parse(text.as_bytes(), &settings), Ok(out));
        }
    }

    #[test]
    fn an_export_takes_one_window_and_the_whole_tree_of_a_zoomed_tab() {
        let mut ws = Workspace::new();
        let (first_window, ..) = window(&mut ws);
        let (second, tab, pane) = window(&mut ws);
        let new = split(&mut ws, pane, Side::Down);
        ws.toggle_zoom(new).expect("zooms");
        let windows = |_| WindowFacts::default();
        let panes = |_| PaneFacts::default();

        let out = ws
            .to_layout(Some(second), &windows, &panes)
            .expect("exports");
        assert_eq!(out.windows.len(), 1);
        let root = &out.windows[0].tabs[0].root;
        assert_eq!(root.pane_count(), order(&ws, tab).len());
        let layout::Node::Split { axis, children } = root else {
            panic!("no split");
        };
        assert_eq!(*axis, Axis::Column);
        // The focus is on the second pane in reading order.
        assert!(matches!(&children[1].node, layout::Node::Pane(p) if p.focus));

        let all = ws.to_layout(None, &windows, &panes).expect("exports");
        assert_eq!(all.windows.len(), 2);
        ws.close_window(first_window).expect("closes");
        assert_eq!(
            ws.to_layout(Some(first_window), &windows, &panes),
            Err(ModelError::NoSuchWindow)
        );
    }
}
