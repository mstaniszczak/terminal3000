//! The menus of the window: what stands beside their items and how the items
//! look when a menu opens. What the menus are is described in `t3k-core`.

use t3k_core::command::{self, Command, Info, MenuItem, State};
use t3k_core::keys::Bindings;
use t3k_core::model::{PaneId, WindowId, Workspace};

use super::commands::{self, Geometry};
use crate::branding::ABOUT_LABEL;
use crate::platform::menu::{MenuBar, PopupMenu};

/// The shortcut shown beside a command: the first of those bound to it.
pub fn shortcut_text(bindings: &Bindings, command: Command) -> Option<String> {
    bindings.chords(command).first().map(ToString::to_string)
}

/// What the menus know of a command: its entry in the table, with the name of
/// the product where the label has one.
pub fn info(command: Command) -> Option<&'static Info> {
    static ABOUT: Info = Info {
        id: "help.about",
        label: ABOUT_LABEL,
        defaults: &[],
    };
    match command {
        Command::HelpAbout => Some(&ABOUT),
        _ => command::info(command),
    }
}

/// The menu bar with the shortcuts of `bindings`.
pub fn bar(bindings: &Bindings) -> Result<MenuBar, String> {
    MenuBar::build(command::menus(), info, |command| {
        shortcut_text(bindings, command)
    })
}

/// The menus of the bar as one popup, for a window whose bar is hidden.
pub fn popup(
    bindings: &Bindings,
    state: impl FnMut(Command) -> State,
) -> Result<PopupMenu, String> {
    PopupMenu::of_menus(
        command::menus(),
        info,
        |command| shortcut_text(bindings, command),
        state,
    )
}

/// What the menus go by of a pane beside what the model knows.
#[derive(Debug, Clone, Copy, Default)]
pub struct PaneNow {
    /// It shows the alternate screen.
    pub alt_screen: bool,
    /// Dropped files are being copied for it.
    pub copying: bool,
    /// It remembers the shell at the far end of its session.
    pub far_end: bool,
}

/// How the item of `command` looks for `pane`, a pane of `window`, or for the
/// focused one: greyed if there is nothing to do or no room for it.
pub fn item_state(
    workspace: &Workspace,
    window: WindowId,
    pane: Option<PaneId>,
    command: Command,
    now: PaneNow,
    geometry: &Geometry,
) -> State {
    let Some(pane) = commands::target(workspace, window, pane) else {
        return State::default();
    };
    let mut context = commands::context(workspace, window, pane, now.alt_screen);
    context.panes_open = Some(workspace.pane_count());
    context.copying = now.copying;
    context.far_end = now.far_end;
    if commands::lack_of_room(workspace, command, pane, geometry).is_some() {
        context.no_room.add(command);
    }
    let mut state = command::state(command, &context);
    state.enabled &= geometry.nowhere_to_name(command).is_none();
    state
}

/// The commands of the menu called `name`, whatever the case and without the
/// mark of its access key, those of its submenus included; each with the titles
/// of the submenus that lead to it.
pub fn items(name: &str) -> Option<Vec<(String, Command)>> {
    let menu = command::menus()
        .iter()
        .find(|menu| menu.title.replace('&', "").eq_ignore_ascii_case(name))?;
    let mut all = Vec::new();
    collect("", menu.items, &mut all);
    Some(all)
}

