//! What a change of the focus does to the panes, as plain values. A pane has the
//! focus in the eyes of its program only while the window has it too.

use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::input::encode_focus;
use t3k_core::model::PaneId;

/// The focused pane, and whether the window has the keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Focus {
    pub pane: PaneId,
    pub window: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusStep {
    /// The pane is left: a paste question that waits in it is dropped.
    Leave(PaneId),
    /// The cursor of the pane is drawn as focused or not.
    Cursor(PaneId, bool),
    /// Bytes for the program of a pane, which asked to be told.
    Report(PaneId, &'static [u8]),
}

/// What to do to which pane, in order; `mode` gives the terminal modes of one.
pub fn change(from: Focus, to: Focus, mode: impl Fn(PaneId) -> TermMode) -> Vec<FocusStep> {
    let mut steps = Vec::new();
    if from == to {
        return steps;
    }
    if from.pane != to.pane {
        steps.push(FocusStep::Leave(from.pane));
        steps.push(FocusStep::Cursor(from.pane, false));
    }
    steps.push(FocusStep::Cursor(to.pane, to.window));
    let had = from.window.then_some(from.pane);
    let has = to.window.then_some(to.pane);
    if had != has {
        for (pane, focused) in [(had, false), (has, true)] {
            if let Some(pane) = pane
                && let Some(bytes) = encode_focus(focused, mode(pane))
            {
                steps.push(FocusStep::Report(pane, bytes));
            }
        }
    }
    steps
}

/// The states the focus goes through before the input of one batch is routed.
/// `window` is the newest state of the focus of the window, if it was told, and
/// `press` the pane that a press of this batch is to move the focus to.
///
/// A click that activates the window brings both at once. The pane focus moves
/// first then, so that the pane being left is not told that it gained the focus
/// only to lose it at once.
pub fn before_input(
    from: Focus,
    window: Option<bool>,
    press: Option<PaneId>,
) -> [Option<Focus>; 2] {
    match window {
        Some(window) if window != from.window => match press.filter(|_| window) {
            Some(pane) => [false, true].map(|window| Some(Focus { pane, window })),
            None => [Some(Focus { window, ..from }), None],
        },
        _ => [None, None],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use FocusStep::{Cursor, Leave, Report};

    const IN: &[u8] = b"\x1b[I";
    const OUT: &[u8] = b"\x1b[O";

    /// The pane the tests call `number`, which is counted from zero.
    fn id(number: u32) -> PaneId {
        PaneId::new(number + 1).expect("not zero")
    }

    fn focus(pane: u32, window: bool) -> Focus {
        Focus {
            pane: id(pane),
            window,
        }
    }

    fn all(_: PaneId) -> TermMode {
        TermMode::FOCUS_IN_OUT
    }

    /// The reports of a batch, as `apply_events` makes them.
    fn reports(
        from: Focus,
        window: Option<bool>,
        press: Option<u32>,
    ) -> Vec<(PaneId, &'static [u8])> {
        let mut at = from;
        let mut reports = Vec::new();
        for to in before_input(from, window, press.map(id))
            .into_iter()
            .flatten()
        {
            for step in change(at, to, all) {
                if let Report(pane, bytes) = step {
                    reports.push((pane, bytes));
                }
            }
            at = to;
        }
        reports
    }

    #[test]
    fn another_pane_is_told_after_the_one_being_left() {
        assert_eq!(
            change(focus(0, true), focus(2, true), all),
            [
                Leave(id(0)),
                Cursor(id(0), false),
                Cursor(id(2), true),
                Report(id(0), OUT),
                Report(id(2), IN),
            ]
        );
    }

    #[test]
    fn only_a_program_that_asked_is_told() {
        let only = |wanted: u32| {
            move |pane| {
                if pane == id(wanted) {
                    TermMode::FOCUS_IN_OUT
                } else {
                    TermMode::empty()
                }
            }
        };
        let reports = |mode: fn(PaneId) -> TermMode| {
            change(focus(0, true), focus(1, true), mode)
                .into_iter()
                .filter(|step| matches!(step, Report(..)))
                .collect::<Vec<_>>()
        };
        assert_eq!(reports(|_| TermMode::empty()), []);
        assert_eq!(
            change(focus(0, true), focus(1, true), only(0))[3..],
            [Report(id(0), OUT)]
        );
        assert_eq!(
            change(focus(0, true), focus(1, true), only(1))[3..],
            [Report(id(1), IN)]
        );
    }

    /// In a window in the background no program has the focus.
    #[test]
    fn nothing_is_reported_without_the_focus_of_the_window() {
        assert_eq!(
            change(focus(0, false), focus(1, false), all),
            [Leave(id(0)), Cursor(id(0), false), Cursor(id(1), false)]
        );
        assert_eq!(change(focus(1, true), focus(1, true), all), []);
    }

    #[test]
    fn the_window_tells_only_the_focused_pane() {
        assert_eq!(
            change(focus(3, true), focus(3, false), all),
            [Cursor(id(3), false), Report(id(3), OUT)]
        );
        assert_eq!(reports(focus(3, false), Some(true), None), [(id(3), IN)]);
        assert_eq!(reports(focus(3, true), Some(true), None), []);
        assert_eq!(reports(focus(3, true), None, Some(1)), []);
        // A loss is not held back for a press.
        assert_eq!(
            reports(focus(3, true), Some(false), Some(1)),
            [(id(3), OUT)]
        );
    }

    /// Regression: a click into another pane of a window in the background told
    /// the focused pane that it gained the focus and at once that it lost it.
    #[test]
    fn a_click_that_activates_the_window_tells_only_the_clicked_pane() {
        assert_eq!(reports(focus(0, false), Some(true), Some(1)), [(id(1), IN)]);
        assert_eq!(reports(focus(0, false), Some(true), Some(0)), [(id(0), IN)]);
        // The pane being left still loses its paste question and its cursor.
        let [first, _] = before_input(focus(0, false), Some(true), Some(id(1)));
        let steps = change(focus(0, false), first.expect("a state"), all);
        assert_eq!(
            steps,
            [Leave(id(0)), Cursor(id(0), false), Cursor(id(1), false)]
        );
    }
}
