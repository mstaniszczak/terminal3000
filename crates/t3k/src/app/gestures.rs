//! The mouse on the tab bar, the pane headers and the dividers: asks
//! [`super::pointer`] what a message means and does it, and sets the pointer
//! shown over the window.

use t3k_core::command::Command;
use t3k_core::input::MouseButton;
use t3k_core::model::{Axis, PaneId, Rect, SplitId, TabId};

use super::App;
use super::commands::{self, Step};
use super::event::{MouseInput, MouseKind};
use super::pointer::{self, Act, DropTarget, Shown, Spot, TabShown, landing, outer};
use super::route::Route;
use crate::frame::chrome::TabHit;
use crate::win32::input;
use crate::win32::window::CursorShape;

impl App {
    /// Does what a mouse message means on the tab bar, a header or a divider,
    /// and returns where it goes among the panes.
    pub(super) fn chrome_mouse(&mut self, mouse: &MouseInput) -> Route {
        self.win.pointer = Some((mouse.x, mouse.y));
        let mut hit = self.win.hit(mouse.x, mouse.y);
        let pressed = matches!(mouse.kind, MouseKind::Down(_));
        let left = mouse.kind == MouseKind::Down(MouseButton::Left);
        let last = if pressed {
            self.win.tab_shown.take()
        } else {
            None
        };
        let mut second = false;
        if left && let Some(last) = last {
            let seen = hit;
            hit = pointer::pressed(
                seen,
                last,
                input::click_rules(),
                mouse.time,
                mouse.x,
                mouse.y,
            );
            second = hit != seen;
        }
        let before = self.win.shown_tab;
        let at = Spot {
            x: mouse.x,
            y: mouse.y,
            hit,
        };
        let under = self.win.pane_under(mouse.x, mouse.y);
        let cell = self.win.renderer.metrics();
        let drag = input::drag_distance(self.win.window.dpi().unwrap_or(96));
        let shown = self.win.shown_tab.map(|tab| Shown {
            solved: &self.win.solved,
            tab,
            cell: (cell.width, cell.height),
            drag,
        });
        let routed = pointer::message(
            &mut self.win.mouse,
            &mut self.win.router,
            mouse.kind,
            at,
            shown,
            under,
        );
        // A press that showed a tab, and one that follows it as its double
        // click, keep the close mark that came under the pointer from closing.
        if left
            && let Some(Act::ShowTab(tab)) = routed.act
            && (second || before != Some(tab))
        {
            self.win.tab_shown = Some(TabShown {
                tab,
                time: mouse.time,
                x: mouse.x,
                y: mouse.y,
            });
        }
        if let Some(act) = routed.act {
            self.perform_act(act);
        }
        routed.route
    }

    /// Where a dragged header would land has to be said again: what it was
    /// shown on has moved.
    pub(super) fn forget_aim(&mut self) {
        self.win.aim = None;
        self.win.mouse.forget_aim();
        self.win.highlight();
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

    /// Outlines where the header of `pane` would land, if it may be dropped
    /// there.
    fn aim(&mut self, pane: PaneId, onto: Option<DropTarget>) {
        let geometry = self.geometry();
        let aim = onto
            .filter(|&onto| commands::can_drop(&self.workspace, pane, onto, &geometry))
            .and_then(|onto| self.landing_of(onto));
        if aim != self.win.aim {
            self.win.aim = aim;
            self.win.highlight();
        }
    }

    fn landing_of(&self, onto: DropTarget) -> Option<Rect> {
        let pane = |id, side| {
            let place = self.win.solved.panes.iter().find(|place| place.id == id)?;
            Some(landing(outer(place), side))
        };
        match onto {
            DropTarget::Swap(id) => pane(id, None),
            DropTarget::Beside(id, side) => pane(id, Some(side)),
            DropTarget::Tab(tab) => self
                .win
                .chrome
                .bar_area(&[TabHit::Tab(tab), TabHit::Close(tab)]),
        }
    }

    fn drop_header(&mut self, pane: PaneId, onto: DropTarget) {
        self.win.aim = None;
        self.win.highlight();
        let geometry = self.geometry();
        match commands::drop_pane(&mut self.workspace, pane, onto, &geometry) {
            Ok(Step::Change(change)) => {
                self.clear_refusals();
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
        if self.win.aim.take().is_some() {
            self.win.highlight();
        }
        self.update_cursor();
    }

    /// Shows the pointer that fits what it is over or what it drags.
    pub(super) fn update_cursor(&mut self) {
        let hit = self.win.pointer.map(|(x, y)| self.win.hit(x, y));
        let held = !self.win.router.is_idle();
        let shape = match self.win.mouse.resize_axis(hit, held) {
            Some(Axis::Row) => CursorShape::SizeWE,
            Some(Axis::Column) => CursorShape::SizeNS,
            None => CursorShape::Arrow,
        };
        self.win.window.set_cursor(shape);
    }

    /// The pointer the window shows over its client area.
    pub fn cursor(&self) -> CursorShape {
        self.win.window.cursor()
    }

    /// Where a dragged header is shown to land.
    pub fn drop_aim(&self) -> Option<Rect> {
        self.win.aim
    }

    /// Where the columns of the tab bar that are any of `hits` lie.
    pub fn bar_area(&mut self, hits: &[TabHit]) -> Option<Rect> {
        self.refresh_chrome();
        self.win.chrome.bar_area(hits)
    }
}
