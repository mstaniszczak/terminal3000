//! From a key press as Windows reports it to the [`KeyEvent`] that the encoder
//! of `t3k-core` takes, or to plain text.

use t3k_core::input::{KeyEvent, Mods, is_modifier_key};

use super::event::KeyStroke;

/// Virtual-key codes, as `KeyStroke` carries them.
pub mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const CLEAR: u16 = 0x0C;
    pub const RETURN: u16 = 0x0D;
    #[cfg(test)]
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    pub const MENU: u16 = 0x12;
    pub const ESCAPE: u16 = 0x1B;
    pub const SPACE: u16 = 0x20;
    pub const PRIOR: u16 = 0x21;
    pub const NEXT: u16 = 0x22;
    pub const END: u16 = 0x23;
    pub const HOME: u16 = 0x24;
    pub const LEFT: u16 = 0x25;
    pub const UP: u16 = 0x26;
    pub const RIGHT: u16 = 0x27;
    pub const DOWN: u16 = 0x28;
    pub const INSERT: u16 = 0x2D;
    pub const DELETE: u16 = 0x2E;
    pub const NUMPAD0: u16 = 0x60;
    pub const NUMPAD9: u16 = 0x69;
    pub const F1: u16 = 0x70;
    pub const F3: u16 = 0x72;
    pub const F4: u16 = 0x73;
    pub const PROCESSKEY: u16 = 0xE5;
    pub const PACKET: u16 = 0xE7;
}

/// Bit of `MapVirtualKeyW` that marks a dead key.
const DEAD_KEY: u32 = 0x8000_0000;

/// What a key press or a stray character amounts to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Typed {
    /// A key, to be pressed `count` times.
    Key { event: KeyEvent, count: u16 },
    /// Text to be sent as it is.
    Text(String),
}

/// Keys that stay with the system: Alt+Space opens the window menu, Alt+F4
/// closes the window.
pub fn left_to_system(vk: u16, mods: Mods) -> bool {
    mods.alt && !mods.ctrl && (vk == vk::SPACE || vk == vk::F4)
}

/// A digit of an Alt code being typed on the keypad. With Num Lock off the
/// keypad sends the navigation keys, which lack the extended flag that the
/// dedicated keys have.
fn is_alt_code_digit(stroke: &KeyStroke) -> bool {
    stroke.mods.alt
        && !stroke.mods.ctrl
        && (matches!(stroke.vk, vk::NUMPAD0..=vk::NUMPAD9)
            || !stroke.extended
                && matches!(
                    stroke.vk,
                    vk::INSERT
                        | vk::END
                        | vk::DOWN
                        | vk::NEXT
                        | vk::LEFT
                        | vk::CLEAR
                        | vk::RIGHT
                        | vk::HOME
                        | vk::UP
                        | vk::PRIOR
                ))
}

/// The character of a key with no modifiers, lower case for letters.
fn unshifted(mapped: u32) -> Option<char> {
    char::from_u32(mapped & !DEAD_KEY)
        .filter(|&ch| ch != '\0')
        .map(|ch| ch.to_lowercase().next().unwrap_or(ch))
}

/// The key of `stroke` as the encoder takes it, with the text it typed.
pub fn key_event(stroke: &KeyStroke, text: String) -> KeyEvent {
    KeyEvent {
        vk: stroke.vk,
        scancode: stroke.scancode,
        extended: stroke.extended,
        repeat: stroke.repeat,
        mods: stroke.mods,
        text,
        unshifted: unshifted(stroke.unshifted),
        dead: stroke.dead,
        caps_lock: stroke.caps_lock,
        num_lock: stroke.num_lock,
        shifted: stroke.shifted,
    }
}

/// Joins the UTF-16 units of typed text, which arrive one message at a time.
#[derive(Debug, Default)]
pub struct Keyboard {
    /// A high surrogate waiting for its pair.
    high: Option<u16>,
}

impl Keyboard {
    fn join(&mut self, units: &[u16]) -> String {
        let mut text = String::new();
        for &unit in units {
            let high = self.high.take();
            if (0xD800..0xDC00).contains(&unit) {
                self.high = Some(unit);
                continue;
            }
            // A surrogate without its pair is not a character and is dropped.
            let units = match high {
                Some(high) if (0xDC00..0xE000).contains(&unit) => [Some(high), Some(unit)],
                _ => [Some(unit), None],
            };
            text.extend(char::decode_utf16(units.into_iter().flatten()).filter_map(Result::ok));
        }
        text
    }

    /// Text that no key press brought.
    pub fn text(&mut self, unit: u16, repeat: u16) -> Option<Typed> {
        let mut text = self.join(&[unit]);
        // Backspace is DEL; BS means Ctrl+Backspace to programs.
        if text == "\x08" {
            "\x7f".clone_into(&mut text);
        }
        (!text.is_empty()).then(|| Typed::Text(text.repeat(usize::from(repeat.max(1)))))
    }

