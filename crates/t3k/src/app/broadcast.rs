//! Typing into all panes of a tab at once. A controller hands back what its
//! pane was given ([`Shared`]); here it goes to the controllers of the other
//! panes of the tab, shown or not, and each of them encodes it for its own
//! terminal, see [`Control::receive`](super::control::Control::receive).
//! Whether a tab does this is in the model, as
//! [`Tab::broadcast`](t3k_core::model::Tab::broadcast).

use t3k_core::PASTE_CAP;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::input::paste_needs_confirmation;
use t3k_core::model::PaneId;

use super::App;
use super::attention::now_ms;
use super::control::{Gate, Outcome, Shared, Typing};
use super::panes::mode_of;

/// Why `bytes` of text are not pasted into `panes` panes at once: each pane
/// queues a copy of its own, and all of them together are bounded.
fn too_much(bytes: usize, panes: usize) -> Option<String> {
    (bytes.saturating_mul(panes) > PASTE_CAP).then(|| {
        format!(
            "paste failed: {bytes} bytes into each of {panes} panes is more than the limit of \
             {PASTE_CAP} bytes in all"
        )
    })
}

impl App {
    /// Tells every pane of the window whether its tab types into all of them,
    /// for the next key. A pane of a tab that does not loses a question about
    /// pasting into several.
    pub(super) fn follow_broadcast(&mut self) {
        let Some(window) = self.workspace.window(self.win.id) else {
            return;
        };
        let mut dropped = Vec::new();
        for tab in &window.tabs {
            for id in tab.tree.panes() {
                if let Some(slot) = self.win.panes.get_mut(id) {
                    slot.broadcast = tab.broadcast;
                    if !tab.broadcast && slot.control.cancel_paste_all() {
                        dropped.push(id);
                    }
                }
            }
        }
        for id in dropped {
            self.show_overlay(id);
        }
    }

    /// The panes of the tab of `of` that take what goes to all of them, `of`
    /// included: none if the tab does not broadcast. Left out are panes whose
    /// program has ended and panes with a question of their own.
    fn receivers(&self, of: PaneId) -> Vec<PaneId> {
        let tab = self.workspace.locate(of);
        let tab = tab.and_then(|(_, tab)| self.workspace.tab(tab));
        let Some(tab) = tab.filter(|tab| tab.broadcast) else {
            return Vec::new();
        };
        let takes = |id: &PaneId| {
            let slot = self.win.panes.get(*id);
            slot.is_some_and(|slot| !slot.ended && slot.control.takes_broadcast())
                && slot.is_some_and(|slot| {
                    self.transfers.gate(*id, slot.control.agreed_send()) == Gate::Open
                })
        };
        tab.tree.panes().filter(takes).collect()
    }

    /// Hands round what the controller of `from`, a pane of the window, left
    /// for the panes of its tab.
    pub(super) fn share(&mut self, from: PaneId, shared: Shared) {
        match shared {
            // `from` has it already.
            Shared::Typed(typing) => {
                for id in self.receivers(from) {
                    if id != from {
                        self.type_into(id, &typing);
                    }
                }
            }
            Shared::Paste(text) => self.paste_to_all(from, text),
            Shared::Agreed { text, into } => {
                // Those that were asked about and still take it.
                let still = self.receivers(from);
                for id in into {
                    if still.contains(&id) {
                        let bracketed = self.bracketed(id);
                        self.paste_one(id, &text, bracketed);
                    }
                }
            }
        }
    }

    fn type_into(&mut self, id: PaneId, typing: &Typing) {
        let outcome = self.with_control(id, |control, link| control.receive(typing, link));
        if let Some(outcome) = outcome {
            self.heard(id, outcome);
        }
    }

    fn bracketed(&self, id: PaneId) -> bool {
        mode_of(&self.win.panes, id).contains(TermMode::BRACKETED_PASTE)
    }

    /// Pastes the clipboard text `text` into all panes of the tab of `from`, or
    /// asks on `from` first, once for all of them, if one of them would run
    /// lines of it.
    fn paste_to_all(&mut self, from: PaneId, text: String) {
        // Each mode is read once: what decides against asking is what the text
        // is sent by.
        let into: Vec<(PaneId, bool)> = self
            .receivers(from)
            .into_iter()
            .map(|id| (id, self.bracketed(id)))
            .collect();
        if into.is_empty() {
            return;
        }
        if let Some(error) = too_much(text.len(), into.len()) {
            self.show_error(from, error);
            return;
        }
        let asks = into
            .iter()
            .any(|&(_, bracketed)| paste_needs_confirmation(&text, bracketed));
        if asks {
            let into = into.into_iter().map(|(id, _)| id).collect();
            if let Some(slot) = self.win.panes.get_mut(from) {
                slot.control.ask_paste_all(text, into);
            }
            self.show_overlay(from);
        } else {
            for (id, bracketed) in into {
                self.paste_one(id, &text, bracketed);
            }
        }
    }

    fn paste_one(&mut self, id: PaneId, text: &str, bracketed: bool) {
        let outcome = self.with_control(id, |control, link| {
            control.paste_made(text, bracketed, link)
        });
        if let Some(outcome) = outcome {
            self.heard(id, outcome);
        }
    }

    /// Takes over what input from elsewhere in the tab did to a pane, as if it
    /// had been given there: it takes the message of the pane away, unless the
    /// pane is not on the screen, where nobody has read it.
    fn heard(&mut self, id: PaneId, outcome: Outcome) {
        let win = &mut *self.win;
        let shown = win.panes.position(id).is_some();
        let Some(slot) = win.panes.get_mut(id) else {
            return;
        };
        slot.schedule.view_changed |= outcome.redraw;
        let mut cleared = false;
        if outcome.typed && slot.alert.typed(now_ms) {
            win.chrome.mark();
        }
        if outcome.clear_error && shown {
            let (error, refusal) = (slot.error.take(), slot.refusal.take());
            cleared = error.is_some() || refusal.is_some();
        }
        match outcome.error {
            Some(error) => self.show_error(id, error),
            None if cleared => self.show_overlay(id),
            None => {}
        }
        // Input a client typed may have answered a window that flashes.
        self.settle_flash();
    }
}

#[cfg(test)]
mod tests;
