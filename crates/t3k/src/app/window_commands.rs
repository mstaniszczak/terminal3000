//! What the window does itself, on its menu and on the settings file, and what
//! reaches it from there: chosen menu items and the popup that stands for a
//! hidden menu bar.

use std::cell::RefCell;

use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::command::{Command, State};

use super::actions::Executed;
use super::preferences::Preferences;
use super::{App, Arrangement, menus, with_app};
use crate::log;
use crate::win32::menu::PopupMenu;
use crate::win32::window::PopupAnchor;

/// One item of a menu as it would look if the menu opened now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuLine {
    /// The titles of the submenus that lead to it, each ended by `/`.
    pub path: String,
    pub command: Command,
    /// The shortcut shown beside it.
    pub shortcut: Option<String>,
    pub state: State,
}

/// A popup that waits to be shown, which is done with nothing borrowed.
pub struct WantedMenu {
    popup: Result<PopupMenu, String>,
    anchor: PopupAnchor,
    /// In screen coordinates.
    at: (i32, i32),
}

impl App {
    /// Carries out a command that is about the window and not about its panes.
    /// A failure is shown over the focused pane and returned.
    pub(super) fn run_window_command(&mut self, command: Command) -> Result<Executed, String> {
        let done = match command {
            Command::MenuOpen => self.open_menu(),
            Command::SettingsOpen => self.open_settings(),
            Command::SettingsReload => self.reload_settings(),
            _ => return Ok(Executed::Nothing),
        };
        match done {
            Ok(()) => Ok(Executed::Done),
            Err(error) => {
                self.show_error(self.win.focus, error.clone());
                Err(error)
            }
        }
    }

    /// Runs a command chosen in a menu. A refusal is shown over the pane.
    pub(super) fn run_menu_command(&mut self, command: Command) {
        let _ = self.run_command(command);
    }

    fn open_menu(&mut self) -> Result<(), String> {
        if !self.win.window.open_menu_bar()? {
            self.win.menu_wanted = true;
        }
        Ok(())
    }

    fn open_settings(&mut self) -> Result<(), String> {
        let notifier = self.hub.notifier();
        self.prefs.open(move |error| notifier.tell(error))
    }

    /// Reads the settings file again and applies it: keys, menu and chrome at
    /// once, the shell and the history to panes opened from now on.
    fn reload_settings(&mut self) -> Result<(), String> {
        let previous = self.prefs.summary().map(str::to_owned);
        self.prefs.reload()?;
        // What was said about the file before does not stand any more.
        if let Some(previous) = previous {
            self.clear_errors(&previous);
        }
        self.shell = self.prefs.shell().clone();
        self.host.scrollback = self.prefs.scrollback();
        self.set_chrome_options(self.prefs.chrome_options());
        self.report_settings();
        self.apply_menu_bar()
    }

    fn clear_errors(&mut self, text: &str) {
        while let Some(id) = self
            .win
            .panes
            .all()
            .iter()
            .find(|slot| slot.error.as_deref() == Some(text))
            .map(|slot| slot.id())
        {
            if let Some(slot) = self.win.panes.get_mut(id) {
                slot.error = None;
            }
            self.show_overlay(id);
        }
    }

    /// Logs all that the settings file has wrong and shows one line of it over
    /// the focused pane.
    pub(super) fn report_settings(&mut self) {
        for line in self.prefs.log_lines() {
            log::record(line);
        }
        if let Some(summary) = self.prefs.summary().map(str::to_owned) {
            self.show_error(self.win.focus, summary);
        }
    }

    /// Gives the window the menu bar the settings ask for, or takes it away.
    pub(super) fn apply_menu_bar(&mut self) -> Result<(), String> {
        let wanted = self.arrangement == Arrangement::Model && self.prefs.menu_bar();
        if !wanted && !self.win.window.has_menu_bar() {
            return Ok(());
        }
        let bar = wanted
            .then(|| menus::bar(self.prefs.bindings()))
            .transpose()?;
        self.win.window.set_menu_bar(bar)
    }

    /// How the menu item of `command` looks now.
    pub fn menu_state(&self, command: Command) -> State {
        let alt_screen = self
            .win
            .focused_slot()
            .is_some_and(|slot| slot.pane.mode().contains(TermMode::ALT_SCREEN));
        menus::item_state(
            &self.workspace,
            self.win.id,
            command,
            alt_screen,
            &self.geometry(),
        )
    }

    /// What the menu called `name` would show if it opened now.
    pub fn menu_lines(&self, name: &str) -> Option<Vec<MenuLine>> {
        let items = menus::items(name)?;
        let lines = items.into_iter().map(|(path, command)| MenuLine {
            path,
            command,
            shortcut: menus::shortcut_text(self.prefs.bindings(), command),
            state: self.menu_state(command),
        });
        Some(lines.collect())
    }

    pub fn has_menu_bar(&self) -> bool {
        self.win.window.has_menu_bar()
    }

    pub fn preferences(&self) -> &Preferences {
        &self.prefs
    }

    /// The popup for the hidden menu bar, if it was asked for.
    fn take_wanted_menu(&mut self) -> Option<WantedMenu> {
        if !std::mem::take(&mut self.win.menu_wanted) {
            return None;
        }
        let popup = menus::popup(self.prefs.bindings(), |command| self.menu_state(command));
        // At the top left of the panes, below the tab bar.
        let tabs = self
            .workspace
            .window(self.win.id)
            .map_or(0, |window| window.tabs.len());
        let below = self.geometry().tab_bar(tabs).height;
        let at = self
            .win
            .window
            .screen_point(0, i32::try_from(below).unwrap_or(0));
        Some(WantedMenu {
            popup,
            anchor: self.win.window.popup_anchor(),
            at,
        })
    }
}

/// Shows the popup that was asked for, if one was, and runs what is chosen in
/// it. The application must not be borrowed: the menu runs a modal loop in which
/// it is called to draw. Returns whether there was one.
pub(super) fn show_wanted_menu(app: &RefCell<App>) -> Result<bool, String> {
    let Some(WantedMenu { popup, anchor, at }) = with_app(app, App::take_wanted_menu)? else {
        return Ok(false);
    };
    match popup.and_then(|popup| popup.show(anchor, at, app)) {
        Ok(Some(command)) => with_app(app, |app| app.run_menu_command(command))?,
        Ok(None) => {}
        Err(error) => with_app(app, |app| app.show_error(app.win.focus, error))?,
    }
    Ok(true)
}
