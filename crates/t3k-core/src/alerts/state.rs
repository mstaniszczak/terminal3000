//! The state of one pane, fed with events of hooks, with what the user does in
//! the pane and with notifications that programs print.
//!
//! Hooks run side by side and their events arrive in any order, so each carries
//! the time its hook started. An event older than the last one applied is
//! ignored; of two from the same millisecond the later arrival wins. One that is
//! older by more than [`CLOCK_STEP_MS`] is not late but stamped after the clock
//! was set back, and applies.

use super::hook::{Event, EventKind};
use super::stop::Verdict;

/// How much older an event may be than what it is compared with and still count
/// as late. Hooks arrive within seconds.
const CLOCK_STEP_MS: u64 = 60_000;

fn is_late(at: u64, newest: u64) -> bool {
    at < newest && newest - at <= CLOCK_STEP_MS
}

/// Why a pane waits for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The question tool.
    Question,
    /// A permission is asked for.
    Permission,
    /// The turn ended with the wait marker.
    Marker,
    /// The turn ended with a question in its text.
    Text,
    /// A notification that input is needed.
    Input,
    /// A notification printed by a program in the terminal.
    Signal,
}

/// What a pane shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Status {
    /// Nothing was reported, or it is over.
    #[default]
    Empty,
    /// A session that was interrupted or whose result has been seen.
    Idle,
    Working,
    /// The turn ended, tasks in the background go on.
    Background,
    /// The turn ended and its result has not been seen.
    Done,
    /// Waiting for the user.
    Waiting {
        why: Why,
        since: u64,
    },
    /// The turn ended in an error.
    Failed {
        since: u64,
    },
}

impl Status {
    /// Since when the pane needs the user: it waits or it failed.
    pub fn since(self) -> Option<u64> {
        match self {
            Self::Waiting { since, .. } | Self::Failed { since } => Some(since),
            _ => None,
        }
    }
}

/// The alert state of one pane. A pane that never gets an event holds no
/// memory beyond the value itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Alert {
    status: Status,
    /// The time of the last event of a hook that was applied, or of the clear.
    changed: u64,
    /// The time of the last input of the user.
    typed: u64,
    /// Of the last applied event that named one.
    session: Option<String>,
    /// The permission wait that is shown includes one of a handed-on task.
    agent_wait: bool,
    /// Hooks report on this pane: a session is known that has not ended.
    hooked: bool,
}

impl Alert {
    pub fn status(&self) -> Status {
        self.status
    }

