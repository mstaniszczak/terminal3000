//! What the mouse means on the tab bar, the pane headers and the dividers: a
//! press, a move, a release or a turn of the wheel becomes an [`Act`], which
//! [`super::gestures`] carries out.
//!
//! A gesture belongs to the first button that goes down: what is pressed on the
//! chrome stays with it until the button is released, and nothing of it reaches
//! a pane. [`message`] shares the messages between the chrome and, by
//! [`super::route`], the panes.
//!
//! Only plain values and layouts: tested without a window. A move allocates
//! nothing.

use t3k_core::input::MouseButton;
use t3k_core::model::{Axis, Effects, PaneId, PanePlace, Side, Solved, SplitId, TabId, WindowId};

use super::control::ClickRules;
use super::event::{InputEvent, MouseKind};
use super::naming::{Target, named_at};
use super::popups::Popup;
use super::route::{MouseRouter, Route};
use crate::frame::PixelRect;
use crate::frame::chrome::{Hit, TabHit};
use crate::frame::grid;

/// One notch of the wheel, as `WM_MOUSEWHEEL` counts.
const NOTCH: i32 = 120;
/// A drop this close to an edge of a pane, as a share of its size, puts the
/// dragged pane on that side: a quarter.
const EDGE_SHARE: u64 = 4;

/// Where a dragged header would be dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropTarget {
    /// The two panes change places.
    Swap(PaneId),
    /// The dragged pane moves to this side of the other one.
    Beside(PaneId, Side),
    /// The dragged pane moves into another tab.
    Tab(TabId),
    /// The dragged pane moves into a new tab of another window.
    NewTab(WindowId),
}

/// Which window the pointer of a header drag is over. The window that was
/// pressed holds the mouse, so all messages are its own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Over {
    /// That window itself: its own layout says what the pointer means.
    #[default]
    Home,
    /// Not that one. What a drop there would do, in another window of the
    /// program; `None` where there is nothing to drop on.
    Away(Option<DropTarget>),
}

/// What the application has to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// The message is the chrome's and asks for nothing.
    Nothing,
    ShowTab(TabId),
    CloseTab(TabId),
    NewTab,
    /// A click on the button that opens the menu.
    MenuButton,
    /// The right button was clicked on a tab or a header.
    Menu(Popup),
    /// Scroll the tab bar by this many tabs, towards the end if positive.
    Scroll(i32),
    /// A header was pressed: its pane gets the focus.
    Focus(PaneId),
    /// The divider of a split of `tab` is to have its left or top edge at `to`.
    Drag {
        tab: TabId,
        split: SplitId,
        index: usize,
        to: u32,
    },
    /// Where a dragged header would be dropped has changed.
    Aim(PaneId, Option<DropTarget>),
    /// A dragged header was let go over `onto`.
    Drop {
        pane: PaneId,
        onto: DropTarget,
    },
}

/// What a button does when it is released over what it was pressed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Click {
    /// The close mark of a tab, or a middle click on it.
    Close(TabId),
    New,
    MenuButton,
    /// The right button on a tab or a header, whose menu opens when it is
    /// released, so that the loop of the menu takes no release away.
    Menu(Popup),
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Gesture {
    /// No button of the chrome is down, or its press has done all it does.
    #[default]
    Idle,
    Click {
        button: MouseButton,
        click: Click,
    },
    Divider {
        tab: TabId,
        split: SplitId,
        index: usize,
        axis: Axis,
        /// How far into the line, or beside it, the press was.
        grab: i64,
        /// The position last asked for, so that it is asked once.
        asked: Option<u32>,
    },
    Header {
        tab: TabId,
        pane: PaneId,
        /// Where it was pressed.
        from: (i32, i32),
        /// It has moved far enough to be a drag and not a click.
        dragged: bool,
        aim: Option<DropTarget>,
        /// What showed where it would land is gone, so that it must not be
        /// dropped before a move has said it again.
        stale: bool,
    },
}

/// The layout the window shows.
#[derive(Debug, Clone, Copy)]
pub struct Shown<'a> {
    pub solved: &'a Solved,
    /// The active tab.
    pub tab: TabId,
    /// Width and height of a cell.
    pub cell: (u32, u32),
    /// How far, across and down, the pointer may move from where a header was
    /// pressed before that is a drag.
    pub drag: (u32, u32),
}

