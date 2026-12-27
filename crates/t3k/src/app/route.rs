//! Which pane an event is for. A mouse message goes to the pane under the
//! pointer, except while a button is down: then everything goes to the pane
//! where the first button went down, as the window holds the mouse capture until
//! the last one is released.

use t3k_core::input::MouseButton;
use t3k_core::model::PaneId;

use super::control::Control;
use super::event::{InputEvent, KeyStroke, MouseInput, MouseKind};

/// Whom an event which is not a mouse message is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recipients {
    One(PaneId),
    All,
    Nobody,
}

/// The keyboard goes to the focused pane, a loss of the mouse or of the focus to
/// all, as each knows what it has to let go of. A mouse message has its own way,
/// see [`MouseRouter`].
pub fn recipients(event: &InputEvent, focus: PaneId) -> Recipients {
    match event {
        InputEvent::Key(_) | InputEvent::Text { .. } => Recipients::One(focus),
        InputEvent::CaptureLost | InputEvent::FocusLost => Recipients::All,
        // A release goes to whoever got the press, which only the panes know.
        InputEvent::KeyUp(_) | InputEvent::Mouse(_) | InputEvent::PointerLeft => Recipients::Nobody,
    }
}

/// The panes that are owed the release of the key of `stroke`: those that got
/// its press, wherever the focus is by now.
pub fn holders<'a>(
    panes: impl Iterator<Item = (PaneId, &'a Control)>,
    stroke: &KeyStroke,
) -> Vec<PaneId> {
    panes
        .filter(|(_, control)| control.holds(stroke))
        .map(|(id, _)| id)
        .collect()
}

/// The pane that the first press of this batch gives the focus to, unless
/// something was typed before it: that was typed into the pane that has the
/// focus now. `under` gives the pane a message is on.
pub fn focus_press(
    router: &MouseRouter,
    events: &[InputEvent],
    under: impl Fn(&MouseInput) -> Option<PaneId>,
) -> Option<PaneId> {
    let mut router = *router;
    for event in events {
        match event {
            InputEvent::Mouse(mouse) => {
                let route = router.route(mouse.kind, under(mouse));
                if route.focus.is_some() {
                    return route.focus;
                }
            }
            InputEvent::CaptureLost => router.reset(),
            InputEvent::Key(_) | InputEvent::Text { .. } => return None,
            InputEvent::KeyUp(_) | InputEvent::FocusLost | InputEvent::PointerLeft => {}
        }
    }
    None
}

/// Where one mouse message goes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Route {
    /// The pane that handles it, if any.
    pub target: Option<PaneId>,
    /// The pane that gets the keyboard focus from it.
    pub focus: Option<PaneId>,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct MouseRouter {
    /// Buttons that are down.
    held: u8,
    /// The pane they went down in; `None` for a press on no pane.
    grab: Option<PaneId>,
}

fn bit(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 4,
        MouseButton::WheelUp | MouseButton::WheelDown | MouseButton::None => 0,
    }
}

impl MouseRouter {
    /// Whether no button is down.
    pub fn is_idle(&self) -> bool {
        self.held == 0
    }

    /// Whether the buttons that are down went down in a pane, which holds the
    /// mouse until they are released.
    pub fn in_pane(&self) -> bool {
        self.grab.is_some()
    }

    /// Routes one message; `under` is the pane under the pointer.
    pub fn route(&mut self, kind: MouseKind, under: Option<PaneId>) -> Route {
        match kind {
            MouseKind::Down(button) => {
                // A further button belongs to the drag that runs.
                let first = self.held == 0;
                if first {
                    self.grab = under;
                }
                self.held |= bit(button);
                Route {
                    target: self.grab,
                    focus: if first { under } else { None },
                }
            }
            MouseKind::Up(button) => {
                let ours = self.held & bit(button) != 0;
                let target = if self.held == 0 { under } else { self.grab };
                if ours {
                    self.held &= !bit(button);
                    if self.held == 0 {
                        self.grab = None;
                    }
                }
                Route {
                    target,
                    focus: None,
                }
            }
            MouseKind::Move | MouseKind::Wheel { .. } => Route {
                target: if self.held == 0 { under } else { self.grab },
                focus: None,
            },
        }
    }

    /// The pane is gone. A drag that started in it keeps the buttons down and
    /// reaches nobody until they are released.
    pub fn forget(&mut self, pane: PaneId) {
        if self.grab == Some(pane) {
            self.grab = None;
        }
    }

    /// The mouse is gone, and with it every button.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use t3k_core::input::Mods;

    use super::*;
    use crate::app::event::KeyStroke;

    const LEFT: MouseButton = MouseButton::Left;
    const RIGHT: MouseButton = MouseButton::Right;
    const WHEEL: MouseKind = MouseKind::Wheel {
        delta: 120,
        lines: 3,
    };

    /// The pane the tests call `number`, which is counted from zero.
    fn id(number: u32) -> PaneId {
        PaneId::new(number + 1).expect("not zero")
    }

    fn at(number: u32) -> Option<PaneId> {
        Some(id(number))
    }

    fn route(target: Option<PaneId>, focus: Option<PaneId>) -> Route {
        Route { target, focus }
    }

    #[test]
    fn without_a_button_the_pane_under_the_pointer_gets_it() {
        let mut router = MouseRouter::default();
        for under in [at(0), at(3), None] {
            assert_eq!(router.route(MouseKind::Move, under), route(under, None));
            // The wheel scrolls another pane without focusing it.
            assert_eq!(router.route(WHEEL, under), route(under, None));
        }
    }

