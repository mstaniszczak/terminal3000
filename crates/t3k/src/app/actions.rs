//! What the user asked for and what it does to the panes: commands, focus,
//! input, paste, copy, scrolling, and the messages a pane shows over its
//! output.

use std::time::Instant;

use t3k_core::alacritty_terminal::Term;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::command::Command;
use t3k_core::model::PaneId;
use t3k_core::{InputError, Listener, Pane};

use super::clipboard::Clipboard;
use super::commands::{self, Change, Geometry, Step};
use super::control::{Host, Outcome};
use super::event::InputEvent;
use super::focus::{self, Focus, FocusStep};
use super::panes::grid_size;
use super::route::{self, Recipients};
use super::shortcuts::Action;
use super::trace::InputTrace;
use super::windows::place;
use super::{App, Arrangement};
use crate::frame::grid;
use crate::log;

/// What became of a command that was not refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Executed {
    Done,
    /// There was nothing to do here: an edge, a free jump slot.
    Nothing,
    /// Not enabled here; a menu shows it greyed out.
    Disabled,
}

/// A pane and the clipboard, as the controller reaches them.
struct Link<'a> {
    pane: &'a Pane,
    clipboard: &'a mut Clipboard,
    trace: &'a mut Option<InputTrace>,
    written: &'a mut Option<Instant>,
    other_panes: bool,
}

impl Link<'_> {
    fn record(&mut self, bytes: &[u8]) {
        if let Some(trace) = self.trace {
            trace.record(bytes);
        }
    }
}

impl Host for Link<'_> {
    type Listener = Listener;

    fn mode(&self) -> TermMode {
        self.pane.mode()
    }

    fn term<R>(&mut self, change: impl FnOnce(&mut Term<Listener>) -> R) -> Option<R> {
        self.pane.update_term(change)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), InputError> {
        self.pane.write_input(bytes)?;
        *self.written = Some(Instant::now());
        self.record(bytes);
        Ok(())
    }

    fn write_paste(&mut self, bytes: Vec<u8>) -> Result<(), InputError> {
        // Recorded first: the bytes are given away.
        let record = self.trace.is_some().then(|| bytes.clone());
        self.pane.write_paste(bytes)?;
        if let Some(bytes) = record {
            self.record(&bytes);
        }
        Ok(())
    }

    fn clipboard_text(&mut self) -> Result<Option<String>, String> {
        self.clipboard.text()
    }

    fn set_clipboard_text(&mut self, text: &str) -> Result<(), String> {
        self.clipboard.set_text(text)
    }

    fn has_other_panes(&self) -> bool {
        self.other_panes
    }
}

/// The most pressing of the messages of a pane: a question about a paste comes
/// before an error, and both before the end of the pane.
fn overlay_text<'a>(
    prompt: Option<&'a str>,
    error: Option<&'a str>,
    end_line: Option<&'a str>,
) -> Option<&'a str> {
    prompt.or(error).or(end_line)
}

impl App {
    /// Shows the message of a pane that [`overlay_text`] picks, if any.
    pub(super) fn show_overlay(&mut self, id: PaneId) {
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        let text = overlay_text(
            slot.control.prompt(),
            slot.error.as_deref(),
            slot.end_line.as_deref(),
        );
        // Setting the same text again would draw its row again.
        if slot.screen.overlay() != text {
            slot.screen.set_overlay(text);
            slot.schedule.view_changed = true;
        }
    }

    /// The text for the log, which names the pane if there are several: by its
    /// place in the reading order, or by its identifier while it is not shown.
    pub(super) fn of_pane(&self, id: PaneId, text: &str) -> String {
        if self.win.panes.len() <= 1 {
            return text.to_owned();
        }
        match self.win.panes.position(id) {
            Some(position) => format!("pane {position}: {text}"),
            None => format!("pane {id}: {text}"),
        }
    }

    pub(super) fn show_error(&mut self, id: PaneId, error: String) {
        log::record(&self.of_pane(id, &error));
        if let Some(slot) = self.win.panes.get_mut(id) {
            slot.error = Some(error);
        }
        self.show_overlay(id);
    }