/// A left press on the label of a tab or on a header, as the presses after it
/// have to know it.
#[derive(Debug, Clone, Copy)]
struct Last {
    on: Target,
    /// Time of the message in milliseconds; it wraps around.
    time: u32,
    x: i32,
    y: i32,
    /// It was the second of a pair, so that a third one starts over.
    paired: bool,
}

/// What a press counts as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pressed {
    /// What it is on, which need not be what is drawn there.
    pub hit: Hit,
    /// What it asks to name, being the second of a double click.
    pub double: Option<Target>,
}

/// The one record of the last press, by which a double click is found. A narrow
/// tab has a close mark only while it is shown, so showing it can put the mark
/// under the pointer, and a hand can slip from the label onto it: a press on the mark
/// that would be the second of a double click on the tab is a press on the tab,
/// and closes nothing.
#[derive(Debug, Default)]
pub struct Presses {
    last: Option<Last>,
}

impl Presses {
    /// Takes note of the press of a button on `hit`. A press of another button
    /// than the left one, or of the left one elsewhere, ends a pair.
    pub fn press(
        &mut self,
        rules: ClickRules,
        button: MouseButton,
        hit: Hit,
        (time, x, y): (u32, i32, i32),
    ) -> Pressed {
        let last = self.last.take();
        if button != MouseButton::Left {
            return Pressed { hit, double: None };
        }
        // What the system would count as the second press of a double click.
        let last = last.filter(|last| {
            time.wrapping_sub(last.time) <= rules.time_ms
                && x.abs_diff(last.x) <= rules.width.unsigned_abs() / 2
                && y.abs_diff(last.y) <= rules.height.unsigned_abs() / 2
        });
        let hit = match (hit, last) {
            (Hit::Tabs(TabHit::Close(id)), Some(last)) if last.on == Target::Tab(id) => {
                Hit::Tabs(TabHit::Tab(id))
            }
            _ => hit,
        };
        let on = named_at(hit);
        let same = last.filter(|last| Some(last.on) == on);
        let double = on.filter(|_| same.is_some_and(|last| !last.paired));
        self.last = on.map(|on| Last {
            on,
            time,
            x,
            y,
            paired: double.is_some(),
        });
        Pressed { hit, double }
    }
}

/// A point of the client area with what is under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spot {
    pub x: i32,
    pub y: i32,
    pub hit: Hit,
    pub over: Over,
}

/// What the mouse is doing on the chrome of one window.
#[derive(Debug, Default, Clone, Copy)]
pub struct ChromeMouse {
    gesture: Gesture,
    /// What the wheel over the tab bar has turned beyond whole notches.
    wheel: i32,
}

impl ChromeMouse {
    /// The first button goes down. `None` when the press is not the chrome's.
    pub fn press(&mut self, button: MouseButton, at: Spot, shown: Shown<'_>) -> Option<Act> {
        self.gesture = Gesture::Idle;
        let left = button == MouseButton::Left;
        let middle = button == MouseButton::Middle;
        let right = button == MouseButton::Right;
        let act = match at.hit {
            Hit::Tabs(hit) => match hit {
                TabHit::Tab(id) if left => Act::ShowTab(id),
                TabHit::ScrollLeft if left => Act::Scroll(-1),
                TabHit::ScrollRight if left => Act::Scroll(1),
                TabHit::Tab(id) | TabHit::Close(id) if middle => {
                    self.clicking(button, Click::Close(id))
                }
                TabHit::Close(id) if left => self.clicking(button, Click::Close(id)),
                TabHit::New if left => self.clicking(button, Click::New),
                TabHit::Menu if left => self.clicking(button, Click::MenuButton),
                TabHit::Tab(id) | TabHit::Close(id) if right => {
                    self.clicking(button, Click::Menu(Popup::Tab(id)))
                }
                _ => Act::Nothing,
            },
            Hit::Header(pane) => {
                if left {
                    self.gesture = Gesture::Header {
                        tab: shown.tab,
                        pane,
                        from: (at.x, at.y),
                        dragged: false,
                        aim: None,
                        stale: false,
                    };
                } else if right {
                    self.clicking(button, Click::Menu(Popup::Pane(pane)));
                }
                Act::Focus(pane)
            }
            // Only the left button drags; another one is for the pane whose
            // margin it went down in.
            Hit::Divider { .. } if !left => return None,
            Hit::Divider { split, index, axis } => {
                if let Some(line) = divider(shown.solved, split, index) {
                    self.gesture = Gesture::Divider {
                        tab: shown.tab,
                        split,
                        index,
                        axis,
                        grab: i64::from(along(axis, at.x, at.y)) - i64::from(start(axis, line)),
                        asked: None,
                    };
                }
                Act::Nothing
            }
            Hit::Pane(_) | Hit::Nothing => return None,
        };
        Some(act)
    }

