//! Shortcuts: how they are written, which are refused, and which command a key
//! press means.
//!
//! A shortcut names a **virtual-key code**, not a character. Letters, digits,
//! function, editing and numpad keys have the same codes on every layout. A
//! punctuation key is written as the character it types on the **US layout**
//! and means the key with that code: `;` is `VK_OEM_1`, `=` is `VK_OEM_PLUS`
//! (also `Plus`), `,` `VK_OEM_COMMA`, `-` `VK_OEM_MINUS` (also `Minus`), `.`
//! `VK_OEM_PERIOD`, `/` `VK_OEM_2`, `` ` `` `VK_OEM_3`, `[` `VK_OEM_4`, `\`
//! `VK_OEM_5`, `]` `VK_OEM_6`, `'` `VK_OEM_7`, and `Oem102` the extra key of
//! ISO keyboards. Windows keeps `=`/`+`, `,`, `-` and `.` on those codes on
//! every layout; where the others are depends on the layout.

use std::collections::HashMap;
use std::fmt;

use crate::command::{self, Command};
/// The modifiers of a key press, the same as the input encoders take.
pub use crate::input::Mods;

/// The Windows virtual-key codes used here. Defined in this crate because it
/// does not depend on the `windows` crate.
mod vk {
    pub const BACK: u16 = 0x08;
    pub const TAB: u16 = 0x09;
    pub const RETURN: u16 = 0x0D;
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
    pub const DIGIT_0: u16 = 0x30;
    pub const DIGIT_2: u16 = 0x32;
    pub const DIGIT_8: u16 = 0x38;
    pub const DIGIT_9: u16 = 0x39;
    pub const A: u16 = 0x41;
    pub const Z: u16 = 0x5A;
    pub const LWIN: u16 = 0x5B;
    pub const RWIN: u16 = 0x5C;
    pub const NUMPAD0: u16 = 0x60;
    pub const NUMPAD9: u16 = 0x69;
    pub const MULTIPLY: u16 = 0x6A;
    pub const ADD: u16 = 0x6B;
    pub const SEPARATOR: u16 = 0x6C;
    pub const SUBTRACT: u16 = 0x6D;
    pub const DECIMAL: u16 = 0x6E;
    pub const DIVIDE: u16 = 0x6F;
    pub const F1: u16 = 0x70;
    pub const F4: u16 = 0x73;
    pub const F24: u16 = 0x87;
    pub const OEM_1: u16 = 0xBA;
    pub const OEM_PLUS: u16 = 0xBB;
    pub const OEM_COMMA: u16 = 0xBC;
    pub const OEM_MINUS: u16 = 0xBD;
    pub const OEM_PERIOD: u16 = 0xBE;
    pub const OEM_2: u16 = 0xBF;
    pub const OEM_3: u16 = 0xC0;
    pub const ABNT_C2: u16 = 0xC2;
    pub const OEM_4: u16 = 0xDB;
    pub const OEM_5: u16 = 0xDC;
    pub const OEM_6: u16 = 0xDD;
    pub const OEM_7: u16 = 0xDE;
    pub const OEM_8: u16 = 0xDF;
    pub const OEM_102: u16 = 0xE2;
}

/// The keys that are not a letter, a digit or F1 to F24. The first name of a
/// code is the canonical one.
const NAMED: &[(u16, &str)] = &[
    (vk::BACK, "Backspace"),
    (vk::TAB, "Tab"),
    (vk::RETURN, "Enter"),
    (vk::RETURN, "Return"),
    (vk::ESCAPE, "Esc"),
    (vk::ESCAPE, "Escape"),
    (vk::SPACE, "Space"),
    (vk::PRIOR, "PageUp"),
    (vk::NEXT, "PageDown"),
    (vk::END, "End"),
    (vk::HOME, "Home"),
    (vk::LEFT, "Left"),
    (vk::UP, "Up"),
    (vk::RIGHT, "Right"),
    (vk::DOWN, "Down"),
    (vk::INSERT, "Insert"),
    (vk::DELETE, "Delete"),
    (vk::NUMPAD0, "Numpad0"),
    (0x61, "Numpad1"),
    (0x62, "Numpad2"),
    (0x63, "Numpad3"),
    (0x64, "Numpad4"),
    (0x65, "Numpad5"),
    (0x66, "Numpad6"),
    (0x67, "Numpad7"),
    (0x68, "Numpad8"),
    (vk::NUMPAD9, "Numpad9"),
    (vk::MULTIPLY, "NumpadMultiply"),
    (vk::ADD, "NumpadAdd"),
    (vk::SEPARATOR, "NumpadSeparator"),
    (vk::SUBTRACT, "NumpadSubtract"),
    (vk::DECIMAL, "NumpadDecimal"),
    (vk::DIVIDE, "NumpadDivide"),
    (vk::OEM_1, ";"),
    (vk::OEM_PLUS, "="),
    (vk::OEM_PLUS, "Plus"),
    (vk::OEM_COMMA, ","),
    (vk::OEM_MINUS, "-"),
    (vk::OEM_MINUS, "Minus"),
    (vk::OEM_PERIOD, "."),
    (vk::OEM_2, "/"),
    (vk::OEM_3, "`"),
    (vk::OEM_4, "["),
    (vk::OEM_5, "\\"),
    (vk::OEM_6, "]"),
    (vk::OEM_7, "'"),
    (vk::OEM_102, "Oem102"),
];

