use alacritty_terminal::term::TermMode;

use super::{KeyEvent, Mods, encode_key, encode_release, encode_text};

const DISAMBIGUATE: TermMode = TermMode::DISAMBIGUATE_ESC_CODES;
const EVENTS: TermMode = TermMode::REPORT_EVENT_TYPES;
const ALTERNATES: TermMode = TermMode::REPORT_ALTERNATE_KEYS;
const ALL: TermMode = TermMode::REPORT_ALL_KEYS_AS_ESC;
const TEXT: TermMode = TermMode::REPORT_ASSOCIATED_TEXT;

const NONE: Mods = mods(false, false, false);
const SHIFT: Mods = mods(true, false, false);
const CTRL: Mods = mods(false, true, false);
const ALT: Mods = mods(false, false, true);
const CTRL_SHIFT: Mods = mods(true, true, false);
const ALT_SHIFT: Mods = mods(true, false, true);
const ALTGR: Mods = mods(false, true, true);
const ALTGR_SHIFT: Mods = mods(true, true, true);

const fn mods(shift: bool, ctrl: bool, alt: bool) -> Mods {
    Mods {
        shift,
        ctrl,
        alt,
        win: false,
    }
}

const BACK: u16 = 0x08;
const TAB: u16 = 0x09;
const RETURN: u16 = 0x0D;
const SHIFT_KEY: u16 = 0x10;
const CONTROL_KEY: u16 = 0x11;
const MENU_KEY: u16 = 0x12;
const CAPITAL: u16 = 0x14;
const ESCAPE: u16 = 0x1B;
const SPACE: u16 = 0x20;
const LEFT: u16 = 0x25;
const UP: u16 = 0x26;
const DELETE: u16 = 0x2E;
const NUMPAD1: u16 = 0x61;
const F1: u16 = 0x70;

fn mode(flags: TermMode) -> TermMode {
    TermMode::default() | flags
}

/// A key as Windows reports it; the character of the key is its first one.
fn key(vk: u16, mods: Mods, text: &str, unshifted: char) -> KeyEvent {
    KeyEvent {
        vk,
        mods,
        text: text.to_owned(),
        unshifted: (unshifted != '\0').then_some(unshifted),
        ..KeyEvent::default()
    }
}

/// A letter key, with what `TranslateMessage` makes of the modifiers.
fn letter(c: char, mods: Mods) -> KeyEvent {
    let upper = c.to_ascii_uppercase();
    let text = if mods.ctrl && !mods.alt {
        char::from((upper as u8) & 0x1f).to_string()
    } else if mods.ctrl {
        String::new()
    } else if mods.shift {
        upper.to_string()
    } else {
        c.to_string()
    };
    key(upper as u16, mods, &text, c)
}

fn repeated(event: KeyEvent) -> KeyEvent {
    KeyEvent {
        repeat: true,
        ..event
    }
}

fn sent(event: &KeyEvent, flags: TermMode) -> String {
    let bytes = encode_key(event, mode(flags)).unwrap_or_default();
    bytes.escape_ascii().to_string()
}

fn released(event: &KeyEvent, flags: TermMode) -> String {
    let bytes = encode_release(event, event, mode(flags)).unwrap_or_default();
    bytes.escape_ascii().to_string()
}

#[track_caller]
fn check(event: &KeyEvent, flags: TermMode, expected: &str) {
    let expected = expected.as_bytes().escape_ascii().to_string();
    assert_eq!(sent(event, flags), expected, "{event:?} under {flags:?}");
}

#[track_caller]
fn check_release(event: &KeyEvent, flags: TermMode, expected: &str) {
    let expected = expected.as_bytes().escape_ascii().to_string();
    assert_eq!(
        released(event, flags),
        expected,
        "release of {event:?} under {flags:?}"
    );
}

fn enter(mods: Mods) -> KeyEvent {
    let text = if mods.ctrl { "\n" } else { "\r" };
    key(RETURN, mods, text, '\r')
}

