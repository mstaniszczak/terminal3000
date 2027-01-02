//! What a key press does: a command of the application, or a key for the
//! program in the pane. A decision made before the pane's own key handling.
//! Nothing here calls Windows.
//!
//! **What the caller does first.** [`KeyRouter::route`] takes a press that is
//! already a key: the event
//! [`Keyboard::key`](super::keyboard::Keyboard::key) returned. That step drops
//! modifiers and the digits of an Alt code typed on the numeric keypad. The
//! latter matters: with Num Lock off those digits arrive with the virtual-key
//! codes of the arrows and navigation keys, and Alt+arrow is bound to moving
//! the focus.
//!
//! **A shortcut whose command is disabled** goes to the program, except where
//! the program would get something it cannot tell from the chord without
//! Shift, such as a control code that means something else. Then the press is
//! swallowed:
//!
//! | chord                                  | disabled | the program would get          |
//! |----------------------------------------|----------|--------------------------------|
//! | Ctrl+Shift+letter, digit, Space,       | swallow  | the Ctrl code (Ctrl+Shift+3 is |
//! | punctuation                            |          | ESC), or nothing               |
//! | Ctrl+Shift or Alt+Shift with Enter or  | swallow  | what it gets without Shift     |
//! | Backspace                              |          |                                |
//! | Shift with a numeric keypad key        | swallow  | what it gets without Shift, a  |
//! |                                        |          | Ctrl code, or nothing          |
//! | Ctrl+letter, digit, Space, punctuation | program  | the control code of that key   |
//! | (no Shift)                             |          |                                |
//! | Alt+letter, digit, punctuation, with   | program  | ESC and the character          |
//! | Shift or not; Alt+keypad operator      |          |                                |
//! | Ctrl or Alt with Enter or Backspace    | program  | the code of that chord         |
//! | (no Shift)                             |          |                                |
//! | Tab with any modifiers                 | program  | Tab, or back-tab with Shift;   |
//! |                                        |          | Ctrl+Tab arrives as a plain    |
//! |                                        |          | Tab                            |
//! | arrows, Home, End, Page Up, Page Down, | program  | a sequence that names the      |
//! | Insert, Delete, F1 to F24, with any    |          | modifiers                      |
//! | modifiers                              |          |                                |
//!
//! So Ctrl+Tab, Ctrl+Page Up and Down, Alt+arrows, Alt+digits and the
//! scrolling keys reach the program when they have nothing to do here.
//!
//! **A held key** is decided by its first press, and its auto-repeats follow:
//!
//! - The first press went to the program: so do the repeats, also if a command
//!   has become enabled meanwhile.
//! - It ran a command that is meant to be stepped through ([`repeats`]: next
//!   and previous tab, moving the focus or a divider, scrolling, zooming): the
//!   repeats run it again while the chord still means it and it is enabled, and
//!   are swallowed otherwise.
//! - Anything else: the repeats are swallowed. So a key held a moment too long
//!   does not open five tabs or paste twice, and a command that disables itself
//!   does not type its shortcut into the pane.
//!
//! A repeat whose first press the router did not see is swallowed.
//!
//! **What the window does.** It keeps one [`KeyRouter`] and gives it every key
//! press meant for a pane, first presses and repeats. It calls
//! [`KeyRouter::reset`] when it loses the keyboard focus, and whenever a press
//! is used without being given to the router (the answer to the paste question,
//! the name editor, a menu), so that the repeats of that key are not taken for
//! those of an earlier press of it. A menu loop of the system takes its keys
//! without the window seeing them and without a change of focus, so leaving
//! one is a reset too. A new press needs no reset.

use t3k_core::command::{Command, State};
use t3k_core::input::Mods;
use t3k_core::keys::Bindings;

use super::keyboard::vk;
use super::shortcuts::Action;

/// The last of the numeric keypad codes, `VK_DIVIDE`.
const NUMPAD_LAST: u16 = 0x6F;

