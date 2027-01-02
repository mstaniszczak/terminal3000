//! Carries out what [`super::closing`] decides: puts the question on a pane,
//! takes the input that answers it and closes what was agreed to.

use t3k_core::PaneState;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::command::Command;
use t3k_core::model::{PaneId, TabId, WindowId};

use super::App;
use super::chrome::{PaneFacts, label};
use super::closing::{Busy, Question, Taken, Target};
use super::commands::{self, Step};
use super::dispatch::Shortcuts;
use super::event::InputEvent;
use super::windows::AppWindow;

impl App {
    /// Whether the program of a pane runs.
    fn runs(&self, id: PaneId) -> bool {
        let mut windows = self.win.iter();
        let slot = windows.find_map(|window| window.panes.get(id));
        slot.is_some_and(|slot| {
            matches!(slot.pane.state(), PaneState::Starting | PaneState::Running)
        })
    }

    /// What the tab bar calls a tab.
    fn tab_name(&self, id: TabId) -> String {
        let Some(tab) = self.workspace.tab(id) else {
            return String::new();
        };
        let slot = self.win.panes.get(tab.focus);
        let facts = PaneFacts {
            title: slot.and_then(|slot| slot.title.as_deref()),
            program: slot.map(|slot| slot.launch.shell.program.as_path()),
            unseen: false,
            alert: Default::default(),
        };
        label(tab.name.as_deref(), &facts).to_owned()
    }

    /// Asks before `target` is closed, if the settings and what runs in it call
    /// for that.
    fn ask(&mut self, target: Target) -> bool {
        let question = Question::new(
            self.prefs.settings().confirm_close,
            &self.workspace,
            self.win.id,
            target,
            &Busy {
                running: &|id| self.runs(id),
                copying: &|id| self.transfers.name_of(id),
                sending: &|id| self.transfers.sending(id),
            },
            &|id| self.win.panes.position(id).is_some(),
            &|id| self.tab_name(id),
        );
        self.put_question(question)
    }

    /// Puts `question` on its pane, if there is one to ask.
    fn put_question(&mut self, question: Option<Question>) -> bool {
        let Some(question) = question else {
            return false;
        };
        self.clear_refusals();
        // One question at a time.
        while let Some(id) = self
            .win
            .panes
            .all()
            .iter()
            .find(|slot| slot.control.pastes())
            .map(|slot| slot.id())
        {
            if let Some(slot) = self.win.panes.get_mut(id) {
                slot.control.cancel_paste();
            }
            self.show_overlay(id);
        }
        let on = question.on();
        self.win.closing.ask(question);
        self.show_overlay(on);
        true
    }

    /// Writes the question anew, in the wording that fits its pane now.
    pub(super) fn refit_question(&mut self) {
        if let Some(on) = self.win.closing.question().map(Question::on) {
            self.show_overlay(on);
        }
    }

    pub(super) fn drop_question(&mut self) {
        if let Some(question) = self.win.closing.take() {
            self.show_overlay(question.on());
        }
    }

    fn asks_about(&self, target: Target) -> bool {
        self.win
            .closing
            .question()
            .is_some_and(|question| question.target() == target)
    }

    /// Looks at a command before it is run. Returns whether it has to wait for
    /// the answer to a question; any other command takes a question away.
    pub(super) fn ask_before(&mut self, pane: PaneId, command: Command) -> bool {
        let target = Target::of(&self.workspace, pane, command);
        // Asking again is no yes.
        if target.is_some_and(|target| self.asks_about(target)) {
            return true;
        }
        self.drop_question();
        // One question about all of them, not one in each window.
        if target == Some(Target::Program) {
            let own = self.win.id;
            self.in_each_window(|app| {
                if app.win.id != own {
                    app.drop_question();
                }
            });
        }
        target.is_some_and(|target| self.ask(target))
    }

    /// The window that asks whether the program may end, if one does.
    pub(super) fn asking_to_exit(&self) -> Option<WindowId> {
        let asks = |window: &&AppWindow| {
            window.closing.question().map(Question::target) == Some(Target::Program)
        };
        self.win.iter().find(asks).map(|window| window.id)
    }

    /// Closes the window if it was asked to and nothing speaks against it, or
    /// asks the user first.
    pub(super) fn answer_close_request(&mut self) {
        let requested = self.win.window.events().close.replace(false);
        if !requested || self.win.closed {
            return;
        }
        // A question that cannot be drawn cannot be answered, and must not
        // keep the window open.
        let asks = !self.retry.failing();
        // A name being typed is stored first: it and a question never both
        // take keys, and the question may have to say it.
        self.end_naming(true);
        if !(asks && self.asks_about(Target::Window)) {
            self.drop_question();
            if !(asks && self.ask(Target::Window)) {
                self.close_target(Target::Window);
                return;
            }
        }
        // The request may come from the taskbar, with the window out of sight.
        self.win.window.raise();
    }

    /// Whether what a waiting question named is still what would be closed.
    fn question_stands(&self) -> bool {
        self.win.closing.question().is_none_or(|question| {
            let busy = Busy {
                running: &|id| self.runs(id),
                copying: &|id| self.transfers.name_of(id),
                sending: &|id| self.transfers.sending(id),
            };
            question.stands(&self.workspace, self.win.id, &busy)
        })
    }

    /// If what a waiting question named is no longer what would be closed, it
    /// is asked anew, about what is there now, even if nothing is left to
    /// lose: an Enter on its way to the old question then waits for the new
    /// one, and does not reach a program. It goes only if what it is about is
    /// gone.
    pub(super) fn review_question(&mut self) {
        self.review_own_question();
        // That one is about the panes of every window.
        if let Some(window) = self.asking_to_exit()
            && window != self.win.id
        {
            self.in_window(window, Self::review_own_question);
        }
    }

