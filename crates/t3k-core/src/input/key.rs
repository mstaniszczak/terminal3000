//! Key presses to PTY bytes: the legacy xterm encoding here, the kitty
//! keyboard protocol in [`kitty`](super::kitty), which takes over when a
//! program has turned it on.

use alacritty_terminal::term::TermMode;

use super::{Encoded, Mods, kitty};

/// The Windows virtual-key codes used below. Defined here because this crate
/// does not depend on the `windows` crate.
pub(super) mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    /// Keypad 5 with Num Lock off.
    pub const CLEAR: u16 = 0x0C;
    pub const RETURN: u16 = 0x0D;
    pub const SHIFT: u16 = 0x10;
    pub const CONTROL: u16 = 0x11;
    pub const MENU: u16 = 0x12;
    pub const PAUSE: u16 = 0x13;
    pub const CAPITAL: u16 = 0x14;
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
    pub const SNAPSHOT: u16 = 0x2C;
    pub const INSERT: u16 = 0x2D;
    pub const DELETE: u16 = 0x2E;
    pub const DIGIT_0: u16 = 0x30;
    pub const DIGIT_9: u16 = 0x39;
    pub const A: u16 = 0x41;
    pub const Z: u16 = 0x5A;
    pub const LWIN: u16 = 0x5B;
    pub const RWIN: u16 = 0x5C;
    pub const APPS: u16 = 0x5D;
    pub const NUMPAD0: u16 = 0x60;
    pub const NUMPAD9: u16 = 0x69;
    pub const MULTIPLY: u16 = 0x6A;
    pub const ADD: u16 = 0x6B;
    pub const SEPARATOR: u16 = 0x6C;
    pub const SUBTRACT: u16 = 0x6D;
    pub const DECIMAL: u16 = 0x6E;
    pub const DIVIDE: u16 = 0x6F;
    pub const F1: u16 = 0x70;
    pub const F2: u16 = 0x71;
    pub const F3: u16 = 0x72;
    pub const F4: u16 = 0x73;
    pub const F5: u16 = 0x74;
    pub const F6: u16 = 0x75;
    pub const F7: u16 = 0x76;
    pub const F8: u16 = 0x77;
    pub const F9: u16 = 0x78;
    pub const F10: u16 = 0x79;
    pub const F11: u16 = 0x7A;
    pub const F12: u16 = 0x7B;
    pub const F13: u16 = 0x7C;
    pub const F24: u16 = 0x87;
    pub const NUMLOCK: u16 = 0x90;
    pub const SCROLL: u16 = 0x91;
    pub const LSHIFT: u16 = 0xA0;
    pub const RSHIFT: u16 = 0xA1;
    pub const LCONTROL: u16 = 0xA2;
    pub const RCONTROL: u16 = 0xA3;
    pub const LMENU: u16 = 0xA4;
    pub const RMENU: u16 = 0xA5;
}

/// One key press (or auto-repeat) as the window procedure sees it, or the
/// state of the keyboard when a key goes up, see
/// [`encode_release`](super::encode_release).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyEvent {
    /// Windows virtual-key code; 0 for text that no key produced.
    pub vk: u16,
    pub scancode: u16,
    /// The extended-key flag; tells keypad Enter from the main one.
    pub extended: bool,
    pub repeat: bool,
    pub mods: Mods,
    /// What `TranslateMessage` produced for this press, possibly empty, with
    /// surrogate pairs already joined.
    pub text: String,
    /// The character of the key with no modifiers, if it has one.
    pub unshifted: Option<char>,
    /// `TranslateMessage` reported a dead key.
    pub dead: bool,
    /// Caps Lock is on. Only the keyboard protocol reports it.
    pub caps_lock: bool,
    /// Num Lock is on, likewise.
    pub num_lock: bool,
    /// The character of the key with Shift alone, if it is known.
    pub shifted: Option<char>,
}

/// Encodes one key press or auto-repeat. The bytes are returned in a `Vec`:
/// key presses come at typing speed and `text` has no fixed length, so an
/// inline buffer would buy nothing.
///
/// With none of the keyboard protocol's flags in `mode` this is the legacy
/// encoding. Nothing is reserved here: shortcuts of the application or the
/// system (such as Alt+F4) must be taken out by the caller.
pub fn encode_key(event: &KeyEvent, mode: TermMode) -> Encoded {
    if mode.intersects(TermMode::KITTY_KEYBOARD_PROTOCOL) {
        kitty::press(event, mode)
    } else {
        legacy(event, mode)
    }
}