    /// Takes an event whose hook started at `at`. True when the status changed.
    pub fn apply(&mut self, event: &Event, at: u64) -> bool {
        if is_late(at, self.changed) {
            return false;
        }
        let before = self.status;
        // Waiting that goes on keeps its start, whatever it is for now.
        let waiting = |why| Status::Waiting {
            why,
            since: match before {
                Status::Waiting { since, .. } => since,
                _ => at,
            },
        };
        // A task's permission is open, which the end of the turn does not close.
        let agents = self.agent_wait
            && matches!(
                before,
                Status::Waiting {
                    why: Why::Permission,
                    ..
                }
            );
        let next = match event.kind {
            EventKind::PromptSubmitted | EventKind::QuestionAnswered => Status::Working,
            EventKind::QuestionAsked => waiting(Why::Question),
            // What the user typed after it was asked has answered it.
            EventKind::PermissionRequested
            | EventKind::PermissionNotice
            | EventKind::InputNotice
                if is_late(at, self.typed) =>
            {
                return false;
            }
            // The session's question stays: typing must not end it just because
            // a task asked for a permission meanwhile. (A notice never replaces
            // it anyway.)
            EventKind::PermissionRequested
                if event.from_agent
                    && matches!(
                        before,
                        Status::Waiting {
                            why: Why::Question | Why::Marker | Why::Text,
                            ..
                        }
                    ) =>
            {
                return false;
            }
            EventKind::PermissionRequested => waiting(Why::Permission),
            // A notification only fills in for a missing event: it starts a
            // wait, or says more about one that says little.
            EventKind::PermissionNotice => match before {
                Status::Failed { .. }
                | Status::Waiting {
                    why: Why::Question | Why::Permission | Why::Marker | Why::Text,
                    ..
                } => return false,
                _ => waiting(Why::Permission),
            },
            EventKind::InputNotice => match before {
                Status::Failed { .. }
                | Status::Waiting {
                    why: Why::Question | Why::Permission | Why::Marker | Why::Text | Why::Input,
                    ..
                } => return false,
                _ => waiting(Why::Input),
            },
            EventKind::Stopped(Verdict::Marker) => waiting(Why::Marker),
            EventKind::Stopped(Verdict::Question) => waiting(Why::Text),
            EventKind::Stopped(Verdict::Background | Verdict::Done) if agents => before,
            EventKind::Stopped(Verdict::Background) => Status::Background,
            EventKind::Stopped(Verdict::Done) => Status::Done,
            EventKind::Failed => Status::Failed {
                since: match before {
                    Status::Failed { since } => since,
                    _ => at,
                },
            },
            EventKind::Interrupted => Status::Idle,
            EventKind::SessionEnded => {
                // The end of an older session says nothing about a newer one.
                if let (Some(ended), Some(current)) = (&event.session, &self.session)
                    && ended != current
                {
                    return false;
                }
                Status::Empty
            }
        };
        self.status = next;
        self.changed = at;
        self.agent_wait = (agents || event.from_agent)
            && matches!(
                next,
                Status::Waiting {
                    why: Why::Permission,
                    ..
                }
            );
        self.hooked = event.kind != EventKind::SessionEnded;
        if event.kind == EventKind::SessionEnded {
            self.session = None;
        } else if event.session.is_some() && event.session != self.session {
            self.session.clone_from(&event.session);
        }
        next != before
    }

    /// The user sent input to the pane at `at`: a key or a paste. What the
    /// terminal sends by itself is not typing: its replies to queries (cursor
    /// position, device attributes) and reports of the mouse and the focus.
    ///
    /// Input answers a request for permission or input, acknowledges an error
    /// and a signal, and counts as having seen the pane. A question is not over
    /// with the first key of its answer: its own event, the next prompt or
    /// [`Alert::dismiss`] ends it. True when the status changed.
    pub fn typed(&mut self, at: u64) -> bool {
        self.typed = at;
        self.status = match self.status {
            Status::Waiting {
                why: Why::Permission | Why::Input,
                ..
            } => Status::Working,
            Status::Failed { .. } => Status::Idle,
            _ => return self.seen(),
        };
        true
    }

    /// The user ends whatever wants their attention, for a wait that no event
    /// is going to end (the program was killed, a hook was lost). Later events
    /// apply as before. True when the status changed.
    pub fn dismiss(&mut self) -> bool {
        match self.status {
            Status::Waiting { .. } | Status::Failed { .. } | Status::Done => {
                self.status = Status::Idle;
                true
            }
            _ => false,
        }
    }

    /// The pane was looked at: focused in the active window. True when the
    /// status changed.
    pub fn seen(&mut self) -> bool {
        self.status = match self.status {
            Status::Done => Status::Idle,
            Status::Waiting {
                why: Why::Signal, ..
            } => Status::Empty,
            _ => return false,
        };
        true
    }

    /// A program printed a notification (OSC 9 or OSC 777) at `at`. It is for
    /// panes that hooks do not reach, such as a program on a remote machine:
    /// once a hook event has been applied, signals are ignored until the session
    /// ends or [`Alert::clear`]. True when the status changed.
    pub fn signal(&mut self, at: u64) -> bool {
        if self.hooked || !matches!(self.status, Status::Empty | Status::Idle) {
            return false;
        }
        self.status = Status::Waiting {
            why: Why::Signal,
            since: at,
        };
        true
    }

    /// The program of the session has ended, noticed at `at`: nothing is left.
    /// Events that started before and are still on their way stay ignored; the
    /// pane is ready for a new session. True when the status changed.
    pub fn clear(&mut self, at: u64) -> bool {
        let shown = self.status != Status::Empty;
        *self = Self {
            changed: at,
            ..Self::default()
        };
        shown
    }
}

#[cfg(test)]
mod tests;