/// The code of a key name, in any case.
fn key_code(name: &str) -> Option<u16> {
    if let &[byte] = name.as_bytes()
        && byte.is_ascii_alphanumeric()
    {
        return Some(u16::from(byte.to_ascii_uppercase()));
    }
    if let Some(number) = name.strip_prefix(['F', 'f'])
        && !number.starts_with('0')
        && number.bytes().all(|b| b.is_ascii_digit())
        && let Ok(number @ 1..=24) = number.parse::<u16>()
    {
        return Some(vk::F1 + number - 1);
    }
    NAMED
        .iter()
        .find(|(_, known)| known.eq_ignore_ascii_case(name))
        .map(|&(code, _)| code)
}

/// A shortcut: a virtual-key code and the modifiers held with it, exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    /// Windows virtual-key code.
    pub vk: u16,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Chord {
    /// Reads a shortcut such as `Ctrl+Shift+T` or `Alt+1`: any of `Ctrl`, `Alt`
    /// and `Shift` in any order, then one key, joined by `+`, in any case. The
    /// key names are in the module documentation.
    pub fn parse(text: &str) -> Result<Self, ChordError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(ChordError::Empty);
        }
        let (modifiers, key) = match text.rsplit_once('+') {
            Some((modifiers, key)) => (Some(modifiers), key.trim()),
            None => (None, text),
        };
        let mut chord = Self {
            vk: 0,
            shift: false,
            ctrl: false,
            alt: false,
        };
        // "Ctrl++" means the `+` key, which is written `=` or `Plus`.
        if key.is_empty() && modifiers.is_some_and(|m| m.is_empty() || m.trim_end().ends_with('+'))
        {
            return Err(ChordError::UnknownKey("+".to_owned()));
        }
        for name in modifiers.into_iter().flat_map(|m| m.split('+')) {
            let name = name.trim();
            let held = chord
                .modifier(name)
                .ok_or_else(|| ChordError::UnknownModifier(name.to_owned()))?;
            if std::mem::replace(held, true) {
                return Err(ChordError::RepeatedModifier(name.to_owned()));
            }
        }
        if key.is_empty() || chord.modifier(key).is_some() {
            return Err(ChordError::MissingKey);
        }
        chord.vk = key_code(key).ok_or_else(|| ChordError::UnknownKey(key.to_owned()))?;
        Ok(chord)
    }

    /// The flag of a modifier name.
    fn modifier(&mut self, name: &str) -> Option<&mut bool> {
        if name.eq_ignore_ascii_case("ctrl") {
            Some(&mut self.ctrl)
        } else if name.eq_ignore_ascii_case("alt") {
            Some(&mut self.alt)
        } else if name.eq_ignore_ascii_case("shift") {
            Some(&mut self.shift)
        } else {
            None
        }
    }
}

/// The canonical form, which [`Chord::parse`] reads back: `Ctrl`, `Alt`,
/// `Shift`, then the key. A code without a name, which `parse` never returns,
/// is written `Key(0x..)` and cannot be read back.
impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
        ] {
            if held {
                f.write_str(name)?;
            }
        }
        match self.vk {
            code @ (vk::DIGIT_0..=vk::DIGIT_9 | vk::A..=vk::Z) => {
                // Both ranges are ASCII.
                write!(f, "{}", char::from(code.to_le_bytes()[0]))
            }
            code @ vk::F1..=vk::F24 => write!(f, "F{}", code - vk::F1 + 1),
            code => match NAMED.iter().find(|&&(known, _)| known == code) {
                Some((_, name)) => f.write_str(name),
                None => write!(f, "Key({code:#04x})"),
            },
        }
    }
}

/// Why a text is not a shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChordError {
    Empty,
    /// No key has this name.
    UnknownKey(String),
    /// Not `Ctrl`, `Alt` or `Shift`.
    UnknownModifier(String),
    /// The same modifier twice.
    RepeatedModifier(String),
    /// Modifiers only.
    MissingKey,
}

impl fmt::Display for ChordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("empty shortcut"),
            Self::UnknownKey(key) => write!(f, "unknown key '{key}'"),
            Self::UnknownModifier(name) => write!(f, "unknown modifier '{name}'"),
            Self::RepeatedModifier(name) => write!(f, "'{name}' given twice"),
            Self::MissingKey => f.write_str("a shortcut needs a key besides its modifiers"),
        }
    }
}

impl std::error::Error for ChordError {}