    /// A key press. `None` for keys that are nothing on their own.
    pub fn key(&mut self, stroke: &KeyStroke) -> Option<Typed> {
        // The window has left out the Ctrl of AltGr already, see
        // `platform::input`; here it would be dropped like any modifier.
        if is_modifier_key(stroke.vk) || stroke.vk == vk::PROCESSKEY || is_alt_code_digit(stroke) {
            return None;
        }
        let count = stroke.count.max(1);
        let text = self.join(&stroke.text);
        // An injected character: there is no key, so no modifiers apply.
        if stroke.vk == vk::PACKET {
            return (!text.is_empty()).then(|| Typed::Text(text.repeat(usize::from(count))));
        }
        Some(Typed::Key {
            event: key_event(stroke, text),
            count,
        })
    }
}

#[cfg(test)]
mod tests {
    use t3k_core::alacritty_terminal::term::TermMode;
    use t3k_core::input::encode_key;

    use super::*;

    const NONE: Mods = mods(false, false, false);
    const SHIFT: Mods = mods(true, false, false);
    const CTRL: Mods = mods(false, true, false);
    const ALT: Mods = mods(false, false, true);
    const ALTGR: Mods = mods(false, true, true);

    const fn mods(shift: bool, ctrl: bool, alt: bool) -> Mods {
        Mods {
            shift,
            ctrl,
            alt,
            win: false,
        }
    }

    fn stroke(vk: u16, mods: Mods, text: &str, unshifted: char) -> KeyStroke {
        KeyStroke {
            vk,
            mods,
            count: 1,
            text: text.encode_utf16().collect(),
            unshifted: u32::from(unshifted),
            ..KeyStroke::default()
        }
    }

    /// The bytes a sequence of presses sends.
    fn sent(strokes: &[KeyStroke]) -> Vec<u8> {
        let mut keyboard = Keyboard::default();
        let mut bytes = Vec::new();
        for stroke in strokes {
            match keyboard.key(stroke) {
                Some(Typed::Key { event, count }) => {
                    for _ in 0..count {
                        bytes.extend(encode_key(&event, TermMode::default()).unwrap_or_default());
                    }
                }
                Some(Typed::Text(text)) => bytes.extend(text.into_bytes()),
                None => {}
            }
        }
        bytes
    }

    /// As Windows reports AltGr on the Polish programmer's layout: a made-up
    /// left Ctrl, the extended right Alt, then the letter with both held.
    fn altgr(key: char, shift: bool, text: &str) -> [KeyStroke; 3] {
        let held = Mods { shift, ..ALTGR };
        let alt = KeyStroke {
            extended: true,
            ..stroke(vk::MENU, ALTGR, "", '\0')
        };
        [
            stroke(vk::CONTROL, CTRL, "", '\0'),
            alt,
            stroke(
                key.to_ascii_uppercase() as u16,
                held,
                text,
                key.to_ascii_uppercase(),
            ),
        ]
    }

    #[test]
    fn altgr_types_every_polish_letter() {
        let keys = ['a', 'c', 'e', 'l', 'n', 'o', 's', 'x', 'z'];
        for (letters, shift) in [("ąćęłńóśźż", false), ("ĄĆĘŁŃÓŚŹŻ", true)] {
            for (key, letter) in keys.into_iter().zip(letters.chars()) {
                let letter = letter.to_string();
                assert_eq!(
                    sent(&altgr(key, shift, &letter)),
                    letter.as_bytes(),
                    "{key}"
                );
            }
        }
    }

    #[test]
    fn modifiers_alone_are_not_keys() {
        let mut keyboard = Keyboard::default();
        for key in [
            0x10, 0x11, 0x12, 0x14, 0x5B, 0x5C, 0x90, 0x91, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5,
            0xE5,
        ] {
            assert_eq!(
                keyboard.key(&stroke(key, ALTGR, "", '\0')),
                None,
                "{key:#x}"
            );
        }
    }

    #[test]
    fn the_keys_of_the_checks() {
        // TranslateMessage gives Enter, Tab, Backspace and Ctrl+Backspace these
        // characters; the encoder goes by the key.
        for (stroke, expected) in [
            (stroke(vk::RETURN, SHIFT, "\r", '\r'), &b"\x1b\r"[..]),
            (stroke(vk::BACK, NONE, "\x08", '\x08'), b"\x7f"),
            (stroke(vk::BACK, CTRL, "\x7f", '\x08'), b"\x08"),
            (stroke(vk::TAB, SHIFT, "\t", '\t'), b"\x1b[Z"),
            (stroke(u16::from(b'V'), ALT, "v", 'V'), b"\x1bv"),
            (stroke(u16::from(b'C'), CTRL, "\x03", 'C'), b"\x03"),
            (stroke(u16::from(b'V'), CTRL, "\x16", 'V'), b"\x16"),
        ] {
            assert_eq!(sent(std::slice::from_ref(&stroke)), expected, "{stroke:?}");
        }
    }

