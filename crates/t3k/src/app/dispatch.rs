//! What a key press meant for a pane does: the router of the window asked with
//! the bindings in force and with what the model says can be done. Nothing here
//! calls Windows.

use t3k_core::command::{self, Command};
use t3k_core::input::KeyEvent;
use t3k_core::keys::Bindings;
use t3k_core::model::{PaneId, WindowId, Workspace};

use super::commands;
use super::keymap::{self, KeyRouter, Route};

/// The shortcuts as they stand for one press in one pane.
pub struct Shortcuts<'a> {
    /// That of the window, which remembers the held key.
    pub router: &'a mut KeyRouter,
    pub bindings: &'a Bindings,
    pub workspace: &'a Workspace,
    pub window: WindowId,
    pub pane: PaneId,
    /// Dropped files are being copied for the pane.
    pub copying: bool,
    /// The pane remembers the shell at the far end of its session.
    pub far_end: bool,
}

impl Shortcuts<'_> {
    /// What the press does. `alt_screen` is that of the pane.
    pub fn route(&mut self, event: &KeyEvent, alt_screen: bool) -> Route {
        let (workspace, window, pane) = (self.workspace, self.window, self.pane);
        let (copying, far_end) = (self.copying, self.far_end);
        // Asked only for a chord that is bound: typing pays nothing for it.
        // Neither limits nor room are asked about: a command run by a key says
        // why it cannot be done.
        let state = |command| {
            let mut context = commands::context(workspace, window, pane, alt_screen);
            context.copying = copying;
            context.far_end = far_end;
            command::state(command, &context)
        };
        self.router
            .route(self.bindings, event.vk, event.mods, event.repeat, state)
    }

    /// A press was used without asking [`Shortcuts::route`].
    pub fn forget(&mut self) {
        self.router.reset();
    }
}

/// How often the command of a press is run: the press may stand for `count`
/// auto-repeats that came together.
pub fn times(command: Command, count: u16) -> u16 {
    if keymap::repeats(command) {
        count.max(1)
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use t3k_core::input::Mods;
    use t3k_core::keys::Chord;
    use t3k_core::model::Side;

    use super::*;

    fn press(chord: &str) -> KeyEvent {
        let chord = Chord::parse(chord).expect("a chord");
        KeyEvent {
            vk: chord.vk,
            mods: Mods {
                shift: chord.shift,
                ctrl: chord.ctrl,
                alt: chord.alt,
                win: false,
            },
            ..KeyEvent::default()
        }
    }

    /// The route of one press in the focused pane of a window of `tabs` tabs of
    /// one pane.
    fn routed(tabs: usize, chord: &str, alt_screen: bool) -> Route {
        let mut workspace = Workspace::new();
        let (window, panes) = commands::open(&mut workspace, tabs, (1, 1)).expect("a window");
        let bindings = Bindings::new(&[]);
        let mut router = KeyRouter::default();
        let mut shortcuts = Shortcuts {
            router: &mut router,
            bindings: &bindings,
            workspace: &workspace,
            window,
            pane: panes[0],
            copying: false,
            far_end: false,
        };
        shortcuts.route(&press(chord), alt_screen)
    }

    /// The route of a chord bound to `command` in a pane with a copy going on
    /// and a far shell remembered, or with neither.
    fn bound(command: Command, busy: bool) -> Route {
        let mut workspace = Workspace::new();
        let (window, panes) = commands::open(&mut workspace, 1, (1, 1)).expect("a window");
        let chord = Chord::parse("Ctrl+Shift+U").expect("a chord");
        let bindings = Bindings::new(&[(command, vec![chord])]);
        let mut router = KeyRouter::default();
        let mut shortcuts = Shortcuts {
            router: &mut router,
            bindings: &bindings,
            workspace: &workspace,
            window,
            pane: panes[0],
            copying: busy,
            far_end: busy,
        };
        shortcuts.route(&press("Ctrl+Shift+U"), false)
    }

    #[test]
    fn what_goes_on_in_the_pane_says_what_a_shortcut_can_do() {
        for command in [Command::TransferCancel, Command::DropForgetShell] {
            assert_eq!(bound(command, true), Route::Run(command), "{command:?}");
            assert_eq!(bound(command, false), Route::Swallow, "{command:?}");
        }
    }

    #[test]
    fn the_model_says_what_a_shortcut_can_do() {
        assert_eq!(
            routed(1, "Ctrl+Shift+E", false),
            Route::Run(Command::PaneSplit(Side::Right))
        );
        // One tab: the next one is the program's key.
        assert_eq!(routed(1, "Ctrl+Tab", false), Route::Program);
        assert_eq!(routed(2, "Ctrl+Tab", false), Route::Run(Command::TabNext));
        // One pane: nothing to focus, and nothing to swallow either.
        assert_eq!(routed(1, "Alt+Left", false), Route::Program);
        assert_eq!(routed(1, "Ctrl+Shift+X", false), Route::Swallow);
        // A full-screen program keeps the scrolling keys.
        assert_eq!(
            routed(1, "Shift+PageUp", false),
            Route::Run(Command::ScrollPageUp)
        );
        assert_eq!(routed(1, "Shift+PageUp", true), Route::Program);
    }

    #[test]
    fn a_forgotten_press_has_no_repeats() {
        let mut workspace = Workspace::new();
        let (window, panes) = commands::open(&mut workspace, 1, (1, 1)).expect("a window");
        let bindings = Bindings::new(&[]);
        let mut router = KeyRouter::default();
        let mut shortcuts = Shortcuts {
            router: &mut router,
            bindings: &bindings,
            workspace: &workspace,
            window,
            pane: panes[0],
            copying: false,
            far_end: false,
        };
        let mut event = press("Ctrl+W");
        assert_eq!(shortcuts.route(&event, false), Route::Program);
        event.repeat = true;
        assert_eq!(shortcuts.route(&event, false), Route::Program);
        shortcuts.forget();
        assert_eq!(shortcuts.route(&event, false), Route::Swallow);
    }

    #[test]
    fn only_stepping_commands_run_once_for_each_repeat() {
        assert_eq!(times(Command::TabNext, 3), 3);
        assert_eq!(times(Command::TabNext, 0), 1);
        assert_eq!(times(Command::TabNew, 3), 1);
    }
}
