//! The one place that knows how a pane says it has something new: its thread
//! posts its identifier to the hub, which collects them until the loop takes
//! them. A wake of a pane that is gone names nothing any more, as identifiers
//! are never used again.

use std::rc::Rc;
use std::time::Instant;

use t3k_core::model::PaneId;

use crate::platform::hub::Hub;

/// The wakes of the panes, as the hub receives them.
pub struct Wakes {
    hub: Rc<Hub>,
    /// Kept so that taking the woken panes allocates nothing.
    woken: Vec<PaneId>,
}

impl Wakes {
    pub fn new(hub: Rc<Hub>) -> Self {
        Self {
            hub,
            woken: Vec::new(),
        }
    }

    /// What the thread of a new pane calls when it has something new.
    pub fn notifier(&self, pane: PaneId) -> impl Fn() -> bool + Send + Sync + 'static {
        let waker = self.hub.waker();
        move || waker.post(pane)
    }

    /// Calls `woken` for each pane that woke since the last call.
    pub fn take(&mut self, woken: impl FnMut(PaneId)) {
        self.hub.take_woken(&mut self.woken);
        self.woken.iter().copied().for_each(woken);
    }

    /// Notes from now on when a wake of `pane` is received; `None` stops it.
    pub fn time(&self, pane: Option<PaneId>) {
        self.hub.time_wakes(pane);
    }

    /// When the wake of the timed pane was received that `pane` acknowledges
    /// now.
    pub fn take_time(&self, pane: PaneId) -> Option<Instant> {
        self.hub.take_wake_time(pane)
    }
}