    fn clicking(&mut self, button: MouseButton, click: Click) -> Act {
        self.gesture = Gesture::Click { button, click };
        Act::Nothing
    }

    /// The pointer moves. `held` says that a button is down. `None` when the
    /// move is not the chrome's.
    pub fn motion(&mut self, at: Spot, held: bool, shown: Shown<'_>) -> Option<Act> {
        match self.gesture {
            Gesture::Idle => {
                // Over a line that can be dragged the pointer is the chrome's.
                let hover = !held && matches!(at.hit, Hit::Divider { .. });
                hover.then_some(Act::Nothing)
            }
            Gesture::Click { .. } => Some(Act::Nothing),
            Gesture::Divider { .. } => Some(self.drag(at, shown)),
            Gesture::Header {
                tab,
                pane,
                from,
                dragged,
                aim,
                ..
            } => {
                if !dragged && !moved_far(from, at, shown.drag) {
                    return Some(Act::Nothing);
                }
                let now = drop_target(at, shown, tab, pane);
                self.gesture = Gesture::Header {
                    tab,
                    pane,
                    from,
                    dragged: true,
                    aim: now,
                    stale: false,
                };
                if now == aim {
                    return Some(Act::Nothing);
                }
                Some(Act::Aim(pane, now))
            }
        }
    }

    /// Where the dragged divider is to go, in whole cells from where it is.
    fn drag(&mut self, at: Spot, shown: Shown<'_>) -> Act {
        let Gesture::Divider {
            tab,
            split,
            index,
            axis,
            grab,
            asked,
        } = &mut self.gesture
        else {
            return Act::Nothing;
        };
        // Gone with a zoom, another tab or a change of the tree: the rest of
        // the drag does nothing.
        let line = divider(shown.solved, *split, *index).filter(|_| shown.tab == *tab);
        let Some(line) = line else {
            self.gesture = Gesture::Idle;
            return Act::Nothing;
        };
        let cell = match axis {
            Axis::Row => shown.cell.0,
            Axis::Column => shown.cell.1,
        };
        let cell = i64::from(cell.max(1));
        let now = i64::from(start(*axis, line));
        let wanted = i64::from(along(*axis, at.x, at.y)) - *grab;
        let cells = (wanted - now + cell / 2).div_euclid(cell);
        let to = (now + cells * cell).clamp(0, i64::from(u32::MAX));
        let to = u32::try_from(to).unwrap_or(u32::MAX);
        if *asked == Some(to) {
            return Act::Nothing;
        }
        *asked = Some(to);
        if i64::from(to) == now {
            return Act::Nothing;
        }
        Act::Drag {
            tab: *tab,
            split: *split,
            index: *index,
            to,
        }
    }