#[test]
fn disambiguate_tells_chords_from_control_codes() {
    let tab = key(TAB, NONE, "\t", '\t');
    let cases = [
        (enter(NONE), "\r"),
        (enter(SHIFT), "\x1b[13;2u"),
        (enter(ALT), "\x1b[13;3u"),
        (enter(CTRL), "\x1b[13;5u"),
        (enter(CTRL_SHIFT), "\x1b[13;6u"),
        (letter('m', CTRL), "\x1b[109;5u"),
        (tab.clone(), "\t"),
        (key(TAB, SHIFT, "\t", '\t'), "\x1b[9;2u"),
        (key(TAB, CTRL, "", '\t'), "\x1b[9;5u"),
        (letter('i', CTRL), "\x1b[105;5u"),
        (key(BACK, NONE, "\x08", '\x08'), "\x7f"),
        (key(BACK, CTRL, "\x7f", '\x08'), "\x1b[127;5u"),
        (key(ESCAPE, NONE, "\x1b", '\x1b'), "\x1b[27u"),
        (key(ESCAPE, ALT, "\x1b", '\x1b'), "\x1b[27;3u"),
        (letter('c', CTRL), "\x1b[99;5u"),
        (letter('a', CTRL_SHIFT), "\x1b[97;6u"),
        (letter('v', ALT), "\x1b[118;3u"),
        (letter('v', ALT_SHIFT), "\x1b[118;4u"),
        (key(SPACE, CTRL, " ", ' '), "\x1b[32;5u"),
        (key(0x31, CTRL, "", '1'), "\x1b[49;5u"),
        // Text stays text.
        (letter('a', NONE), "a"),
        (letter('a', SHIFT), "A"),
        (key(SPACE, SHIFT, " ", ' '), " "),
        (key(0x34, SHIFT, "$", '4'), "$"),
    ];
    for (event, expected) in cases {
        check(&event, DISAMBIGUATE, expected);
        // Without event types a repeat is a press and nothing is released.
        check(&repeated(event.clone()), DISAMBIGUATE, expected);
        check_release(&event, DISAMBIGUATE, "");
    }
}

#[test]
fn caps_lock_and_num_lock_are_reported_in_escape_codes() {
    let caps = KeyEvent {
        caps_lock: true,
        // What TranslateMessage makes of Alt+V with Caps Lock.
        text: "V".to_owned(),
        ..letter('v', ALT)
    };
    check(&caps, TermMode::empty(), "\x1bV");
    check(&caps, DISAMBIGUATE, "\x1b[118;67u");
    let num = KeyEvent {
        num_lock: true,
        extended: true,
        ..key(UP, NONE, "", '\0')
    };
    check(&num, DISAMBIGUATE, "\x1b[1;129A");
    // Text, and the three keys a shell needs, are not affected.
    let locked = KeyEvent {
        num_lock: true,
        caps_lock: true,
        ..enter(NONE)
    };
    check(&locked, DISAMBIGUATE, "\r");
}

#[test]
fn functional_keys_use_the_forms_of_the_protocol() {
    let extended = |vk, mods| KeyEvent {
        extended: true,
        ..key(vk, mods, "", '\0')
    };
    let cases = [
        (extended(UP, NONE), "\x1b[A"),
        (extended(UP, CTRL), "\x1b[1;5A"),
        (extended(DELETE, NONE), "\x1b[3~"),
        (extended(DELETE, SHIFT), "\x1b[3;2~"),
        (key(F1, NONE, "", '\0'), "\x1b[P"),
        (key(F1 + 1, SHIFT, "", '\0'), "\x1b[1;2Q"),
        (key(F1 + 2, NONE, "", '\0'), "\x1b[13~"),
        (key(F1 + 3, NONE, "", '\0'), "\x1b[S"),
        (key(F1 + 4, NONE, "", '\0'), "\x1b[15~"),
        (key(F1 + 12, NONE, "", '\0'), "\x1b[57376u"),
        (key(F1 + 23, NONE, "", '\0'), "\x1b[57387u"),
        (key(0x5D, NONE, "", '\0'), "\x1b[57363u"),
    ];
    for (event, expected) in cases {
        check(&event, DISAMBIGUATE, expected);
    }
    // The application cursor mode does not bring back `SS3`.
    check(
        &extended(UP, NONE),
        DISAMBIGUATE | TermMode::APP_CURSOR,
        "\x1b[A",
    );
}

