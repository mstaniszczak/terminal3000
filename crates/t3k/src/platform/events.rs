//! What a window records for the loop, and the rules of its queues. The same
//! for every platform, so that all behave alike.

use std::cell::{Cell, RefCell};
use std::time::Instant;

use t3k_core::command::Command;

use crate::app::event::{InputEvent, MouseInput, MouseKind};

/// Menu commands kept between two turns of the loop.
pub(crate) const MAX_QUEUED_COMMANDS: usize = 64;
/// Keyboard and mouse messages kept between two turns of the loop; more are
/// dropped and counted, except those that end something (see [`ends_a_state`]).
const MAX_QUEUED_INPUT: usize = 4096;

/// What the window procedure reports. Only cells, so a re-entrant call can
/// always record what happened.
#[derive(Default)]
pub struct Events {
    /// The newest client size; zero while minimised.
    pub size: Cell<Option<(u32, u32)>>,
    pub paint: Cell<bool>,
    pub dpi: Cell<Option<u32>>,
    pub close: Cell<bool>,
    /// When the latest key press was taken from the queue.
    pub key_taken: Cell<Option<Instant>>,
    /// Whether the window has the keyboard focus, after it changed.
    pub focus: Cell<Option<bool>>,
    input: Cell<Vec<InputEvent>>,
    /// The commands chosen in the menu bar, not yet executed.
    commands: Cell<Vec<Command>>,
    /// Messages that did not fit into the queue.
    lost_input: Cell<usize>,
    /// Inside the system's size or move loop.
    pub(crate) sizing: Cell<bool>,
    /// Inside a menu loop.
    pub(crate) menu: Cell<bool>,
    /// A menu loop has ended since this was last asked.
    pub(crate) menu_closed: Cell<bool>,
    /// Calls of `DefWindowProcW` that may run a modal loop.
    pub(crate) modal_calls: Cell<u32>,
    /// Whether the modal timer exists.
    pub(crate) timer: Cell<bool>,
    /// Windows was asked to tell when the pointer leaves the client area.
    pub(crate) leave_asked: Cell<bool>,
    /// See `Window::ignore_pointer`.
    pub(crate) pointer_ignored: Cell<bool>,
    /// The Ctrl that AltGr brings was left out; its right Alt comes next.
    pub(crate) made_up_ctrl: Cell<bool>,
    /// When `WM_NCCREATE` and `WM_CREATE` arrived.
    pub nccreate: Cell<u64>,
    pub create: Cell<u64>,
    failure: RefCell<Option<String>>,
}

impl Events {
    /// Records the first failure; the loop ends the program with it. What goes
    /// wrong in the procedure of a window of a hub is kept by the hub instead,
    /// see `Hub::take_failure`.
    pub fn fail(&self, message: String) {
        if let Ok(mut failure) = self.failure.try_borrow_mut() {
            failure.get_or_insert(message);
        }
    }

    pub fn take_failure(&self) -> Option<String> {
        self.failure.try_borrow_mut().ok()?.take()
    }

    /// Queues an event. Of mouse moves in a row only the last one matters.
    pub(crate) fn push_input(&self, event: InputEvent) {
        let mut queue = self.input.take();
        let full = queue.len() >= MAX_QUEUED_INPUT;
        // Above the limit there is one place for each event that ends
        // something, so that a drag and its timer cannot outlive the button.
        let reserved = full
            && ends_a_state(&event)
            && !queue[MAX_QUEUED_INPUT..]
                .iter()
                .any(|queued| same_end(queued, &event));
        match (&event, queue.last_mut()) {
            (InputEvent::Mouse(new), Some(InputEvent::Mouse(last)))
                if new.kind == MouseKind::Move
                    && last.kind == MouseKind::Move
                    && new.mods == last.mods =>
            {
                *last = *new;
            }
            _ if !full || reserved => queue.push(event),
            _ => self.lost_input.set(self.lost_input.get().saturating_add(1)),
        }
        self.input.set(queue);
    }

    /// The focus came or went: the newest state for the drawing, and a loss
    /// also in its place among the input, because the focus can be back before
    /// the loop looks.
    pub fn focus_changed(&self, focused: bool) {
        self.focus.set(Some(focused));
        if !focused {
            self.push_input(InputEvent::FocusLost);
        }
    }

    pub fn take_input(&self) -> Vec<InputEvent> {
        self.input.take()
    }

    pub(crate) fn push_command(&self, command: Command) {
        let mut queue = self.commands.take();
        if queue.len() < MAX_QUEUED_COMMANDS {
            queue.push(command);
        } else {
            self.lost_input.set(self.lost_input.get().saturating_add(1));
        }
        self.commands.set(queue);
    }

    /// The commands chosen in the menu bar since the last call, in order. The
    /// application executes them; the window procedure never does.
    pub fn take_commands(&self) -> Vec<Command> {
        self.commands.take()
    }

    /// Whether a menu, the system menu included, has been closed since the
    /// last call. It took keys that the window did not see.
    pub fn take_menu_closed(&self) -> bool {
        self.menu_closed.take()
    }

    /// How many messages were dropped since the last call.
    pub fn take_lost_input(&self) -> usize {
        self.lost_input.take()
    }

    /// Whether a modal loop of the system may be running instead of ours.
    pub fn in_modal(&self) -> bool {
        self.sizing.get() || self.menu.get() || self.modal_calls.get() > 0
    }
}