/// The encoding without a keyboard protocol.
pub(super) fn legacy(event: &KeyEvent, mode: TermMode) -> Encoded {
    if event.dead && event.text.is_empty() {
        return None;
    }

    let Mods {
        shift, ctrl, alt, ..
    } = event.mods;

    // Windows delivers AltGr as Ctrl+Alt. If the layout turned the chord into
    // a printable character, it is text and both modifiers are spent.
    if ctrl && alt && is_printable(&event.text) {
        return Some(event.text.as_bytes().to_vec());
    }

    match event.vk {
        vk::RETURN => Some(enter(event, mode)),
        // Back-tab: xterm ctlseqs, "PC-Style Function Keys".
        vk::TAB => Some(meta(alt, if shift { b"\x1b[Z" } else { b"\t" })),
        vk::ESCAPE => Some(meta(alt, b"\x1b")),
        // DEL for Backspace and BS for Ctrl+Backspace, as Windows Terminal
        // does (xterm's default is the other way round).
        vk::BACK => Some(meta(alt, if ctrl { b"\x08" } else { b"\x7f" })),
        key => {
            if let Some(special) = special_key(key) {
                return Some(special.encode(event.mods, mode));
            }
            if !ctrl
                && !alt
                && mode.contains(TermMode::APP_KEYPAD)
                && let Some(last) = keypad_final(key)
            {
                return Some(vec![0x1b, b'O', last]);
            }
            if ctrl && let Some(code) = control_code(event) {
                return Some(meta(alt, &[code]));
            }
            if event.text.is_empty() || (ctrl && !is_printable(&event.text)) {
                return None;
            }
            Some(meta(alt, event.text.as_bytes()))
        }
    }
}

/// Non-empty and free of control characters.
fn is_printable(text: &str) -> bool {
    !text.is_empty() && !text.chars().any(char::is_control)
}

/// Alt is sent as an `ESC` prefix (xterm ctlseqs, "Alt and Meta Keys").
fn meta(alt: bool, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + 1);
    if alt {
        out.push(0x1b);
    }
    out.extend_from_slice(bytes);
    out
}

/// `CR`; `ESC CR` with Shift or Alt and `LF` with Ctrl are what Claude Code
/// reads as "insert a newline" without any keyboard protocol.
fn enter(event: &KeyEvent, mode: TermMode) -> Vec<u8> {
    let Mods {
        shift, ctrl, alt, ..
    } = event.mods;
    // Keypad Enter in application keypad mode: xterm ctlseqs, "VT220-Style
    // Function Keys".
    if event.extended && !shift && !ctrl && !alt && mode.contains(TermMode::APP_KEYPAD) {
        return b"\x1bOM".to_vec();
    }
    if ctrl {
        meta(alt, b"\n")
    } else {
        meta(shift || alt, b"\r")
    }
}

/// The C0 code (or `DEL`) of a Ctrl chord, taken from the key so that Caps
/// Lock and Shift do not change it.
fn control_code(event: &KeyEvent) -> Option<u8> {
    match event.vk {
        key @ vk::A..=vk::Z => u8::try_from(key).ok().map(|key| key & 0x1f),
        vk::SPACE => Some(0x00),
        // The digit row as in xterm and VT220; it also gives Ctrl+@ and Ctrl+^
        // on a US layout without looking at Shift.
        key @ vk::DIGIT_0..=vk::DIGIT_9 => match key - vk::DIGIT_0 {
            2 => Some(0x00),
            3 => Some(0x1b),
            4 => Some(0x1c),
            5 => Some(0x1d),
            6 => Some(0x1e),
            7 => Some(0x1f),
            8 => Some(0x7f),
            _ => None,
        },
        _ => match event.unshifted {
            Some('@') => Some(0x00),
            Some('[') => Some(0x1b),
            Some('\\') => Some(0x1c),
            Some(']') => Some(0x1d),
            Some('^') => Some(0x1e),
            // Ctrl+- counts as Ctrl+_ so that Shift is not needed; xterm
            // sends a plain "-" here.
            Some('_' | '-') => Some(0x1f),
            Some('?') => Some(0x7f),
            // Ctrl+/ is 0x1F and Ctrl+? is DEL.
            Some('/') => Some(if event.mods.shift { 0x7f } else { 0x1f }),
            // Layouts that put these codes on other keys report them as text.
            _ => match event.text.as_bytes() {
                &[code @ (0x00 | 0x1b..=0x1f)] => Some(code),
                _ => None,
            },
        },
    }
}