/// Why a chord may not be bound at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Ctrl+Alt with a printable key is how AltGr arrives.
    AltGr,
    /// A printable key without Ctrl or Alt is typing; so are Enter, Tab,
    /// Backspace and Esc.
    Printable,
    /// The system takes it: Alt+F4, Alt+Space, Alt+Tab, Alt+Esc (each also with
    /// Shift), Ctrl+Esc, Ctrl+Shift+Esc, Ctrl+Alt+Delete, Alt with a numpad
    /// digit (Alt codes) and everything with the Windows key.
    System,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AltGr => "Ctrl+Alt with a printable key is AltGr",
            Self::Printable => "a typing key needs Ctrl or Alt",
            Self::System => "the system uses this shortcut",
        })
    }
}

impl std::error::Error for Refusal {}

/// Whether a key types a character, so that AltGr may turn it into another.
fn is_printable(code: u16) -> bool {
    matches!(
        code,
        vk::SPACE
            | vk::DIGIT_0..=vk::DIGIT_9
            | vk::A..=vk::Z
            | vk::NUMPAD0..=vk::DIVIDE
            | vk::OEM_1..=vk::ABNT_C2
            | vk::OEM_4..=vk::OEM_8
            | vk::OEM_102
    )
}

/// Whether a chord may be bound. `Ok(Some(..))` allows it with a warning:
///
/// - Ctrl+Alt with a key that is not printable, because AltGr with that key is
///   the same press.
/// - A navigation or editing key alone (arrows, Home, End, Page Up, Page Down,
///   Insert, Delete), which programs then lose. F1 to F24 alone have none.
/// - Alt+letter, with Shift or not, which programs receive as ESC and the
///   letter.
/// - Ctrl+letter and the other Ctrl chords that send a control code, and
///   Ctrl+- with Shift or not.
///
/// Alt+digit has no warning here, as the quick jump has Alt+1 to Alt+9;
/// [`load`](crate::settings::load) warns when the settings give one to a
/// command that does not have it by default.
pub fn check(chord: Chord) -> Result<Option<&'static str>, Refusal> {
    let Chord {
        vk: code,
        shift,
        ctrl,
        alt,
    } = chord;
    let system = match code {
        vk::LWIN | vk::RWIN => true,
        vk::TAB => alt,
        vk::ESCAPE => alt || ctrl,
        vk::DELETE => ctrl && alt,
        vk::F4 | vk::SPACE | vk::NUMPAD0..=vk::NUMPAD9 => alt && !ctrl,
        _ => false,
    };
    if system {
        return Err(Refusal::System);
    }
    if ctrl && alt && is_printable(code) {
        return Err(Refusal::AltGr);
    }
    let typed = is_printable(code) || matches!(code, vk::BACK | vk::TAB | vk::RETURN | vk::ESCAPE);
    if !ctrl && !alt && typed {
        return Err(Refusal::Printable);
    }
    let navigation = matches!(code, vk::PRIOR..=vk::DOWN | vk::INSERT | vk::DELETE);
    // With Shift these send what they send without it, so taking them costs a
    // program nothing.
    let control_code = !shift
        && matches!(
            code,
            vk::SPACE
                | vk::DIGIT_2..=vk::DIGIT_8
                | vk::OEM_2
                | vk::OEM_4..=vk::OEM_6
        );
    Ok(match (ctrl, alt) {
        (true, true) => Some("AltGr plus this key will trigger it too"),
        (false, false) if navigation && !shift => {
            Some("programs use this key and will no longer receive it")
        }
        (false, true) if matches!(code, vk::A..=vk::Z) => {
            Some("programs receive Alt+letter as ESC and the letter")
        }
        (true, false) => match code {
            vk::OEM_MINUS => Some("shells use Ctrl+- and Ctrl+Shift+- for undo"),
            vk::A..=vk::Z if !shift => Some("programs receive Ctrl+letter as a control code"),
            _ if control_code => Some("programs receive this shortcut as a control code"),
            _ => None,
        },
        _ => None,
    })
}

/// Whether `chord` is one of the default shortcuts of `command`.
fn is_default(command: Command, chord: Chord) -> bool {
    default_chords(command).any(|default| default == chord)
}

fn default_chords(command: Command) -> impl Iterator<Item = Chord> {
    let defaults = command::info(command).map_or(&[][..], |info| info.defaults);
    // The tests pin that every default parses.
    defaults.iter().filter_map(|text| Chord::parse(text).ok())
}

/// [`check`] for a chord the settings give to `command`, with the warning that
/// depends on which command that is.
pub(crate) fn check_for(command: Command, chord: Chord) -> Result<Option<&'static str>, Refusal> {
    let warning = check(chord)?;
    let alt_digit = chord.alt && !chord.ctrl && matches!(chord.vk, vk::DIGIT_0..=vk::DIGIT_9);
    Ok(warning.or_else(|| {
        (alt_digit && !is_default(command, chord))
            .then_some("programs receive Alt+digit as ESC and the digit")
    }))
}

/// Two commands given one chord: only `winner` has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conflict {
    pub chord: Chord,
    pub winner: Command,
    pub loser: Command,
    /// The loser lost one of its own default shortcuts, whether the settings
    /// repeat it or not.
    pub loser_is_default: bool,
}

/// The shortcuts in force: the defaults of the command table with the user's
/// changes on top.
#[derive(Debug, Clone)]
pub struct Bindings {
    by_chord: HashMap<Chord, Command>,
    by_command: HashMap<Command, Vec<Chord>>,
    conflicts: Vec<Conflict>,
}

