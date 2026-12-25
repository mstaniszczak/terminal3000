//! What a pane does itself when a command asks it to: copy, paste and
//! scrolling. Which keys run those commands is decided by the bindings in
//! force, see [`keymap`](super::keymap).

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
}

impl Action {
    /// Whether the action moves the view through the scrollback. The alternate
    /// screen has none, so there it does nothing.
    pub fn scrolls(self) -> bool {
        matches!(
            self,
            Self::PageUp | Self::PageDown | Self::Top | Self::Bottom
        )
    }
}

/// Whether a key pastes into the name editor, which is not reached through the
/// bindings: Ctrl+Shift+V or Shift+Insert, with exactly these modifiers. Never
/// with Ctrl+Alt, which is AltGr on a Polish keyboard.
pub fn is_paste_key(key: u16, mods: Mods) -> bool {
    let chord = (key, mods.shift, mods.ctrl);
    !mods.alt
        && !mods.win
        && (chord == (u16::from(b'V'), true, true) || chord == (vk::INSERT, true, false))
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
    fn the_paste_keys_need_their_exact_modifiers() {
        let v = u16::from(b'V');
        for (key, shift, ctrl, expected) in [
            (v, true, true, true),
            (vk::INSERT, true, false, true),
            (v, false, true, false),
            (vk::INSERT, false, false, false),
            (vk::INSERT, false, true, false),
        ] {
            assert_eq!(
                is_paste_key(key, mods(shift, ctrl, false)),
                expected,
                "{key:#x} {shift} {ctrl}"
            );
            // AltGr never triggers anything.
            assert!(!is_paste_key(key, mods(shift, ctrl, true)));
        }
    }
}
