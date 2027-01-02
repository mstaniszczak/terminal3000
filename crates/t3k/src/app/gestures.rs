//! The mouse on the tab bar, the pane headers and the dividers: asks
//! [`super::pointer`] what a message means and does it, and sets the pointer
//! shown over the window. The header of a pane may be dragged into another
//! window, which [`super::crossing`] finds.

use t3k_core::command::Command;
use t3k_core::input::MouseButton;
use t3k_core::model::{Axis, PaneId, Rect, SplitId, TabId};

use super::App;
use super::commands::{self, Step};
use super::event::{InputEvent, MouseInput, MouseKind};
use super::keyboard::vk;
use super::pointer::{self, Act, DropTarget, Over, Shown, Spot, landing, outer};
use super::route::Route;
use crate::frame::chrome::{FindHit, TabHit};
use crate::platform::input;
use crate::platform::types::PointerShape;

impl App {
    /// Does what a mouse message means on the tab bar, a header or a divider,
    /// and returns where it goes among the panes.
    pub(super) fn chrome_mouse(&mut self, mouse: &MouseInput) -> Route {
        self.win.pointer = Some((mouse.x, mouse.y));
        let mut hit = self.win.hit(mouse.x, mouse.y);
        let mut double = None;
        if let MouseKind::Down(button) = mouse.kind {
            let pressed = self.win.presses.press(
                input::click_rules(),
                button,
                hit,
                (mouse.time, mouse.x, mouse.y),
            );
            (hit, double) = (pressed.hit, pressed.double);
        }
        let released = matches!(mouse.kind, MouseKind::Up(_));
        let over = match mouse.kind {
            MouseKind::Move | MouseKind::Up(_) if self.win.mouse.holds_header() => {
                self.header_over(mouse.x, mouse.y, released)
            }
            _ => Over::Home,
        };
        let at = Spot {
            x: mouse.x,
            y: mouse.y,
            hit,
            over,
        };
        let under = self.win.pane_under(mouse.x, mouse.y);
        // A search bar lies over its pane: the pane gets neither its presses
        // nor, with no button held, what moves over it. The wheel passes
        // through: over the bar it scrolls, and with Ctrl zooms, as over the
        // text.
        let bar = self
            .win
            .router
            .is_idle()
            .then(|| self.win.chrome.find_hit(mouse.x, mouse.y))
            .flatten();
        // What the user saw is what was hit, though storing a name may move it.
        if let MouseKind::Down(button) = mouse.kind
            && self.name_press(button, at)
        {
            return self.win.router.route(mouse.kind, None);
        }
        match (mouse.kind, bar) {
            (MouseKind::Down(button), Some((pane, part))) => {
                if button == MouseButton::Left {
                    self.click_search(pane, part);
                } else {
                    self.focus_id(pane);
                }
                return self.win.router.route(mouse.kind, None);
            }
            (MouseKind::Move, Some(_)) => return Route::default(),
            // A press in a pane gives it the keys.
            (MouseKind::Down(_), None) => {
                if let Some(pane) = under {
                    self.leave_search(pane);
                }
            }
            _ => {}
        }
        let cell = self.win.surface.metrics();
        let drag = input::drag_distance(self.win.window.dpi().unwrap_or(96));
        let win = &mut *self.win;
        let shown = win.shown_tab.map(|tab| Shown {
            solved: &win.solved,
            tab,
            cell: (cell.width, cell.height),
            drag,
        });
        let routed = pointer::message(
            &mut win.mouse,
            &mut win.router,
            mouse.kind,
            at,
            shown,
            under,
        );
        if let Some(act) = routed.act {
            self.perform_act(act);
            // After the first press has shown the tab or focused the pane; it
            // ends the drag of a header that the second one began.
            if let Some(target) = double {
                self.rename(target);
            }
        }
        routed.route
    }

    /// Where a dragged header would land has to be said again: what it was
    /// shown on has moved. The drag and its outline need not be in the same
    /// window.
    pub(super) fn forget_aim(&mut self) {
        for window in self.win.iter_mut() {
            window.mouse.forget_aim();
            if window.aim.take().is_some() {
                window.highlight();
            }
        }
        self.win.highlight();
        // Without an outline no drop is promised: the pointer of the drag says
        // so at once, though another window may be the one that was laid out.
        self.in_each_window(|app| {
            if app.win.mouse.drags_header() {
                app.update_cursor();
            }
        });
    }

