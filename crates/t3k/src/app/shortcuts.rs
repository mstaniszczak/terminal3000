//! The keys the terminal keeps for itself. Fixed for now, in one table that a
//! configuration can replace later.
//!
//! None uses Ctrl+Alt: on a Polish keyboard that is AltGr. Plain Ctrl+C and
//! Ctrl+V belong to the program.

use t3k_core::input::Mods;

use super::keyboard::vk;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Copy,
    Paste,
    PageUp,
    PageDown,
    Top,
    Bottom,
    NextPane,
    PreviousPane,
}

impl Action {
    /// How many panes the action moves the focus by. With one pane these keys go
    /// to the program.
    pub fn pane_step(self) -> Option<i32> {
        match self {
            Self::NextPane => Some(1),
            Self::PreviousPane => Some(-1),
            _ => None,
        }
    }

    /// Whether the action moves the view through the scrollback. The alternate
    /// screen has none, so there these keys go to the program.
    pub fn scrolls(self) -> bool {
        matches!(
            self,
            Self::PageUp | Self::PageDown | Self::Top | Self::Bottom
        )
    }
}

#[derive(Debug, Clone, Copy)]
struct Shortcut {
    vk: u16,
    shift: bool,
    ctrl: bool,
    alt: bool,
    action: Action,
}

const fn shortcut(vk: u16, shift: bool, ctrl: bool, action: Action) -> Shortcut {
    Shortcut {
        vk,
        shift,
        ctrl,
        alt: false,
        action,
    }
}

const SHORTCUTS: [Shortcut; 10] = [
    shortcut(b'C' as u16, true, true, Action::Copy),
    shortcut(vk::INSERT, false, true, Action::Copy),
    shortcut(b'V' as u16, true, true, Action::Paste),
    shortcut(vk::INSERT, true, false, Action::Paste),
    shortcut(vk::PRIOR, true, false, Action::PageUp),
    shortcut(vk::NEXT, true, false, Action::PageDown),
    shortcut(vk::HOME, true, true, Action::Top),
    shortcut(vk::END, true, true, Action::Bottom),
    // Until panes can be arranged and keys configured.
    shortcut(vk::TAB, false, true, Action::NextPane),
    shortcut(vk::TAB, true, true, Action::PreviousPane),
];

/// The action bound to a key with these modifiers held, exactly.
pub fn action(key: u16, mods: Mods) -> Option<Action> {
    SHORTCUTS
        .iter()
        .find(|s| {
            s.vk == key
                && s.shift == mods.shift
                && s.ctrl == mods.ctrl
                && s.alt == mods.alt
                && !mods.win
        })
        .map(|s| s.action)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(shift: bool, ctrl: bool, alt: bool) -> Mods {
        Mods {
            shift,
            ctrl,
            alt,
            win: false,
        }
    }

    #[test]
    fn nothing_is_bound_to_ctrl_alt() {
        assert!(SHORTCUTS.iter().all(|s| !(s.ctrl && s.alt)));
    }

    #[test]
    fn keys_are_bound_with_their_exact_modifiers() {
        let c = u16::from(b'C');
        let v = u16::from(b'V');
        for (key, shift, ctrl, expected) in [
            (c, true, true, Some(Action::Copy)),
            (vk::INSERT, false, true, Some(Action::Copy)),
            (v, true, true, Some(Action::Paste)),
            (vk::INSERT, true, false, Some(Action::Paste)),
            (vk::PRIOR, true, false, Some(Action::PageUp)),
            (vk::NEXT, true, false, Some(Action::PageDown)),
            (vk::HOME, true, true, Some(Action::Top)),
            (vk::END, true, true, Some(Action::Bottom)),
            (vk::TAB, false, true, Some(Action::NextPane)),
            (vk::TAB, true, true, Some(Action::PreviousPane)),
            (vk::TAB, false, false, None),
            (vk::TAB, true, false, None),
            // What the program keeps.
            (c, false, true, None),
            (v, false, true, None),
            (vk::INSERT, false, false, None),
            (vk::PRIOR, false, false, None),
            (vk::HOME, true, false, None),
        ] {
            assert_eq!(
                action(key, mods(shift, ctrl, false)),
                expected,
                "{key:#x} {shift} {ctrl}"
            );
            // AltGr never triggers anything.
            assert_eq!(action(key, mods(shift, ctrl, true)), None);
        }
    }
}