    /// A button is released. `None` when no gesture ends with it.
    pub fn release(&mut self, button: MouseButton, at: Spot, shown: Shown<'_>) -> Option<Act> {
        let act = match self.gesture {
            Gesture::Idle => return None,
            Gesture::Click {
                button: pressed,
                click,
            } => {
                if button != pressed {
                    return Some(Act::Nothing);
                }
                match (click, at.hit) {
                    (Click::Close(id), Hit::Tabs(TabHit::Close(over))) if over == id => {
                        Act::CloseTab(id)
                    }
                    // A middle click closes wherever on the tab it is.
                    (Click::Close(id), Hit::Tabs(TabHit::Tab(over)))
                        if over == id && button == MouseButton::Middle =>
                    {
                        Act::CloseTab(id)
                    }
                    (Click::New, Hit::Tabs(TabHit::New)) => Act::NewTab,
                    (Click::MenuButton, Hit::Tabs(TabHit::Menu)) => Act::MenuButton,
                    (
                        Click::Menu(popup @ Popup::Tab(id)),
                        Hit::Tabs(TabHit::Tab(over) | TabHit::Close(over)),
                    ) if over == id => Act::Menu(popup),
                    (Click::Menu(popup @ Popup::Pane(id)), Hit::Header(over)) if over == id => {
                        Act::Menu(popup)
                    }
                    _ => Act::Nothing,
                }
            }
            Gesture::Divider { .. } => {
                if button != MouseButton::Left {
                    return Some(Act::Nothing);
                }
                // The last move may not have been to where it is let go.
                self.drag(at, shown)
            }
            Gesture::Header {
                tab,
                pane,
                from,
                dragged,
                aim,
                stale,
            } => {
                if button != MouseButton::Left {
                    return Some(Act::Nothing);
                }
                // A click, or what would be dropped on is not shown.
                let drop = !stale && (dragged || moved_far(from, at, shown.drag));
                let onto = drop.then(|| drop_target(at, shown, tab, pane)).flatten();
                match onto {
                    Some(onto) => Act::Drop { pane, onto },
                    None if aim.is_some() => Act::Aim(pane, None),
                    None => Act::Nothing,
                }
            }
        };
        self.gesture = Gesture::Idle;
        Some(act)
    }

    /// The wheel turns over the tab bar, which scrolls by a tab a notch: away
    /// from the user towards the start.
    pub fn wheel(&mut self, delta: i16) -> Act {
        let delta = i32::from(delta);
        // A change of direction starts over.
        if self.wheel.signum() * delta.signum() < 0 {
            self.wheel = 0;
        }
        self.wheel = self.wheel.saturating_add(delta);
        let notches = self.wheel / NOTCH;
        self.wheel %= NOTCH;
        match notches {
            0 => Act::Nothing,
            _ => Act::Scroll(-notches),
        }
    }

    /// Whether nothing of the chrome is held or dragged.
    pub fn is_idle(&self) -> bool {
        matches!(self.gesture, Gesture::Idle)
    }

    /// Whether the header of a pane is held, dragged or not yet.
    pub fn holds_header(&self) -> bool {
        matches!(self.gesture, Gesture::Header { .. })
    }

    /// Whether the header of a pane is being dragged.
    pub fn drags_header(&self) -> bool {
        matches!(self.gesture, Gesture::Header { dragged: true, .. })
    }

    /// Ends what is going on: the mouse was taken away, or what it was about
    /// has changed. Nothing is dropped.
    pub fn cancel(&mut self) {
        self.gesture = Gesture::Idle;
    }

    /// The drop that was shown is not shown any more, as what it was shown on
    /// has moved. The next move says again where it would go; a release before
    /// that drops nothing. A press that is not a drag yet has shown nothing,
    /// and is left as it is.
    pub fn forget_aim(&mut self) {
        if let Gesture::Header {
            dragged: true,
            aim,
            stale,
            ..
        } = &mut self.gesture
        {
            *aim = None;
            *stale = true;
        }
    }

    /// The part of the tab bar to highlight, with the pointer at `hit`: none
    /// while something is dragged or a button that went down elsewhere is held.
    pub fn hover(&self, hit: Option<Hit>, held: bool) -> Option<TabHit> {
        let free = match self.gesture {
            Gesture::Idle => !held,
            Gesture::Click { .. } => true,
            Gesture::Divider { .. } | Gesture::Header { .. } => false,
        };
        match hit {
            Some(Hit::Tabs(hit)) if free => Some(hit),
            _ => None,
        }
    }

    /// The axis of the split whose divider the pointer is to show it can move:
    /// that of a drag, or else of the line under a pointer with no button down.
    pub fn resize_axis(&self, hit: Option<Hit>, held: bool) -> Option<Axis> {
        match (self.gesture, hit) {
            (Gesture::Divider { axis, .. }, _) => Some(axis),
            (_, Some(Hit::Divider { axis, .. })) if !held => Some(axis),
            _ => None,
        }
    }
}

/// What became of one mouse message.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Routed {
    /// What the chrome does, if the message is its.
    pub act: Option<Act>,
    /// Where it goes among the panes.
    pub route: Route,
}

