//! What the user asked for and what it does to the panes: commands, focus,
//! input, paste, copy, scrolling, and the messages a pane shows over its
//! output.

use std::time::Instant;

use t3k_core::alacritty_terminal::Term;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::command::Command;
use t3k_core::input::KeyEvent;
use t3k_core::model::{Effects, PaneId, TabId, WindowId};
use t3k_core::{InputError, Listener, Pane};

use super::attention::now_ms;
use super::chrome::{Overlay, PaneFacts};
use super::clipboard::Clipboard;
use super::closing;
use super::commands::{self, Change, ChromeOptions, Geometry, Step};
use super::control::{Control, Gate, Host, Outcome};
use super::dispatch::Shortcuts;
use super::drag::Paste;
use super::event::InputEvent;
use super::focus::{self, Focus, FocusStep};
use super::hidden;
use super::keymap::Route;
use super::naming::{self, Naming};
use super::panes::{mode_of, opened_launch};
use super::pointer;
use super::requests::{Launch, PaneLaunch, Source};
use super::route::{self, Recipients};
use super::searching;
use super::shortcuts::Action;
use super::trace::InputTrace;
use super::windows::place;
use super::{App, Arrangement};
use crate::frame::chrome::{Scale, tint_rgb};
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
pub(super) struct Link<'a> {
    pane: &'a Pane,
    clipboard: &'a mut Clipboard,
    trace: &'a mut Option<InputTrace>,
    written: &'a mut Option<Instant>,
    keys: Shortcuts<'a>,
    /// The tab of the pane types into all its panes.
    broadcasts: bool,
    /// What a send lets the pane take.
    gate: Gate,
}