#[test]
fn the_keypad_has_keys_of_its_own() {
    let digit = key(NUMPAD1, NONE, "1", '1');
    let enter = KeyEvent {
        extended: true,
        ..enter(NONE)
    };
    // Keypad 8 with Num Lock off: the arrow without the extended flag.
    let up = key(UP, NONE, "", '\0');
    check(&digit, DISAMBIGUATE, "1");
    check(&digit, DISAMBIGUATE | TermMode::APP_KEYPAD, "1");
    check(&key(NUMPAD1, CTRL, "", '1'), DISAMBIGUATE, "\x1b[57400;5u");
    check(&enter, DISAMBIGUATE, "\x1b[57414u");
    check(&up, DISAMBIGUATE, "\x1b[57419u");
    check(&digit, ALL, "\x1b[57400u");
    check(&digit, ALL | TEXT, "\x1b[57400;;49u");
    // With event types alone they are the main keys.
    check(&repeated(up), EVENTS, "\x1b[1;1:2A");
    check_release(&enter, EVENTS, "");
}

#[test]
fn altgr_types_the_polish_letters_under_every_flag() {
    let cases = [
        ('a', 'ą', 'Ą'),
        ('c', 'ć', 'Ć'),
        ('e', 'ę', 'Ę'),
        ('l', 'ł', 'Ł'),
        ('n', 'ń', 'Ń'),
        ('o', 'ó', 'Ó'),
        ('s', 'ś', 'Ś'),
        ('x', 'ź', 'Ź'),
        ('z', 'ż', 'Ż'),
    ];
    for (base, lower, upper) in cases {
        for (mods, c, field) in [(ALTGR, lower, ""), (ALTGR_SHIFT, upper, "2")] {
            let event = key(base.to_ascii_uppercase() as u16, mods, &c.to_string(), base);
            for flags in [
                DISAMBIGUATE,
                EVENTS,
                ALTERNATES,
                DISAMBIGUATE | EVENTS | ALTERNATES,
                // Undefined without "all keys".
                DISAMBIGUATE | TEXT,
            ] {
                check(&event, flags, &c.to_string());
                check(&repeated(event.clone()), flags, &c.to_string());
                check_release(&event, flags, "");
            }
            // Where the text is not asked for, the character is the key, in the
            // form without Shift.
            let code = u32::from(lower);
            let modifiers = if field.is_empty() {
                String::new()
            } else {
                format!(";{field}")
            };
            check(&event, ALL, &format!("\x1b[{code}{modifiers}u"));
            // The capital is the shifted key, which is named with Shift only.
            let shifted = if field.is_empty() {
                String::new()
            } else {
                format!(":{}", u32::from(upper))
            };
            check(
                &event,
                ALL | ALTERNATES,
                &format!("\x1b[{code}{shifted}{modifiers}u"),
            );
            check(
                &event,
                ALL | TEXT,
                &format!("\x1b[{};{field};{}u", u32::from(base), u32::from(c)),
            );
        }
    }
}

