//! Carries out what [`super::naming`] decides about a name being typed.

use t3k_core::command::Command;
use t3k_core::input::MouseButton;

use super::App;
use super::event::InputEvent;
use super::naming::{self, Naming, Taken, Target};
use super::pointer::Spot;
use crate::frame::chrome::Hit;

impl App {
    /// Starts typing the name of `target`, with its tab bar or header in place.
    pub(super) fn start_naming(&mut self, target: Target) -> Result<(), String> {
        // A name is typed where it can be seen.
        if let Some(tab) = naming::hidden_tab(target, &self.workspace, self.win.id) {
            self.activate_tab(tab)?;
        }
        let naming =
            Naming::new(target, &self.workspace).ok_or("there is nothing to name any more")?;
        self.cancel_gesture();
        // Its keys go to the name from now on: a question cannot be answered.
        let focus = self.win.focus;
        if let Some(slot) = self.win.panes.get_mut(focus) {
            slot.control.cancel_paste();
        }
        self.leave_search(focus);
        self.show_overlay(focus);
        self.win.naming = Some(naming);
        // The bar may have been scrolled away from the tab.
        self.win.chrome.reveal_active();
        self.arrange();
        // The layout ends an edit that has no place.
        if self.win.naming.is_none() {
            return Err("there is no room to type the name".to_owned());
        }
        Ok(())
    }

    /// Ends the edit, if there is one, and lays the window out without it.
    pub(super) fn end_naming(&mut self, store: bool) {
        let Some(naming) = self.win.naming.take() else {
            return;
        };
        if store && let Err(error) = naming.store(&mut self.workspace) {
            self.show_error(self.win.focus, format!("naming failed: {error}"));
        }
        self.arrange();
    }

    /// After a layout: ends an edit whose tab or pane is gone or out of sight.
    pub(super) fn settle_naming(&mut self) {
        let Some(naming) = &self.win.naming else {
            return;
        };
        let placed = match naming.target() {
            Target::Tab(_) => self.win.chrome.tab_bar().is_some(),
            Target::Pane(pane) => self.win.chrome.has_header(pane),
        };
        if let Some(store) = naming.fate(&self.workspace, self.win.id, placed).ends() {
            self.end_naming(store);
        }
    }

    /// Gives an event that is not of the mouse to the edit. Returns whether it
    /// was used up.
    pub(super) fn name_input(&mut self, event: &InputEvent) -> bool {
        let taken = {
            let win = &mut *self.win;
            naming::take(&mut win.naming, &mut win.keys, event)
        };
        match taken {
            Taken::No | Taken::Kept => {}
            Taken::Redraw => self.win.chrome.mark(),
            Taken::Paste => self.paste_name(),
            Taken::End { store } => self.end_naming(store),
            Taken::StoreAndPass => self.end_naming(true),
        }
        taken.used_up()
    }

    fn paste_name(&mut self) {
        match self.clipboard.text() {
            Ok(Some(text)) => {
                let win = &mut *self.win;
                if let Some(naming) = &mut win.naming
                    && naming.paste(&text)
                {
                    win.chrome.mark();
                }
            }
            Ok(None) => {}
            Err(error) => self.show_error(self.win.focus, format!("paste failed: {error}")),
        }
    }

    /// A button goes down at `at`. Any press beside the name being typed stores
    /// it. Returns whether the press is used up: it is on the field, or what it
    /// was aimed at has moved because a bar or header shown for the edit is
    /// gone. The tab bar stays where it is when only a header goes, so a press
    /// on it still counts.
    pub(super) fn name_press(&mut self, button: MouseButton, at: Spot) -> bool {
        let Some(naming) = &self.win.naming else {
            return false;
        };
        if button == MouseButton::Left && naming.covers(at.hit) {
            return true;
        }
        let seen = self.win.hit(at.x, at.y);
        let chrome = self.win.chrome.frames_before_panes();
        self.end_naming(true);
        let moved = self.win.chrome.frames_before_panes() < chrome;
        let still = matches!(seen, Hit::Tabs(_)) && self.win.hit(at.x, at.y) == seen;
        moved && !still
    }

    /// Runs the command that names `target`, as its shortcut would.
    pub(super) fn rename(&mut self, target: Target) {
        let (pane, command) = match target {
            Target::Tab(tab) => match self.workspace.tab(tab) {
                Some(tab) => (tab.focus, Command::TabRename),
                None => return,
            },
            Target::Pane(pane) => (pane, Command::PaneRename),
        };
        // A refusal is shown by the command itself.
        let _ = self.run_command_for(pane, command);
    }

    /// The tab or pane being named, as `("tab" | "pane", id, text)`.
    pub fn naming_view(&self) -> Option<(&'static str, String, &str)> {
        let naming = self.win.naming.as_ref()?;
        let (kind, id) = match naming.target() {
            Target::Tab(tab) => ("tab", tab.to_string()),
            Target::Pane(pane) => ("pane", pane.to_string()),
        };
        Some((kind, id, naming.text()))
    }
}