/// What the window does with a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Run this command; the program gets nothing.
    Run(Command),
    /// Not a shortcut here: the pane handles the key.
    Program,
    /// Nothing happens, and the program gets nothing.
    Swallow,
}

/// What a window remembers of the key that was pressed last, which is the one
/// that auto-repeats.
#[derive(Debug, Default)]
pub struct KeyRouter {
    /// Its virtual-key code and what its first press did.
    held: Option<(u16, Route)>,
}

impl KeyRouter {
    /// Decides what a key press does. `repeat` is the auto-repeat of a held
    /// key; `state_of` says whether a command can do something right now.
    ///
    /// A [`Route::Run`] of a command that [`repeats`] is to be run as often as
    /// the press was counted; any other command once.
    pub fn route(
        &mut self,
        bindings: &Bindings,
        key: u16,
        mods: Mods,
        repeat: bool,
        state_of: impl Fn(Command) -> State,
    ) -> Route {
        if !repeat {
            let route = first_press(bindings, key, mods, state_of);
            self.held = Some((key, route));
            return route;
        }
        match self.held {
            Some((held, first)) if held == key => match first {
                Route::Program => Route::Program,
                Route::Run(command)
                    if repeats(command)
                        && bindings.command(key, mods) == Some(command)
                        && state_of(command).enabled =>
                {
                    first
                }
                Route::Run(_) | Route::Swallow => Route::Swallow,
            },
            _ => Route::Swallow,
        }
    }

    /// Forgets the held key: its further repeats are swallowed.
    pub fn reset(&mut self) {
        self.held = None;
    }
}

/// What the first press of a key does.
fn first_press(
    bindings: &Bindings,
    key: u16,
    mods: Mods,
    state_of: impl Fn(Command) -> State,
) -> Route {
    match bindings.command(key, mods) {
        None => Route::Program,
        Some(command) if state_of(command).enabled => Route::Run(command),
        Some(_) if reaches_the_program_as_typed(key, mods) => Route::Program,
        Some(_) => Route::Swallow,
    }
}

/// Whether a program that receives this chord can tell it from the chord
/// without Shift. See the table in the module documentation.
fn reaches_the_program_as_typed(key: u16, mods: Mods) -> bool {
    if !mods.shift {
        return true;
    }
    match key {
        // These send the same with Shift.
        vk::BACK | vk::RETURN | vk::NUMPAD0..=NUMPAD_LAST => false,
        // With Alt alone Shift changes the character; with Ctrl it is lost.
        key if is_typing_key(key) => !mods.ctrl,
        _ => true,
    }
}

/// Whether a key of the main block types a character: a letter, a digit, Space
/// or punctuation.
fn is_typing_key(key: u16) -> bool {
    matches!(
        key,
        vk::SPACE
            // Digits and letters.
            | 0x30..=0x39
            | 0x41..=0x5A
            // The OEM punctuation keys.
            | 0xBA..=0xC2
            | 0xDB..=0xDF
            | 0xE2
    )
}

/// Whether holding the key of a command runs it again.
pub fn repeats(command: Command) -> bool {
    // Every command is named, so that a new one has to be decided here.
    match command {
        Command::TabNext
        | Command::TabPrevious
        | Command::PaneFocus(_)
        | Command::PaneResize(_)
        | Command::ScrollPageUp
        | Command::ScrollPageDown
        | Command::ScrollTop
        | Command::ScrollBottom
        | Command::ZoomIn
        | Command::ZoomOut => true,
        Command::ZoomReset
        | Command::TabNew
        | Command::TabClose
        | Command::TabGo(_)
        | Command::TabRename
        | Command::TabBroadcast
        | Command::TabColor(_)
        | Command::TabColorMenu
        | Command::PaneSplit(_)
        | Command::PaneClose
        | Command::PaneSwap(_)
        | Command::PaneSwapNext
        | Command::PaneMove(_)
        | Command::PaneZoom
        | Command::PaneEqualize
        | Command::PaneGrid { .. }
        | Command::PaneRename
        | Command::PaneColor(_)
        | Command::PaneColorMenu
        | Command::PaneAssignJump(_)
        | Command::PaneJump(_)
        | Command::PaneNextWaiting
        | Command::PaneDismiss
        | Command::Copy
        | Command::Paste
        | Command::Search
        | Command::TransferCancel
        | Command::DropForgetShell
        | Command::WindowNew
        | Command::WindowClose
        | Command::AppExit
        | Command::MenuOpen
        | Command::SettingsOpen
        | Command::SettingsReload
        | Command::HelpAbout => false,
    }
}

