//! Key events to PTY bytes while a program has turned on the kitty keyboard
//! protocol (<https://sw.kovidgoyal.net/kitty/keyboard-protocol>; section
//! names in comments are its sections).
//!
//! With no flag set none of this is used: [`super::encode_key`] then gives the
//! legacy encoding. The flags are independent:
//!
//! - *disambiguate* or *report all keys* change what a press sends;
//! - *event types* adds repeats and releases, to the keys that are sent as
//!   escape codes;
//! - *alternate keys* and *associated text* add fields to those escape codes.

use std::fmt::Write;

use alacritty_terminal::term::TermMode;

use super::key::{KeyEvent, legacy, vk};
use super::{Encoded, Mods};

/// The flags in force.
#[derive(Debug, Clone, Copy)]
struct Flags {
    disambiguate: bool,
    events: bool,
    alternates: bool,
    all: bool,
    /// Associated text; defined only together with `all`.
    text: bool,
}

impl Flags {
    fn of(mode: TermMode) -> Self {
        let all = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
        Self {
            disambiguate: mode.contains(TermMode::DISAMBIGUATE_ESC_CODES),
            events: mode.contains(TermMode::REPORT_EVENT_TYPES),
            alternates: mode.contains(TermMode::REPORT_ALTERNATE_KEYS),
            all,
            text: all && mode.contains(TermMode::REPORT_ASSOCIATED_TEXT),
        }
    }

    /// Whether presses are sent as escape codes where the protocol says so.
    fn escapes(self) -> bool {
        self.disambiguate || self.all
    }
}

/// The event type sub-field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Press = 1,
    Repeat = 2,
    Release = 3,
}

/// What a key is, apart from the modifiers held with it.
struct Parts {
    /// `ctrl` and `alt` are cleared if the layout spent them on the text.
    mods: Mods,
    altgr: bool,
}

fn parts(event: &KeyEvent, mods: Mods) -> Parts {
    // Windows delivers AltGr as Ctrl+Alt. If the layout turned the chord into
    // a character, both are spent ("Text as code points").
    let altgr = event.mods.ctrl && event.mods.alt && is_printable(&event.text);
    let mut mods = mods;
    if altgr {
        mods.ctrl = false;
        mods.alt = false;
    }
    Parts { mods, altgr }
}

/// The text the key types, if it types any: not with Ctrl, Alt or the Windows
/// key, which make it a chord.
fn typed(event: &KeyEvent) -> Option<&str> {
    let mods = parts(event, event.mods).mods;
    (!mods.ctrl && !mods.alt && !mods.win && is_printable(&event.text))
        .then_some(event.text.as_str())
}

/// Non-empty and free of control characters.
fn is_printable(text: &str) -> bool {
    !text.is_empty() && !text.chars().any(char::is_control)
}

/// Keys that hold or lock a modifier. They are reported only with *report all
/// keys*.
pub fn is_modifier_key(key: u16) -> bool {
    matches!(
        key,
        vk::SHIFT
            | vk::CONTROL
            | vk::MENU
            | vk::CAPITAL
            | vk::LWIN
            | vk::RWIN
            | vk::NUMLOCK
            | vk::SCROLL
            | vk::LSHIFT..=vk::RMENU
    )
}

/// Enter, Tab and Backspace, which "Disambiguate escape codes" and "Report
/// event types" treat apart, so that a shell stays usable after a program that
/// did not restore the mode.
fn is_shell_key(key: u16) -> bool {
    matches!(key, vk::RETURN | vk::TAB | vk::BACK)
}

