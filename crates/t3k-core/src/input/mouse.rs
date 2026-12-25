//! Mouse events to PTY bytes (xterm ctlseqs, "Mouse Tracking").

use alacritty_terminal::term::TermMode;

use super::{Encoded, Mods};

/// Added to the button code of a motion report.
const MOTION: u8 = 32;
/// Button code of "no button": motion with nothing held, and every release in
/// the encodings that cannot say which button was released.
const NO_BUTTON: u8 = 3;
/// Largest 1-based position of the default encoding: one byte, offset by 32.
const DEFAULT_LIMIT: u32 = 223;
/// Largest 1-based position of the UTF-8 encoding (1005): two UTF-8 bytes,
/// offset by 32.
const UTF8_LIMIT: u32 = 2015;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    /// One notch of the wheel; report it as a press.
    WheelUp,
    WheelDown,
    /// Motion with no button held.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    pub button: MouseButton,
    pub action: MouseAction,
    /// 0-based cell column; the protocols count from 1.
    pub column: u16,
    /// 0-based cell row of the visible screen.
    pub row: u16,
    pub mods: Mods,
}

/// Encodes one mouse event for the reporting mode and encoding in `mode`.
///
/// `scroll_lines` is the number of arrow presses that one wheel notch sends in
/// alternate scroll mode; it has no effect on mouse reports.
///
/// The caller decides whether an event is for the program at all (for example
/// Shift to select text while reporting is on), and only passes motion when the
/// pointer enters another cell.
pub fn encode_mouse(event: &MouseEvent, mode: TermMode, scroll_lines: u8) -> Encoded {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return alternate_scroll(event, mode, scroll_lines);
    }

    let button = match event.button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
        MouseButton::None => NO_BUTTON,
    };
    let held = event.button != MouseButton::None;
    let wheel = matches!(event.button, MouseButton::WheelUp | MouseButton::WheelDown);
    let reported = match event.action {
        MouseAction::Press => held,
        // The wheel has no release.
        MouseAction::Release => held && !wheel,
        // 1003 reports all motion, 1002 only with a button held, 1000 none.
        MouseAction::Motion => {
            !wheel
                && (mode.contains(TermMode::MOUSE_MOTION)
                    || (held && mode.contains(TermMode::MOUSE_DRAG)))
        }
    };
    if !reported {
        return None;
    }

    let Mods {
        shift, ctrl, alt, ..
    } = event.mods;
    let mut flags = 4 * u8::from(shift) + 8 * u8::from(alt) + 16 * u8::from(ctrl);
    if event.action == MouseAction::Motion {
        flags += MOTION;
    }
    let column = u32::from(event.column) + 1;
    let row = u32::from(event.row) + 1;
    let release = event.action == MouseAction::Release;

    if mode.contains(TermMode::SGR_MOUSE) {
        let last = if release { 'm' } else { 'M' };
        let code = button + flags;
        return Some(format!("\x1b[<{code};{column};{row}{last}").into_bytes());
    }

    let utf8 = mode.contains(TermMode::UTF8_MOUSE);
    let limit = if utf8 { UTF8_LIMIT } else { DEFAULT_LIMIT };
    // A position that does not fit is dropped rather than sent wrong.
    if column > limit || row > limit {
        return None;
    }
    let code = if release { NO_BUTTON } else { button } + flags;
    let mut out = Vec::with_capacity(9);
    out.extend_from_slice(b"\x1b[M");
    for value in [u32::from(code), column, row] {
        let value = value + 32;
        if utf8 {
            let mut buffer = [0; 4];
            out.extend_from_slice(char::from_u32(value)?.encode_utf8(&mut buffer).as_bytes());
        } else {
            out.push(u8::try_from(value).ok()?);
        }
    }
    Some(out)
}