    /// Takes over what an event did to a pane.
    fn apply(&mut self, id: PaneId, outcome: Outcome) {
        if let Some(slot) = self.win.panes.get_mut(id) {
            slot.schedule.view_changed |= outcome.redraw;
            if outcome.clear_error {
                slot.error = None;
            }
        }
        match outcome.error {
            Some(error) => self.show_error(id, error),
            None => self.show_overlay(id),
        }
        if outcome.pane_step != 0 {
            self.step_focus(outcome.pane_step);
        }
    }

    /// Moves the focus `step` panes on in the reading order of the visible tab,
    /// those behind a zoomed pane included.
    fn step_focus(&mut self, step: i32) {
        let Some(tab) = commands::active_tab(&self.workspace, self.win.id) else {
            return;
        };
        let order: Vec<PaneId> = tab.tree.panes().collect();
        let at = order.iter().position(|&id| id == self.win.focus);
        let next = order.get(grid::cycle(at.unwrap_or(0), order.len(), step));
        if let Some(&next) = next {
            self.focus_id(next);
        }
    }

    /// Whether the visible tab has another pane the focus could go to.
    fn has_other_panes(&self) -> bool {
        commands::active_tab(&self.workspace, self.win.id)
            .is_some_and(|tab| tab.tree.panes().nth(1).is_some())
    }

    /// Lets the controller of a pane act on an event, or on the time if there
    /// is none.
    pub(super) fn control_pane(&mut self, id: PaneId, event: Option<InputEvent>, now: Instant) {
        let Some(view) = self.win.view(id) else {
            return;
        };
        let other_panes = self.has_other_panes();
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        let mut link = Link {
            pane: &slot.pane,
            clipboard: &mut self.clipboard,
            trace: &mut slot.trace,
            written: &mut slot.written,
            other_panes,
        };
        let outcome = match event {
            Some(event) => slot.control.handle(event, &view, &mut link, now),
            None => slot.control.tick(&view, &mut link, now),
        };
        self.apply(id, outcome);
    }

    /// Does what a command asks of the controller of a pane.
    fn pane_action(&mut self, id: PaneId, action: Action) {
        let other_panes = self.has_other_panes();
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        let mut link = Link {
            pane: &slot.pane,
            clipboard: &mut self.clipboard,
            trace: &mut slot.trace,
            written: &mut slot.written,
            other_panes,
        };
        let outcome = slot.control.run(action, &mut link);
        self.apply(id, outcome);
    }

    /// The room the panes of the window are laid out in.
    pub(super) fn geometry(&self) -> Geometry {
        Geometry::new(self.win.renderer.size(), self.win.renderer.metrics())
    }

    /// Runs a command for the focused pane of the window: the one way for the
    /// script, and for the menu and the shortcuts to come. A command that is
    /// refused says why over that pane, and the error is returned as well.
    pub fn run_command(&mut self, command: Command) -> Result<Executed, String> {
        if self.win.closed {
            return Err("there is no window".to_owned());
        }
        let Some(pane) = commands::target(&self.workspace, self.win.id, None) else {
            return Err("there is no pane".to_owned());
        };
        let alt_screen = self
            .win
            .panes
            .get(pane)
            .is_some_and(|slot| slot.pane.mode().contains(TermMode::ALT_SCREEN));
        let geometry = self.geometry();
        let step = commands::execute(
            &mut self.workspace,
            self.win.id,
            command,
            pane,
            &geometry,
            alt_screen,
        );
        match step {
            Ok(Step::Change(change)) => {
                let applied = self.apply_change(change);
                if let Err(error) = &applied {
                    self.show_error(self.win.focus, error.clone());
                }
                applied.map(|()| Executed::Done)
            }
            Ok(Step::Nothing) => Ok(Executed::Nothing),
            Ok(Step::Disabled) => Ok(Executed::Disabled),
            Ok(Step::Pane(id, action)) => {
                self.pane_action(id, action);
                Ok(Executed::Done)
            }
            // What was asked for cannot be done, which is no failure of the
            // program: said, not logged.
            Err(error) => {
                if let Some(slot) = self.win.panes.get_mut(pane) {
                    slot.error = Some(error.clone());
                }
                self.show_overlay(pane);
                Err(error)
            }
        }
    }