impl Link<'_> {
    /// Writes what the terminal says by itself, a focus report for one: it is
    /// no input of the user, and the pane does not count as written to.
    fn write_own(&mut self, bytes: &[u8]) -> Result<(), InputError> {
        self.pane.write_input(bytes)?;
        self.record(bytes);
        Ok(())
    }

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
        self.write_own(bytes)?;
        *self.written = Some(Instant::now());
        Ok(())
    }

    fn gate(&self) -> Gate {
        self.gate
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

    fn route_key(&mut self, event: &KeyEvent) -> Route {
        let alt_screen = self.mode().contains(TermMode::ALT_SCREEN);
        self.keys.route(event, alt_screen)
    }

    fn forget_key(&mut self) {
        self.keys.forget();
    }

    fn broadcasts(&self) -> bool {
        self.broadcasts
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
    /// Whether a question or a name field of the window being served concerns
    /// the pane: it is about the pane, its tab or the window, or drawn on it.
    /// A message on the pane that nobody has answered by a key counts too: it
    /// would go with the pane.
    pub(super) fn asked_about(&self, id: PaneId) -> bool {
        let on_it = self
            .win
            .panes
            .get(id)
            .is_some_and(|slot| slot.control.prompt().is_some() || slot.error.is_some());
        let tab = self.workspace.locate(id).map(|(_, tab)| tab);
        let close = self.win.closing.question().is_some_and(|question| {
            question.on() == id
                || match question.target() {
                    closing::Target::Pane(pane) => pane == id,
                    closing::Target::Tab(other) => Some(other) == tab,
                    closing::Target::Window | closing::Target::Program => true,
                }
        });
        // Asked on another window, that one is about this pane too.
        let close = close || self.asking_to_exit().is_some();
        let name = self.win.naming.as_ref();
        on_it
            || close
            || name.is_some_and(|naming| match naming.target() {
                naming::Target::Pane(pane) => pane == id,
                naming::Target::Tab(other) => Some(other) == tab,
            })
    }

    /// Shows the message of a pane that [`overlay_text`] picks, if any.
    pub(super) fn show_overlay(&mut self, id: PaneId) {
        let win = &mut *self.win;
        let cell = win.surface.metrics().width.max(1);
        let Some(slot) = win.panes.get_mut(id) else {
            return;
        };
        // In cells, as far as the pane shows them.
        let width = (slot.screen.frame().rect.width / cell) as usize;
        let question = win.closing.text_on(id, width);
        let question = question.or_else(|| slot.control.prompt_within(width));
        let copying = slot.copying.as_deref();
        let text = overlay_text(
            question,
            slot.refusal.as_deref().or(slot.error.as_deref()),
            copying.or(slot.end_line.as_deref()),
        );
        // Setting the same text again would draw its row again.
        if slot.screen.overlay() != text {
            match question {
                Some(question) => slot.screen.set_question(question),
                None => slot.screen.set_overlay(text),
            }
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
            // The newer message is the one to read.
            slot.refusal = None;
        }
        self.show_overlay(id);
    }

    /// Lets `act` use the controller of a pane of the window, with that pane
    /// behind it. `None` if there is no such pane.
    pub(super) fn with_control<R>(
        &mut self,
        id: PaneId,
        act: impl FnOnce(&mut Control, &mut Link<'_>) -> R,
    ) -> Option<R> {
        let win = &mut *self.win;
        let slot = win.panes.get_mut(id)?;
        let mut link = Link {
            pane: &slot.pane,
            clipboard: &mut self.clipboard,
            trace: &mut slot.trace,
            written: &mut slot.written,
            keys: Shortcuts {
                router: &mut win.keys,
                bindings: self.prefs.bindings(),
                workspace: &self.workspace,
                window: win.id,
                pane: id,
                copying: self.transfers.busy(id),
                far_end: slot.far_end.is_some(),
            },
            broadcasts: slot.broadcast,
            gate: self.transfers.gate(id, slot.control.agreed_send()),
        };
        Some(act(&mut slot.control, &mut link))
    }

    /// Takes over what an event did to a pane.
    fn apply(&mut self, id: PaneId, outcome: Outcome) {
        if let Some(slot) = self.win.panes.get_mut(id) {
            slot.schedule.view_changed |= outcome.redraw;
            if outcome.clear_error {
                slot.error = None;
                slot.refusal = None;
            }
            if outcome.typed && slot.alert.typed(now_ms) {
                self.win.chrome.mark();
                self.settle_flash();
            }
        }
        // After the messages were cleared: a send that this ends says so.
        if outcome.cancel_send {
            self.cancel_copy(id);
        }
        match outcome.error {
            Some(error) => self.show_error(id, error),
            None => self.show_overlay(id),
        }
        if outcome.zoom != 0 {
            // Taken over before the next frame.
            self.text_size.zoom(outcome.zoom);
        }
        if let Some((command, times)) = outcome.command {
            for _ in 0..times {
                // A refusal is shown over the pane by the command itself.
                if self.run_command(command).is_err() {
                    break;
                }
            }
        }
        if let Some((shell, drop)) = outcome.far_end {
            self.far_end_answered(id, shell, drop);
        }
        if let Some(shared) = outcome.shared {
            self.share(id, shared);
        }
    }

    /// Lets the controller of a pane act on an event, or on the time if there
    /// is none.
    pub(super) fn control_pane(&mut self, id: PaneId, event: Option<InputEvent>, now: Instant) {
        let Some(view) = self.win.view(id) else {
            return;
        };
        let outcome = self.with_control(id, |control, link| match event {
            Some(event) => control.handle(event, &view, link, now),
            None => control.tick(&view, link, now),
        });
        if let Some(outcome) = outcome {
            self.apply(id, outcome);
        }
    }

    /// Does what a command asks of the controller of a pane.
    fn pane_action(&mut self, id: PaneId, action: Action) {
        if let Some(outcome) = self.with_control(id, |control, link| control.run(action, link)) {
            self.apply(id, outcome);
        }
    }

    /// Pastes a text the application made itself into a pane of the window, see
    /// [`Control::paste_made`](super::control::Control::paste_made).
    pub(super) fn paste_into(&mut self, id: PaneId, paste: &Paste) {
        let outcome = self.with_control(id, |control, link| {
            control.paste_made(&paste.text, paste.bracketed, link)
        });
        if let Some(outcome) = outcome {
            self.apply(id, outcome);
        }
    }

    /// The client area of the window and what chrome takes of it.
    pub(super) fn geometry(&self) -> Geometry {
        let size = self.win.surface.size();
        let cell = self.win.surface.metrics();
        let dpi = self.win.surface.dpi();
        match self.arrangement {
            Arrangement::Grid => Geometry::new(size, cell),
            Arrangement::Model => Geometry::with_chrome(size, cell, dpi, self.chrome_options)
                .while_naming(
                    self.win
                        .naming
                        .as_ref()
                        .and_then(|naming| naming.holds_place(&self.workspace, self.win.id)),
                ),
        }
    }

    /// Takes over the settings that decide what chrome the windows have and
    /// lays them out anew.
    pub(super) fn set_chrome_options(&mut self, options: ChromeOptions) {
        self.chrome_options = options;
        self.in_each_window(|app| {
            app.cancel_gesture();
            app.arrange();
        });
    }

    /// Writes the tab bar and the headers, if what they show may have changed
    /// since the last time.
    pub fn refresh_chrome(&mut self) {
        self.settle_searches();
        // What lies under a pointer that stays may be another thing afterwards.
        // Highlighting that moves nothing, so twice is enough.
        for _ in 0..2 {
            if !self.win.chrome.is_dirty() {
                return;
            }
            self.write_chrome();
            self.update_hover();
            // A search bar may have come over a link, or left one.
            self.follow_link();
        }
    }

    fn write_chrome(&mut self) {
        let watched = self.watched();
        let Some(window) = self.workspace.window(self.win.id) else {
            return;
        };
        let win = &mut *self.win;
        let panes = &win.panes;
        let facts = |id| {
            panes
                .get(id)
                .map_or_else(PaneFacts::default, |slot| PaneFacts {
                    title: slot.title.as_deref(),
                    program: Some(slot.launch.shell.program.as_path()),
                    unseen: slot.unseen,
                    alert: slot.alert.status(),
                })
        };
        let naming = win.naming.as_ref();
        let shown = panes.shown();
        let statuses: Vec<_> = shown
            .iter()
            .filter_map(|slot| slot.search.as_ref().map(|finder| finder.status()))
            .collect();
        let cell = win.surface.metrics().height.max(1);
        let finds = searching::bars(shown, &statuses, win.chrome.scale(), cell);
        let mut overlay = naming.map_or_else(Overlay::default, Naming::overlay);
        overlay.finds = &finds;
        overlay.watched = watched;
        overlay.blink = self.prefs.settings().alerts.blink;
        overlay.dimmed = self.blink.dimmed();
        // The surface keeps these fonts, so they are there.
        match self.engine.interface(win.surface.dpi()) {
            Ok(font) => win
                .chrome
                .draw(window, &self.workspace, facts, &overlay, font),
            Err(error) => log::record(&format!("the tab bar cannot be drawn: {error}")),
        }
    }

    /// Runs a command for the focused pane of the window: the one way for the
    /// menu, the shortcuts and the script. A command that is refused says why
    /// over that pane, and the error is returned as well.
    pub fn run_command(&mut self, command: Command) -> Result<Executed, String> {
        let Some(pane) = commands::target(&self.workspace, self.win.id, None) else {
            return Err("there is no pane".to_owned());
        };
        self.run_command_for(pane, command)
    }

    /// [`App::run_command`] for a pane that need not be the focused one.
    pub(super) fn run_command_for(
        &mut self,
        pane: PaneId,
        command: Command,
    ) -> Result<Executed, String> {
        if self.win.closed {
            return Err("there is no window".to_owned());
        }
        self.front = self.win.id;
        // A name being typed is stored before anything is done.
        self.end_naming(true);
        // After the name, which a question may have to say.
        if self.ask_before(pane, command) {
            return Ok(Executed::Done);
        }
        // Not work for the model, which knows nothing of copies.
        if command == Command::TransferCancel {
            return Ok(self.cancel_copy(pane));
        }
        // Nor of what the user has said of a remote session.
        if command == Command::DropForgetShell {
            return Ok(self.forget_far_end(pane));
        }
        // Nor of the search bar, which takes a paste while it has the keys.
        if self.search_command(pane, command) {
            return Ok(Executed::Done);
        }
        // Nor of what wants the user.
        if command == Command::PaneNextWaiting {
            return self.go_to_next_waiting(pane);
        }
        if command == Command::PaneDismiss {
            return Ok(self.dismiss_alert(pane));
        }
        let alt_screen = self
            .win
            .panes
            .get(pane)
            .is_some_and(|slot| slot.pane.mode().contains(TermMode::ALT_SCREEN));
        let made = if commands::opens_window(&self.workspace, self.win.id, command, pane) {
            let named = commands::opens_named(&self.workspace, command, pane);
            match self.make_window_from_this(named) {
                Ok(made) => Some(made),
                Err(error) => {
                    self.show_error(pane, error.clone());
                    return Err(error);
                }
            }
        } else {
            None
        };
        let geometry = self.geometry();
        // While all of it is there.
        self.before_closing(pane, command);
        let step = commands::execute(
            &mut self.workspace,
            self.win.id,
            command,
            pane,
            &geometry,
            alt_screen,
        );
        // What was refused before does not stand beside what is done now.
        if matches!(
            step,
            Ok(Step::Change(_) | Step::Pane(..) | Step::Name(_) | Step::Window)
        ) {
            self.clear_refusals();
        }
        match step {
            Ok(Step::Change(change)) => {
                if let Some(made) = made {
                    self.add_window(made, true);
                }
                self.enter_after(command, pane, &change.effects);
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
            Ok(Step::Window) => self.run_window_command(command),
            Ok(Step::Menu(popup)) => {
                self.want_menu(popup, None);
                Ok(Executed::Done)
            }
            Ok(Step::Name(target)) => match self.start_naming(target) {
                Ok(()) => Ok(Executed::Done),
                Err(error) => {
                    self.refuse(pane, error.clone());
                    Err(error)
                }
            },
            Err(error) => {
                self.refuse(pane, error.clone());
                Err(error)
            }
        }
    }

    /// Says over `pane` why what was asked for cannot be done, which is no
    /// failure of the program: said, not logged.
    pub(super) fn refuse(&mut self, pane: PaneId, why: String) {
        self.clear_refusals();
        if let Some(slot) = self.win.panes.get_mut(pane) {
            slot.refusal = Some(why);
        }
        self.show_overlay(pane);
    }

    /// Takes the messages about refused commands away.
    pub(super) fn clear_refusals(&mut self) {
        while let Some(id) = self
            .win
            .panes
            .all()
            .iter()
            .find(|slot| slot.refusal.is_some())
            .map(|slot| slot.id())
        {
            if let Some(slot) = self.win.panes.get_mut(id) {
                slot.refusal = None;
            }
            self.show_overlay(id);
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
        self.activate_tab(tab)
    }

    pub(super) fn activate_tab(&mut self, tab: TabId) -> Result<(), String> {
        let effects = self.workspace.activate(tab).map_err(|e| e.to_string())?;
        self.enter_front_tabs(&effects, None);
        self.apply_change(Change {
            effects,
            ..Change::default()
        })
    }

    /// Does what a change of the model asks for, in every window it is about:
    /// ends, starts and moves panes, lays the windows out again, moves the focus
    /// and brings a window to the user.
    pub(super) fn apply_change(&mut self, change: Change) -> Result<(), String> {
        let Change {
            effects,
            new,
            like,
            from,
            raise,
        } = change;
        let launch = Launch::Opened { like, from };
        let new = new.into_iter().map(|id| (id, launch.clone())).collect();
        self.apply_launches(effects, new, raise, Source::User)
    }

    /// Does what a change of the model asks for: `new` says what to start in
    /// each new pane, `source` who asked.
    pub(super) fn apply_launches(
        &mut self,
        effects: Effects,
        new: Vec<(PaneId, Launch)>,
        raise: Option<WindowId>,
        source: Source,
    ) -> Result<(), String> {
        let ids: Vec<PaneId> = new.iter().map(|&(id, _)| id).collect();
        let gesture_ends = pointer::ends_gesture(&effects, &ids);
        let mut windows = effects.relayout;
        windows.extend_from_slice(&effects.closed_windows);
        let changed = windows.len();
        // The one all of this began in has to look at itself in any case.
        if !windows.contains(&self.win.id) {
            windows.push(self.win.id);
        }
        // A drag over what is about to move would be about nothing.
        if gesture_ends {
            for &window in &windows {
                self.in_window(window, Self::cancel_gesture);
            }
        }
        for &id in &effects.closed_panes {
            self.remove_pane(id);
        }
        if windows.len() > 1 {
            self.follow_moves();
        }
        let mut failure = None;
        // Read before any is started: a new pane may be like one that is
        // replaced.
        let new: Vec<(PaneId, PaneLaunch)> = new
            .into_iter()
            .map(|(id, launch)| (id, self.resolve_launch(launch)))
            .collect();
        for (id, launch) in new {
            if let Err(error) = self.start_pane(id, launch) {
                // The model must not hold a pane that does not exist.
                if let Err(e) = self.workspace.close_pane(id) {
                    log::record(&format!("removing pane {id} from the model failed: {e}"));
                }
                failure = Some(error);
            }
        }
        for &window in &effects.closed_windows {
            self.in_window(window, |app| {
                app.win.closed = true;
                app.close_own_about();
                app.win.window.hide();
            });
        }
        for (at, &window) in windows.iter().enumerate() {
            self.in_window(window, |app| {
                if at < changed {
                    app.arrange();
                }
                app.follow_focus();
                app.settle_flash();
            });
        }
        if let Some(window) = raise {
            self.in_window(window, |app| {
                app.win.window.raise();
                app.front = source.front_after(app.front, window);
            });
        }
        for &window in &windows {
            self.in_window(window, Self::review_question);
        }
        failure.map_or(Ok(()), Err)
    }

    /// What `launch` stands for now.
    fn resolve_launch(&mut self, launch: Launch) -> PaneLaunch {
        match launch {
            Launch::Given(launch) => launch,
            Launch::Opened { like, from } => {
                opened_launch(like, from, |id| self.slot(id), &self.shell)
            }
        }
    }

    /// Closes the panes whose programs ended cleanly, as the settings ask and
    /// as the user would close them; nothing runs there to ask about. Returns
    /// whether there were any.
    pub(super) fn close_ended(&mut self) -> bool {
        if self.ended.is_empty() {
            return false;
        }
        for id in std::mem::take(&mut self.ended) {
            // It may have been closed by now.
            let Some(window) = self.window_of(id) else {
                continue;
            };
            self.in_window(window, |app| {
                // A question or a copy can have come up since the end was seen.
                if app.transfers.busy(id) || app.asked_about(id) {
                    return;
                }
                let why = "a pane closed by itself: its program ended with exit code 0";
                log::record(&app.of_pane(id, why));
                app.before_closing(id, Command::PaneClose);
                let closed = app.workspace.close_pane(id).map_err(|e| e.to_string());
                let applied = closed.and_then(|effects| {
                    app.apply_change(Change {
                        effects,
                        ..Change::default()
                    })
                });
                if let Err(error) = applied {
                    app.show_error(app.win.focus, format!("closing a pane failed: {error}"));
                }
            });
        }
        true
    }

    /// Takes over which pane of the window the model says has the focus.
    fn follow_focus(&mut self) {
        if let Some(focus) = commands::target(&self.workspace, self.win.id, None) {
            self.set_focus(Focus {
                pane: focus,
                window: self.win.focused,
            });
            // A pane that came from another window brought its title along.
            self.win.update_title();
        }
    }

    /// Gives the shown panes their places: those of the fixed grid, or those
    /// the tree of the visible tab says, which also decides what is shown.
    pub(super) fn arrange(&mut self) {
        match self.arrangement {
            Arrangement::Grid => self.win.layout_grid(),
            Arrangement::Model => self.arrange_tab(),
        }
        // Whatever changes which tab a pane is in lays the window out. After
        // the layout, which may have left a tab.
        self.follow_broadcast();
        // Where a header would land was measured on the layout before.
        self.forget_aim();
        // Another cell may be under a pointer that stayed.
        self.relook_link();
        self.update_cursor();
        // The pane of a question may have another width now.
        self.refit_question();
        // Last: it may end the edit and lay the window out again.
        self.settle_naming();
    }

    fn arrange_tab(&mut self) {
        let geometry = self.geometry();
        let cell = self.win.surface.metrics();
        let window = self.workspace.window(self.win.id);
        let (tabs, active) =
            window.map_or((0, None), |window| (window.tabs.len(), Some(window.active)));
        if self.win.shown_tab != active {
            if let Some(left) = self.win.shown_tab {
                self.leave_tab(left);
            }
            self.win.shown_tab = active;
        }
        let win = &mut *self.win;
        self.left.clear();
        self.left
            .extend(win.panes.shown().iter().map(|slot| slot.id()));
        commands::arrange(
            &self.workspace,
            win.id,
            &geometry,
            &mut win.solved,
            &mut self.order,
            &mut win.panes,
            |slot, rect| {
                place(slot, rect, cell);
                slot.unseen = false;
            },
        );
        self.tint_shown();
        // The button stands in for a menu bar that the settings hide.
        let win = &mut *self.win;
        win.chrome.set_menu_button(!self.prefs.menu_bar());
        win.chrome.place(
            geometry.tab_bar(tabs),
            (cell.width, cell.height),
            Scale::new(win.surface.dpi()),
            &win.solved,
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

    /// Another tab is about to be shown: what the panes of `tab` that are on
    /// the screen printed up to now has been seen.
    fn leave_tab(&mut self, tab: TabId) {
        // A closed tab has nothing to remember.
        if let Some(tab) = self.workspace.tab(tab) {
            hidden::leave_tab(&mut self.win.panes, tab.tree.panes(), Instant::now());
        }
    }

    /// Gives the screens of the shown panes the colour the model has for them.
    fn tint_shown(&mut self) {
        let win = &mut *self.win;
        for spot in &win.solved.panes {
            let tint = self
                .workspace
                .pane(spot.id)
                .and_then(|pane| pane.color)
                .map(tint_rgb);
            if let Some(slot) = win.panes.get_mut(spot.id)
                && slot.tint != tint
            {
                slot.tint = tint;
                slot.screen.set_tint(tint);
                slot.schedule.view_changed = true;
            }
        }
    }

    /// Sends an event to the pane it is for.
    pub(super) fn route(&mut self, event: InputEvent, now: Instant) {
        self.hear_for_links(&event);
        // A release concerns nothing but the panes that got the press: without
        // such a pane it is nothing.
        if let InputEvent::KeyUp(stroke) = &event {
            let panes = self.win.panes.all().iter();
            let panes = panes.map(|slot| (slot.id(), &slot.control));
            for id in route::holders(panes, stroke) {
                self.control_pane(id, Some(event.clone()), now);
            }
            return;
        }
        // The source of a drag holds the mouse: a message means it is over,
        // told or not.
        if matches!(event, InputEvent::Mouse(_)) {
            self.end_drag();
        }
        self.search_sees(&event);
        // Before a question, which Esc would answer.
        if self.escapes_drag(&event) || self.question_takes(&event) {
            return;
        }
        if event == InputEvent::PointerLeft {
            self.win.pointer = None;
            self.follow_link();
            self.update_cursor();
            return;
        }
        if event == InputEvent::FocusLost {
            self.win.keys.reset();
        }
        if self.name_input(&event) || self.search_input(&event) {
            return;
        }
        match event {
            InputEvent::Mouse(mouse) => {
                if self.link_mouse(&mouse) {
                    self.follow_link();
                    self.update_cursor();
                    return;
                }
                let route = self.chrome_mouse(&mouse);
                if let Some(id) = route.focus {
                    self.focus_id(id);
                }
                if let Some(id) = route.target {
                    self.control_pane(id, Some(InputEvent::Mouse(mouse)), now);
                }
                // After the message, which may have ended a drag.
                self.follow_link();
                self.update_cursor();
            }
            event => {
                let win = &mut *self.win;
                if pointer::interrupted(&mut win.mouse, &mut win.router, &event) {
                    self.clear_gesture_marks();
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
    pub(super) fn focus_id(&mut self, id: PaneId) {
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
        // A window that has closed may still name a pane that went to another
        // window alive; the focus there is not this window's to move.
        if self.win.closed || commands::target(&self.workspace, self.win.id, None) == Some(pane) {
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
        let steps = focus::change(from, to, |id| mode_of(panes, id));
        self.win.focus = to.pane;
        self.win.focused = to.window;
        self.do_focus_steps(steps);
        if from != to {
            self.alerts_follow_focus(from, to);
        }
        if from.pane != to.pane {
            self.win.highlight();
            self.win.update_title();
            // The headers and the label of the tab follow the focus.
            self.win.chrome.mark();
        }
    }

    /// Does what [`focus::change`] says to the panes.
    pub(super) fn do_focus_steps(&mut self, steps: Vec<FocusStep>) {
        for step in steps {
            match step {
                FocusStep::Leave(id) => {
                    // The keys stay with a pane, not with a bar left behind.
                    self.leave_search(id);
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
    }

    fn send(&mut self, id: PaneId, bytes: &[u8]) {
        match self.with_control(id, |_, link| link.write_own(bytes)) {
            // There is no such pane, or it has ended, which it says itself.
            // While files are sent through a pane, what is written by itself
            // is dropped.
            None | Some(Ok(()) | Err(InputError::Closed | InputError::Wired)) => {}
            Some(Err(error)) => self.show_error(id, error.to_string()),
        }
    }

    /// Takes a pane out of its window and tells it to close, without waiting.
    /// The caller moves the focus off it and lays the window out again. What
    /// is left of a drag that started in it goes nowhere.
    pub(super) fn remove_pane(&mut self, id: PaneId) -> bool {
        let Some(window) = self.window_of(id) else {
            return false;
        };
        self.close_send(id);
        let removed = self.in_window(window, |app| {
            app.win.router.forget(id);
            app.host.remove(&mut app.win.panes, id)
        });
        removed == Some(true)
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