/// Shares one mouse message between the chrome and the panes. `shown` is `None`
/// while there is no tab; `under` is the pane under the pointer.
pub fn message(
    chrome: &mut ChromeMouse,
    router: &mut MouseRouter,
    kind: MouseKind,
    at: Spot,
    shown: Option<Shown<'_>>,
    under: Option<PaneId>,
) -> Routed {
    let held = !router.is_idle();
    let act = shown.and_then(|shown| match kind {
        // A further button belongs to the drag that runs.
        MouseKind::Down(_) if held => None,
        MouseKind::Down(button) => chrome.press(button, at, shown),
        MouseKind::Move => chrome.motion(at, held, shown),
        MouseKind::Up(button) => chrome.release(button, at, shown),
        // The wheel over the bar scrolls it, unless a pane has the mouse.
        MouseKind::Wheel { delta, .. } => {
            (matches!(at.hit, Hit::Tabs(_)) && !router.in_pane()).then(|| chrome.wheel(delta))
        }
    });
    // What the chrome takes is under no pane.
    let under = under.filter(|_| act.is_none());
    Routed {
        act,
        route: router.route(kind, under),
    }
}

/// Takes over an event that is not a mouse message. Returns whether it took the
/// mouse or the focus away, which ends what the mouse is doing with nothing
/// dropped.
pub fn interrupted(chrome: &mut ChromeMouse, router: &mut MouseRouter, event: &InputEvent) -> bool {
    match event {
        InputEvent::CaptureLost => router.reset(),
        // The buttons stay down for the panes, which are told about the focus.
        InputEvent::FocusLost => {}
        InputEvent::Key(_)
        | InputEvent::KeyUp(_)
        | InputEvent::Text { .. }
        | InputEvent::Mouse(_)
        | InputEvent::PointerLeft => return false,
    }
    chrome.cancel();
    true
}

/// Whether a change of the model ends what the mouse is doing on the chrome:
/// whatever lays the window out anew, or adds or removes panes, moves what the
/// gesture is about.
pub fn ends_gesture(effects: &Effects, new: &[PaneId]) -> bool {
    !new.is_empty() || !effects.closed_panes.is_empty() || !effects.relayout.is_empty()
}

/// The pane a press at a point gives the focus to: that of a header, or the one
/// under it. A press on the tab bar, or one that takes a divider, moves no
/// focus. `under` is the pane at the point.
pub fn focus_target(hit: Hit, kind: MouseKind, under: Option<PaneId>) -> Option<PaneId> {
    match hit {
        Hit::Header(pane) => Some(pane),
        Hit::Tabs(_) => None,
        Hit::Divider { .. } if kind == MouseKind::Down(MouseButton::Left) => None,
        Hit::Divider { .. } | Hit::Pane(_) | Hit::Nothing => under,
    }
}

/// Whether `at` is further from `from` than a click may move.
fn moved_far(from: (i32, i32), at: Spot, limit: (u32, u32)) -> bool {
    from.0.abs_diff(at.x) > limit.0 || from.1.abs_diff(at.y) > limit.1
}

fn divider(solved: &Solved, split: SplitId, index: usize) -> Option<PixelRect> {
    solved
        .dividers
        .iter()
        .find(|line| line.split == split && line.index == index)
        .map(|line| line.rect)
}

/// The coordinate of a point that a divider of a split of `axis` moves along.
fn along(axis: Axis, x: i32, y: i32) -> i32 {
    match axis {
        Axis::Row => x,
        Axis::Column => y,
    }
}

fn start(axis: Axis, rect: PixelRect) -> u32 {
    match axis {
        Axis::Row => rect.x,
        Axis::Column => rect.y,
    }
}

/// A pane with its header.
pub fn outer(place: &PanePlace) -> PixelRect {
    place.header.map_or(place.body, |header| PixelRect {
        height: header.height.saturating_add(place.body.height),
        ..header
    })
}

/// The side of `rect` that a point of it is near enough to, `None` in the
/// middle. In a corner the edge that is nearer for the size of `rect` wins.
fn zone(rect: PixelRect, x: u32, y: u32) -> Option<Side> {
    let left = u64::from(x.saturating_sub(rect.x));
    let top = u64::from(y.saturating_sub(rect.y));
    let width = u64::from(rect.width);
    let height = u64::from(rect.height);
    let edges = [
        (left, width, Side::Left),
        (width.saturating_sub(left + 1), width, Side::Right),
        (top, height, Side::Up),
        (height.saturating_sub(top + 1), height, Side::Down),
    ];
    edges
        .into_iter()
        .filter(|&(distance, size, _)| distance * EDGE_SHARE < size)
        // Shares compared without dividing.
        .min_by(|a, b| (a.0 * b.1).cmp(&(b.0 * a.1)))
        .map(|(_, _, side)| side)
}