impl Bindings {
    /// `overrides` holds the commands the settings name, each with all its
    /// shortcuts; an empty list unbinds the command. A chord that [`check`]
    /// refuses is left out, so AltGr can never match.
    ///
    /// **Who gets a chord that two commands ask for.** A chord an entry changed,
    /// which is one that is not among that command's own defaults, wins over a
    /// default, whether an entry repeats that default or not. So a file that
    /// lists every default still lets one edited line take a chord. Between two
    /// changed chords the command that comes first in the command table wins;
    /// commands without a row there come after it, in the order of
    /// `overrides`. Defaults never collide with each other.
    ///
    /// **What a command has then.** With an entry, the chords of its list that
    /// it got, in the order of the list, and no others: losing one chord costs
    /// that one only. If it got none of a list that is not empty, it is back on
    /// those of its defaults that no other command has. Without an entry, its
    /// defaults that no entry took.
    pub fn new(overrides: &[(Command, Vec<Chord>)]) -> Self {
        let mut user: HashMap<Command, Vec<Chord>> = HashMap::new();
        for (command, chords) in overrides {
            user.entry(*command).or_default().extend(chords);
        }
        let mut bindings = Self {
            by_chord: HashMap::new(),
            by_command: HashMap::new(),
            conflicts: Vec::new(),
        };
        let table = command::table();
        let free: Vec<Command> = overrides
            .iter()
            .map(|(command, _)| *command)
            .filter(|&command| command::info(command).is_none())
            .collect();
        let commands = || {
            let rows = table.iter().map(|&(command, _)| command);
            rows.chain(free.iter().copied())
        };
        // What the user changed comes first.
        for command in commands() {
            for &chord in user.get(&command).into_iter().flatten() {
                if !is_default(command, chord) {
                    bindings.claim(command, chord, false);
                }
            }
        }
        // Then the defaults: those the entries repeat and those of the
        // commands without an entry. Only the table has defaults.
        for &(command, _) in table {
            match user.get(&command) {
                Some(listed) => {
                    for &chord in listed {
                        if is_default(command, chord) {
                            bindings.claim(command, chord, true);
                        }
                    }
                }
                None => {
                    for chord in default_chords(command) {
                        bindings.claim(command, chord, true);
                    }
                }
            }
        }
        for command in commands() {
            match user.get(&command) {
                Some(listed) => {
                    bindings.settle(command, listed.iter().copied());
                    if !listed.is_empty() && bindings.chords(command).is_empty() {
                        for chord in default_chords(command) {
                            bindings.by_chord.entry(chord).or_insert(command);
                        }
                        bindings.settle(command, default_chords(command));
                    }
                }
                None => bindings.settle(command, default_chords(command)),
            }
        }
        bindings
    }

    /// Gives `chord` to `command` if nobody has it.
    fn claim(&mut self, command: Command, chord: Chord, default: bool) {
        if check(chord).is_err() {
            return;
        }
        let winner = *self.by_chord.entry(chord).or_insert(command);
        if winner != command {
            self.conflicts.push(Conflict {
                chord,
                winner,
                loser: command,
                loser_is_default: default,
            });
        }
    }

    /// Lists for `command` those of `wanted` that it got, in that order.
    fn settle(&mut self, command: Command, wanted: impl Iterator<Item = Chord>) {
        for chord in wanted {
            if self.by_chord.get(&chord) != Some(&command) {
                continue;
            }
            let chords = self.by_command.entry(command).or_default();
            if !chords.contains(&chord) {
                chords.push(chord);
            }
        }
    }

    /// The command of a key press. `None` for an unbound one, and always with
    /// the Windows key.
    pub fn command(&self, vk: u16, mods: Mods) -> Option<Command> {
        if mods.win {
            return None;
        }
        let chord = Chord {
            vk,
            shift: mods.shift,
            ctrl: mods.ctrl,
            alt: mods.alt,
        };
        self.by_chord.get(&chord).copied()
    }

    /// The shortcuts of a command, the one menus show first.
    pub fn chords(&self, c: Command) -> &[Chord] {
        self.by_command.get(&c).map_or(&[], Vec::as_slice)
    }