/// Whether dropping this event would leave a button, a drag or a question
/// standing for good.
fn ends_a_state(event: &InputEvent) -> bool {
    matches!(
        event,
        InputEvent::Mouse(MouseInput {
            kind: MouseKind::Up(_),
            ..
        }) | InputEvent::KeyUp(_)
            | InputEvent::CaptureLost
            | InputEvent::FocusLost
            | InputEvent::PointerLeft
    )
}

/// Whether two such events end the same thing, whenever and wherever.
fn same_end(a: &InputEvent, b: &InputEvent) -> bool {
    match (a, b) {
        (InputEvent::Mouse(a), InputEvent::Mouse(b)) => a.kind == b.kind,
        (InputEvent::KeyUp(a), InputEvent::KeyUp(b)) => {
            (a.vk, a.scancode, a.extended) == (b.vk, b.scancode, b.extended)
        }
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use t3k_core::input::{Mods, MouseButton};

    use super::*;

    fn text_event() -> InputEvent {
        InputEvent::Text { unit: 1, repeat: 1 }
    }

    fn move_to(x: i32, mods: Mods) -> InputEvent {
        InputEvent::Mouse(MouseInput {
            kind: MouseKind::Move,
            x,
            y: 0,
            mods,
            time: 0,
        })
    }

    #[test]
    fn the_input_queue_is_bounded() {
        let events = Events::default();
        for _ in 0..MAX_QUEUED_INPUT + 10 {
            events.push_input(text_event());
        }
        assert_eq!(events.take_input().len(), MAX_QUEUED_INPUT);
        assert!(events.take_input().is_empty());
        // Regression: the dropped ones were not reported.
        assert_eq!(events.take_lost_input(), 10);
        assert_eq!(events.take_lost_input(), 0);
    }

    #[test]
    fn mouse_moves_in_a_row_are_merged() {
        let events = Events::default();
        let none = Mods::default();
        let shift = Mods {
            shift: true,
            ..none
        };
        for x in 0..10_000 {
            events.push_input(move_to(x, none));
        }
        events.push_input(move_to(1, shift));
        events.push_input(text_event());
        events.push_input(move_to(2, shift));
        assert_eq!(
            events.take_input(),
            [
                move_to(9999, none),
                move_to(1, shift),
                text_event(),
                move_to(2, shift)
            ]
        );
        assert_eq!(events.take_lost_input(), 0);
    }

    fn button_at(kind: MouseKind, x: i32) -> InputEvent {
        InputEvent::Mouse(MouseInput {
            kind,
            x,
            y: 0,
            mods: Mods::default(),
            time: 0,
        })
    }

    /// Regression: a full queue dropped the release of a button, and the drag
    /// with its scroll timer stayed.
    #[test]
    fn a_full_queue_still_takes_what_ends_a_state() {
        let events = Events::default();
        for _ in 0..MAX_QUEUED_INPUT {
            events.push_input(text_event());
        }
        let left = MouseKind::Up(MouseButton::Left);
        let right = MouseKind::Up(MouseButton::Right);
        events.push_input(button_at(MouseKind::Down(MouseButton::Left), 1));
        events.push_input(button_at(left, 2));
        events.push_input(InputEvent::CaptureLost);
        events.push_input(button_at(right, 3));
        // Again and again: one place each, so the queue stays bounded.
        for x in 0..100 {
            events.push_input(button_at(left, x));
            events.push_input(InputEvent::CaptureLost);
            events.focus_changed(false);
        }
        let queued = events.take_input();
        assert_eq!(
            queued[MAX_QUEUED_INPUT..],
            [
                button_at(left, 2),
                InputEvent::CaptureLost,
                button_at(right, 3),
                InputEvent::FocusLost,
            ]
        );
        assert_eq!(events.take_lost_input(), 1 + 300 - 1);
    }

    /// A lost release would leave a program with a key that stays down.
    #[test]
    fn a_full_queue_still_takes_the_release_of_a_key() {
        let release = |scancode, time| {
            InputEvent::KeyUp(crate::app::event::KeyStroke {
                scancode,
                time,
                ..Default::default()
            })
        };
        let events = Events::default();
        for _ in 0..MAX_QUEUED_INPUT {
            events.push_input(text_event());
        }
        for time in 0..100 {
            events.push_input(release(0x1E, time));
            events.push_input(release(0x2A, time));
        }
        let queued = events.take_input();
        assert_eq!(
            queued[MAX_QUEUED_INPUT..],
            [release(0x1E, 0), release(0x2A, 0)]
        );
    }

    /// Regression: the focus was back before the loop looked, so that nothing
    /// told of the loss.
    #[test]
    fn a_loss_of_focus_stays_among_the_input() {
        let events = Events::default();
        events.focus_changed(false);
        events.push_input(text_event());
        events.focus_changed(true);
        assert_eq!(events.focus.take(), Some(true));
        assert_eq!(events.take_input(), [InputEvent::FocusLost, text_event()]);
    }

    #[test]
    fn the_first_failure_is_kept() {
        let events = Events::default();
        events.fail("first".to_owned());
        events.fail("second".to_owned());
        assert_eq!(events.take_failure(), Some("first".to_owned()));
        assert_eq!(events.take_failure(), None);
    }
}