/// A capital that the layout makes, not the key with Shift: of AltGr or of a
/// dead key, also with Caps Lock.
#[test]
fn a_composed_capital_has_the_lower_case_as_its_key_code() {
    let dead_capital = KeyEvent {
        scancode: 0x1E,
        shifted: Some('A'),
        ..key(u16::from(b'A'), SHIFT, "Á", 'a')
    };
    check(&dead_capital, ALL, "\x1b[225;2u");
    check(&dead_capital, ALL | ALTERNATES, "\x1b[225:193:97;2u");
    check(&dead_capital, ALL | TEXT, "\x1b[97;2;193u");
    let locked = KeyEvent {
        scancode: 0x2C,
        caps_lock: true,
        ..key(u16::from(b'Z'), ALTGR, "Ż", 'z')
    };
    check(&locked, ALL, "\x1b[380;65u");
    check(&locked, ALL | ALTERNATES, "\x1b[380::122;65u");
}

#[test]
fn altgr_symbols_and_chords_without_a_character() {
    let at = key(u16::from(b'2'), ALTGR, "@", '2');
    check(&at, DISAMBIGUATE, "@");
    // AltGr+V types nothing on the Polish layout: the chord is Ctrl+Alt+V.
    check(&letter('v', ALTGR), TermMode::empty(), "\x1b\x16");
    check(&letter('v', ALTGR), DISAMBIGUATE, "\x1b[118;7u");
}

#[test]
fn dead_keys_send_nothing_until_the_text_arrives() {
    let dead = KeyEvent {
        dead: true,
        ..key(0xDE, NONE, "", '\'')
    };
    for flags in [DISAMBIGUATE, EVENTS, ALL, ALL | TEXT | EVENTS] {
        check(&dead, flags, "");
        check_release(&dead, flags, "");
    }
    let composed = key(u16::from(b'A'), NONE, "á", 'a');
    check(&composed, DISAMBIGUATE, "á");
    check(&composed, ALL, "\x1b[225u");
    check(&composed, ALL | TEXT, "\x1b[97;;225u");
    // A letter that does not combine brings both characters.
    let both = key(u16::from(b'X'), NONE, "'x", 'x');
    check(&both, DISAMBIGUATE, "'x");
    check(&both, ALL, "'x");
    check(&both, ALL | TEXT, "\x1b[0;;39:120u");
    check_release(&both, ALL | TEXT | EVENTS, "");
}

#[test]
fn event_types_add_repeats_and_releases_to_escape_codes() {
    let flags = DISAMBIGUATE | EVENTS;
    let ctrl_a = letter('a', CTRL);
    check(&ctrl_a, flags, "\x1b[97;5u");
    check(&repeated(ctrl_a.clone()), flags, "\x1b[97;5:2u");
    check_release(&ctrl_a, flags, "\x1b[97;5:3u");

    let up = KeyEvent {
        extended: true,
        ..key(UP, NONE, "", '\0')
    };
    check(&up, flags, "\x1b[A");
    check(&repeated(up.clone()), flags, "\x1b[1;1:2A");
    check_release(&up, flags, "\x1b[1;1:3A");
    check_release(&key(ESCAPE, NONE, "\x1b", '\x1b'), flags, "\x1b[27;1:3u");
    check_release(
        &KeyEvent {
            extended: true,
            ..key(DELETE, CTRL, "", '\0')
        },
        flags,
        "\x1b[3;5:3~",
    );

    // Text has no events, and Enter, Tab and Backspace no release.
    let a = letter('a', NONE);
    check(&repeated(a.clone()), flags, "a");
    check_release(&a, flags, "");
    for event in [
        enter(NONE),
        enter(SHIFT),
        key(TAB, SHIFT, "\t", '\t'),
        key(BACK, CTRL, "\x7f", '\x08'),
    ] {
        check_release(&event, flags, "");
    }
    check(&repeated(enter(NONE)), flags, "\r");
    check(&repeated(enter(SHIFT)), flags, "\x1b[13;2:2u");
}