    #[test]
    fn a_drag_stays_with_the_pane_it_started_in() {
        let mut router = MouseRouter::default();
        assert_eq!(
            router.route(MouseKind::Down(LEFT), at(2)),
            route(at(2), at(2))
        );
        for under in [at(5), None] {
            assert_eq!(router.route(MouseKind::Move, under), route(at(2), None));
            assert_eq!(router.route(WHEEL, under), route(at(2), None));
        }
        // A second button joins the drag and focuses nothing.
        assert_eq!(
            router.route(MouseKind::Down(RIGHT), at(5)),
            route(at(2), None)
        );
        assert_eq!(router.route(MouseKind::Up(LEFT), at(5)), route(at(2), None));
        // Still captured by the other button.
        assert_eq!(router.route(MouseKind::Move, at(5)), route(at(2), None));
        assert_eq!(
            router.route(MouseKind::Up(RIGHT), at(5)),
            route(at(2), None)
        );
        assert_eq!(router.route(MouseKind::Move, at(5)), route(at(5), None));
    }

    #[test]
    fn a_press_on_a_line_reaches_no_pane_until_released() {
        let mut router = MouseRouter::default();
        assert_eq!(router.route(MouseKind::Down(LEFT), None), route(None, None));
        assert_eq!(router.route(MouseKind::Move, at(1)), route(None, None));
        assert_eq!(router.route(MouseKind::Up(LEFT), at(1)), route(None, None));
        assert_eq!(router.route(MouseKind::Move, at(1)), route(at(1), None));
    }

    fn mouse(kind: MouseKind, x: i32) -> InputEvent {
        InputEvent::Mouse(MouseInput {
            kind,
            x,
            y: 0,
            mods: Mods::default(),
            time: 0,
        })
    }

    fn text() -> InputEvent {
        InputEvent::Text {
            unit: u16::from(b'a'),
            repeat: 1,
        }
    }

    #[test]
    fn capture_and_focus_losses_reach_every_pane_and_keys_only_one() {
        for event in [InputEvent::CaptureLost, InputEvent::FocusLost] {
            assert_eq!(recipients(&event, id(2)), Recipients::All, "{event:?}");
        }
        for event in [InputEvent::Key(KeyStroke::default()), text()] {
            assert_eq!(
                recipients(&event, id(2)),
                Recipients::One(id(2)),
                "{event:?}"
            );
        }
        let mouse = mouse(MouseKind::Move, 0);
        assert_eq!(recipients(&mouse, id(2)), Recipients::Nobody);
    }

    #[test]
    fn the_first_press_of_a_batch_names_the_pane_to_focus() {
        // A pane is ten pixels wide.
        let under = |mouse: &MouseInput| u32::try_from(mouse.x / 10).ok().map(id);
        let find = |router: &MouseRouter, events: &[InputEvent]| focus_press(router, events, under);
        let router = MouseRouter::default();
        let down = |x| mouse(MouseKind::Down(LEFT), x);
        assert_eq!(find(&router, &[]), None);
        assert_eq!(find(&router, &[mouse(MouseKind::Move, 15), text()]), None);
        assert_eq!(
            find(
                &router,
                &[InputEvent::FocusLost, mouse(MouseKind::Move, 25), down(35)]
            ),
            at(3)
        );
        assert_eq!(find(&router, &[down(15), down(25)]), at(1));
        // What was typed before the click was typed into the focused pane.
        assert_eq!(find(&router, &[text(), down(15)]), None);
        assert_eq!(find(&router, &[down(15), text()]), at(1));

        // A further button of a drag that runs moves no focus, and the router
        // itself is left as it was.
        let mut held = MouseRouter::default();
        held.route(MouseKind::Down(RIGHT), at(0));
        assert_eq!(find(&held, &[down(15)]), None);
        assert_eq!(find(&held, &[InputEvent::CaptureLost, down(15)]), at(1));
        assert_eq!(held.route(MouseKind::Move, at(4)), route(at(0), None));
    }

    #[test]
    fn a_drag_of_a_removed_pane_reaches_nobody() {
        let mut router = MouseRouter::default();
        assert!(router.is_idle() && !router.in_pane());
        router.route(MouseKind::Down(LEFT), at(2));
        assert!(!router.is_idle() && router.in_pane());
        // Another pane going changes nothing.
        router.forget(id(3));
        assert_eq!(router.route(MouseKind::Move, at(5)), route(at(2), None));
        router.forget(id(2));
        assert!(!router.is_idle() && !router.in_pane());
        assert_eq!(router.route(MouseKind::Move, at(5)), route(None, None));
        // The button is still down: a further one starts no new drag.
        assert_eq!(
            router.route(MouseKind::Down(RIGHT), at(5)),
            route(None, None)
        );
        router.route(MouseKind::Up(RIGHT), at(5));
        assert_eq!(router.route(MouseKind::Up(LEFT), at(5)), route(None, None));
        assert_eq!(router.route(MouseKind::Move, at(5)), route(at(5), None));
    }

    #[test]
    fn a_lost_capture_and_a_release_without_a_press() {
        let mut router = MouseRouter::default();
        router.route(MouseKind::Down(LEFT), at(1));
        router.reset();
        assert_eq!(router.route(MouseKind::Move, at(3)), route(at(3), None));
        // Pressed before the window had the mouse.
        assert_eq!(router.route(MouseKind::Up(LEFT), at(3)), route(at(3), None));
    }
}