    /// Shows the tab at `place` of the tab bar, counted from 0, as a click on
    /// it would.
    pub fn show_tab(&mut self, place: usize) -> Result<(), String> {
        let tab = self
            .workspace
            .window(self.win.id)
            .and_then(|window| window.tabs.get(place))
            .map(|tab| tab.id)
            .ok_or_else(|| format!("there is no tab {}", place + 1))?;
        let effects = self.workspace.activate(tab).map_err(|e| e.to_string())?;
        self.apply_change(Change {
            effects,
            ..Change::default()
        })
    }

    /// Does what a change of the model asks for: ends and starts shells, lays
    /// the window out again and moves the focus.
    fn apply_change(&mut self, change: Change) -> Result<(), String> {
        let Change { effects, new, like } = change;
        for &id in &effects.closed_panes {
            self.remove_pane(id);
        }
        let mut failure = None;
        if !new.is_empty() {
            let shell = like
                .and_then(|id| self.win.panes.get(id))
                .map_or_else(|| self.shell.clone(), |slot| slot.shell.clone());
            let geometry = self.geometry();
            let cell = self.win.renderer.metrics();
            for id in new {
                let body = commands::body_of(&self.workspace, id, &geometry);
                let pixels = body.map_or((0, 0), |rect| (rect.width, rect.height));
                let grid = grid_size(cell, pixels);
                if let Err(error) = self.host.add(&mut self.win.panes, id, shell.clone(), grid) {
                    // The model must not hold a pane that does not exist.
                    if let Err(e) = self.workspace.close_pane(id) {
                        log::record(&format!("removing pane {id} from the model failed: {e}"));
                    }
                    failure = Some(error);
                }
            }
        }
        if effects.closed_windows.contains(&self.win.id) {
            self.win.closed = true;
            self.win.window.hide();
        }
        if !effects.relayout.is_empty() || !effects.closed_panes.is_empty() {
            self.arrange();
        }
        if let Some(focus) = commands::target(&self.workspace, self.win.id, None) {
            self.set_focus(Focus {
                pane: focus,
                window: self.win.focused,
            });
        }
        failure.map_or(Ok(()), Err)
    }

    /// Gives the shown panes their places: those of the fixed grid, or those
    /// the tree of the visible tab says, which also decides what is shown.
    pub(super) fn arrange(&mut self) {
        match self.arrangement {
            Arrangement::Grid => self.win.layout_grid(),
            Arrangement::Model => self.arrange_tab(),
        }
        self.win.highlight();
    }

    fn arrange_tab(&mut self) {
        let geometry = self.geometry();
        let cell = self.win.renderer.metrics();
        self.left.clear();
        self.left
            .extend(self.win.panes.shown().iter().map(|slot| slot.id()));
        commands::arrange(
            &self.workspace,
            self.win.id,
            &geometry,
            &mut self.solved,
            &mut self.order,
            &mut self.win.panes,
            |slot, rect| {
                place(slot, rect, cell);
                slot.unseen = false;
            },
        );
        // Panes that left the screen let go of what they hold: a drag, a
        // button reported to the program as down.
        let left = std::mem::take(&mut self.left);
        for &id in &left {
            if self.win.panes.position(id).is_none() && self.win.panes.get(id).is_some() {
                self.win.router.forget(id);
                self.control_pane(id, Some(InputEvent::CaptureLost), Instant::now());
            }
        }
        self.left = left;
    }