#[test]
fn the_release_has_the_modifiers_of_its_own_time() {
    let press = letter('a', CTRL);
    // Ctrl was let go of first.
    let now = letter('a', NONE);
    let bytes = encode_release(&press, &now, mode(DISAMBIGUATE | EVENTS));
    assert_eq!(bytes.as_deref(), Some(&b"\x1b[97;1:3u"[..]));
    // The other way round: the press was text, so there is no release.
    let bytes = encode_release(&now, &press, mode(DISAMBIGUATE | EVENTS));
    assert_eq!(bytes, None);
}

#[test]
fn event_types_alone_leave_presses_as_they_were() {
    let cases = [
        (letter('a', CTRL), "\x01", "\x1b[97;5:2u", "\x1b[97;5:3u"),
        (letter('v', ALT), "\x1bv", "\x1b[118;3:2u", "\x1b[118;3:3u"),
        (
            key(ESCAPE, NONE, "\x1b", '\x1b'),
            "\x1b",
            "\x1b[27;1:2u",
            "\x1b[27;1:3u",
        ),
        (
            KeyEvent {
                extended: true,
                ..key(LEFT, NONE, "", '\0')
            },
            "\x1b[D",
            "\x1b[1;1:2D",
            "\x1b[1;1:3D",
        ),
        (enter(SHIFT), "\x1b\r", "\x1b[13;2:2u", ""),
        (enter(NONE), "\r", "\r", ""),
        (letter('a', NONE), "a", "a", ""),
        // Nothing for the press, so nothing after it.
        (key(0x31, CTRL, "", '1'), "", "", ""),
    ];
    for (event, press, repeat, release) in cases {
        check(&event, EVENTS, press);
        check(&repeated(event.clone()), EVENTS, repeat);
        check_release(&event, EVENTS, release);
    }
}

#[test]
fn alternate_keys_and_associated_text_alone_change_no_press() {
    let events = [
        enter(SHIFT),
        letter('v', ALT),
        letter('a', CTRL),
        letter('a', NONE),
        key(ESCAPE, NONE, "\x1b", '\x1b'),
        key(F1, NONE, "", '\0'),
    ];
    for event in events {
        let legacy = sent(&event, TermMode::empty());
        for flags in [ALTERNATES, TEXT, ALTERNATES | TEXT] {
            assert_eq!(sent(&event, flags), legacy, "{event:?} under {flags:?}");
            check_release(&event, flags, "");
        }
    }
}

#[test]
fn alt_v_under_every_flag() {
    let alt_v = letter('v', ALT);
    let alt_shift_v = letter('v', ALT_SHIFT);
    for (flags, plain, shifted) in [
        (TermMode::empty(), "\x1bv", "\x1bV"),
        (DISAMBIGUATE, "\x1b[118;3u", "\x1b[118;4u"),
        (EVENTS, "\x1bv", "\x1bV"),
        (ALTERNATES, "\x1bv", "\x1bV"),
        (ALL, "\x1b[118;3u", "\x1b[118;4u"),
        (TEXT, "\x1bv", "\x1bV"),
        (DISAMBIGUATE | ALTERNATES, "\x1b[118;3u", "\x1b[118:86;4u"),
        // Alt takes the character, so there is no associated text.
        (ALL | TEXT, "\x1b[118;3u", "\x1b[118;4u"),
    ] {
        check(&alt_v, flags, plain);
        check(&alt_shift_v, flags, shifted);
    }
}

#[test]
fn alternate_keys_name_the_shifted_and_the_base_layout_key() {
    let flags = DISAMBIGUATE | ALTERNATES;
    let plus = KeyEvent {
        shifted: Some('+'),
        scancode: 0x0D,
        ..key(0xBB, CTRL_SHIFT, "", '=')
    };
    check(&plus, flags, "\x1b[61:43;6u");
    // No Shift, no shifted key.
    let equals = KeyEvent {
        mods: CTRL,
        ..plus.clone()
    };
    check(&equals, flags, "\x1b[61;5u");
    // A Cyrillic layout: the key in the place of C.
    let cyrillic = KeyEvent {
        scancode: 0x2E,
        shifted: Some('С'),
        ..key(u16::from(b'C'), CTRL, "\x03", 'с')
    };
    check(&cyrillic, flags, "\x1b[1089::99;5u");
    let both = KeyEvent {
        mods: CTRL_SHIFT,
        ..cyrillic
    };
    check(&both, flags, "\x1b[1089:1057:99;6u");
    // Without the flag neither.
    check(&both, DISAMBIGUATE, "\x1b[1089;6u");
}

