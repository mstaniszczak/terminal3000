//! The links of the panes under the pointer: while Ctrl is held, the one the
//! pointer is on is underlined and the pointer is a hand, and a Ctrl+click
//! opens it in the browser. [`t3k_core::link_at`] says what a link is. While a
//! hyperlink of a program is underlined, a row of the pane says where it leads.
//!
//! Nothing is looked for while Ctrl is not held. While it is, the terminal is
//! looked at when the pointer comes to another cell and when the pane under it
//! is copied or laid out anew.

use t3k_core::alacritty_terminal::index::{Column, Line, Point};
use t3k_core::input::{Mods, MouseButton};
use t3k_core::model::PaneId;
use t3k_core::{Link, link_at};

use super::App;
use super::control::View;
use super::event::{InputEvent, MouseInput, MouseKind};
use crate::frame::chrome::Hit;
use crate::platform::{input, shell};

/// Most addresses a [`Browser::Recorded`] keeps.
const MAX_RECORDED: usize = 64;

/// What the address of a clicked link is handed to.
#[derive(Debug)]
pub(super) enum Browser {
    /// Nothing is started; the addresses are kept here. Every application is
    /// made with this one, so that only the program of the user, which puts
    /// [`Browser::System`] in its place, can start anything.
    Recorded(Vec<String>),
    /// The browser of the user.
    System,
}

/// A cell of the screen of a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell {
    pane: PaneId,
    col: u16,
    row: u16,
}

/// A Ctrl+click on a link whose button is still down.
#[derive(Debug)]
struct Pressed {
    address: String,
    /// Where the button went down.
    from: (i32, i32),
}

/// The link that is underlined.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    pane: PaneId,
    link: Link,
    /// For a hyperlink, whose address the text need not show: the row of the
    /// pointer, which that address keeps off.
    keep_off: Option<u16>,
}

/// What the pointer of one window has to do with links.
#[derive(Debug, Default)]
pub(super) struct LinkPointer {
    /// Ctrl alone was held at the last key or mouse message.
    ctrl: bool,
    /// The cell that was looked at last: the pointer is on it with Ctrl held.
    looked: Option<Cell>,
    /// The link that is underlined, which is the one of that cell.
    shown: Option<Shown>,
    pressed: Option<Pressed>,
}

impl LinkPointer {
    /// Whether the pointer is on a link with Ctrl held.
    pub(super) fn on_link(&self) -> bool {
        self.shown.is_some()
    }

    /// Whether what is under the pointer is a cell of `pane`.
    pub(super) fn looks_at(&self, pane: PaneId) -> bool {
        self.looked.is_some_and(|cell| cell.pane == pane)
    }
}

/// Ctrl with nothing else: with Alt it is AltGr, with Shift the mouse is for
/// the selection.
fn ctrl_alone(mods: Mods) -> bool {
    mods.ctrl && !(mods.alt || mods.shift || mods.win)
}

/// The column and row of the grid of a pane under a point of the client area;
/// `None` beside the grid.
fn cell_under(view: &View, x: i32, y: i32) -> Option<(u16, u16)> {
    let along = |at: i32, start: u32, length: u32, cell: u32, count: u16| {
        let inside = u32::try_from(i64::from(at) - i64::from(start)).ok()?;
        let index = u16::try_from(inside / cell.max(1)).ok()?;
        (inside < length && index < count).then_some(index)
    };
    let (pane, cell) = (view.pane, view.cell);
    let col = along(x, pane.x, pane.width, cell.width, view.grid.0)?;
    let row = along(y, pane.y, pane.height, cell.height, view.grid.1)?;
    Some((col, row))
}

impl App {
    /// Takes note of what an event says of Ctrl and of a press, before
    /// anything uses it up. What a mouse message does with a link is for
    /// [`App::link_mouse`].
    pub(super) fn hear_for_links(&mut self, event: &InputEvent) {
        match event {
            InputEvent::Key(stroke) | InputEvent::KeyUp(stroke) => {
                self.win.links.ctrl = ctrl_alone(stroke.mods);
                self.follow_link();
            }
            InputEvent::Mouse(mouse) => {
                self.win.links.ctrl = ctrl_alone(mouse.mods);
                // At once, whatever becomes of the message.
                if !self.win.links.ctrl {
                    self.follow_link();
                }
            }
            // The releases of Ctrl and of the button may go to another window.
            InputEvent::FocusLost => {
                self.win.links.ctrl = false;
                self.win.links.pressed = None;
                self.relook_link();
            }
            InputEvent::CaptureLost => {
                self.win.links.pressed = None;
                self.relook_link();
            }
            InputEvent::Text { .. } | InputEvent::PointerLeft => {}
        }
    }

    /// Takes a mouse message that belongs to a Ctrl+click on a link: neither
    /// the program of the pane nor the selection hears of it. Returns whether
    /// it did.
    pub(super) fn link_mouse(&mut self, mouse: &MouseInput) -> bool {
        if self.win.links.pressed.is_none() {
            return self.link_press(mouse);
        }
        self.win.pointer = Some((mouse.x, mouse.y));
        match mouse.kind {
            MouseKind::Up(MouseButton::Left) => {
                let dpi = self.win.window.dpi().unwrap_or(96);
                let (width, height) = input::drag_distance(dpi);
                // Moving away before letting go takes the click back.
                if let Some(pressed) = self.win.links.pressed.take()
                    && pressed.from.0.abs_diff(mouse.x) <= width
                    && pressed.from.1.abs_diff(mouse.y) <= height
                {
                    self.open_address(&pressed.address);
                }
                // What was left alone while the button was down.
                self.relook_link();
                true
            }
            // The release got lost.
            MouseKind::Down(MouseButton::Left) => {
                self.win.links.pressed = None;
                self.relook_link();
                self.link_press(mouse)
            }
            _ => true,
        }
    }

