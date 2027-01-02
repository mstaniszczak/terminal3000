//! What the window does itself, on its menus and on the settings file, and what
//! reaches it from there: chosen menu items and the popup menus.

use std::cell::RefCell;
use std::time::Instant;

use t3k_core::Palette;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::command::{Command, State};
use t3k_core::model::{PaneId, WindowId};

use super::about;
use super::actions::Executed;
use super::event::InputEvent;
use super::popups::Popup;
use super::preferences::Preferences;
use super::{App, Arrangement, menus, with_app};
use crate::frame::chrome::TabHit;
use crate::frame::terminal::packed;
use crate::log;
use crate::platform::about::{AboutView, AboutWindow};
use crate::platform::menu::PopupMenu;
use crate::platform::window::PopupAnchor;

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

/// A popup menu that was asked for and has not been opened yet.
#[derive(Debug, Clone, Copy)]
pub struct WantedMenu {
    popup: Popup,
    /// The point of the client area it was asked at; `None` puts it at the
    /// place of what it is about.
    at: Option<(i32, i32)>,
}

/// A menu a window nobody attends to would have opened.
#[derive(Debug, Clone)]
pub struct MenuRecord {
    pub popup: Popup,
    /// Where it would open, in the client area.
    pub at: (i32, i32),
    pub lines: Vec<MenuLine>,
}