/// Mode 1007: on the alternate screen the wheel of a program that does not
/// read the mouse presses the arrow keys. Modifiers are ignored.
fn alternate_scroll(event: &MouseEvent, mode: TermMode, scroll_lines: u8) -> Encoded {
    if !mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL)
        || event.action != MouseAction::Press
        || scroll_lines == 0
    {
        return None;
    }
    let last = match event.button {
        MouseButton::WheelUp => b'A',
        MouseButton::WheelDown => b'B',
        _ => return None,
    };
    let introducer = if mode.contains(TermMode::APP_CURSOR) {
        b'O'
    } else {
        b'['
    };
    Some([0x1b, introducer, last].repeat(usize::from(scroll_lines)))
}

#[cfg(test)]
mod tests {
    use super::*;

    use MouseAction::{Motion, Press, Release};
    use MouseButton::{Left, Middle, Right, WheelDown, WheelUp};

    const NO_MODS: Mods = Mods {
        shift: false,
        ctrl: false,
        alt: false,
        win: false,
    };

    const CLICK: TermMode = TermMode::MOUSE_REPORT_CLICK;
    const DRAG: TermMode = TermMode::MOUSE_DRAG;
    const ANY_MOTION: TermMode = TermMode::MOUSE_MOTION;

    fn at(button: MouseButton, action: MouseAction, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            button,
            action,
            column,
            row,
            mods: NO_MODS,
        }
    }

    fn encode(event: MouseEvent, mode: TermMode) -> Encoded {
        encode_mouse(&event, mode, 3)
    }

    #[test]
    fn every_reporting_mode_with_every_encoding() {
        // Event, the SGR form, the Cb byte of the other two encodings, and
        // whether modes 1000, 1002 and 1003 report it.
        type Case = (MouseButton, MouseAction, &'static str, u8, [bool; 3]);
        let none = MouseButton::None;
        let cases: &[Case] = &[
            (Left, Press, "0;10;5M", 32, [true, true, true]),
            (Middle, Press, "1;10;5M", 33, [true, true, true]),
            (Right, Press, "2;10;5M", 34, [true, true, true]),
            (Left, Release, "0;10;5m", 35, [true, true, true]),
            (Middle, Release, "1;10;5m", 35, [true, true, true]),
            (Right, Release, "2;10;5m", 35, [true, true, true]),
            (WheelUp, Press, "64;10;5M", 96, [true, true, true]),
            (WheelDown, Press, "65;10;5M", 97, [true, true, true]),
            (Left, Motion, "32;10;5M", 64, [false, true, true]),
            (Middle, Motion, "33;10;5M", 65, [false, true, true]),
            (Right, Motion, "34;10;5M", 66, [false, true, true]),
            (none, Motion, "35;10;5M", 67, [false, false, true]),
            (WheelUp, Release, "", 0, [false; 3]),
            (WheelDown, Motion, "", 0, [false; 3]),
            (none, Press, "", 0, [false; 3]),
            (none, Release, "", 0, [false; 3]),
        ];
        for &(button, action, sgr, cb, reported) in cases {
            for (tracking, reported) in [CLICK, DRAG, ANY_MOTION].into_iter().zip(reported) {
                let event = at(button, action, 9, 4);
                let legacy = vec![0x1b, b'[', b'M', cb, 32 + 10, 32 + 5];
                let forms = [
                    (TermMode::SGR_MOUSE, format!("\x1b[<{sgr}").into_bytes()),
                    (TermMode::UTF8_MOUSE, legacy.clone()),
                    (TermMode::NONE, legacy),
                ];
                for (encoding, bytes) in forms {
                    let mode = tracking | encoding;
                    assert_eq!(
                        encode(event, mode),
                        reported.then_some(bytes),
                        "{event:?} in {mode:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn modifiers_are_added_to_the_button_code() {
        let cases = [
            ((true, false, false), 4),
            ((false, true, false), 8),
            ((false, false, true), 16),
            ((true, true, true), 28),
        ];
        for ((shift, alt, ctrl), flags) in cases {
            let mods = Mods {
                shift,
                alt,
                ctrl,
                win: true,
            };
            let press = MouseEvent {
                mods,
                ..at(Right, Press, 0, 0)
            };
            let release = MouseEvent {
                action: Release,
                ..press
            };
            assert_eq!(
                encode(press, CLICK | TermMode::SGR_MOUSE),
                Some(format!("\x1b[<{};1;1M", 2 + flags).into_bytes())
            );
            assert_eq!(
                encode(press, CLICK),
                Some(vec![0x1b, b'[', b'M', 32 + 2 + flags, 33, 33])
            );
            assert_eq!(
                encode(release, CLICK),
                Some(vec![0x1b, b'[', b'M', 32 + 3 + flags, 33, 33])
            );
        }
    }

    #[test]
    fn default_encoding_stops_at_223() {
        let last = encode(at(Left, Press, 222, 222), CLICK);
        assert_eq!(last, Some(vec![0x1b, b'[', b'M', 32, 255, 255]));
        assert_eq!(encode(at(Left, Press, 223, 0), CLICK), None);
        assert_eq!(encode(at(Left, Press, 0, 223), CLICK), None);
        assert_eq!(encode(at(Left, Release, u16::MAX, 0), CLICK), None);
    }

    #[test]
    fn utf8_encoding_uses_two_bytes_up_to_2015() {
        let mode = CLICK | TermMode::UTF8_MOUSE;
        // Position 95 is the last one that is a single byte (127).
        let cases: &[(u16, &str)] = &[
            (94, "\u{7f}"),
            (95, "\u{80}"),
            (222, "\u{ff}"),
            (223, "\u{100}"),
            (2014, "\u{7ff}"),
        ];
        for &(column, encoded) in cases {
            let mut expected = b"\x1b[M ".to_vec();
            expected.extend_from_slice(encoded.as_bytes());
            expected.push(33);
            assert_eq!(encode(at(Left, Press, column, 0), mode), Some(expected));
        }
        assert_eq!(encode(at(Left, Press, 2015, 0), mode), None);
        assert_eq!(encode(at(Left, Press, 0, 2015), mode), None);
    }

    #[test]
    fn sgr_encoding_has_no_coordinate_limit() {
        let event = at(Left, Press, u16::MAX, u16::MAX);
        assert_eq!(
            encode(event, CLICK | TermMode::SGR_MOUSE),
            Some(b"\x1b[<0;65536;65536M".to_vec())
        );
    }

    #[test]
    fn alternate_scroll_presses_arrow_keys() {
        let screen = TermMode::default() | TermMode::ALT_SCREEN;
        let cases: &[(MouseButton, TermMode, u8, &[u8])] = &[
            (WheelUp, screen, 3, b"\x1b[A\x1b[A\x1b[A"),
            (WheelDown, screen, 3, b"\x1b[B\x1b[B\x1b[B"),
            (WheelUp, screen, 1, b"\x1b[A"),
            (WheelDown, screen | TermMode::APP_CURSOR, 2, b"\x1bOB\x1bOB"),
        ];
        for &(button, mode, lines, expected) in cases {
            let event = at(button, Press, 0, 0);
            assert_eq!(
                encode_mouse(&event, mode, lines).as_deref(),
                Some(expected),
                "{button:?} in {mode:?}"
            );
        }
    }

    #[test]
    fn wheel_sends_nothing_without_alternate_scroll() {
        let screen = TermMode::default() | TermMode::ALT_SCREEN;
        let cases = [
            (at(WheelUp, Press, 0, 0), TermMode::default(), 3),
            (
                at(WheelUp, Press, 0, 0),
                screen.difference(TermMode::ALTERNATE_SCROLL),
                3,
            ),
            (at(WheelUp, Press, 0, 0), screen, 0),
            (at(WheelUp, Release, 0, 0), screen, 3),
            (at(Left, Press, 0, 0), screen, 3),
            (at(MouseButton::None, Motion, 0, 0), screen, 3),
        ];
        for (event, mode, lines) in cases {
            assert_eq!(
                encode_mouse(&event, mode, lines),
                None,
                "{event:?} in {mode:?}"
            );
        }
    }

    #[test]
    fn mouse_reporting_takes_precedence_over_alternate_scroll() {
        let mode = TermMode::default() | TermMode::ALT_SCREEN | CLICK | TermMode::SGR_MOUSE;
        assert_eq!(
            encode(at(WheelDown, Press, 0, 0), mode),
            Some(b"\x1b[<65;1;1M".to_vec())
        );
    }
}
