//! The session: what is open, kept so that the next start can open it again.
//! It has the format of a layout file, without the lines to run: nothing that
//! was asked for once is carried out again. No input or output here; the
//! application reads and writes the file.

use std::time::{Duration, Instant};

use crate::command::Command;
use crate::layout::{self, Layout, Node, Problem, WriteError};
use crate::model::{PaneId, Workspace};
use crate::settings::Settings;

/// The text of the session file for `layout`. No line to run is written.
pub fn write(layout: &Layout, settings: &Settings) -> Result<String, WriteError> {
    layout::write(&without_run(layout.clone()), settings)
}

/// Reads the content of a session file, as [`layout::parse`] reads a layout.
/// A line to run that the file holds is dropped. A shell that the file writes
/// out as a command is left as it is: whoever opens the session has to take it
/// only if it is one of the user's shells. So is the name of a profile that the
/// settings no longer have, which a layout is refused for: whoever opens the
/// session has to start another shell there.
pub fn read(bytes: &[u8], settings: &Settings) -> Result<Layout, Vec<Problem>> {
    layout::parse_keeping_profiles(bytes, settings).map(without_run)
}

/// `layout` with no line to run in any pane.
fn without_run(mut layout: Layout) -> Layout {
    // Not deeper than a layout may be: the model and the reader see to that.
    fn strip(node: &mut Node) {
        match node {
            Node::Pane(pane) => pane.run = None,
            Node::Split { children, .. } => {
                for child in children {
                    strip(&mut child.node);
                }
            }
        }
    }
    let windows = layout.windows.iter_mut();
    for tab in windows.flat_map(|window| &mut window.tabs) {
        strip(&mut tab.root);
    }
    layout
}

/// What closing the last of what is open leaves for the next start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaving {
    /// What was open before it was closed.
    Keep,
    /// Nothing: the next start is the usual one.
    Forget,
}

/// What `command`, run for `pane`, leaves behind if it closes the last window
/// there is; `None` if something stays open. Closing the only pane there is,
/// by itself or with its tab, was meant to be rid of it. Closing the window
/// keeps what it held, and so does closing a tab of several panes.
pub fn leaving(workspace: &Workspace, pane: PaneId, command: Command) -> Option<Leaving> {
    let [window] = workspace.windows() else {
        return None;
    };
    let (own, _) = workspace.locate(pane)?;
    let tab = match window.tabs.as_slice() {
        [only] if own == window.id => Some(only),
        _ => None,
    };
    let alone = tab.is_some_and(|tab| tab.tree.panes().count() == 1);
    match command {
        Command::WindowClose if own == window.id => Some(Leaving::Keep),
        Command::PaneClose if alone => Some(Leaving::Forget),
        Command::TabClose if alone => Some(Leaving::Forget),
        Command::TabClose if tab.is_some() => Some(Leaving::Keep),
        _ => None,
    }
}

/// What Windows says about the end of the logon session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEnd {
    /// It asks whether the session may end.
    Asked,
    /// The session ends; the program is about to be stopped.
    Ends,
    /// The session goes on after all.
    Stays,
}

/// Whether the session file is held as it is because the logon session is
/// ending: what closes from then on is the system's doing, not the user's.
#[derive(Debug, Default)]
pub struct Held(bool);

impl Held {
    /// Takes in what Windows said. Returns whether the file is to be written
    /// now, which is once, however many windows are told.
    pub fn hear(&mut self, said: SessionEnd) -> bool {
        match said {
            SessionEnd::Asked | SessionEnd::Ends => !std::mem::replace(&mut self.0, true),
            SessionEnd::Stays => {
                self.0 = false;
                false
            }
        }
    }

    /// The user is at work, so the session did not end.
    pub fn release(&mut self) {
        self.0 = false;
    }

    pub fn is_held(&self) -> bool {
        self.0
    }
}

/// When to write the session while the program runs: a while after something
/// happened, however much happened in between. Nothing is due while nothing
/// happens.
#[derive(Debug, Default)]
pub struct Later {
    stirred: bool,
    due: Option<Instant>,
}

impl Later {
    /// Something happened that may have changed what is open.
    pub fn stir(&mut self) {
        self.stirred = true;
    }

    /// Whether the time has come, `wait` after the first stir since the last
    /// time.
    pub fn take_due(&mut self, now: Instant, wait: Duration) -> bool {
        let stirred = std::mem::take(&mut self.stirred);
        match self.due {
            // What stirred by now is in what is written now.
            Some(due) if now >= due => {
                self.due = None;
                true
            }
            Some(_) => false,
            None => {
                self.due = stirred.then(|| now.checked_add(wait)).flatten();
                false
            }
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.due
    }
}

#[cfg(test)]
mod tests;