    /// Sends an event to the pane it is for.
    pub(super) fn route(&mut self, event: InputEvent, now: Instant) {
        match event {
            InputEvent::Mouse(mouse) => {
                let under = self.win.pane_under(mouse.x, mouse.y);
                let route = self.win.router.route(mouse.kind, under);
                if let Some(id) = route.focus {
                    self.focus_id(id);
                }
                if let Some(id) = route.target {
                    self.control_pane(id, Some(InputEvent::Mouse(mouse)), now);
                }
            }
            event => {
                if event == InputEvent::CaptureLost {
                    self.win.router.reset();
                }
                match route::recipients(&event, self.win.focus) {
                    Recipients::One(id) => self.control_pane(id, Some(event), now),
                    // Only events without content go to all: the clones are
                    // free.
                    Recipients::All => {
                        for index in 0..self.win.panes.len() {
                            if let Some(id) = self.win.panes.all().get(index).map(|slot| slot.id())
                            {
                                self.control_pane(id, Some(event.clone()), now);
                            }
                        }
                    }
                    Recipients::Nobody => {}
                }
            }
        }
    }

    /// Gives the focus to the shown pane at `position` in reading order.
    pub fn focus_pane(&mut self, position: usize) {
        if let Some(id) = self.win.panes.id_at(position) {
            self.focus_id(id);
        }
    }

    /// Gives the focus to a pane.
    fn focus_id(&mut self, id: PaneId) {
        if self.win.panes.get(id).is_some() {
            self.set_focus(Focus {
                pane: id,
                window: self.win.focused,
            });
        }
    }

    /// The model learns where the user moved the focus, which may activate a
    /// tab or end a zoom.
    fn model_focus(&mut self, pane: PaneId) {
        if commands::target(&self.workspace, self.win.id, None) == Some(pane) {
            return;
        }
        // A pane the model does not know is one that is gone.
        if let Ok(effects) = self.workspace.focus(pane)
            && !effects.relayout.is_empty()
        {
            self.arrange();
        }
    }

    /// Moves the focus, of a pane, of the window or both.
    pub(super) fn set_focus(&mut self, to: Focus) {
        self.model_focus(to.pane);
        let from = self.win.focus_now();
        let panes = &self.win.panes;
        let steps = focus::change(from, to, |id| {
            panes
                .get(id)
                .map_or_else(TermMode::empty, |slot| slot.pane.mode())
        });
        self.win.focus = to.pane;
        self.win.focused = to.window;
        for step in steps {
            match step {
                FocusStep::Leave(id) => {
                    // Whoever comes back later may not remember the question.
                    if let Some(slot) = self.win.panes.get_mut(id) {
                        slot.control.cancel_paste();
                    }
                    self.show_overlay(id);
                }
                FocusStep::Cursor(id, focused) => {
                    if let Some(slot) = self.win.panes.get_mut(id) {
                        slot.screen.set_focused(focused);
                    }
                }
                FocusStep::Report(id, bytes) => self.send(id, bytes),
            }
        }
        if from.pane != to.pane {
            self.win.highlight();
            self.win.update_title();
        }
    }

    fn send(&mut self, id: PaneId, bytes: &[u8]) {
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        let mut link = Link {
            pane: &slot.pane,
            clipboard: &mut self.clipboard,
            trace: &mut slot.trace,
            written: &mut slot.written,
            other_panes: false,
        };
        match link.write(bytes) {
            // The pane has ended, which it says itself.
            Ok(()) | Err(InputError::Closed) => {}
            Err(error) => self.show_error(id, error.to_string()),
        }
    }

    /// Takes a pane out of the window and tells it to close, without waiting.
    /// The caller moves the focus off it and lays the window out again. What
    /// is left of a drag that started in it goes nowhere.
    pub(super) fn remove_pane(&mut self, id: PaneId) -> bool {
        self.win.router.forget(id);
        self.host.remove(&mut self.win.panes, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_comes_before_an_error_and_both_before_the_end() {
        let (question, error, end) = (Some("paste?"), Some("failed"), Some("ended"));
        assert_eq!(overlay_text(question, error, end), question);
        assert_eq!(overlay_text(None, error, end), error);
        assert_eq!(overlay_text(None, None, end), end);
        assert_eq!(overlay_text(None, None, None), None);
    }
}