    fn review_own_question(&mut self) {
        let Some(target) = self.win.closing.question().map(Question::target) else {
            return;
        };
        if self.question_stands() {
            return;
        }
        let question = Question::again(
            &self.workspace,
            self.win.id,
            target,
            &Busy {
                running: &|id| self.runs(id),
                copying: &|id| self.transfers.name_of(id),
                sending: &|id| self.transfers.sending(id),
            },
            &|id| self.win.panes.position(id).is_some(),
            &|id| self.tab_name(id),
        );
        self.drop_question();
        self.put_question(question);
    }

    /// Lets a waiting question act on an event. Returns whether the event is
    /// used up.
    pub(super) fn question_takes(&mut self, event: &InputEvent) -> bool {
        let Some(stood) = self.win.closing.question().map(Question::on) else {
            return false;
        };
        let pane = self.win.focus;
        let alt_screen = self
            .win
            .panes
            .get(pane)
            .is_some_and(|slot| slot.pane.mode().contains(TermMode::ALT_SCREEN));
        let far_end = self
            .win
            .panes
            .get(pane)
            .is_some_and(|slot| slot.far_end.is_some());
        let win = &mut *self.win;
        let mut shortcuts = Shortcuts {
            router: &mut win.keys,
            bindings: self.prefs.bindings(),
            workspace: &self.workspace,
            window: win.id,
            pane,
            copying: self.transfers.busy(pane),
            far_end,
        };
        let taken = win
            .closing
            .input(event, |key| shortcuts.route(key, alt_screen));
        match taken {
            Taken::Pass => {}
            Taken::Run(command, times) => {
                for _ in 0..times {
                    // A refusal is shown over the pane by the command itself.
                    if self.run_command(command).is_err() {
                        break;
                    }
                }
            }
            Taken::KeepAndPass => self.drop_question(),
            Taken::Wait | Taken::Keep | Taken::Close => {
                // The repeats of this key are not for the program either.
                self.win.keys.reset();
                if taken == Taken::Keep {
                    self.drop_question();
                } else if taken == Taken::Close {
                    self.close_agreed();
                }
            }
        }
        // Whatever took a question off a pane between the yes and the start of
        // its send ends that too: a key, a click, the window losing the focus.
        let stands = self.win.closing.question().map(Question::on);
        if stands != Some(stood) {
            // A command may have taken the pane to another window, and what it
            // shows for the send is there.
            let window = self.window_of(stood).unwrap_or(self.win.id);
            self.in_window(window, |app| app.cancel_look(stood));
        }
        !taken.passes()
    }

    /// Closes what the waiting question named, unless that has changed.
    fn close_agreed(&mut self) {
        // The answer was to a question that no longer holds.
        if !self.question_stands() {
            self.review_question();
            return;
        }
        let Some(question) = self.win.closing.take() else {
            return;
        };
        self.show_overlay(question.on());
        self.close_target(question.target());
    }

    /// Closes `target` without asking.
    fn close_target(&mut self, target: Target) {
        let Some((pane, command)) = target.closed_by(&self.workspace, self.win.id) else {
            return;
        };
        if target == Target::Program {
            if let Err(error) = self.exit() {
                self.show_error(self.win.focus, error);
            }
            return;
        }
        // While all of it is there.
        self.before_closing(pane, command);
        self.carry_out_close(pane, command);
    }

    /// Closes every window, which ends the program. What is open now is the
    /// session: it is described while all of it is there.
    pub(super) fn exit(&mut self) -> Result<(), String> {
        // A name being typed is kept, as where its window is closed.
        self.in_each_window(|app| app.end_naming(true));
        self.before_exit();
        // That of the command last, so that no other one comes to the front
        // as it goes.
        let own = self.win.id;
        let windows = self.workspace.windows().iter().map(|window| window.id);
        let mut windows: Vec<WindowId> = windows.filter(|&id| id != own).collect();
        windows.push(own);
        for window in windows {
            self.in_window(window, |app| {
                let target = commands::target(&app.workspace, window, None);
                if let Some(pane) = target {
                    app.carry_out_close(pane, Command::WindowClose);
                }
            });
        }
        match self.workspace.windows().len() {
            0 => Ok(()),
            left => Err(format!("{left} windows could not be closed")),
        }
    }

    /// Closes what `command`, run for `pane`, closes.
    fn carry_out_close(&mut self, pane: PaneId, command: Command) {
        let geometry = self.geometry();
        let step = commands::execute(
            &mut self.workspace,
            self.win.id,
            command,
            pane,
            &geometry,
            false,
        );
        let failed = match step {
            Ok(Step::Change(change)) => {
                self.enter_after(command, pane, &change.effects);
                self.apply_change(change).err()
            }
            Ok(_) => None,
            Err(error) => Some(error),
        };
        if let Some(error) = failed {
            self.show_error(self.win.focus, error);
        }
    }

    /// The waiting question, for the developer commands: the pane it is shown
    /// on, its text and what it is about.
    pub fn close_question(&self) -> Option<(PaneId, &str, String)> {
        let question = self.win.closing.question()?;
        let about = match question.target() {
            Target::Pane(pane) => format!("pane {pane}"),
            Target::Tab(tab) => {
                let place = self
                    .workspace
                    .window(self.win.id)
                    .and_then(|window| window.tabs.iter().position(|own| own.id == tab));
                format!("tab {}", place.map_or(0, |place| place + 1))
            }
            Target::Window => "window".to_owned(),
            Target::Program => "program".to_owned(),
        };
        let on = question.on();
        let shown = self.win.panes.get(on)?.screen.overlay()?;
        Some((on, shown, about))
    }
}
