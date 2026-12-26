//! When the shells of the start are launched. A process that starts holds up
//! every call to the window system, also those of this program, so a window that
//! opens with many panes is shown first: only the focused pane of the first
//! window is launched at once. The others wait here until their window has shown
//! a frame, or cannot, and no longer than [`LAUNCH_LIMIT`].
//!
//! A pane that waits is like any other: its terminal is blank, and what is
//! typed into it is kept for the shell.

use std::time::{Duration, Instant};

use t3k_core::model::PaneId;

use super::App;

/// Longest wait for a frame, counted from the first turn of the loop: a window
/// that cannot be drawn must not keep the programs from running.
const LAUNCH_LIMIT: Duration = Duration::from_millis(500);

/// What decides about a pane that waits.
#[derive(Debug, Clone, Copy)]
pub struct Stand {
    /// Its window has shown a frame, or cannot be drawn.
    pub ready: bool,
    /// The pane is one of those on the screen.
    pub shown: bool,
}

/// The panes that are not launched yet.
#[derive(Debug, Default)]
pub struct Launches {
    waiting: Vec<PaneId>,
    /// When all are launched, whatever became of their windows.
    until: Option<Instant>,
}

impl Launches {
    pub fn add(&mut self, pane: PaneId) {
        self.waiting.push(pane);
    }

    /// Takes the panes whose time has come at `now`: the shown ones first, each
    /// kind in the order they were added. `stand` is `None` for a pane that is
    /// gone, which is forgotten.
    pub fn take_ready(
        &mut self,
        now: Instant,
        stand: impl Fn(PaneId) -> Option<Stand>,
    ) -> Vec<PaneId> {
        if self.waiting.is_empty() {
            return Vec::new();
        }
        let overdue = now >= *self.until.get_or_insert(now + LAUNCH_LIMIT);
        let (mut ready, mut hidden) = (Vec::new(), Vec::new());
        self.waiting.retain(|&pane| {
            let Some(stand) = stand(pane) else {
                return false;
            };
            if !stand.ready && !overdue {
                return true;
            }
            let taken = if stand.shown { &mut ready } else { &mut hidden };
            taken.push(pane);
            false
        });
        if self.waiting.is_empty() {
            self.until = None;
        }
        ready.append(&mut hidden);
        ready
    }

    /// The moment to wake up at; `None` while no pane waits, so that an idle
    /// program sleeps without a limit.
    pub fn deadline(&self) -> Option<Instant> {
        self.until
    }
}

impl App {
    /// Launches the panes whose window is on the screen by now, or cannot be.
    pub(super) fn launch_ready(&mut self, now: Instant) {
        let windows = &self.win;
        let ready = self.launches.take_ready(now, |pane| {
            let mut windows = windows.iter();
            let window = windows.find(|window| window.panes.get(pane).is_some())?;
            Some(Stand {
                ready: window.frames > 0
                    || window.occlusion.active()
                    || window.window.is_minimised(),
                shown: window.panes.position(pane).is_some(),
            })
        });
        for pane in ready {
            if let Some(slot) = self.slot(pane) {
                slot.pane.launch();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panes(numbers: &[u32]) -> Vec<PaneId> {
        numbers
            .iter()
            .map(|&number| PaneId::new(number).expect("an identifier"))
            .collect()
    }

    fn waiting(numbers: &[u32]) -> Launches {
        let mut launches = Launches::default();
        panes(numbers).into_iter().for_each(|id| launches.add(id));
        launches
    }

    const HELD: Option<Stand> = Some(Stand {
        ready: false,
        shown: true,
    });

    #[test]
    fn the_shown_panes_of_a_window_on_the_screen_go_first() {
        let mut launches = waiting(&[1, 2, 3, 4, 5]);
        let now = Instant::now();
        // 5 is in a window that has shown nothing yet, 4 is closed.
        let stand = |pane: PaneId| match pane.get() {
            4 => None,
            5 => HELD,
            number => Some(Stand {
                ready: true,
                shown: number > 1,
            }),
        };
        assert_eq!(launches.take_ready(now, stand), panes(&[2, 3, 1]));
        assert_eq!(launches.deadline(), Some(now + LAUNCH_LIMIT));
        assert_eq!(launches.take_ready(now, stand), []);
        let on_screen = |_| {
            Some(Stand {
                ready: true,
                shown: true,
            })
        };
        assert_eq!(launches.take_ready(now, on_screen), panes(&[5]));
        assert_eq!(launches.deadline(), None);
    }

    #[test]
    fn a_window_that_shows_nothing_holds_its_panes_for_a_limited_time() {
        let mut launches = waiting(&[1, 2]);
        let start = Instant::now();
        assert_eq!(launches.take_ready(start, |_| HELD), []);
        let due = launches.deadline().expect("a deadline");
        let early = due - Duration::from_millis(1);
        assert_eq!(launches.take_ready(early, |_| HELD), []);
        assert_eq!(launches.take_ready(due, |_| HELD), panes(&[1, 2]));
        assert_eq!(launches.deadline(), None);
    }

    #[test]
    fn there_is_no_deadline_without_a_waiting_pane() {
        let now = Instant::now();
        let mut none = Launches::default();
        assert_eq!(none.take_ready(now, |_| HELD), []);
        assert_eq!(none.deadline(), None);

        let mut closed = waiting(&[1]);
        assert_eq!(closed.take_ready(now, |_| None), []);
        assert_eq!(closed.deadline(), None);
    }
}
