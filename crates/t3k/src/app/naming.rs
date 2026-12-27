//! Naming a tab or a pane in place: what is being named, what an event does
//! while it is, when the edit is over and which presses start one. Nothing here
//! calls Windows; [`super::renaming`] carries the answers out.
//!
//! An edit takes every key press and every typed character, so that nothing of
//! them reaches a program or runs a shortcut. It is over, and the name stored,
//! on Enter, on a press outside it, before any command and when the window
//! loses the keyboard focus; on Esc the name stays as it was. If what is named
//! is gone, the edit is dropped.

use crate::frame::chrome::text_cells;
use t3k_core::model::{ModelError, PaneId, TabId, WindowId, Workspace};

use super::chrome::Overlay;
use super::edit::{Edited, LineEdit};
use super::event::InputEvent;
use super::keymap::KeyRouter;
use crate::frame::chrome::{Hit, TabHit};

/// What a name is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Tab(TabId),
    Pane(PaneId),
}

/// What a press at `hit` would name by a double click: the label of a tab, not
/// its close mark, or a header.
pub fn named_at(hit: Hit) -> Option<Target> {
    match hit {
        Hit::Tabs(TabHit::Tab(tab)) => Some(Target::Tab(tab)),
        Hit::Header(pane) => Some(Target::Pane(pane)),
        _ => None,
    }
}

/// The tab that has to be shown before the name of `target` can be typed:
/// `None` if it is shown already, or if there is no such tab or pane.
pub fn hidden_tab(target: Target, workspace: &Workspace, window: WindowId) -> Option<TabId> {
    let tab = match target {
        Target::Tab(tab) => workspace.tab(tab)?.id,
        Target::Pane(pane) => workspace.locate(pane)?.1,
    };
    (workspace.window(window)?.active != tab).then_some(tab)
}

/// What becomes of an edit after the window was laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Keep,
    /// It is not where it can be seen any more.
    Store,
    /// What it names is gone.
    Drop,
}

impl Fate {
    /// Whether the edit is over, and if so whether the name is stored.
    pub fn ends(self) -> Option<bool> {
        match self {
            Self::Keep => None,
            Self::Store => Some(true),
            Self::Drop => Some(false),
        }
    }
}

/// One name being typed.
#[derive(Debug)]
pub struct Naming {
    target: Target,
    edit: LineEdit,
    /// The key whose first press the edit saw last: only its repeats count. A
    /// key held since before the edit, as the one of its shortcut, types
    /// nothing.
    held: Option<u16>,
}

impl Naming {
    /// An edit of the name `target` has now, empty where it has none; `None` if
    /// there is no such tab or pane.
    pub fn new(target: Target, workspace: &Workspace) -> Option<Self> {
        let name = match target {
            Target::Tab(tab) => &workspace.tab(tab)?.name,
            Target::Pane(pane) => &workspace.pane(pane)?.name,
        };
        Some(Self {
            target,
            edit: LineEdit::new(name.as_deref().unwrap_or("")),
            held: None,
        })
    }

    pub fn target(&self) -> Target {
        self.target
    }

    /// The text as it is being typed.
    pub fn text(&self) -> &str {
        self.edit.text()
    }