    fn perform_act(&mut self, act: Act) {
        match act {
            Act::Nothing => {}
            Act::ShowTab(tab) => {
                if let Err(error) = self.activate_tab(tab) {
                    self.show_error(self.win.focus, error);
                }
            }
            Act::CloseTab(tab) => {
                // The command is for the tab of the pane it is given.
                let pane = self.workspace.tab(tab).map(|tab| tab.focus);
                if let Some(pane) = pane {
                    // A refusal is shown by the command itself.
                    let _ = self.run_command_for(pane, Command::TabClose);
                }
            }
            Act::NewTab => {
                let _ = self.run_command(Command::TabNew);
            }
            Act::MenuButton => self.click_menu_button(),
            Act::Menu(popup) => self.want_menu(popup, self.win.pointer),
            Act::Scroll(tabs) => {
                let before = self.win.chrome.first_tab();
                self.win.chrome.scroll(tabs);
                // The next message is for the bar as it is now.
                self.refresh_chrome();
                // A turn at the end of the bar moves nothing under the pointer.
                if self.win.chrome.first_tab() != before {
                    self.forget_aim();
                    // The tab being named may have left the bar.
                    self.end_naming(true);
                }
            }
            Act::Focus(pane) => self.focus_id(pane),
            Act::Drag {
                tab,
                split,
                index,
                to,
            } => self.drag_divider(tab, split, index, to),
            Act::Aim(pane, onto) => self.aim(pane, onto),
            Act::Drop { pane, onto } => self.drop_header(pane, onto),
        }
    }

    /// The panes learn their new sizes with the next frame, once, however often
    /// the divider moved before it.
    fn drag_divider(&mut self, tab: TabId, split: SplitId, index: usize, to: u32) {
        let geometry = self.geometry();
        let dragged = commands::drag(
            &mut self.workspace,
            &geometry,
            &self.win.solved,
            tab,
            split,
            index,
            to,
        );
        match dragged {
            // Laid out directly: the drag goes on over its own change.
            Ok(true) => self.arrange(),
            Ok(false) => {}
            Err(error) => self.show_error(self.win.focus, error),
        }
    }

    /// Outlines where the header of `pane` would land, in the window of that
    /// place and in no other, if it may be dropped there. A window whose
    /// outline stays as it was draws nothing.
    fn aim(&mut self, pane: PaneId, onto: Option<DropTarget>) {
        let shown = onto.and_then(|onto| {
            let there = self.window_of_target(onto)?;
            let outline = self.in_window(there, |app| app.outline_of(pane, onto))?;
            Some((there, outline?))
        });
        for window in self.win.iter_mut() {
            let aim = shown
                .filter(|&(there, _)| there == window.id)
                .map(|(_, rect)| rect);
            if aim != window.aim {
                window.aim = aim;
                window.highlight();
            }
        }
    }

    /// The outline of a drop onto a place of the window being served; `None`
    /// if it cannot take the pane.
    fn outline_of(&self, pane: PaneId, onto: DropTarget) -> Option<Rect> {
        commands::can_drop(&self.workspace, pane, onto, &self.geometry())
            .then(|| self.landing_of(onto))
            .flatten()
    }

    fn landing_of(&self, onto: DropTarget) -> Option<Rect> {
        let tab = self.win.shown_tab.and_then(|tab| self.workspace.tab(tab));
        let zoomed = tab.is_some_and(|tab| tab.zoomed.is_some());
        let pane = |id, side: Option<_>| {
            let place = self.win.solved.panes.iter().find(|place| place.id == id)?;
            // A drop ends the zoom, so that a side of the zoomed pane is not
            // where the pane would land: the whole says no more than the tab.
            Some(landing(outer(place), side.filter(|_| !zoomed)))
        };
        match onto {
            DropTarget::Swap(id) => pane(id, None),
            DropTarget::Beside(id, side) => pane(id, Some(side)),
            DropTarget::Tab(tab) => self
                .win
                .chrome
                .bar_area(&[TabHit::Tab(tab), TabHit::Close(tab)]),
            DropTarget::NewTab(_) => self.win.chrome.tab_bar(),
        }
    }