/// A press or an auto-repeat.
pub(super) fn press(event: &KeyEvent, mode: TermMode) -> Encoded {
    let flags = Flags::of(mode);
    if event.dead && event.text.is_empty() {
        return None;
    }
    let kind = if event.repeat && flags.events {
        Kind::Repeat
    } else {
        Kind::Press
    };
    if is_modifier_key(event.vk) {
        return if flags.all {
            sequence(event, event, kind, flags)
        } else {
            None
        };
    }
    let mods = parts(event, event.mods).mods;
    let unmodified = !(mods.shift || mods.ctrl || mods.alt || mods.win);
    if !flags.escapes() {
        // Only "event types" or "alternate keys": presses stay as they are.
        let as_before =
            kind == Kind::Press || typed(event).is_some() || (unmodified && is_shell_key(event.vk));
        let before = legacy(event, mode);
        return match before {
            Some(_) if !as_before => sequence(event, event, kind, flags),
            before => before,
        };
    }
    if !flags.all {
        if let Some(text) = typed(event) {
            return Some(text.as_bytes().to_vec());
        }
        // The keypad's Enter is a key of its own.
        if unmodified && !(event.vk == vk::RETURN && event.extended) {
            match event.vk {
                vk::RETURN => return Some(b"\r".to_vec()),
                vk::TAB => return Some(b"\t".to_vec()),
                vk::BACK => return Some(b"\x7f".to_vec()),
                _ => {}
            }
        }
    }
    sequence(event, event, kind, flags)
}

/// The release of a key whose press was sent to the program. `press` is that
/// press as it was encoded; `released` has the modifiers and locks as they are
/// now. `None` unless the program asked for event types and the press was one
/// that has a release.
pub fn encode_release(press: &KeyEvent, released: &KeyEvent, mode: TermMode) -> Encoded {
    let flags = Flags::of(mode);
    if !flags.events || (press.dead && press.text.is_empty()) {
        return None;
    }
    if is_modifier_key(press.vk) {
        return if flags.all {
            sequence(press, released, Kind::Release, flags)
        } else {
            None
        };
    }
    // "Key events that result in text are reported as plain UTF-8 text, so
    // events are not supported for them", and Enter, Tab and Backspace have no
    // release, unless all keys are reported.
    if !flags.all && (typed(press).is_some() || is_shell_key(press.vk)) {
        return None;
    }
    if !flags.escapes() {
        legacy(press, mode)?;
    }
    sequence(press, released, Kind::Release, flags)
}

/// Text that no key press brought: an input method, an Alt code, an injected
/// character. With *associated text* it is an event of the key 0.
pub fn encode_text(text: &str, mode: TermMode) -> Vec<u8> {
    if Flags::of(mode).text && is_printable(text) {
        format!("\x1b[0;;{}u", code_points(text)).into_bytes()
    } else {
        text.as_bytes().to_vec()
    }
}

fn code_points(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if !out.is_empty() {
            out.push(':');
        }
        // Writing to a `String` cannot fail.
        let _ = write!(out, "{}", u32::from(c));
    }
    out
}