    /// The chords that two commands asked for, and which of them got each.
    pub fn conflicts(&self) -> &[Conflict] {
        &self.conflicts
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::model::{Side, Tint};

    fn chord(text: &str) -> Chord {
        match Chord::parse(text) {
            Ok(chord) => chord,
            Err(error) => panic!("{text:?}: {error}"),
        }
    }

    fn mods(shift: bool, ctrl: bool, alt: bool) -> Mods {
        Mods {
            shift,
            ctrl,
            alt,
            win: false,
        }
    }

    fn press(bindings: &Bindings, text: &str) -> Option<Command> {
        let c = chord(text);
        bindings.command(c.vk, mods(c.shift, c.ctrl, c.alt))
    }

    /// Every code that has a name, and its canonical name.
    fn named_keys() -> Vec<(u16, String)> {
        let plain = |vk| Chord {
            vk,
            shift: false,
            ctrl: false,
            alt: false,
        };
        (0..=0xFF)
            .map(|vk| (vk, plain(vk).to_string()))
            .filter(|(_, name)| !name.starts_with("Key("))
            .collect()
    }

    #[test]
    fn every_key_round_trips_with_every_modifier() {
        let keys = named_keys();
        // 26 letters, 10 digits, 24 function keys, 15 editing and control
        // keys, 16 of the numpad, 12 of punctuation.
        assert_eq!(keys.len(), 26 + 10 + 24 + 15 + 16 + 12);
        for (vk, _) in keys {
            for bits in 0..8 {
                let chord = Chord {
                    vk,
                    shift: bits & 1 != 0,
                    ctrl: bits & 2 != 0,
                    alt: bits & 4 != 0,
                };
                let text = chord.to_string();
                assert_eq!(Chord::parse(&text), Ok(chord), "{text}");
                assert_eq!(Chord::parse(&text.to_ascii_lowercase()), Ok(chord));
                assert_eq!(Chord::parse(&text.to_ascii_uppercase()), Ok(chord));
            }
        }
    }

    #[test]
    fn names_are_read_as_the_codes_of_windows() {
        for (text, vk) in [
            ("A", 0x41),
            ("z", 0x5A),
            ("0", 0x30),
            ("9", 0x39),
            ("F1", 0x70),
            ("f12", 0x7B),
            ("F24", 0x87),
            ("Left", 0x25),
            ("PageUp", 0x21),
            ("Insert", 0x2D),
            ("Esc", 0x1B),
            ("Escape", 0x1B),
            ("Enter", 0x0D),
            ("Return", 0x0D),
            ("Numpad5", 0x65),
            ("NumpadAdd", 0x6B),
            ("=", 0xBB),
            ("Plus", 0xBB),
            ("Minus", 0xBD),
            ("`", 0xC0),
            ("\\", 0xDC),
            ("Oem102", 0xE2),
        ] {
            assert_eq!(chord(text).vk, vk, "{text}");
        }
    }

    #[test]
    fn the_canonical_form_has_one_order_of_modifiers() {
        for text in [
            "Shift+Alt+Ctrl+f5",
            "alt+CTRL+shift+F5",
            " Ctrl + Alt + Shift + F5 ",
        ] {
            assert_eq!(chord(text).to_string(), "Ctrl+Alt+Shift+F5", "{text:?}");
        }
        assert_eq!(chord("shift+ctrl+t").to_string(), "Ctrl+Shift+T");
        let unnamed = Chord {
            vk: 0x07,
            shift: false,
            ctrl: true,
            alt: false,
        };
        assert_eq!(unnamed.to_string(), "Ctrl+Key(0x07)");
        assert!(Chord::parse(&unnamed.to_string()).is_err());
    }

    #[test]
    fn what_is_no_shortcut_says_why() {
        use ChordError::{Empty, MissingKey, RepeatedModifier, UnknownKey, UnknownModifier};
        let unknown = |key: &str| UnknownKey(key.to_owned());
        let modifier = |name: &str| UnknownModifier(name.to_owned());
        for (text, expected) in [
            ("", Empty),
            ("   ", Empty),
            ("+", unknown("+")),
            ("Ctrl", MissingKey),
            ("Ctrl+", MissingKey),
            ("Ctrl+Shift", MissingKey),
            ("Win+E", modifier("Win")),
            ("Control+A", modifier("Control")),
            ("AltGr+A", modifier("AltGr")),
            ("A+Ctrl", modifier("A")),
            ("Ctrl++T", modifier("")),
            ("Ctrl+ctrl+A", RepeatedModifier("ctrl".to_owned())),
            ("Ctrl++", unknown("+")),
            ("Ctrl+F0", unknown("F0")),
            ("Ctrl+F01", unknown("F01")),
            ("Ctrl+F25", unknown("F25")),
            ("Ctrl+F+1", modifier("F")),
            ("Ctrl+F99999999999", unknown("F99999999999")),
            ("Ctrl+Numpad10", unknown("Numpad10")),
            ("Ctrl+ą", unknown("ą")),
            ("Ctrl+TT", unknown("TT")),
        ] {
            assert_eq!(Chord::parse(text), Err(expected), "{text:?}");
        }
    }

    #[test]
    fn some_chords_are_refused_and_some_warned_about() {
        for text in [
            "Ctrl+Alt+A",
            "Ctrl+Alt+Shift+Z",
            "Ctrl+Alt+7",
            "Ctrl+Alt+Space",
            "Ctrl+Alt+;",
            "Ctrl+Alt+Oem102",
            "Ctrl+Alt+NumpadAdd",
        ] {
            assert_eq!(check(chord(text)), Err(Refusal::AltGr), "{text}");
        }
        for text in [
            "A",
            "Shift+A",
            "1",
            "Shift+;",
            "Space",
            "Numpad1",
            "Enter",
            "Shift+Enter",
            "Tab",
            "Shift+Tab",
            "Backspace",
            "Esc",
        ] {
            assert_eq!(check(chord(text)), Err(Refusal::Printable), "{text}");
        }
        for text in [
            "Alt+F4",
            "Alt+Shift+F4",
            "Alt+Space",
            "Alt+Shift+Space",
            "Alt+Tab",
            "Alt+Shift+Tab",
            "Ctrl+Alt+Tab",
            "Alt+Esc",
            "Ctrl+Esc",
            "Ctrl+Shift+Esc",
            "Alt+Numpad0",
            "Alt+Shift+Numpad9",
        ] {
            assert_eq!(check(chord(text)), Err(Refusal::System), "{text}");
        }
        for vk in [vk::LWIN, vk::RWIN] {
            let windows = Chord {
                vk,
                ..chord("Ctrl+A")
            };
            assert_eq!(check(windows), Err(Refusal::System));
        }
        for text in [
            "Ctrl+C",
            "Ctrl+W",
            "Ctrl+2",
            "Ctrl+[",
            "Ctrl+/",
            "Ctrl+Space",
            "Ctrl+-",
            "Ctrl+Shift+-",
            "Alt+A",
            "Alt+Shift+Z",
            "Left",
            "Up",
            "Right",
            "Down",
            "Home",
            "End",
            "PageUp",
            "PageDown",
            "Insert",
            "Delete",
        ] {
            assert!(matches!(check(chord(text)), Ok(Some(_))), "{text}");
        }
        for text in [
            "Ctrl+Alt+Left",
            "Ctrl+Alt+Enter",
            "Ctrl+Alt+F4",
            "Ctrl+Alt+Shift+Home",
            "Ctrl+Alt+Backspace",
        ] {
            assert_eq!(
                check(chord(text)),
                Ok(Some("AltGr plus this key will trigger it too")),
                "{text}"
            );
        }
        for text in ["Ctrl+Alt+Delete", "Ctrl+Alt+Shift+Delete"] {
            assert_eq!(check(chord(text)), Err(Refusal::System), "{text}");
        }
        for text in [
            "Ctrl+Shift+C",
            "Ctrl+1",
            "Ctrl+Shift+2",
            "Alt+1",
            "Alt+Shift+9",
            "Alt+Left",
            "Ctrl+Tab",
            "Ctrl+Enter",
            "F2",
            "Shift+F10",
            "Shift+Delete",
            "Shift+Home",
            "F1",
            "F24",
        ] {
            assert_eq!(check(chord(text)), Ok(None), "{text}");
        }
    }

    #[test]
    fn alt_digit_is_warned_about_where_it_is_no_default() {
        let jump = Command::PaneJump(1);
        assert_eq!(check_for(jump, chord("Alt+1")), Ok(None));
        for (command, text) in [
            (jump, "Alt+2"),
            (Command::TabNew, "Alt+1"),
            (Command::TabNew, "Alt+Shift+0"),
        ] {
            assert!(
                matches!(check_for(command, chord(text)), Ok(Some(_))),
                "{text}"
            );
        }
        assert_eq!(check_for(jump, chord("Ctrl+Alt+1")), Err(Refusal::AltGr));
    }

    #[test]
    fn the_defaults_are_those_of_the_design() {
        let mut expected: Vec<(String, String)> = [
            ("Ctrl+Shift+N", "window.new"),
            ("Ctrl+Shift+T", "tab.new"),
            ("Ctrl+Shift+Q", "tab.close"),
            ("Ctrl+Tab", "tab.next"),
            ("Ctrl+PageDown", "tab.next"),
            ("Ctrl+Shift+Tab", "tab.previous"),
            ("Ctrl+PageUp", "tab.previous"),
            ("Ctrl+Shift+F2", "tab.rename"),
            ("Ctrl+Shift+A", "tab.broadcast"),
            ("Ctrl+Shift+E", "pane.split:right"),
            ("Ctrl+Shift+O", "pane.split:down"),
            ("Ctrl+Shift+W", "pane.close"),
            ("Ctrl+Shift+X", "pane.zoom"),
            ("Ctrl+Shift+B", "pane.equalize"),
            ("Ctrl+Shift+S", "pane.swap-next"),
            ("Ctrl+Shift+R", "pane.rename"),
            ("Ctrl+Shift+K", "pane.color"),
            ("Ctrl+Shift+J", "pane.next-waiting"),
            ("Ctrl+Shift+F10", "menu.open"),
            ("Ctrl+Shift+C", "copy"),
            ("Ctrl+Insert", "copy"),
            ("Ctrl+Shift+V", "paste"),
            ("Shift+Insert", "paste"),
            ("Ctrl+Shift+F", "search"),
            ("Shift+PageUp", "scroll.page-up"),
            ("Shift+PageDown", "scroll.page-down"),
            ("Ctrl+Shift+Home", "scroll.top"),
            ("Ctrl+Shift+End", "scroll.bottom"),
            ("Ctrl+=", "zoom.in"),
            ("Ctrl+NumpadAdd", "zoom.in"),
            ("Ctrl+NumpadSubtract", "zoom.out"),
            ("Ctrl+0", "zoom.reset"),
            ("Ctrl+Numpad0", "zoom.reset"),
        ]
        .map(|(chord, id)| (chord.to_owned(), id.to_owned()))
        .to_vec();
        for n in 1..=9 {
            expected.push((format!("Ctrl+Shift+{n}"), format!("tab.go:{n}")));
            expected.push((format!("Alt+{n}"), format!("pane.jump:{n}")));
        }
        for side in ["left", "right", "up", "down"] {
            let mut key = side.to_owned();
            key[..1].make_ascii_uppercase();
            expected.push((format!("Alt+{key}"), format!("pane.focus:{side}")));
            expected.push((format!("Alt+Shift+{key}"), format!("pane.resize:{side}")));
        }
        let mut actual: Vec<(String, String)> = command::table()
            .iter()
            .flat_map(|(_, info)| {
                info.defaults
                    .iter()
                    .map(|chord| ((*chord).to_owned(), info.id.to_owned()))
            })
            .collect();
        expected.sort();
        actual.sort();
        assert_eq!(actual, expected);
    }

    #[test]
    fn the_defaults_are_allowed_distinct_and_free_of_ctrl_alt() {
        let mut seen = HashSet::new();
        for (command, info) in command::table() {
            for text in info.defaults {
                let chord = chord(text);
                assert_eq!(chord.to_string(), *text, "not canonical");
                assert_eq!(check(chord), Ok(None), "{text}");
                assert!(!(chord.ctrl && chord.alt), "{text}");
                assert!(seen.insert(chord), "{text} twice");
                assert!(Bindings::new(&[]).chords(*command).contains(&chord));
            }
        }
        let bindings = Bindings::new(&[]);
        assert_eq!(bindings.conflicts(), []);
        // Reserved for later, left to shells or to the program.
        for text in [
            "Ctrl+-",
            "Ctrl+Shift+-",
            "Ctrl+C",
            "Ctrl+V",
            "Ctrl+W",
            "F2",
            "F10",
            "Shift+F10",
        ] {
            assert_eq!(press(&bindings, text), None, "{text}");
        }
    }

    #[test]
    fn a_press_means_the_command_of_exactly_its_modifiers() {
        let bindings = Bindings::new(&[]);
        assert_eq!(press(&bindings, "Ctrl+Shift+T"), Some(Command::TabNew));
        assert_eq!(press(&bindings, "Alt+3"), Some(Command::PaneJump(3)));
        assert_eq!(
            press(&bindings, "Alt+Shift+Up"),
            Some(Command::PaneResize(Side::Up))
        );
        assert_eq!(press(&bindings, "Ctrl+T"), None);
        assert_eq!(press(&bindings, "Alt+Shift+3"), None);
        let held = Mods {
            win: true,
            ..mods(true, true, false)
        };
        assert_eq!(bindings.command(u16::from(b'T'), held), None);
        assert_eq!(
            bindings.chords(Command::Copy),
            [chord("Ctrl+Shift+C"), chord("Ctrl+Insert")]
        );
        assert_eq!(bindings.chords(Command::WindowClose), []);
    }

    #[test]
    fn altgr_never_matches_whatever_is_asked_for() {
        // Written out, not taken from `is_printable`, which is under test.
        let mut printable: Vec<u16> = (u16::from(b'A')..=u16::from(b'Z')).collect();
        printable.extend(u16::from(b'0')..=u16::from(b'9'));
        printable.extend([
            0x20, // Space
            0x60, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, // numpad digits
            0x6A, 0x6B, 0x6C, 0x6D, 0x6E, 0x6F, // numpad operators
            0xBA, 0xBB, 0xBC, 0xBD, 0xBE, 0xBF, 0xC0, // ; = , - . / `
            0xC1, 0xC2, // the extra keys of Brazilian keyboards
            0xDB, 0xDC, 0xDD, 0xDE, 0xDF, // [ \ ] ' and OEM_8
            0xE2, // the extra key of ISO keyboards
        ]);
        for &vk in &printable {
            for shift in [false, true] {
                let asked = Chord {
                    vk,
                    shift,
                    ctrl: true,
                    alt: true,
                };
                assert_eq!(check(asked), Err(Refusal::AltGr), "{asked}");
                let bindings = Bindings::new(&[(Command::TabNew, vec![asked])]);
                assert_eq!(bindings.command(vk, mods(shift, true, true)), None);
                // Nothing of the list could be had.
                assert_eq!(bindings.chords(Command::TabNew), [chord("Ctrl+Shift+T")]);
            }
        }
        let bindings = Bindings::new(&[]);
        for vk in printable {
            for shift in [false, true] {
                assert_eq!(bindings.command(vk, mods(shift, true, true)), None);
            }
        }
    }

    #[test]
    fn the_settings_replace_and_unbind() {
        let bindings = Bindings::new(&[
            (Command::TabNew, vec![chord("F6"), chord("F7")]),
            (Command::PaneZoom, Vec::new()),
            (
                Command::PaneColor(Some(Tint::Custom(1, 2, 3))),
                vec![chord("F8")],
            ),
        ]);
        assert_eq!(press(&bindings, "F6"), Some(Command::TabNew));
        assert_eq!(press(&bindings, "F7"), Some(Command::TabNew));
        assert_eq!(press(&bindings, "Ctrl+Shift+T"), None);
        assert_eq!(press(&bindings, "Ctrl+Shift+X"), None);
        assert_eq!(bindings.chords(Command::PaneZoom), []);
        assert_eq!(
            press(&bindings, "F8"),
            Some(Command::PaneColor(Some(Tint::Custom(1, 2, 3))))
        );
        assert_eq!(press(&bindings, "Ctrl+Shift+W"), Some(Command::PaneClose));
        assert_eq!(bindings.conflicts(), []);
    }

    #[test]
    fn the_user_wins_over_a_default() {
        // `pane.zoom` comes after `tab.new` in the table.
        let taken = chord("Ctrl+Shift+T");
        let bindings = Bindings::new(&[(Command::PaneZoom, vec![taken])]);
        assert_eq!(press(&bindings, "Ctrl+Shift+T"), Some(Command::PaneZoom));
        assert_eq!(bindings.chords(Command::TabNew), []);
        assert_eq!(
            bindings.conflicts(),
            [Conflict {
                chord: taken,
                winner: Command::PaneZoom,
                loser: Command::TabNew,
                loser_is_default: true,
            }]
        );
    }

    #[test]
    fn between_two_entries_the_table_order_decides() {
        let both = chord("F6");
        let free = Command::PaneGrid {
            columns: 8,
            rows: 8,
        };
        // Given in the reverse of the table order.
        let bindings = Bindings::new(&[
            (free, vec![both]),
            (Command::PaneZoom, vec![both, both]),
            (Command::TabNew, vec![both]),
        ]);
        assert_eq!(press(&bindings, "F6"), Some(Command::TabNew));
        // Nothing of its list could be had: back on the default.
        assert_eq!(bindings.chords(Command::PaneZoom), [chord("Ctrl+Shift+X")]);
        assert_eq!(bindings.chords(free), []);
        let losers: Vec<_> = bindings
            .conflicts()
            .iter()
            .map(|c| (c.loser, c.winner, c.loser_is_default))
            .collect();
        assert_eq!(
            losers,
            [
                (Command::PaneZoom, Command::TabNew, false),
                (Command::PaneZoom, Command::TabNew, false),
                (free, Command::TabNew, false),
            ]
        );
    }

    #[test]
    fn a_repeated_default_ranks_as_a_default() {
        // `tab.new` comes first in the table and repeats its default.
        let taken = chord("Ctrl+Shift+T");
        let bindings = Bindings::new(&[
            (Command::TabNew, vec![taken]),
            (Command::PaneZoom, vec![taken]),
        ]);
        assert_eq!(bindings.chords(Command::PaneZoom), [taken]);
        assert_eq!(bindings.chords(Command::TabNew), []);
        assert_eq!(
            bindings.conflicts(),
            [Conflict {
                chord: taken,
                winner: Command::PaneZoom,
                loser: Command::TabNew,
                loser_is_default: true,
            }]
        );
    }

    #[test]
    fn a_list_keeps_its_order_and_loses_only_what_is_taken() {
        let own = chord("Ctrl+Shift+T");
        let bindings = Bindings::new(&[(Command::TabNew, vec![own, chord("F6")])]);
        assert_eq!(bindings.chords(Command::TabNew), [own, chord("F6")]);
        // `copy` keeps the default it has left.
        let bindings = Bindings::new(&[(Command::PaneZoom, vec![chord("Ctrl+Insert")])]);
        assert_eq!(bindings.chords(Command::Copy), [chord("Ctrl+Shift+C")]);
    }

    #[test]
    fn a_list_that_gets_nothing_falls_back_to_the_free_defaults() {
        // `window.new` wins F6, and `pane.zoom` takes one default of `copy`.
        let bindings = Bindings::new(&[
            (Command::WindowNew, vec![chord("F6")]),
            (Command::Copy, vec![chord("F6")]),
            (Command::PaneZoom, vec![chord("Ctrl+Insert")]),
        ]);
        assert_eq!(bindings.chords(Command::Copy), [chord("Ctrl+Shift+C")]);
        assert_eq!(press(&bindings, "F6"), Some(Command::WindowNew));
        assert_eq!(press(&bindings, "Ctrl+Insert"), Some(Command::PaneZoom));
        // An empty list stays unbound.
        let bindings = Bindings::new(&[(Command::Copy, Vec::new())]);
        assert_eq!(bindings.chords(Command::Copy), []);
        assert_eq!(press(&bindings, "Ctrl+Shift+C"), None);
    }

    #[test]
    fn a_command_given_twice_has_both_lists() {
        let bindings = Bindings::new(&[
            (Command::TabNew, vec![chord("F6")]),
            (Command::TabNew, vec![chord("F7"), chord("F6")]),
        ]);
        assert_eq!(bindings.chords(Command::TabNew), [chord("F6"), chord("F7")]);
        assert_eq!(bindings.conflicts(), []);
    }
}
