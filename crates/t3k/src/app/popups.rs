//! The popup menus of a window: which there are, what is in each, and which
//! pane its commands are for.
//!
//! Plain values: tested without a window.

use t3k_core::command::{self, Command, MenuItem};
use t3k_core::model::{PaneId, TabId, WindowId, Workspace};

use super::{commands, menus};

/// A popup menu that can be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Popup {
    /// The menus of the bar, for a window whose bar is hidden.
    MenuBar,
    /// The menu of one tab.
    Tab(TabId),
    /// The menu of one pane.
    Pane(PaneId),
    /// The colours of a tab.
    TabColors(TabId),
    /// The colours of a pane.
    PaneColors(PaneId),
}

impl Popup {
    /// The entries of the menu; `None` for the menus of the bar.
    pub fn items(self) -> Option<&'static [MenuItem]> {
        match self {
            Self::MenuBar => None,
            Self::Tab(_) => Some(command::context_menu(true)),
            Self::Pane(_) => Some(command::context_menu(false)),
            Self::TabColors(_) => Some(command::color_menu(true)),
            Self::PaneColors(_) => Some(command::color_menu(false)),
        }
    }

    /// The pane its items are asked about and a chosen one is run for: the one
    /// the menu is of, the focused one of its tab, or the focused one of the
    /// window. `None` when what the menu is about is not in the window any more.
    pub fn target(self, workspace: &Workspace, window: WindowId) -> Option<PaneId> {
        match self {
            Self::MenuBar => commands::target(workspace, window, None),
            Self::Tab(id) | Self::TabColors(id) => workspace
                .window(window)?
                .tabs
                .iter()
                .find(|tab| tab.id == id)
                .map(|tab| tab.focus),
            Self::Pane(id) | Self::PaneColors(id) => workspace
                .locate(id)
                .filter(|&(own, _)| own == window)
                .map(|_| id),
        }
    }

    /// The commands of the menu, each with the titles of the submenus that lead
    /// to it.
    pub fn commands(self) -> Vec<(String, Command)> {
        let mut all = Vec::new();
        match self.items() {
            Some(items) => menus::collect("", items, &mut all),
            None => {
                for menu in command::menus() {
                    let path = format!("{}/", menu.title.replace('&', ""));
                    menus::collect(&path, menu.items, &mut all);
                }
            }
        }
        all
    }

    /// What a report calls the menu, such as `pane.color:p2`.
    pub fn name(self) -> String {
        match self {
            Self::MenuBar => "main".to_owned(),
            Self::Tab(id) => format!("tab:{id}"),
            Self::Pane(id) => format!("pane:{id}"),
            Self::TabColors(id) => format!("tab.color:{id}"),
            Self::PaneColors(id) => format!("pane.color:{id}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use t3k_core::command::{MoveTo, State};
    use t3k_core::model::{Side, Tint};

    use super::super::commands::{ChromeOptions, Geometry, Step, execute};
    use super::*;
    use crate::frame::geometry::{CellMetrics, FontUnits, em_pixels};

    fn geometry() -> Geometry {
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
        Geometry::with_chrome(
            (1000, 600),
            CellMetrics::new(units, em_pixels(11.0, 96), 96),
            96,
            ChromeOptions::default(),
        )
    }

    /// Two tabs of two panes each; the panes tab by tab.
    fn open() -> (Workspace, WindowId, Vec<PaneId>) {
        let mut workspace = Workspace::new();
        let (window, panes) = commands::open(&mut workspace, 2, (2, 1)).expect("a window");
        (workspace, window, panes)
    }

    fn tab_of(workspace: &Workspace, pane: PaneId) -> TabId {
        workspace.locate(pane).expect("there is the pane").1
    }

    fn state(workspace: &Workspace, window: WindowId, popup: Popup, command: Command) -> State {
        let pane = popup.target(workspace, window).expect("a target");
        menus::item_state(
            workspace,
            window,
            Some(pane),
            command,
            menus::PaneNow::default(),
            &geometry(),
        )
    }

    fn run(workspace: &mut Workspace, window: WindowId, popup: Popup, command: Command) {
        let pane = popup.target(workspace, window).expect("a target");
        let step = execute(workspace, window, command, pane, &geometry(), false);
        assert!(matches!(step, Ok(Step::Change(_))), "{step:?}");
    }

    fn names(popup: Popup) -> Vec<String> {
        popup
            .commands()
            .into_iter()
            .map(|(path, command)| format!("{path}{}", command.id()))
            .collect()
    }

    #[test]
    fn the_menu_of_a_tab() {
        let (workspace, window, panes) = open();
        let popup = Popup::Tab(tab_of(&workspace, panes[2]));
        let names = names(popup);
        assert_eq!(names.first().map(String::as_str), Some("tab.rename"));
        assert!(names.contains(&"Tab colour/tab.color:red".to_owned()));
        assert!(names.ends_with(&["tab.new".to_owned(), "tab.close".to_owned()]));
        for command in [Command::TabNew, Command::TabClose] {
            assert!(state(&workspace, window, popup, command).enabled);
        }
        let rename = state(&workspace, window, popup, Command::TabRename);
        assert!(rename.enabled);
        assert!(state(&workspace, window, popup, Command::TabColor(None)).checked);
    }

    #[test]
    fn the_menu_of_a_pane_that_is_not_focused() {
        let (mut workspace, window, panes) = open();
        let pane = panes[1];
        assert_ne!(commands::target(&workspace, window, None), Some(pane));
        workspace
            .set_pane_color(pane, Some(Tint::Red))
            .expect("there is the pane");
        let popup = Popup::Pane(pane);
        let names = names(popup);
        for name in [
            "pane.rename",
            "Pane colour/pane.color:none",
            "pane.split:right",
            "pane.split:down",
            "pane.zoom",
            "Move/pane.move:next-tab",
            "Move/pane.move:previous-tab",
            "pane.close",
        ] {
            assert!(names.contains(&name.to_owned()), "{name}: {names:?}");
        }
        let red = Command::PaneColor(Some(Tint::Red));
        assert!(state(&workspace, window, popup, red).checked);
        for command in [
            Command::PaneSplit(Side::Right),
            Command::PaneZoom,
            Command::PaneMove(MoveTo::NextTab),
            Command::PaneClose,
        ] {
            assert!(
                state(&workspace, window, popup, command).enabled,
                "{command:?}"
            );
        }
        let rename = state(&workspace, window, popup, Command::PaneRename);
        assert!(rename.enabled);
        // What the focused pane has is not told here.
        let focused = Popup::Pane(panes[0]);
        assert!(!state(&workspace, window, focused, red).checked);
    }

    #[test]
    fn a_colour_menu_checks_the_colour_there_is() {
        let (mut workspace, window, panes) = open();
        let tab = tab_of(&workspace, panes[2]);
        workspace
            .set_tab_color(tab, Some(Tint::Blue))
            .expect("there is the tab");
        let popup = Popup::TabColors(tab);
        let checked: Vec<String> = popup
            .commands()
            .into_iter()
            .filter(|&(_, command)| state(&workspace, window, popup, command).checked)
            .map(|(_, command)| command.id())
            .collect();
        assert_eq!(checked, ["tab.color:blue"]);
        assert_eq!(names(Popup::PaneColors(panes[0])).len(), 10);
    }

    #[test]
    fn a_choice_is_for_what_the_menu_is_of() {
        let (mut workspace, window, panes) = open();
        let focused = commands::target(&workspace, window, None).expect("a focus");
        let other = panes[3];
        assert_ne!(other, focused);
        let red = Some(Tint::Red);
        run(
            &mut workspace,
            window,
            Popup::Pane(other),
            Command::PaneColor(red),
        );
        let tab = tab_of(&workspace, other);
        run(
            &mut workspace,
            window,
            Popup::Tab(tab),
            Command::TabColor(red),
        );
        assert_eq!(workspace.pane(other).and_then(|pane| pane.color), red);
        assert_eq!(workspace.pane(focused).and_then(|pane| pane.color), None);
        assert_eq!(workspace.tab(tab).and_then(|tab| tab.color), red);
        let shown = tab_of(&workspace, focused);
        assert_eq!(workspace.tab(shown).and_then(|tab| tab.color), None);
    }

    #[test]
    fn what_is_gone_has_no_target() {
        let (mut workspace, window, panes) = open();
        let tab = tab_of(&workspace, panes[2]);
        workspace.close_pane(panes[1]).expect("there is the pane");
        workspace.close_tab(tab).expect("there is the tab");
        for popup in [
            Popup::Pane(panes[1]),
            Popup::PaneColors(panes[1]),
            Popup::Tab(tab),
            Popup::TabColors(tab),
        ] {
            assert_eq!(popup.target(&workspace, window), None, "{popup:?}");
        }
        assert_eq!(Popup::MenuBar.target(&workspace, window), Some(panes[0]));
    }
}