    fn drop_header(&mut self, pane: PaneId, onto: DropTarget) {
        self.forget_aim();
        let Some(there) = self.window_of_target(onto) else {
            return;
        };
        let Some(geometry) = self.in_window(there, |app| app.geometry()) else {
            return;
        };
        let across = there != self.win.id;
        // Another window that cannot take the pane showed no outline: nothing
        // happens there, and nothing is said.
        if across && !commands::can_drop(&self.workspace, pane, onto, &geometry) {
            return;
        }
        match commands::drop_pane(&mut self.workspace, pane, onto, &geometry) {
            Ok(Step::Change(mut change)) => {
                // As after a command that moves a pane into another window.
                if across {
                    change.raise = Some(there);
                }
                self.clear_refusals();
                self.enter_front_tabs(&change.effects, Some(pane));
                if let Err(error) = self.apply_change(change) {
                    self.show_error(self.win.focus, error);
                }
            }
            Ok(_) => {}
            Err(why) => self.refuse(pane, why),
        }
    }

    /// Ends what the mouse is doing on the chrome, without doing it.
    pub(super) fn cancel_gesture(&mut self) {
        self.win.mouse.cancel();
        self.clear_gesture_marks();
    }

    /// Takes away what showed a gesture that has ended.
    pub(super) fn clear_gesture_marks(&mut self) {
        self.forget_aim();
        self.update_cursor();
    }

    /// Esc while a header is dragged ends the drag with nothing dropped, and is
    /// not for the program. Returns whether the event was that.
    pub(super) fn escapes_drag(&mut self, event: &InputEvent) -> bool {
        let escape = matches!(event, InputEvent::Key(stroke) if stroke.vk == vk::ESCAPE);
        if !(escape && self.win.mouse.drags_header()) {
            return false;
        }
        // Nor are the repeats of the key if it is held on.
        self.win.keys.reset();
        self.cancel_gesture();
        true
    }

    /// Highlights what the pointer is over on the tab bar.
    pub(super) fn update_hover(&mut self) {
        let hit = self.win.pointer.map(|(x, y)| self.win.hit(x, y));
        let held = !self.win.router.is_idle();
        let hover = self.win.mouse.hover(hit, held);
        self.win.chrome.set_hover(hover);
    }

    /// Shows the pointer that fits what it is over or what it drags, and
    /// highlights what is under it.
    pub(super) fn update_cursor(&mut self) {
        self.update_hover();
        let hit = self.win.pointer.map(|(x, y)| self.win.hit(x, y));
        let held = !self.win.router.is_idle();
        let shape = match self.win.mouse.resize_axis(hit, held) {
            Some(Axis::Row) => PointerShape::SizeWE,
            Some(Axis::Column) => PointerShape::SizeNS,
            // The outline, in whichever window, says that a drop would move.
            None if self.win.mouse.drags_header() => {
                if self.win.iter().any(|window| window.aim.is_some()) {
                    PointerShape::Move
                } else {
                    PointerShape::No
                }
            }
            // Over the field of a search bar, unless a button is held that
            // was pressed elsewhere. A link is never looked for under a bar.
            None if !held
                && self.win.pointer.is_some_and(|(x, y)| {
                    matches!(self.win.chrome.find_hit(x, y), Some((_, FindHit::Field)))
                }) =>
            {
                PointerShape::Text
            }
            None if self.win.links.on_link() => PointerShape::Hand,
            None => PointerShape::Arrow,
        };
        self.win.window.set_cursor(shape);
    }

    /// The pointer the window shows over its client area.
    pub fn cursor(&self) -> PointerShape {
        self.win.window.cursor()
    }

    /// Where a dragged header is shown to land.
    pub fn drop_aim(&self) -> Option<Rect> {
        self.win.aim
    }

    /// Where the parts of the tab bar that are any of `hits` lie.
    pub fn bar_area(&mut self, hits: &[TabHit]) -> Option<Rect> {
        self.refresh_chrome();
        self.win.chrome.bar_area(hits)
    }
}