    fn link_press(&mut self, mouse: &MouseInput) -> bool {
        let press = mouse.kind == MouseKind::Down(MouseButton::Left);
        if !(press && self.win.links.ctrl && self.win.router.is_idle()) {
            return false;
        }
        self.win.pointer = Some((mouse.x, mouse.y));
        // What is underlined is what is opened.
        self.follow_link();
        let Some(Shown { pane, link, .. }) = self.win.links.shown.clone() else {
            return false;
        };
        self.win.links.pressed = Some(Pressed {
            address: link.address,
            from: (mouse.x, mouse.y),
        });
        // As with any other press beside a name being typed, and on a pane:
        // a search bar gives up the keys.
        self.end_naming(true);
        self.focus_id(pane);
        self.leave_search(pane);
        true
    }

    /// The cell whose link would be underlined: the one under the pointer
    /// while Ctrl is held and no button is down.
    fn link_cell(&self) -> Option<Cell> {
        let free = self.win.router.is_idle() && self.win.mouse.is_idle();
        if !(self.win.links.ctrl && free) {
            return None;
        }
        let (x, y) = self.win.pointer?;
        // A search bar lies over its pane, and over any link there.
        let beside = !matches!(self.win.hit(x, y), Hit::Pane(_) | Hit::Nothing);
        if beside || self.win.chrome.find_hit(x, y).is_some() {
            return None;
        }
        let pane = self.win.pane_under(x, y)?;
        let (col, row) = cell_under(&self.win.view(pane)?, x, y)?;
        Some(Cell { pane, col, row })
    }

    fn link_in(&self, cell: Cell) -> Option<Link> {
        let slot = self.win.panes.get(cell.pane)?;
        // A message of the pane is over the text of that row.
        if slot.screen.is_covered(cell.row) {
            return None;
        }
        let found = slot.pane.read_term(|term| {
            let offset = i32::try_from(term.grid().display_offset()).ok()?;
            let line = Line(i32::from(cell.row).checked_sub(offset)?);
            link_at(term, Point::new(line, Column(usize::from(cell.col))))
        });
        found.flatten()
    }

    /// Takes over that the pointer or Ctrl may have moved: nothing is done
    /// while the pointer stays on its cell, Ctrl is not held, or a link is
    /// pressed, which leaves what is underlined as it was.
    pub(super) fn follow_link(&mut self) {
        if self.win.links.pressed.is_some() {
            return;
        }
        let cell = self.link_cell();
        if cell != self.win.links.looked {
            self.look_for_link(cell);
        }
    }

    /// Looks again although the pointer has not moved: the text or the layout
    /// under it may have changed. Not while a link is pressed.
    pub(super) fn relook_link(&mut self) {
        if self.win.links.pressed.is_some() {
            return;
        }
        let cell = self.link_cell();
        if cell.is_some() || self.win.links.looked.is_some() {
            self.look_for_link(cell);
        }
    }

    fn look_for_link(&mut self, cell: Option<Cell>) {
        self.win.links.looked = cell;
        let found = cell.and_then(|cell| {
            let link = self.link_in(cell)?;
            Some(Shown {
                pane: cell.pane,
                keep_off: link.hyperlink.then_some(cell.row),
                link,
            })
        });
        if found == self.win.links.shown {
            return;
        }
        let before = std::mem::replace(&mut self.win.links.shown, found.clone());
        let now = found.as_ref().map(|shown| shown.pane);
        if let Some(before) = before
            && now != Some(before.pane)
        {
            self.mark_link(before.pane, None);
        }
        if let Some(shown) = &found {
            self.mark_link(shown.pane, Some(shown));
        }
        self.update_cursor();
    }

    /// Gives a pane, in whichever window it is by now, what to show of a link:
    /// the cells to underline and the address of a hyperlink.
    fn mark_link(&mut self, pane: PaneId, shown: Option<&Shown>) {
        let span = shown.map(|shown| (shown.link.start, shown.link.end));
        let address = shown.and_then(|shown| Some((shown.link.address.as_str(), shown.keep_off?)));
        for window in self.win.iter_mut() {
            if let Some(slot) = window.panes.get_mut(pane) {
                let underlined = slot.screen.set_link(span);
                let addressed = slot.screen.set_address(address);
                if underlined || addressed {
                    slot.schedule.view_changed = true;
                }
            }
        }
    }

    /// Hands the address of a clicked link to the browser, or says over the
    /// focused pane why not.
    fn open_address(&mut self, address: &str) {
        let opened = match &mut self.browser {
            Browser::Recorded(addresses) => shell::check_link(address).map(|()| {
                if addresses.len() < MAX_RECORDED {
                    addresses.push(address.to_owned());
                }
            }),
            Browser::System => {
                let notifier = self.hub.notifier();
                shell::open_link(address, move |error| notifier.tell(error)).and_then(|started| {
                    if started {
                        Ok(())
                    } else {
                        Err("a link is still being opened".to_owned())
                    }
                })
            }
        };
        if let Err(error) = opened {
            self.show_error(self.win.focus, error);
        }
    }

    /// The link that is underlined in the window, for the developer commands.
    pub fn hovered_link(&self) -> Option<&Link> {
        self.win.links.shown.as_ref().map(|shown| &shown.link)
    }

    /// The addresses that were not opened because nothing is, for the
    /// developer commands.
    pub fn opened_links(&self) -> &[String] {
        match &self.browser {
            Browser::Recorded(addresses) => addresses,
            Browser::System => &[],
        }
    }
}

#[cfg(test)]
mod tests;