    #[test]
    fn alt_codes_on_the_keypad_send_no_keys() {
        // Num Lock on.
        for key in vk::NUMPAD0..=vk::NUMPAD9 {
            assert_eq!(sent(&[stroke(key, ALT, "", '0')]), b"", "{key:#x}");
        }
        // Num Lock off.
        for key in [
            vk::INSERT,
            vk::END,
            vk::DOWN,
            vk::NEXT,
            vk::LEFT,
            vk::CLEAR,
            vk::RIGHT,
            vk::HOME,
            vk::UP,
            vk::PRIOR,
        ] {
            assert_eq!(sent(&[stroke(key, ALT, "", '\0')]), b"", "{key:#x}");
        }
        // The dedicated keys are extended and keep their sequences.
        let up = KeyStroke {
            extended: true,
            ..stroke(vk::UP, ALT, "", '\0')
        };
        assert_eq!(sent(&[up]), b"\x1b[1;3A");
        // Without Alt the keypad is a keyboard again.
        assert_eq!(sent(&[stroke(vk::UP, NONE, "", '\0')]), b"\x1b[A");
        assert_eq!(sent(&[stroke(vk::NUMPAD0, NONE, "0", '0')]), b"0");
    }

    #[test]
    fn injected_and_composed_text_is_sent_as_text() {
        // SendInput with Unicode: one VK_PACKET press per UTF-16 unit, whatever
        // is held.
        let units: Vec<KeyStroke> = "ż😀"
            .encode_utf16()
            .map(|unit| KeyStroke {
                vk: vk::PACKET,
                mods: CTRL,
                count: 1,
                text: vec![unit],
                ..KeyStroke::default()
            })
            .collect();
        assert_eq!(sent(&units), "ż😀".as_bytes());

        let mut keyboard = Keyboard::default();
        let mut text = String::new();
        for unit in "a😀中\x08\r".encode_utf16() {
            if let Some(Typed::Text(part)) = keyboard.text(unit, 1) {
                text.push_str(&part);
            }
        }
        assert_eq!(text, "a😀中\x7f\r");
        assert_eq!(keyboard.text(0x7A, 3), Some(Typed::Text("zzz".to_owned())));
    }

    #[test]
    fn lone_surrogates_are_dropped() {
        let mut keyboard = Keyboard::default();
        let mut text = String::new();
        for unit in [0xD83D, u16::from(b'a'), 0xDE00, 0xD83D, 0xD83D, 0xDE00] {
            if let Some(Typed::Text(part)) = keyboard.text(unit, 1) {
                text.push_str(&part);
            }
        }
        assert_eq!(text, "a😀");
    }

    #[test]
    fn dead_keys_wait_for_the_next_key() {
        let dead = KeyStroke {
            dead: true,
            unshifted: DEAD_KEY | u32::from('\''),
            ..stroke(0xDE, NONE, "", '\0')
        };
        assert_eq!(sent(std::slice::from_ref(&dead)), b"");
        let Some(Typed::Key { event, .. }) = Keyboard::default().key(&dead) else {
            panic!("a key");
        };
        assert_eq!((event.dead, event.unshifted), (true, Some('\'')));
        // A letter that does not combine brings both characters.
        let both = stroke(u16::from(b'X'), NONE, "'x", 'X');
        assert_eq!(sent(&[dead, both]), b"'x");
    }

    #[test]
    fn repeats_are_sent_as_often_as_counted() {
        let up = KeyStroke {
            count: 3,
            repeat: true,
            ..stroke(vk::UP, NONE, "", '\0')
        };
        assert_eq!(sent(&[up]), b"\x1b[A\x1b[A\x1b[A");
    }

    /// What the keyboard protocol names a key by.
    #[test]
    fn a_key_carries_its_character_and_the_locks() {
        let stroke = KeyStroke {
            caps_lock: true,
            num_lock: true,
            shifted: Some('Є'),
            ..stroke(0xDE, SHIFT, "Є", 'Ę')
        };
        let Some(Typed::Key { event, .. }) = Keyboard::default().key(&stroke) else {
            panic!("a key");
        };
        assert_eq!(event.unshifted, Some('ę'));
        assert_eq!(event.shifted, Some('Є'));
        assert!(event.caps_lock && event.num_lock);
    }

    #[test]
    fn only_alt_space_and_alt_f4_stay_with_the_system() {
        assert!(left_to_system(vk::SPACE, ALT));
        assert!(left_to_system(vk::F4, ALT));
        assert!(left_to_system(vk::SPACE, mods(true, false, true)));
        assert!(!left_to_system(vk::SPACE, ALTGR));
        assert!(!left_to_system(vk::F4, NONE));
        assert!(!left_to_system(u16::from(b'V'), ALT));
        assert!(!left_to_system(vk::F1, ALT));
    }
}