#[test]
fn all_keys_as_escape_codes() {
    let flags = ALL | EVENTS;
    let cases = [
        (letter('a', NONE), "\x1b[97u", "\x1b[97;1:3u"),
        (letter('a', SHIFT), "\x1b[97;2u", "\x1b[97;2:3u"),
        (enter(NONE), "\x1b[13u", "\x1b[13;1:3u"),
        (key(TAB, NONE, "\t", '\t'), "\x1b[9u", "\x1b[9;1:3u"),
        (
            key(BACK, NONE, "\x08", '\x08'),
            "\x1b[127u",
            "\x1b[127;1:3u",
        ),
    ];
    for (event, press, release) in cases {
        check(&event, flags, press);
        check_release(&event, flags, release);
    }
    check(&repeated(letter('a', NONE)), flags, "\x1b[97;1:2u");
    check(
        &repeated(letter('a', NONE)),
        flags | TEXT,
        "\x1b[97;1:2;97u",
    );
    check(&letter('a', NONE), flags | TEXT, "\x1b[97;;97u");
    check(&letter('a', SHIFT), flags | TEXT, "\x1b[97;2;65u");
    // No text on a release, nor where Ctrl leaves only a control code.
    check_release(&letter('a', NONE), flags | TEXT, "\x1b[97;1:3u");
    check(&letter('a', CTRL), flags | TEXT, "\x1b[97;5u");
    check(&enter(NONE), flags | TEXT, "\x1b[13u");
}

#[test]
fn modifier_keys_are_reported_with_all_keys_only() {
    let at = |vk, scancode, extended, mods| KeyEvent {
        scancode,
        extended,
        ..key(vk, mods, "", '\0')
    };
    let caps = KeyEvent {
        caps_lock: true,
        ..at(CAPITAL, 0x3A, false, NONE)
    };
    let cases = [
        (at(SHIFT_KEY, 0x2A, false, SHIFT), "\x1b[57441;2u"),
        (at(SHIFT_KEY, 0x36, false, SHIFT), "\x1b[57447;2u"),
        (at(CONTROL_KEY, 0x1D, false, CTRL), "\x1b[57442;5u"),
        (at(CONTROL_KEY, 0x1D, true, CTRL), "\x1b[57448;5u"),
        (at(MENU_KEY, 0x38, false, ALT), "\x1b[57443;3u"),
        (at(MENU_KEY, 0x38, true, ALT), "\x1b[57449;3u"),
        (caps, "\x1b[57358;65u"),
    ];
    for (event, expected) in cases {
        check(&event, ALL, expected);
        check(&event, DISAMBIGUATE | EVENTS, "");
        check_release(&event, DISAMBIGUATE | EVENTS, "");
    }
    check_release(
        &at(SHIFT_KEY, 0x2A, false, NONE),
        ALL | EVENTS,
        "\x1b[57441;1:3u",
    );
}

#[test]
fn text_without_a_key() {
    for flags in [TermMode::empty(), DISAMBIGUATE, ALL, TEXT] {
        assert_eq!(encode_text("ż", mode(flags)), "ż".as_bytes());
    }
    assert_eq!(encode_text("ż😀", mode(ALL | TEXT)), b"\x1b[0;;380:128512u");
    assert_eq!(encode_text("\r", mode(ALL | TEXT)), b"\r");
}