/// The part of a pane at `rect` that a drop on `side` of it would take, all of
/// it for a swap.
pub fn landing(rect: PixelRect, side: Option<Side>) -> PixelRect {
    let (width, height) = (rect.width / 2, rect.height / 2);
    match side {
        None => rect,
        Some(Side::Left) => PixelRect { width, ..rect },
        Some(Side::Right) => PixelRect {
            x: rect.x.saturating_add(rect.width - width),
            width,
            ..rect
        },
        Some(Side::Up) => PixelRect { height, ..rect },
        Some(Side::Down) => PixelRect {
            y: rect.y.saturating_add(rect.height - height),
            height,
            ..rect
        },
    }
}

/// Where the header of `pane`, a pane of `tab`, would be dropped from `at`:
/// onto another pane of that tab, onto another tab, or where [`Over::Away`]
/// says. Nowhere once the pane is not shown any more.
fn drop_target(at: Spot, shown: Shown<'_>, tab: TabId, pane: PaneId) -> Option<DropTarget> {
    let places = &shown.solved.panes;
    if shown.tab != tab || !places.iter().any(|place| place.id == pane) {
        return None;
    }
    if let Over::Away(there) = at.over {
        return there;
    }
    if let Hit::Tabs(hit) = at.hit {
        return match hit {
            TabHit::Tab(id) | TabHit::Close(id) if id != tab => Some(DropTarget::Tab(id)),
            _ => None,
        };
    }
    let (target, on_it) = on_pane(places, at.x, at.y)?;
    (target != pane).then_some(on_it)
}

/// Where a header dragged from another window would be dropped at a point of
/// `window`, whose shown panes are at `places`: onto a tab of its bar, into a
/// new tab from the rest of the bar, or onto one of its panes. `hit` is what
/// the chrome of that window says is there.
pub fn arrival(
    window: WindowId,
    hit: Hit,
    places: &[PanePlace],
    (x, y): (i32, i32),
) -> Option<DropTarget> {
    match hit {
        Hit::Tabs(TabHit::Tab(id) | TabHit::Close(id)) => Some(DropTarget::Tab(id)),
        Hit::Tabs(_) => Some(DropTarget::NewTab(window)),
        _ => on_pane(places, x, y).map(|(_, on_it)| on_it),
    }
}

/// The pane at a point, header included, and what a drop there does to it.
fn on_pane(places: &[PanePlace], x: i32, y: i32) -> Option<(PaneId, DropTarget)> {
    let (x, y) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
    let (target, rect) =
        places
            .iter()
            .map(|place| (place.id, outer(place)))
            .find(|(_, rect)| {
                (rect.x..rect.x.saturating_add(rect.width)).contains(&x)
                    && (rect.y..rect.y.saturating_add(rect.height)).contains(&y)
            })?;
    let on_it = match zone(rect, x, y) {
        Some(side) => DropTarget::Beside(target, side),
        None => DropTarget::Swap(target),
    };
    Some((target, on_it))
}

/// The place in the reading order of the shown pane under a point, `bodies`
/// being where their cells are and `tab_bar` whether there is a tab bar. `hit`
/// is what the chrome says is there.
///
/// The tab bar and the headers belong to no pane, nor does a line between
/// panes. A pane that is alone takes every other point, so that the wheel turned
/// over the title bar scrolls it too, but not the line under the tab bar.
pub fn pane_under(
    hit: Hit,
    tab_bar: bool,
    mut bodies: impl ExactSizeIterator<Item = PixelRect>,
    x: i32,
    y: i32,
) -> Option<usize> {
    if matches!(hit, Hit::Tabs(_) | Hit::Header(_)) {
        return None;
    }
    if bodies.len() == 1 {
        let body = bodies.next()?;
        let above = u32::try_from(y).is_ok_and(|y| y < body.y);
        return (!(tab_bar && above)).then_some(0);
    }
    grid::pane_at(bodies, x, y)
}

#[cfg(test)]
mod tests;