/// The action of the pane's input controller that carries out `command`, for
/// those a pane does itself.
pub fn pane_action(command: Command) -> Option<Action> {
    match command {
        Command::Copy => Some(Action::Copy),
        Command::Paste => Some(Action::Paste),
        Command::ScrollPageUp => Some(Action::PageUp),
        Command::ScrollPageDown => Some(Action::PageDown),
        Command::ScrollTop => Some(Action::Top),
        Command::ScrollBottom => Some(Action::Bottom),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use t3k_core::alacritty_terminal::term::TermMode;
    use t3k_core::command::{self, Context, MoveTo};
    use t3k_core::input::{KeyEvent, encode_key};
    use t3k_core::keys::{self, Chord};
    use t3k_core::model::Side;

    use super::super::event::KeyStroke;
    use super::super::keyboard::{Keyboard, Typed};
    use super::*;

    fn mods(chord: Chord) -> Mods {
        Mods {
            shift: chord.shift,
            ctrl: chord.ctrl,
            alt: chord.alt,
            win: false,
        }
    }

    fn chord(text: &str) -> Chord {
        Chord::parse(text).expect("a chord")
    }

    fn defaults() -> Bindings {
        Bindings::new(&[])
    }

    fn enabled(_: Command) -> State {
        State {
            enabled: true,
            checked: false,
        }
    }

    fn disabled(_: Command) -> State {
        State::default()
    }

    fn press(bindings: &Bindings, text: &str, state: fn(Command) -> State) -> Route {
        let chord = chord(text);
        first_press(bindings, chord.vk, mods(chord), state)
    }

    /// One press of a chord given to a router that goes on living.
    fn key(
        router: &mut KeyRouter,
        bindings: &Bindings,
        text: &str,
        repeat: bool,
        state_of: impl Fn(Command) -> State,
    ) -> Route {
        let chord = chord(text);
        router.route(bindings, chord.vk, mods(chord), repeat, state_of)
    }

    /// The states of a window with so many tabs and panes in the visible one.
    fn window(tabs: usize, panes_in_tab: usize) -> impl Fn(Command) -> State {
        let context = Context {
            tabs,
            panes_in_tab,
            ..Context::default()
        };
        move |command| command::state(command, &context)
    }

    #[test]
    fn an_unbound_key_is_the_programs() {
        for text in ["Ctrl+C", "Ctrl+V", "Ctrl+W", "Alt+V", "F2", "Ctrl+F"] {
            for state in [enabled, disabled] {
                assert_eq!(press(&defaults(), text, state), Route::Program, "{text}");
            }
        }
        // The Windows key is never a shortcut.
        let tab = chord("Ctrl+Shift+T");
        let with_win = Mods {
            win: true,
            ..mods(tab)
        };
        assert_eq!(
            first_press(&defaults(), tab.vk, with_win, enabled),
            Route::Program
        );
    }

    #[test]
    fn every_default_runs_its_command_when_enabled() {
        let bindings = defaults();
        let mut checked = 0;
        for &(command, info) in command::table() {
            for text in info.defaults {
                assert_eq!(press(&bindings, text, enabled), Route::Run(command));
                checked += 1;
            }
        }
        assert!(checked > 40, "{checked}");
    }

    #[test]
    fn a_disabled_default_reaches_the_program_only_with_its_own_meaning() {
        let program = [
            "Ctrl+Tab",
            "Ctrl+Shift+Tab",
            "Ctrl+PageUp",
            "Ctrl+PageDown",
            "Alt+Left",
            "Alt+Right",
            "Alt+Up",
            "Alt+Down",
            "Alt+Shift+Left",
            "Alt+Shift+Right",
            "Alt+Shift+Up",
            "Alt+Shift+Down",
            "Alt+1",
            "Alt+2",
            "Alt+3",
            "Alt+4",
            "Alt+5",
            "Alt+6",
            "Alt+7",
            "Alt+8",
            "Alt+9",
            "Shift+PageUp",
            "Shift+PageDown",
            "Ctrl+Shift+Home",
            "Ctrl+Shift+End",
            "Ctrl+Insert",
            "Shift+Insert",
            "Ctrl+Shift+F2",
            "Ctrl+Shift+F10",
            "Ctrl+=",
            "Ctrl+NumpadAdd",
            "Ctrl+NumpadSubtract",
            "Ctrl+0",
            "Ctrl+Numpad0",
        ];
        let swallowed = [
            // ESC, XOFF and Ctrl+X if they reached the program.
            "Ctrl+Shift+3",
            "Ctrl+Shift+S",
            "Ctrl+Shift+X",
            "Ctrl+Shift+1",
            "Ctrl+Shift+9",
            "Ctrl+Shift+B",
            "Ctrl+Shift+C",
            "Ctrl+Shift+V",
        ];
        let bindings = defaults();
        for text in program {
            assert_eq!(press(&bindings, text, disabled), Route::Program, "{text}");
        }
        for text in swallowed {
            assert_eq!(press(&bindings, text, disabled), Route::Swallow, "{text}");
        }
        // Every other default is a Ctrl+Shift letter or digit.
        for &(_, info) in command::table() {
            for text in info.defaults {
                if !program.contains(text) {
                    let chord = chord(text);
                    assert!(chord.ctrl && chord.shift && !chord.alt, "{text}");
                    assert_eq!(press(&bindings, text, disabled), Route::Swallow, "{text}");
                }
            }
        }
    }

    #[test]
    fn the_rule_holds_for_shortcuts_of_the_user() {
        let cases = [
            ("Ctrl+Shift+J", Route::Swallow),
            ("Ctrl+Shift+0", Route::Swallow),
            ("Ctrl+Shift+Space", Route::Swallow),
            ("Ctrl+Shift+-", Route::Swallow),
            ("Ctrl+Shift+/", Route::Swallow),
            ("Ctrl+Shift+[", Route::Swallow),
            ("Ctrl+Shift+Enter", Route::Swallow),
            ("Ctrl+Shift+Backspace", Route::Swallow),
            ("Alt+Shift+Enter", Route::Swallow),
            ("Alt+Shift+Backspace", Route::Swallow),
            ("Alt+Shift+NumpadAdd", Route::Swallow),
            ("Alt+Shift+NumpadDivide", Route::Swallow),
            ("Ctrl+Shift+Numpad5", Route::Swallow),
            ("Alt+NumpadAdd", Route::Program),
            ("Ctrl+E", Route::Program),
            ("Ctrl+3", Route::Program),
            ("Ctrl+Space", Route::Program),
            ("Ctrl+Enter", Route::Program),
            ("Alt+Enter", Route::Program),
            ("Ctrl+Backspace", Route::Program),
            ("Alt+J", Route::Program),
            ("Alt+Shift+J", Route::Program),
            ("Alt+Shift+4", Route::Program),
            ("Ctrl+Shift+F5", Route::Program),
            ("F9", Route::Program),
            ("Ctrl+Shift+Left", Route::Program),
            ("Ctrl+Shift+Delete", Route::Program),
            ("Ctrl+Alt+Home", Route::Program),
        ];
        for (text, expected) in cases {
            let bindings = Bindings::new(&[(Command::PaneZoom, vec![chord(text)])]);
            assert_eq!(
                press(&bindings, text, enabled),
                Route::Run(Command::PaneZoom),
                "{text}"
            );
            assert_eq!(press(&bindings, text, disabled), expected, "{text}");
        }
    }

    /// The character a US layout types with a key, without and with Shift.
    fn us_characters(key: u16) -> Option<(char, char)> {
        let pairs = match key {
            0x20 => (' ', ' '),
            0x30..=0x39 => {
                let index = usize::from(key - 0x30);
                (
                    "0123456789".chars().nth(index)?,
                    ")!@#$%^&*(".chars().nth(index)?,
                )
            }
            0x41..=0x5A => {
                let letter = char::from(u8::try_from(key).ok()?);
                (letter.to_ascii_lowercase(), letter)
            }
            0xBA => (';', ':'),
            0xBB => ('=', '+'),
            0xBC => (',', '<'),
            0xBD => ('-', '_'),
            0xBE => ('.', '>'),
            0xBF => ('/', '?'),
            0xC0 => ('`', '~'),
            0xDB => ('[', '{'),
            0xDC => ('\\', '|'),
            0xDD => (']', '}'),
            0xDE => ('\'', '"'),
            // The keypad types the same with Shift.
            0x60..=0x6F => {
                let typed = "0123456789*+,-./".chars().nth(usize::from(key - 0x60))?;
                (typed, typed)
            }
            _ => return None,
        };
        Some(pairs)
    }

    /// What the encoder of the terminal sends for a chord on a US layout.
    fn bytes(key: u16, mods: Mods) -> Option<Vec<u8>> {
        let characters = us_characters(key);
        let typed = characters.map(|(plain, shifted)| if mods.shift { shifted } else { plain });
        let text = match key {
            vk::RETURN if mods.ctrl => "\n".to_owned(),
            vk::RETURN => "\r".to_owned(),
            // TranslateMessage gives Ctrl chords no printable text.
            _ if mods.ctrl => String::new(),
            _ => typed.map(String::from).unwrap_or_default(),
        };
        let event = KeyEvent {
            vk: key,
            mods,
            text,
            unshifted: characters.map(|(plain, _)| plain),
            ..KeyEvent::default()
        };
        encode_key(&event, TermMode::default())
    }

    /// The rule of the table, held against what the encoder really sends.
    #[test]
    fn the_rule_agrees_with_what_the_terminal_sends() {
        let keys = [vk::BACK, vk::TAB, vk::RETURN, vk::SPACE]
            .into_iter()
            .chain(0x21..=0x28)
            .chain([vk::INSERT, vk::DELETE])
            .chain(0x30..=0x39)
            .chain(0x41..=0x5A)
            .chain(vk::NUMPAD0..=NUMPAD_LAST)
            .chain(vk::F1..=0x87)
            .chain(0xBA..=0xC0)
            .chain(0xDB..=0xDE);
        let mut swallowed = 0;
        for key in keys {
            for (ctrl, alt) in [(false, false), (true, false), (false, true), (true, true)] {
                let chord = Chord {
                    vk: key,
                    shift: true,
                    ctrl,
                    alt,
                };
                if keys::check(chord).is_err() {
                    continue;
                }
                let with_shift = bytes(key, mods(chord));
                let without = bytes(
                    key,
                    Mods {
                        shift: false,
                        ..mods(chord)
                    },
                );
                if reaches_the_program_as_typed(key, mods(chord)) {
                    assert!(
                        with_shift.is_none() || with_shift != without,
                        "{chord} passes but is sent as without Shift"
                    );
                } else {
                    swallowed += 1;
                    // Nothing, what is sent without Shift, or one control code
                    // (after ESC with Alt).
                    let code = with_shift.as_deref().is_none_or(|sent| {
                        let sent = if alt { &sent[1..] } else { sent };
                        matches!(sent, &[byte] if byte < 0x20 || byte == 0x7f)
                    });
                    assert!(code || with_shift == without, "{chord}: {with_shift:?}");
                }
            }
        }
        assert!(swallowed > 40, "{swallowed}");
    }

    #[test]
    fn a_held_key_repeats_only_what_is_stepped_through() {
        let repeating: Vec<&str> = command::table()
            .iter()
            .filter(|&&(command, _)| repeats(command))
            .map(|(_, info)| info.id)
            .collect();
        assert_eq!(
            repeating,
            [
                "tab.next",
                "tab.previous",
                "pane.focus:left",
                "pane.focus:right",
                "pane.focus:up",
                "pane.focus:down",
                "pane.resize:left",
                "pane.resize:right",
                "pane.resize:up",
                "pane.resize:down",
                "scroll.page-up",
                "scroll.page-down",
                "scroll.top",
                "scroll.bottom",
                "zoom.in",
                "zoom.out",
            ]
        );
        let bindings = defaults();
        for &(command, info) in command::table() {
            for text in info.defaults {
                let mut router = KeyRouter::default();
                let first = key(&mut router, &bindings, text, false, enabled);
                assert_eq!(first, Route::Run(command), "{text}");
                let expected = if repeats(command) {
                    first
                } else {
                    Route::Swallow
                };
                for _ in 0..3 {
                    let held = key(&mut router, &bindings, text, true, enabled);
                    assert_eq!(held, expected, "{text}");
                }
                // A disabled command: the repeats do what the press did.
                let first = key(&mut router, &bindings, text, false, disabled);
                let held = key(&mut router, &bindings, text, true, disabled);
                assert_eq!(held, first, "{text}");
            }
        }
    }

    /// The repeats of a command that disabled itself are not typed into the
    /// pane.
    #[test]
    fn a_command_that_disables_itself_leaks_no_repeats() {
        let to_new_tab = Command::PaneMove(MoveTo::NewTab);
        let bindings = Bindings::new(&[(to_new_tab, vec![chord("Alt+J")])]);
        let mut router = KeyRouter::default();
        assert_eq!(
            key(&mut router, &bindings, "Alt+J", false, window(1, 2)),
            Route::Run(to_new_tab)
        );
        // The pane is alone in its tab now.
        for _ in 0..3 {
            assert_eq!(
                key(&mut router, &bindings, "Alt+J", true, window(2, 1)),
                Route::Swallow
            );
        }
        // Released and pressed again, it is the program's.
        assert_eq!(
            key(&mut router, &bindings, "Alt+J", false, window(2, 1)),
            Route::Program
        );
    }

    #[test]
    fn a_press_the_program_got_stays_with_it() {
        let bindings = defaults();
        let mut router = KeyRouter::default();
        for chord in ["Alt+Left", "Ctrl+Tab"] {
            assert_eq!(
                key(&mut router, &bindings, chord, false, window(1, 1)),
                Route::Program
            );
            // Another pane and tab opened while the key is held.
            for _ in 0..3 {
                assert_eq!(
                    key(&mut router, &bindings, chord, true, window(2, 2)),
                    Route::Program,
                    "{chord}"
                );
            }
            let again = key(&mut router, &bindings, chord, false, window(2, 2));
            assert!(matches!(again, Route::Run(_)), "{chord}: {again:?}");
        }
        // Unbound keys are typing.
        assert_eq!(
            key(&mut router, &bindings, "Ctrl+W", false, enabled),
            Route::Program
        );
        assert_eq!(
            key(&mut router, &bindings, "Ctrl+W", true, enabled),
            Route::Program
        );
    }

    #[test]
    fn a_swallowed_press_stays_swallowed() {
        let bindings = defaults();
        let mut router = KeyRouter::default();
        assert_eq!(
            key(&mut router, &bindings, "Ctrl+Shift+3", false, window(1, 1)),
            Route::Swallow
        );
        assert_eq!(
            key(&mut router, &bindings, "Ctrl+Shift+3", true, window(3, 1)),
            Route::Swallow
        );
    }

    #[test]
    fn a_stepping_command_runs_only_while_it_can() {
        let bindings = defaults();
        let mut router = KeyRouter::default();
        let next = Route::Run(Command::TabNext);
        assert_eq!(
            key(&mut router, &bindings, "Ctrl+Tab", false, window(2, 1)),
            next
        );
        assert_eq!(
            key(&mut router, &bindings, "Ctrl+Tab", true, window(1, 1)),
            Route::Swallow
        );
        assert_eq!(
            key(&mut router, &bindings, "Ctrl+Tab", true, window(2, 1)),
            next
        );
    }

    #[test]
    fn letting_go_of_a_modifier_first_types_nothing() {
        let bindings = defaults();
        for (held, then) in [
            ("Ctrl+Shift+W", "F1"),
            ("Ctrl+Tab", "Tab"),
            // Another command of the same key is not started by a repeat.
            ("Ctrl+Tab", "Ctrl+Shift+Tab"),
            ("Alt+Right", "Alt+Shift+Right"),
        ] {
            let mut router = KeyRouter::default();
            let first = key(&mut router, &bindings, held, false, enabled);
            assert!(matches!(first, Route::Run(_)), "{held}");
            // The same key, whatever `then` is called, with its modifiers.
            let repeated =
                router.route(&bindings, chord(held).vk, mods(chord(then)), true, enabled);
            assert_eq!(repeated, Route::Swallow, "{held} then {then}");
        }
    }

    #[test]
    fn a_repeat_of_a_press_the_router_did_not_see_is_swallowed() {
        let bindings = defaults();
        let mut router = KeyRouter::default();
        for chord in ["Enter", "Alt+Left"] {
            assert_eq!(
                key(&mut router, &bindings, chord, true, enabled),
                Route::Swallow
            );
        }
        assert_eq!(
            key(&mut router, &bindings, "Enter", false, enabled),
            Route::Program
        );
        // Another key than the one pressed.
        assert_eq!(
            key(&mut router, &bindings, "Space", true, enabled),
            Route::Swallow
        );
        // Focus was lost, or something else took a press of this key.
        router.reset();
        assert_eq!(
            key(&mut router, &bindings, "Enter", true, enabled),
            Route::Swallow
        );
    }

    #[test]
    fn the_state_of_the_bound_command_decides() {
        let bindings = defaults();
        let one_pane = Context {
            tabs: 1,
            panes_in_tab: 1,
            ..Context::default()
        };
        let two_panes = Context {
            panes_in_tab: 2,
            ..one_pane
        };
        let left = chord("Alt+Left");
        let decide = |context: Context| {
            first_press(&bindings, left.vk, mods(left), |command| {
                command::state(command, &context)
            })
        };
        assert_eq!(decide(one_pane), Route::Program);
        assert_eq!(
            decide(two_panes),
            Route::Run(Command::PaneFocus(Side::Left))
        );
    }

    #[test]
    fn altgr_is_never_a_shortcut() {
        for &(_, info) in command::table() {
            for text in info.defaults {
                let chord = chord(text);
                assert!(!(chord.ctrl && chord.alt), "{text}");
            }
        }
        // Not even when the settings ask for it: such a chord is refused.
        let wanted = Chord {
            vk: u16::from(b'E'),
            shift: false,
            ctrl: true,
            alt: true,
        };
        let asked = Bindings::new(&[(Command::PaneZoom, vec![wanted])]);
        let printable = (0x20..=0x20)
            .chain(0x30..=0x39)
            .chain(0x41..=0x5A)
            .chain(0xBA..=0xC2)
            .chain(0xDB..=0xDF)
            .chain([0xE2]);
        for key in printable {
            for shift in [false, true] {
                let altgr = Mods {
                    shift,
                    ctrl: true,
                    alt: true,
                    win: false,
                };
                for bindings in [&defaults(), &asked] {
                    assert_eq!(
                        first_press(bindings, key, altgr, enabled),
                        Route::Program,
                        "{key:#x}"
                    );
                }
            }
        }
    }

    /// The route of what the keyboard makes of a press, `None` if it makes no
    /// key of it.
    fn routed(key: u16, extended: bool, held: Mods) -> Option<Route> {
        let stroke = KeyStroke {
            vk: key,
            extended,
            mods: held,
            count: 1,
            ..KeyStroke::default()
        };
        match Keyboard::default().key(&stroke)? {
            Typed::Key { event, .. } => Some(KeyRouter::default().route(
                &defaults(),
                event.vk,
                event.mods,
                event.repeat,
                enabled,
            )),
            Typed::Text(_) => None,
        }
    }

    #[test]
    fn alt_codes_are_dropped_before_the_arrow_shortcuts() {
        let alt = Mods {
            alt: true,
            ..Mods::default()
        };
        // Keypad 4, 8, 6 and 2 with Num Lock off have the codes of the arrows,
        // which are bound.
        for (key, side) in [
            (vk::LEFT, Side::Left),
            (vk::UP, Side::Up),
            (vk::RIGHT, Side::Right),
            (vk::DOWN, Side::Down),
        ] {
            let focus = Route::Run(Command::PaneFocus(side));
            assert_eq!(first_press(&defaults(), key, alt, enabled), focus);
            assert_eq!(routed(key, false, alt), None, "keypad {key:#x}");
            assert_eq!(routed(key, true, alt), Some(focus), "arrow {key:#x}");
        }
    }

    /// Of the zoom shortcuts only Ctrl with the keypad minus would send a
    /// program that reads bytes something, and that is what Ctrl+- sends it too.
    /// The keys beside them stay with the program: shells undo with Ctrl+- and
    /// Ctrl+Shift+-.
    #[test]
    fn zooming_takes_nothing_the_program_has_no_other_key_for() {
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        let ctrl_shift = Mods {
            shift: true,
            ..ctrl
        };
        // Ctrl+_, the undo of readline.
        let undo = Some(vec![0x1f]);
        let zooming = [
            ("Ctrl+=", Command::ZoomIn, None),
            ("Ctrl+NumpadAdd", Command::ZoomIn, None),
            ("Ctrl+NumpadSubtract", Command::ZoomOut, undo.clone()),
            ("Ctrl+0", Command::ZoomReset, None),
            ("Ctrl+Numpad0", Command::ZoomReset, None),
        ];
        for (text, command, sent) in zooming {
            let key = chord(text).vk;
            let route = routed(key, false, ctrl);
            assert_eq!(route, Some(Route::Run(command)), "{text}");
            assert_eq!(bytes(key, ctrl), sent, "{text}");
        }
        assert_eq!(bytes(0xBD, ctrl), undo);
        // The `-` of the main block, and `=` with Shift.
        for (key, held) in [(0xBD, ctrl), (0xBD, ctrl_shift), (0xBB, ctrl_shift)] {
            assert_eq!(routed(key, false, held), Some(Route::Program), "{key:#x}");
        }
    }

    #[test]
    fn the_commands_a_pane_does_itself_have_its_actions() {
        let actions: Vec<(&str, Action)> = command::table()
            .iter()
            .filter_map(|&(command, info)| Some((info.id, pane_action(command)?)))
            .collect();
        assert_eq!(
            actions,
            [
                ("copy", Action::Copy),
                ("paste", Action::Paste),
                ("scroll.page-up", Action::PageUp),
                ("scroll.page-down", Action::PageDown),
                ("scroll.top", Action::Top),
                ("scroll.bottom", Action::Bottom),
            ]
        );
    }
}