/// Adds the commands of `items` to `into`, those of submenus included; each
/// with `path` and the titles of the submenus that lead to it.
pub fn collect(path: &str, items: &[MenuItem], into: &mut Vec<(String, Command)>) {
    for item in items {
        match *item {
            MenuItem::Command(command) => into.push((path.to_owned(), command)),
            MenuItem::Separator => {}
            MenuItem::Submenu(title, items) => {
                collect(&format!("{path}{}/", title.replace('&', "")), items, into);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use t3k_core::model::{MAX_PANES_PER_TAB, Side};
    use t3k_core::settings::PaneHeader;

    use super::super::commands::ChromeOptions;
    use super::*;
    use crate::frame::geometry::{CellMetrics, FontUnits, em_pixels};

    /// 9 x 18 pixels.
    fn cell() -> CellMetrics {
        let units = FontUnits {
            units_per_em: 2048,
            advance: 1200,
            ascent: 1900,
            descent: 480,
            line_gap: 0,
            underline_position: -200,
            underline_thickness: 100,
            strikeout_position: 600,
            strikeout_thickness: 100,
        };
        CellMetrics::new(units, em_pixels(11.0, 96), 96)
    }

    struct Window {
        workspace: Workspace,
        id: WindowId,
        size: (u32, u32),
    }

    impl Window {
        fn new(tabs: usize, grid: (u8, u8), size: (u32, u32)) -> Self {
            let mut workspace = Workspace::new();
            let (id, _) = commands::open(&mut workspace, tabs, grid).expect("a window");
            Self {
                workspace,
                id,
                size,
            }
        }

        fn state(&self, command: Command) -> State {
            let geometry = Geometry::new(self.size, cell());
            item_state(
                &self.workspace,
                self.id,
                None,
                command,
                PaneNow::default(),
                &geometry,
            )
        }

        fn enabled(&self, command: Command) -> bool {
            self.state(command).enabled
        }
    }

    const SPLIT: Command = Command::PaneSplit(Side::Right);
    const GRID: Command = Command::PaneGrid {
        columns: 4,
        rows: 4,
    };

    #[test]
    fn what_has_nothing_to_do_is_greyed() {
        let one = Window::new(1, (1, 1), (1000, 600));
        for command in [SPLIT, GRID, Command::TabNew, Command::Paste] {
            assert!(one.enabled(command), "{command:?}");
        }
        for command in [
            Command::TabNext,
            Command::PaneZoom,
            Command::PaneFocus(Side::Left),
        ] {
            assert!(!one.enabled(command), "{command:?}");
        }
        for command in [
            Command::MenuOpen,
            Command::SettingsOpen,
            Command::SettingsReload,
        ] {
            assert!(one.enabled(command), "{command:?}");
        }
        assert!(Window::new(2, (2, 1), (1000, 600)).enabled(Command::TabNext));
    }

    #[test]
    fn what_has_no_room_is_greyed() {
        // Too small for two panes of ten columns beside each other.
        let narrow = Window::new(1, (1, 1), (150, 600));
        assert!(!narrow.enabled(SPLIT));
        assert!(!narrow.enabled(GRID));
        assert!(narrow.enabled(Command::PaneSplit(Side::Down)));
        // Wide enough for two, not for four.
        let medium = Window::new(1, (1, 1), (300, 600));
        assert!(medium.enabled(SPLIT));
        assert!(!medium.enabled(GRID));
    }

    #[test]
    fn a_full_tab_takes_no_split() {
        let full = Window::new(1, (8, 8), (4000, 2000));
        assert_eq!(full.workspace.pane_count(), MAX_PANES_PER_TAB);
        assert!(!full.enabled(SPLIT));
        assert!(full.enabled(Command::TabNew));
    }

    #[test]
    fn a_window_can_always_be_opened_and_closed() {
        let window = Window::new(1, (1, 1), (1000, 600));
        for command in [Command::WindowNew, Command::WindowClose] {
            assert!(window.enabled(command), "{command:?}");
        }
        // The check mark stays with the item.
        assert!(window.state(Command::PaneColor(None)).checked);
    }

    #[test]
    fn renaming_is_offered_where_there_is_a_place_for_the_name() {
        let window = Window::new(1, (1, 1), (1000, 600));
        let enabled = |pane_header, command| {
            let options = ChromeOptions {
                pane_header,
                ..ChromeOptions::default()
            };
            let geometry = Geometry::with_chrome(window.size, cell(), 96, options);
            item_state(
                &window.workspace,
                window.id,
                None,
                command,
                PaneNow::default(),
                &geometry,
            )
            .enabled
        };
        for header in [PaneHeader::Auto, PaneHeader::Always] {
            assert!(enabled(header, Command::TabRename), "{header:?}");
            assert!(enabled(header, Command::PaneRename), "{header:?}");
        }
        assert!(enabled(PaneHeader::Never, Command::TabRename));
        assert!(!enabled(PaneHeader::Never, Command::PaneRename));
    }

    #[test]
    fn a_menu_is_found_by_its_name_with_its_submenus() {
        let pane = items("pane").expect("there is one");
        assert!(pane.contains(&(String::new(), SPLIT)));
        assert!(
            pane.iter()
                .any(|(path, command)| path == "Grid/"
                    && matches!(command, Command::PaneGrid { .. }))
        );
        assert!(items("File").is_some());
        assert_eq!(items("nothing"), None);
    }

    #[test]
    fn the_item_of_the_about_window_names_the_product() {
        let shown = info(Command::HelpAbout).expect("an entry");
        let table = command::info(Command::HelpAbout).expect("a row");
        assert_eq!((shown.id, shown.defaults), (table.id, table.defaults));
        assert_eq!(
            shown.label.replace('&', ""),
            format!("About {}", crate::branding::APP_NAME)
        );
        assert_eq!(info(Command::Copy), command::info(Command::Copy));
        let help = items("help").expect("there is one");
        assert_eq!(help, [(String::new(), Command::HelpAbout)]);
    }

    #[test]
    fn the_first_shortcut_is_shown() {
        let bindings = Bindings::new(&[]);
        assert_eq!(
            shortcut_text(&bindings, Command::Copy).as_deref(),
            Some("Ctrl+Shift+C")
        );
        assert_eq!(shortcut_text(&bindings, Command::SettingsReload), None);
        let none = Bindings::new(&[(Command::Copy, Vec::new())]);
        assert_eq!(shortcut_text(&none, Command::Copy), None);
    }
}