/// A popup that is ready to be shown, which is done with nothing borrowed.
struct ReadyMenu {
    popup: Popup,
    menu: Result<PopupMenu, String>,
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
            Command::HelpAbout => self.open_about(),
            Command::AppExit => self.exit(),
            // Taken over by the windows before they are next drawn.
            Command::ZoomIn => {
                self.text_size.zoom(1);
                Ok(())
            }
            Command::ZoomOut => {
                self.text_size.zoom(-1);
                Ok(())
            }
            Command::ZoomReset => {
                self.text_size.reset();
                Ok(())
            }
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
            self.want_menu(Popup::MenuBar, None);
        }
        Ok(())
    }

    /// Asks for a popup menu at `at`, a point of the client area, or at the
    /// place of what it is about.
    pub(super) fn want_menu(&mut self, popup: Popup, at: Option<(i32, i32)>) {
        self.win.wanted_menu = Some(WantedMenu { popup, at });
    }

    /// Opens the menu from the button on the tab bar, below it.
    pub(super) fn click_menu_button(&mut self) {
        let at = self.below_on_bar(&[TabHit::Menu]);
        // A failure is shown by the command itself.
        let _ = self.run_command(Command::MenuOpen);
        if let Some(wanted) = &mut self.win.wanted_menu {
            wanted.at = at;
        }
    }

    /// The point below the parts of the tab bar that are any of `hits`.
    fn below_on_bar(&mut self, hits: &[TabHit]) -> Option<(i32, i32)> {
        self.refresh_chrome();
        let rect = self.win.chrome.bar_area(hits)?;
        Some(client_point(rect.x, rect.y.saturating_add(rect.height)))
    }

    /// Where a menu opens that was not asked for at a point: at the tab on the
    /// bar or at the header of the pane, at the top left of a pane without one,
    /// and otherwise at the top left of the panes.
    fn menu_place(&mut self, popup: Popup) -> (i32, i32) {
        let found = match popup {
            Popup::MenuBar => None,
            Popup::Tab(tab) | Popup::TabColors(tab) => {
                self.below_on_bar(&[TabHit::Tab(tab), TabHit::Close(tab)])
            }
            Popup::Pane(pane) | Popup::PaneColors(pane) => self
                .win
                .solved
                .panes
                .iter()
                .find(|place| place.id == pane)
                .map(|place| match place.header {
                    Some(header) => client_point(header.x, header.y.saturating_add(header.height)),
                    None => client_point(place.body.x, place.body.y),
                }),
        };
        found.unwrap_or_else(|| {
            let tabs = self
                .workspace
                .window(self.win.id)
                .map_or(0, |window| window.tabs.len());
            client_point(0, self.geometry().tab_bar(tabs).height)
        })
    }

    /// Opens the About window over this window, or brings the one there is
    /// here.
    fn open_about(&mut self) -> Result<(), String> {
        let owner = self.win.window.popup_anchor();
        if let Some(about) = self.about.as_ref().filter(|about| about.is_open()) {
            return about.show_over(owner);
        }
        let about = AboutWindow::open(owner, &self.hub, about::LOGO)?;
        // The window is there, with the name in place of the picture.
        if let Some(why) = about.logo_failure() {
            self.show_error(self.win.focus, why);
        }
        self.about = Some(about);
        Ok(())
    }

    /// Closes the About window if this window owns it, which is about to go.
    pub(super) fn close_own_about(&mut self) {
        let own = self.win.window.hwnd().0 as isize;
        if self
            .about
            .as_ref()
            .is_some_and(|about| about.owner() == own)
        {
            self.about = None;
        }
    }

    /// What the About window shows and which window owns it, while it is open.
    pub fn about_view(&self) -> Option<(Option<WindowId>, AboutView)> {
        let view = self.about.as_ref()?.view()?;
        let mut windows = self.win.iter();
        let owner = windows.find(|window| window.window.hwnd().0 as isize == view.owner);
        Some((owner.map(|window| window.id), view))
    }

    fn open_settings(&mut self) -> Result<(), String> {
        let notifier = self.hub.notifier();
        self.prefs.open(move |error| notifier.tell(error))
    }

    /// Reads the settings file again and applies it: keys, menu, chrome, the
    /// font and the colours of the panes at once, the shell and the history to
    /// panes opened from now on.
    fn reload_settings(&mut self) -> Result<(), String> {
        let previous = self.prefs.summary().map(str::to_owned);
        self.prefs.reload()?;
        // What was said about the file before does not stand any more.
        if let Some(previous) = previous {
            self.in_each_window(|app| app.clear_errors(&previous));
        }
        self.shell = self.prefs.shell().clone();
        self.host.apply_settings(&self.prefs);
        self.text_size.set_base(self.prefs.font_size());
        self.set_chrome_options(self.prefs.chrome_options());
        let palette = self.prefs.palette();
        self.in_each_window(|app| app.apply_palette(palette));
        self.report_settings();
        let mut applied = Ok(());
        self.in_each_window(|app| {
            if let Err(error) = app.apply_menu_bar() {
                applied = Err(error);
            }
        });
        applied
    }

    /// Gives every pane of the window these colours, for what it shows and for
    /// what it answers its program.
    fn apply_palette(&mut self, palette: Palette) {
        self.win.window.set_background(packed(palette.background));
        for slot in self.win.panes.all_mut() {
            slot.pane.set_palette(palette);
            if slot.screen.set_palette(&palette) {
                slot.schedule.view_changed = true;
            }
        }
    }

    /// Takes the error `text` off the panes of the window.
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
    /// the focused pane of the window in front.
    pub(super) fn report_settings(&mut self) {
        for line in self.prefs.log_lines() {
            log::record(line);
        }
        if let Some(summary) = self.prefs.summary().map(str::to_owned) {
            self.in_front(|app| app.show_error(app.win.focus, summary));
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
        self.menu_state_for(None, command)
    }

    /// [`App::menu_state`] in the menu of `pane`, or of the focused one.
    fn menu_state_for(&self, pane: Option<PaneId>, command: Command) -> State {
        let slot = match pane {
            Some(pane) => self.win.panes.get(pane),
            None => self.win.focused_slot(),
        };
        let now = menus::PaneNow {
            alt_screen: slot.is_some_and(|slot| slot.pane.mode().contains(TermMode::ALT_SCREEN)),
            copying: self.transfers.busy(pane.unwrap_or(self.win.focus)),
            far_end: slot.is_some_and(|slot| slot.far_end.is_some()),
        };
        menus::item_state(
            &self.workspace,
            self.win.id,
            pane,
            command,
            now,
            &self.geometry(),
        )
    }

    /// What the menu called `name` would show if it opened now.
    pub fn menu_lines(&self, name: &str) -> Option<Vec<MenuLine>> {
        Some(self.lines(None, menus::items(name)?))
    }

    fn lines(&self, pane: Option<PaneId>, items: Vec<(String, Command)>) -> Vec<MenuLine> {
        let lines = items.into_iter().map(|(path, command)| MenuLine {
            path,
            command,
            shortcut: menus::shortcut_text(self.prefs.bindings(), command),
            state: self.menu_state_for(pane, command),
        });
        lines.collect()
    }

    pub fn has_menu_bar(&self) -> bool {
        self.win.window.has_menu_bar()
    }

    pub fn preferences(&self) -> &Preferences {
        &self.prefs
    }

    /// The popup that is to open now, and its window.
    fn next_menu(&mut self) -> Option<(WindowId, ReadyMenu)> {
        loop {
            let wants = self.win.iter().find(|window| window.wanted_menu.is_some());
            let window = wants?.id;
            // Whatever comes of it, that window does not want it any more.
            if let Some(ready) = self.in_window(window, Self::take_wanted_menu)? {
                return Some((window, ready));
            }
        }
    }

    /// Makes the popup that was asked for, if one was and what it is about is
    /// still there. A window nobody attends to only records it.
    fn take_wanted_menu(&mut self) -> Option<ReadyMenu> {
        let WantedMenu { popup, at } = self.win.wanted_menu.take()?;
        let pane = popup.target(&self.workspace, self.win.id)?;
        // The loop of the menu takes the mouse, releases of buttons included.
        self.route(InputEvent::CaptureLost, Instant::now());
        let at = match at {
            Some(at) => at,
            None => self.menu_place(popup),
        };
        let anchor = self.win.window.popup_anchor();
        if anchor.unattended() {
            let lines = self.lines(Some(pane), popup.commands());
            self.win.menu_record = Some(MenuRecord { popup, at, lines });
            self.menu_closed();
            return None;
        }
        let bindings = self.prefs.bindings();
        let shortcut = |command| menus::shortcut_text(bindings, command);
        let state = |command| self.menu_state_for(Some(pane), command);
        let menu = match popup.items() {
            Some(items) => PopupMenu::build(items, menus::info, shortcut, state),
            None => menus::popup(bindings, state),
        };
        Some(ReadyMenu {
            popup,
            menu,
            anchor,
            at: self.win.window.screen_point(at.0, at.1),
        })
    }

    /// Forgets the keys and buttons whose release the loop of a menu has taken.
    fn menu_closed(&mut self) {
        self.win.keys.reset();
        self.route(InputEvent::CaptureLost, Instant::now());
    }

    /// Runs a command chosen in `popup` for what the menu is about. `None` when
    /// that has gone while the menu was open, and the choice is dropped.
    pub fn run_chosen(
        &mut self,
        popup: Popup,
        command: Command,
    ) -> Option<Result<Executed, String>> {
        let pane = popup.target(&self.workspace, self.win.id)?;
        Some(self.run_command_for(pane, command))
    }

    /// The menu that was recorded since this was asked last.
    pub fn take_menu_record(&mut self) -> Option<MenuRecord> {
        self.win.menu_record.take()
    }
}

fn client_point(x: u32, y: u32) -> (i32, i32) {
    let signed = |value| i32::try_from(value).unwrap_or(i32::MAX);
    (signed(x), signed(y))
}

/// Shows the popup that was asked for, if one was, and runs what is chosen in
/// it. The application must not be borrowed: the menu runs a modal loop in which
/// it is called to draw. Returns whether there was one.
pub(super) fn show_wanted_menu(app: &RefCell<App>) -> Result<bool, String> {
    let Some((window, ready)) = with_app(app, App::next_menu)? else {
        return Ok(false);
    };
    let ReadyMenu {
        popup,
        menu,
        anchor,
        at,
    } = ready;
    let chosen = menu.and_then(|menu| menu.show(anchor, at, app));
    with_app(app, |app| {
        app.in_window(window, |app| {
            app.menu_closed();
            match chosen {
                // A refusal is shown over the pane by the command itself.
                Ok(Some(command)) => drop(app.run_chosen(popup, command)),
                Ok(None) => {}
                Err(error) => app.show_error(app.win.focus, error),
            }
        });
    })?;
    Ok(true)
}