/// A key that has its own escape sequence.
#[derive(Debug, Clone, Copy)]
enum Special {
    /// Cursor keys: `CSI x`, or `SS3 x` in application cursor mode.
    Cursor(u8),
    /// F1 to F4: `SS3 x`.
    Pf(u8),
    /// `CSI n ~`.
    Tilde(u8),
}

impl Special {
    /// xterm ctlseqs, "PC-Style Function Keys": the modifier parameter is
    /// 1 + Shift (1) + Alt (2) + Ctrl (4), and a modified key always uses CSI.
    fn encode(self, mods: Mods, mode: TermMode) -> Vec<u8> {
        let parameter = 1 + u8::from(mods.shift) + 2 * u8::from(mods.alt) + 4 * u8::from(mods.ctrl);
        let modified = parameter > 1;
        match self {
            Self::Cursor(last) | Self::Pf(last) if modified => {
                vec![0x1b, b'[', b'1', b';', b'0' + parameter, last]
            }
            Self::Cursor(last) if !mode.contains(TermMode::APP_CURSOR) => vec![0x1b, b'[', last],
            Self::Cursor(last) | Self::Pf(last) => vec![0x1b, b'O', last],
            Self::Tilde(number) if modified => format!("\x1b[{number};{parameter}~").into_bytes(),
            Self::Tilde(number) => format!("\x1b[{number}~").into_bytes(),
        }
    }
}

fn special_key(key: u16) -> Option<Special> {
    use Special::{Cursor, Pf, Tilde};

    // F1 to F20, from xterm ctlseqs "PC-Style Function Keys" and "VT220-Style
    // Function Keys". There is no sequence there for F21 to F24.
    const FUNCTION_KEYS: [Special; 20] = [
        Pf(b'P'),
        Pf(b'Q'),
        Pf(b'R'),
        Pf(b'S'),
        Tilde(15),
        Tilde(17),
        Tilde(18),
        Tilde(19),
        Tilde(20),
        Tilde(21),
        Tilde(23),
        Tilde(24),
        Tilde(25),
        Tilde(26),
        Tilde(28),
        Tilde(29),
        Tilde(31),
        Tilde(32),
        Tilde(33),
        Tilde(34),
    ];

    Some(match key {
        vk::UP => Cursor(b'A'),
        vk::DOWN => Cursor(b'B'),
        vk::RIGHT => Cursor(b'C'),
        vk::LEFT => Cursor(b'D'),
        vk::CLEAR => Cursor(b'E'),
        vk::END => Cursor(b'F'),
        vk::HOME => Cursor(b'H'),
        vk::INSERT => Tilde(2),
        vk::DELETE => Tilde(3),
        vk::PRIOR => Tilde(5),
        vk::NEXT => Tilde(6),
        _ => {
            return FUNCTION_KEYS
                .get(usize::from(key.checked_sub(vk::F1)?))
                .copied();
        }
    })
}