/// The escape code of a key. `key` says which key it is, `now` which modifiers
/// and locks are held; they differ for a release only.
fn sequence(key: &KeyEvent, now: &KeyEvent, kind: Kind, flags: Flags) -> Encoded {
    let spent = parts(key, now.mods);
    let mods = spent.mods;
    // "Modifiers": the value is 1 plus the bits.
    let modifiers = 1
        + u16::from(mods.shift)
        + 2 * u16::from(mods.alt)
        + 4 * u16::from(mods.ctrl)
        + 8 * u16::from(mods.win)
        + 64 * u16::from(now.caps_lock)
        + 128 * u16::from(now.num_lock);
    let text = typed(key).filter(|_| flags.text && kind != Kind::Release);

    if let Some((number, end)) = functional(key, flags.escapes()) {
        let text = text.map(code_points);
        return Some(format_key(
            &number.to_string(),
            end,
            modifiers,
            kind,
            text.as_deref(),
        ));
    }

    let mut chars = key.text.chars();
    let single = chars.next().filter(|_| chars.next().is_none());
    // A dead key that did not combine gives two characters at once, which no
    // key code stands for.
    let several = typed(key).is_some_and(|text| text.chars().count() > 1);
    if several {
        return match text {
            Some(text) => Some(format_key("0", b'u', 1, kind, Some(&code_points(text)))),
            None => (kind != Kind::Release).then(|| key.text.as_bytes().to_vec()),
        };
    }
    // Where the text is not reported, a character that the key code cannot
    // tell is given as the key code: one of AltGr, or a letter that a dead key
    // made of the key's.
    let composed = |c: char| {
        !c.is_ascii()
            && typed(key).is_some()
            && key.unshifted.is_some_and(|k| k.is_ascii_alphabetic())
    };
    let own = single.filter(|&c| !c.is_control() && !flags.text && (spent.altgr || composed(c)));
    // "Key codes": always the form without Shift, the lower case of a letter.
    let code = own
        .or(key.unshifted)
        .or_else(|| single.filter(|c| !c.is_control()))
        .map(|c| c.to_lowercase().next().unwrap_or(c))?;

    let mut number = u32::from(code).to_string();
    if flags.alternates {
        // "Key codes": the shifted key only with Shift, the base layout key is
        // the key in that place on a US keyboard.
        let shifted = mods
            .shift
            .then(|| {
                // For a character that is the key code, the layout's Shift of
                // the key says nothing.
                own.or(key.shifted)
                    .or_else(|| Some(code.to_ascii_uppercase()))
                    .filter(|&c| c != code)
            })
            .flatten();
        let base = base_layout(key).filter(|&c| c != code);
        if shifted.is_some() || base.is_some() {
            number.push(':');
            if let Some(shifted) = shifted {
                let _ = write!(number, "{}", u32::from(shifted));
            }
            if let Some(base) = base {
                let _ = write!(number, ":{}", u32::from(base));
            }
        }
    }
    let text = text.map(code_points);
    Some(format_key(&number, b'u', modifiers, kind, text.as_deref()))
}

/// `CSI number ; modifiers:event ; text end`, without the fields that have
/// their default value. A key whose code is a letter has the number 1, which
/// is left out when nothing follows it.
fn format_key(number: &str, end: u8, modifiers: u16, kind: Kind, text: Option<&str>) -> Vec<u8> {
    let mut out = String::from("\x1b[");
    let field = modifiers != 1 || kind != Kind::Press;
    let bare_letter = end.is_ascii_uppercase() && !field;
    if !bare_letter {
        out.push_str(number);
    }
    if field || text.is_some() {
        out.push(';');
        if field {
            let _ = write!(out, "{modifiers}");
            if kind != Kind::Press {
                let _ = write!(out, ":{}", kind as u8);
            }
        }
    }
    if let Some(text) = text {
        out.push(';');
        out.push_str(text);
    }
    out.push(char::from(end));
    out.into_bytes()
}