    /// What the chrome draws of the edit.
    pub fn overlay(&self) -> Overlay<'_> {
        let look = self.edit.look();
        match self.target {
            Target::Tab(_) => Overlay {
                tab_edit: Some(look),
                ..Overlay::default()
            },
            Target::Pane(pane) => Overlay {
                header_edit: Some((pane, look)),
                ..Overlay::default()
            },
        }
    }

    /// Whether `hit` is on the field the name is typed in.
    pub fn covers(&self, hit: Hit) -> bool {
        named_at(hit) == Some(self.target)
    }

    /// Puts pasted text in. Returns whether the name changed.
    pub fn paste(&mut self, text: &str) -> bool {
        self.edit.insert(text)
    }

    fn handle(&mut self, event: &InputEvent) -> Edited {
        if let InputEvent::Key(stroke) = event {
            if !stroke.repeat {
                self.held = Some(stroke.vk);
            } else if self.held != Some(stroke.vk) {
                return Edited::Unchanged;
            }
        }
        self.edit.handle(event)
    }

    /// What becomes of the edit in `window`; `placed` says whether the chrome
    /// has the tab bar or the header it is typed in.
    pub fn fate(&self, workspace: &Workspace, window: WindowId, placed: bool) -> Fate {
        let Some(window) = workspace.window(window) else {
            return Fate::Drop;
        };
        let shown = match self.target {
            Target::Tab(id) => {
                if !window.tabs.iter().any(|tab| tab.id == id) {
                    return Fate::Drop;
                }
                window.active == id
            }
            Target::Pane(pane) => {
                let Some((_, own)) = workspace.locate(pane) else {
                    return Fate::Drop;
                };
                window.active == own
            }
        };
        if shown && placed {
            Fate::Keep
        } else {
            Fate::Store
        }
    }

    /// What the layout has to keep a tab bar or a header for: what is named,
    /// while it is there and in the shown tab.
    pub fn holds_place(&self, workspace: &Workspace, window: WindowId) -> Option<Target> {
        (self.fate(workspace, window, true) == Fate::Keep).then_some(self.target)
    }

    /// Stores what was typed. A name of which nothing can be seen is none: the
    /// tab or pane is called by its automatic title again.
    pub fn store(self, workspace: &mut Workspace) -> Result<(), ModelError> {
        let invisible = self.edit.is_invisible();
        let text = self.edit.finish();
        let name = (!invisible && !text.trim().is_empty()).then_some(text);
        match self.target {
            Target::Tab(tab) => workspace.set_tab_name(tab, name)?,
            Target::Pane(pane) => workspace.set_pane_name(pane, name)?,
        };
        Ok(())
    }
}

/// Whether nothing of `name` can be seen, so that it is no name.
pub fn is_no_name(name: &str) -> bool {
    name.trim().is_empty() || text_cells(name) == 0
}

/// What the application does with an event that is not of the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// No business of an edit: it goes where it always goes.
    No,
    /// The edit took it and there is nothing to draw.
    Kept,
    /// The edit took it and looks different now.
    Redraw,
    /// The clipboard is to be given to [`Naming::paste`].
    Paste,
    /// The edit is over.
    End { store: bool },
    /// The edit is over and stored, and the event is for the panes as well.
    StoreAndPass,
}

impl Taken {
    /// Whether the event is done with and nothing else may see it.
    pub fn used_up(self) -> bool {
        !matches!(self, Self::No | Self::StoreAndPass)
    }
}

/// Gives an event to the name being typed, if one is. A key press or text it
/// takes is used up: `router` forgets the key that was held, so that no repeat
/// of the press counts for a pane or a shortcut afterwards.
pub fn take(naming: &mut Option<Naming>, router: &mut KeyRouter, event: &InputEvent) -> Taken {
    let Some(naming) = naming else {
        return Taken::No;
    };
    match event {
        InputEvent::KeyUp(_)
        | InputEvent::Mouse(_)
        | InputEvent::PointerLeft
        | InputEvent::CaptureLost => {
            return Taken::No;
        }
        // The editor would give up; like a file manager, the name is kept.
        InputEvent::FocusLost => return Taken::StoreAndPass,
        InputEvent::Key(_) | InputEvent::Text { .. } => {}
    }
    router.reset();
    match naming.handle(event) {
        Edited::Unchanged => Taken::Kept,
        Edited::Changed => Taken::Redraw,
        Edited::Paste => Taken::Paste,
        Edited::Commit => Taken::End { store: true },
        Edited::Cancel => Taken::End { store: false },
    }
}

#[cfg(test)]
mod tests;