/// The final byte of a keypad key in application keypad mode (xterm ctlseqs,
/// "VT220-Style Function Keys"): `SS3 p` to `SS3 y` for the digits.
fn keypad_final(key: u16) -> Option<u8> {
    Some(match key {
        vk::NUMPAD0..=vk::NUMPAD9 => b'p' + u8::try_from(key - vk::NUMPAD0).ok()?,
        vk::MULTIPLY => b'j',
        vk::ADD => b'k',
        vk::SEPARATOR => b'l',
        vk::SUBTRACT => b'm',
        vk::DECIMAL => b'n',
        vk::DIVIDE => b'o',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = mods(false, false, false);
    const SHIFT: Mods = mods(true, false, false);
    const CTRL: Mods = mods(false, true, false);
    const ALT: Mods = mods(false, false, true);
    const CTRL_SHIFT: Mods = mods(true, true, false);
    const ALT_SHIFT: Mods = mods(true, false, true);
    const CTRL_ALT: Mods = mods(false, true, true);
    const CTRL_ALT_SHIFT: Mods = mods(true, true, true);

    /// Every Shift/Alt/Ctrl combination with its xterm modifier parameter.
    const COMBINATIONS: [(Mods, u8); 8] = [
        (NONE, 1),
        (SHIFT, 2),
        (ALT, 3),
        (ALT_SHIFT, 4),
        (CTRL, 5),
        (CTRL_SHIFT, 6),
        (CTRL_ALT, 7),
        (CTRL_ALT_SHIFT, 8),
    ];

    const fn mods(shift: bool, ctrl: bool, alt: bool) -> Mods {
        Mods {
            shift,
            ctrl,
            alt,
            win: false,
        }
    }

    fn event(vk: u16, mods: Mods, text: &str, unshifted: Option<char>) -> KeyEvent {
        KeyEvent {
            vk,
            mods,
            text: text.to_owned(),
            unshifted,
            ..KeyEvent::default()
        }
    }

    fn encode(event: &KeyEvent) -> Encoded {
        encode_key(event, TermMode::default())
    }

    fn check(event: &KeyEvent, mode: TermMode, expected: &[u8]) {
        assert_eq!(
            encode_key(event, mode).as_deref(),
            Some(expected),
            "{event:?} in {mode:?}"
        );
    }

    fn vk_of(letter: char) -> u16 {
        u16::try_from(u32::from(letter.to_ascii_uppercase())).unwrap()
    }

    #[test]
    fn altgr_types_the_polish_letters() {
        let cases = [
            ('a', "ą", "Ą"),
            ('c', "ć", "Ć"),
            ('e', "ę", "Ę"),
            ('l', "ł", "Ł"),
            ('n', "ń", "Ń"),
            ('o', "ó", "Ó"),
            ('s', "ś", "Ś"),
            ('x', "ź", "Ź"),
            ('z', "ż", "Ż"),
        ];
        for (key, lower, upper) in cases {
            for (mods, text) in [(CTRL_ALT, lower), (CTRL_ALT_SHIFT, upper)] {
                let event = event(vk_of(key), mods, text, Some(key));
                check(&event, TermMode::default(), text.as_bytes());
            }
        }
    }

    #[test]
    fn altgr_types_symbols_of_other_layouts() {
        let cases = [
            (vk_of('q'), "@"),
            (vk_of('e'), "€"),
            (0x37, "{"),
            (0x38, "["),
            (0x39, "]"),
            (0x30, "}"),
            (0xDB, "\\"),
            (0xDD, "~"),
            (0xE2, "|"),
            (vk::SPACE, "\u{a0}"),
        ];
        for (key, text) in cases {
            check(
                &event(key, CTRL_ALT, text, None),
                TermMode::default(),
                text.as_bytes(),
            );
        }
    }

    #[test]
    fn plain_and_alt_text() {
        let cases: &[(u16, Mods, &str, &[u8])] = &[
            (vk_of('a'), NONE, "a", b"a"),
            (vk_of('a'), SHIFT, "A", b"A"),
            (vk::SPACE, NONE, " ", b" "),
            (vk::SPACE, SHIFT, " ", b" "),
            (0x32, SHIFT, "@", b"@"),
            (vk_of('v'), ALT, "v", b"\x1bv"),
            (vk_of('v'), ALT_SHIFT, "V", b"\x1bV"),
            (vk_of('b'), ALT, "b", b"\x1bb"),
            (0xBE, ALT, ".", b"\x1b."),
            (vk::SPACE, ALT, " ", b"\x1b "),
            (vk_of('a'), ALT, "ą", "\x1bą".as_bytes()),
            // Text that no key produced, or that a dead key completed.
            (0, NONE, "zażółć", "zażółć".as_bytes()),
            (0xE7, NONE, "😀", "😀".as_bytes()),
            (vk_of('e'), NONE, "ê", "ê".as_bytes()),
            (vk_of('x'), NONE, "^x", b"^x"),
        ];
        for &(key, mods, text, expected) in cases {
            check(&event(key, mods, text, None), TermMode::default(), expected);
        }
    }

    #[test]
    fn ctrl_letters_come_from_the_key() {
        for (index, letter) in ('a'..='z').enumerate() {
            let code = u8::try_from(index).unwrap() + 1;
            let upper = letter.to_ascii_uppercase().to_string();
            // Whatever TranslateMessage made of it (control code, nothing, or a
            // letter changed by Caps Lock), the key decides.
            let control = char::from(code).to_string();
            for text in [control.as_str(), "", upper.as_str()] {
                for mods in [CTRL, CTRL_SHIFT] {
                    let event = event(vk_of(letter), mods, text, Some(letter));
                    check(&event, TermMode::default(), &[code]);
                }
            }
            for mods in [CTRL_ALT, CTRL_ALT_SHIFT] {
                let event = event(vk_of(letter), mods, "", Some(letter));
                check(&event, TermMode::default(), &[0x1b, code]);
            }
        }
    }

    #[test]
    fn ctrl_symbols() {
        let cases: &[(u16, Mods, &str, Option<char>, u8)] = &[
            (vk::SPACE, CTRL, " ", Some(' '), 0x00),
            (vk::SPACE, CTRL_SHIFT, " ", Some(' '), 0x00),
            (0x32, CTRL, "", Some('2'), 0x00),
            (0x32, CTRL_SHIFT, "\0", Some('2'), 0x00),
            (0x33, CTRL, "", Some('3'), 0x1b),
            (0x34, CTRL, "", Some('4'), 0x1c),
            (0x35, CTRL, "", Some('5'), 0x1d),
            (0x36, CTRL_SHIFT, "\u{1e}", Some('6'), 0x1e),
            (0x37, CTRL, "", Some('7'), 0x1f),
            (0x38, CTRL, "", Some('8'), 0x7f),
            // French digit row: the unshifted character is not the digit.
            (0x36, CTRL, "", Some('-'), 0x1e),
            (0xC0, CTRL, "", Some('@'), 0x00),
            (0xDB, CTRL, "\u{1b}", Some('['), 0x1b),
            (0xDB, CTRL_SHIFT, "", Some('['), 0x1b),
            (0xDC, CTRL, "\u{1c}", Some('\\'), 0x1c),
            (0xDD, CTRL, "\u{1d}", Some(']'), 0x1d),
            (0xDD, CTRL, "", Some('^'), 0x1e),
            (0xBD, CTRL, "", Some('-'), 0x1f),
            (0xBD, CTRL_SHIFT, "\u{1f}", Some('-'), 0x1f),
            (0xBD, CTRL, "", Some('_'), 0x1f),
            (0xBF, CTRL, "", Some('/'), 0x1f),
            (0xBF, CTRL_SHIFT, "", Some('/'), 0x7f),
            (0xBF, CTRL, "", Some('?'), 0x7f),
            // German Ctrl++ is reported only through the text.
            (0xBB, CTRL, "\u{1d}", Some('+'), 0x1d),
        ];
        for &(key, mods, text, unshifted, code) in cases {
            check(
                &event(key, mods, text, unshifted),
                TermMode::default(),
                &[code],
            );
            let with_alt = Mods { alt: true, ..mods };
            // With printable text Ctrl+Alt is AltGr, which has its own test.
            if !is_printable(text) {
                check(
                    &event(key, with_alt, text, unshifted),
                    TermMode::default(),
                    &[0x1b, code],
                );
            }
        }
    }

    #[test]
    fn ctrl_chords_without_a_code_send_nothing() {
        let cases = [
            (0x30, Some('0')),
            (0x31, Some('1')),
            (0x39, Some('9')),
            (0xBA, Some(';')),
            (0xBC, Some(',')),
            (vk::NUMPAD0, Some('0')),
            (0x5D, None),
        ];
        for (key, unshifted) in cases {
            for mods in [CTRL, CTRL_SHIFT, CTRL_ALT] {
                assert_eq!(encode(&event(key, mods, "", unshifted)), None, "{key:#x}");
            }
        }
    }

    #[test]
    fn enter_variants() {
        let cases: &[(Mods, &[u8])] = &[
            (NONE, b"\r"),
            (SHIFT, b"\x1b\r"),
            (ALT, b"\x1b\r"),
            (ALT_SHIFT, b"\x1b\r"),
            (CTRL, b"\n"),
            (CTRL_SHIFT, b"\n"),
            (CTRL_ALT, b"\x1b\n"),
            (CTRL_ALT_SHIFT, b"\x1b\n"),
        ];
        for &(mods, expected) in cases {
            let text = if mods.ctrl { "\n" } else { "\r" };
            check(
                &event(vk::RETURN, mods, text, None),
                TermMode::default(),
                expected,
            );
        }
    }

    #[test]
    fn tab_escape_and_backspace_variants() {
        type Case = (u16, [&'static [u8]; 8]);
        // In the order of COMBINATIONS.
        let cases: [Case; 3] = [
            (
                vk::TAB,
                [
                    b"\t",
                    b"\x1b[Z",
                    b"\x1b\t",
                    b"\x1b\x1b[Z",
                    b"\t",
                    b"\x1b[Z",
                    b"\x1b\t",
                    b"\x1b\x1b[Z",
                ],
            ),
            (
                vk::ESCAPE,
                [
                    b"\x1b",
                    b"\x1b",
                    b"\x1b\x1b",
                    b"\x1b\x1b",
                    b"\x1b",
                    b"\x1b",
                    b"\x1b\x1b",
                    b"\x1b\x1b",
                ],
            ),
            (
                vk::BACK,
                [
                    b"\x7f",
                    b"\x7f",
                    b"\x1b\x7f",
                    b"\x1b\x7f",
                    b"\x08",
                    b"\x08",
                    b"\x1b\x08",
                    b"\x1b\x08",
                ],
            ),
        ];
        for (key, expected) in cases {
            for ((mods, _), expected) in COMBINATIONS.into_iter().zip(expected) {
                check(&event(key, mods, "", None), TermMode::default(), expected);
            }
        }
    }

    #[test]
    fn cursor_keys_in_both_cursor_modes() {
        let cases = [
            (vk::UP, 'A'),
            (vk::DOWN, 'B'),
            (vk::RIGHT, 'C'),
            (vk::LEFT, 'D'),
            (vk::CLEAR, 'E'),
            (vk::END, 'F'),
            (vk::HOME, 'H'),
        ];
        let application = TermMode::default() | TermMode::APP_CURSOR;
        for (key, last) in cases {
            let plain = event(key, NONE, "", None);
            check(
                &plain,
                TermMode::default(),
                format!("\x1b[{last}").as_bytes(),
            );
            check(&plain, application, format!("\x1bO{last}").as_bytes());
            for (mods, parameter) in &COMBINATIONS[1..] {
                let expected = format!("\x1b[1;{parameter}{last}");
                for mode in [TermMode::default(), application] {
                    check(&event(key, *mods, "", None), mode, expected.as_bytes());
                }
            }
        }
    }

    #[test]
    fn editing_and_function_keys() {
        let ss3 = [(vk::F1, 'P'), (vk::F1 + 1, 'Q'), (vk::F1 + 2, 'R')]
            .into_iter()
            .chain([(vk::F1 + 3, 'S')]);
        for (key, last) in ss3 {
            for (mods, parameter) in COMBINATIONS {
                let expected = if parameter == 1 {
                    format!("\x1bO{last}")
                } else {
                    format!("\x1b[1;{parameter}{last}")
                };
                check(
                    &event(key, mods, "", None),
                    TermMode::default(),
                    expected.as_bytes(),
                );
            }
        }

        let mut tilde = vec![
            (vk::INSERT, 2),
            (vk::DELETE, 3),
            (vk::PRIOR, 5),
            (vk::NEXT, 6),
        ];
        // F5 to F20.
        let numbers = [
            15, 17, 18, 19, 20, 21, 23, 24, 25, 26, 28, 29, 31, 32, 33, 34,
        ];
        tilde.extend((vk::F1 + 4..).zip(numbers));
        for (key, number) in tilde {
            for (mods, parameter) in COMBINATIONS {
                let expected = if parameter == 1 {
                    format!("\x1b[{number}~")
                } else {
                    format!("\x1b[{number};{parameter}~")
                };
                check(
                    &event(key, mods, "", None),
                    TermMode::default() | TermMode::APP_CURSOR,
                    expected.as_bytes(),
                );
            }
        }

        // F21 to F24 have no sequence.
        for key in vk::F1 + 20..vk::F1 + 24 {
            assert_eq!(encode(&event(key, NONE, "", None)), None, "{key:#x}");
        }
    }

    #[test]
    fn keypad_keys_in_both_keypad_modes() {
        let cases = [
            (vk::NUMPAD0, "0", 'p'),
            (vk::NUMPAD0 + 1, "1", 'q'),
            (vk::NUMPAD0 + 2, "2", 'r'),
            (vk::NUMPAD0 + 3, "3", 's'),
            (vk::NUMPAD0 + 4, "4", 't'),
            (vk::NUMPAD0 + 5, "5", 'u'),
            (vk::NUMPAD0 + 6, "6", 'v'),
            (vk::NUMPAD0 + 7, "7", 'w'),
            (vk::NUMPAD0 + 8, "8", 'x'),
            (vk::NUMPAD9, "9", 'y'),
            (vk::MULTIPLY, "*", 'j'),
            (vk::ADD, "+", 'k'),
            (vk::SEPARATOR, ",", 'l'),
            (vk::SUBTRACT, "-", 'm'),
            (vk::DECIMAL, ",", 'n'),
            (vk::DIVIDE, "/", 'o'),
        ];
        let application = TermMode::default() | TermMode::APP_KEYPAD;
        for (key, text, last) in cases {
            let plain = event(key, NONE, text, None);
            check(&plain, TermMode::default(), text.as_bytes());
            check(&plain, application, format!("\x1bO{last}").as_bytes());
            // With Alt held the keypad is used to type Alt codes: no text yet,
            // nothing to send.
            assert_eq!(
                encode_key(&event(key, ALT, "", None), application),
                None,
                "{key:#x}"
            );
        }
    }

    #[test]
    fn keypad_enter() {
        let application = TermMode::default() | TermMode::APP_KEYPAD;
        let keypad = |mods| KeyEvent {
            extended: true,
            ..event(vk::RETURN, mods, "\r", None)
        };
        check(&keypad(NONE), TermMode::default(), b"\r");
        check(&keypad(NONE), application, b"\x1bOM");
        check(&keypad(SHIFT), application, b"\x1b\r");
        check(&keypad(CTRL), application, b"\n");
        // The main Enter key is not affected by keypad mode.
        check(&event(vk::RETURN, NONE, "\r", None), application, b"\r");
    }

    #[test]
    fn dead_key_sends_nothing_until_the_text_arrives() {
        for mods in [NONE, SHIFT, ALT, CTRL_ALT] {
            let dead = KeyEvent {
                dead: true,
                ..event(0xDE, mods, "", Some('\''))
            };
            assert_eq!(encode(&dead), None, "{mods:?}");
        }
        check(
            &event(vk_of('a'), NONE, "á", Some('a')),
            TermMode::default(),
            "á".as_bytes(),
        );
    }

    #[test]
    fn modifier_lock_and_windows_keys_send_nothing() {
        let keys = [
            0x10, 0x11, 0x12, 0x14, 0x5B, 0x5C, 0x90, 0x91, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5,
        ];
        let modes = [
            TermMode::default(),
            TermMode::default() | TermMode::APP_CURSOR | TermMode::APP_KEYPAD,
        ];
        for key in keys {
            for (mods, _) in COMBINATIONS {
                for win in [false, true] {
                    let event = event(key, Mods { win, ..mods }, "", None);
                    for mode in modes {
                        assert_eq!(encode_key(&event, mode), None, "{event:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn scancode_repeat_and_lock_keys_change_nothing_without_a_protocol() {
        let repeated = KeyEvent {
            scancode: 0x1C,
            repeat: true,
            caps_lock: true,
            num_lock: true,
            ..event(vk::RETURN, SHIFT, "\r", None)
        };
        check(&repeated, TermMode::default(), b"\x1b\r");
    }
}