/// The number and final byte of a key that is not a character, "Functional key
/// definitions". The keypad's keys have their own only where `keypad` says so;
/// otherwise they are those of the main keys.
fn functional(event: &KeyEvent, keypad: bool) -> Option<(u32, u8)> {
    let key = event.vk;
    if keypad && let Some(found) = keypad_key(event) {
        return Some(found);
    }
    // F13 and later follow each other.
    if (vk::F13..=vk::F24).contains(&key) {
        return Some((57376 + u32::from(key - vk::F13), b'u'));
    }
    // Left and right, told apart by the scan code of Shift and by the extended
    // flag of the others.
    let side = |right: bool, codes: (u32, u32)| Some((if right { codes.1 } else { codes.0 }, b'u'));
    match key {
        vk::SHIFT => return side(event.scancode == 0x36, (57441, 57447)),
        vk::CONTROL => return side(event.extended, (57442, 57448)),
        vk::MENU => return side(event.extended, (57443, 57449)),
        _ => {}
    }
    Some(match key {
        vk::ESCAPE => (27, b'u'),
        vk::RETURN => (13, b'u'),
        vk::TAB => (9, b'u'),
        vk::BACK => (127, b'u'),
        vk::INSERT => (2, b'~'),
        vk::DELETE => (3, b'~'),
        vk::LEFT => (1, b'D'),
        vk::RIGHT => (1, b'C'),
        vk::UP => (1, b'A'),
        vk::DOWN => (1, b'B'),
        vk::PRIOR => (5, b'~'),
        vk::NEXT => (6, b'~'),
        vk::HOME => (1, b'H'),
        vk::END => (1, b'F'),
        vk::CLEAR => (1, b'E'),
        vk::F1 => (1, b'P'),
        vk::F2 => (1, b'Q'),
        // `CSI R` is the report of the cursor position.
        vk::F3 => (13, b'~'),
        vk::F4 => (1, b'S'),
        vk::F5 => (15, b'~'),
        vk::F6 => (17, b'~'),
        vk::F7 => (18, b'~'),
        vk::F8 => (19, b'~'),
        vk::F9 => (20, b'~'),
        vk::F10 => (21, b'~'),
        vk::F11 => (23, b'~'),
        vk::F12 => (24, b'~'),
        vk::CAPITAL => (57358, b'u'),
        vk::SCROLL => (57359, b'u'),
        vk::NUMLOCK => (57360, b'u'),
        vk::SNAPSHOT => (57361, b'u'),
        vk::PAUSE => (57362, b'u'),
        vk::APPS => (57363, b'u'),
        vk::LSHIFT => (57441, b'u'),
        vk::LCONTROL => (57442, b'u'),
        vk::LMENU => (57443, b'u'),
        vk::LWIN => (57444, b'u'),
        vk::RSHIFT => (57447, b'u'),
        vk::RCONTROL => (57448, b'u'),
        vk::RMENU => (57449, b'u'),
        vk::RWIN => (57450, b'u'),
        _ => return None,
    })
}

/// The keys of the numeric keypad. With Num Lock off they arrive as the
/// navigation keys without the extended flag that the separate keys have.
fn keypad_key(event: &KeyEvent) -> Option<(u32, u8)> {
    let number = match (event.vk, event.extended) {
        (key @ vk::NUMPAD0..=vk::NUMPAD9, _) => 57399 + u32::from(key - vk::NUMPAD0),
        (vk::DECIMAL, _) => 57409,
        (vk::DIVIDE, _) => 57410,
        (vk::MULTIPLY, _) => 57411,
        (vk::SUBTRACT, _) => 57412,
        (vk::ADD, _) => 57413,
        (vk::RETURN, true) => 57414,
        (vk::SEPARATOR, _) => 57416,
        (vk::LEFT, false) => 57417,
        (vk::RIGHT, false) => 57418,
        (vk::UP, false) => 57419,
        (vk::DOWN, false) => 57420,
        (vk::PRIOR, false) => 57421,
        (vk::NEXT, false) => 57422,
        (vk::HOME, false) => 57423,
        (vk::END, false) => 57424,
        (vk::INSERT, false) => 57425,
        (vk::DELETE, false) => 57426,
        (vk::CLEAR, false) => return Some((57427, b'~')),
        _ => return None,
    };
    Some((number, b'u'))
}

/// The character in the place of this key on a US keyboard, from its scan code.
fn base_layout(event: &KeyEvent) -> Option<char> {
    /// Rows of the main block and the scan code of the first key of each.
    const ROWS: [(u16, &str); 4] = [
        (0x02, "1234567890-="),
        (0x10, "qwertyuiop[]"),
        (0x1E, "asdfghjkl;'`"),
        (0x2B, "\\zxcvbnm,./"),
    ];
    if event.extended {
        return None;
    }
    if event.scancode == 0x39 {
        return Some(' ');
    }
    ROWS.iter().find_map(|&(first, keys)| {
        let place = event.scancode.checked_sub(first)?;
        keys.chars().nth(usize::from(place))
    })
}
