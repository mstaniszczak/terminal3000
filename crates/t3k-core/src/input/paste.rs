//! Pasted text to PTY bytes (xterm ctlseqs, "Bracketed Paste Mode").

pub(crate) const START: &[u8] = b"\x1b[200~";
pub(crate) const END: &[u8] = b"\x1b[201~";

/// Prepares clipboard text for the PTY.
///
/// Control characters other than `HT`, `CR` and `LF` are dropped, in both
/// modes; that includes `DEL` and the C1 range, as in Windows Terminal. `ESC`
/// goes too: outside a bracketed paste a shell would run it as the start of an
/// editing command, inside one it is what could end the paste early.
///
/// `CRLF` and `LF` become `CR`, which is what the Enter key sends, in both
/// modes: Windows clipboard text uses `CRLF`, and a program that turns each of
/// the two characters of a bracketed paste into a line break would double them.
///
/// With `bracketed` the text is wrapped in the paste markers and any end marker
/// in it is removed as a whole.
pub fn prepare_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let mut content = Vec::with_capacity(text.len());
    let mut after_cr = false;
    for character in text.chars() {
        let follows_cr = after_cr;
        after_cr = character == '\r';
        match character {
            '\n' => {
                if !follows_cr {
                    content.push(b'\r');
                }
            }
            '\t' | '\r' => content.push(character as u8),
            // ESC stays until the markers are gone, see below.
            '\x1b' => content.push(0x1b),
            _ if character.is_control() => {}
            _ => {
                let mut buffer = [0; 4];
                content.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
                // Checking whenever a marker can be completed also catches one
                // that an earlier removal has just put together.
                if bracketed && character == '~' && content.ends_with(END) {
                    content.truncate(content.len() - END.len());
                }
            }
        }
    }
    // Only now, so that whole markers were removed above and no `[201~` is left
    // behind from them.
    content.retain(|&byte| byte != 0x1b);

    if bracketed {
        [START, &content, END].concat()
    } else {
        content
    }
}

/// Whether to ask the user before pasting: the text has a line break and the
/// program did not enable bracketed paste, so each line would run at once. A
/// single line with a trailing line break counts, because it runs too.
pub fn paste_needs_confirmation(text: &str, bracketed: bool) -> bool {
    !bracketed && text.contains(['\r', '\n'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_paste_turns_line_breaks_into_cr() {
        let cases: &[(&str, &str)] = &[
            ("", ""),
            ("dir", "dir"),
            ("a\r\nb\r\n", "a\rb\r"),
            ("a\nb\n", "a\rb\r"),
            ("a\rb", "a\rb"),
            ("a\n\nb", "a\r\rb"),
            ("a\r\r\nb", "a\r\rb"),
            ("a\n\rb", "a\r\rb"),
            ("\ta\tb", "\ta\tb"),
            ("zażółć gęślą jaźń ZAŻÓŁĆ 😀", "zażółć gęślą jaźń ZAŻÓŁĆ 😀"),
        ];
        for &(text, expected) in cases {
            assert_eq!(prepare_paste(text, false), expected.as_bytes(), "{text:?}");
        }
    }

    #[test]
    fn bracketed_paste_wraps_and_converts_line_breaks() {
        let cases: &[(&str, &str)] = &[
            ("", ""),
            ("a\r\nb\nc\rd\t", "a\rb\rc\rd\t"),
            ("zażółć gęślą jaźń 😀", "zażółć gęślą jaźń 😀"),
            ("[201~ ~", "[201~ ~"),
        ];
        for &(text, expected) in cases {
            let wrapped = format!("\x1b[200~{expected}\x1b[201~");
            assert_eq!(prepare_paste(text, true), wrapped.as_bytes(), "{text:?}");
        }
    }

    #[test]
    fn end_marker_cannot_get_into_a_bracketed_paste() {
        let cases: &[(&str, &str)] = &[
            ("\x1b[201~", ""),
            ("a\x1b[201~b", "ab"),
            ("a\x1b[201~\x1b[201~b", "ab"),
            // Removing the inner marker must not leave a new one.
            ("\x1b[20\x1b[201~1~", ""),
            ("x\x1b[2\x1b[20\x1b[201~1~01~y", "xy"),
            // Nor may removing a control character.
            ("\x1b[20\x001~rm", "rm"),
            ("\x1b\x07[201~", ""),
            // The C1 form of CSI is dropped with the other controls.
            ("\u{9b}201~", "201~"),
        ];
        for &(text, expected) in cases {
            let wrapped = format!("\x1b[200~{expected}\x1b[201~");
            assert_eq!(prepare_paste(text, true), wrapped.as_bytes(), "{text:?}");
        }
    }

    #[test]
    fn control_characters_are_dropped() {
        let dropped: String = (0..=0x9f_u8)
            .map(char::from)
            .filter(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
            .collect();
        // NUL to US without HT, LF and CR, then DEL and the C1 range.
        assert_eq!(dropped.chars().count(), 29 + 1 + 32);
        let text = format!("a{dropped}b");
        assert_eq!(prepare_paste(&text, false), b"ab");
        assert_eq!(prepare_paste(&text, true), b"\x1b[200~ab\x1b[201~");
    }

    #[test]
    fn escape_sequences_lose_their_escape() {
        let text = "\x1b[31mred\x1b[0m";
        assert_eq!(prepare_paste(text, false), b"[31mred[0m");
        assert_eq!(prepare_paste(text, true), b"\x1b[200~[31mred[0m\x1b[201~");
    }

    #[test]
    fn confirms_only_multi_line_plain_pastes() {
        let cases = [
            ("", false, false),
            ("one line", false, false),
            ("two\nlines", false, true),
            ("two\r\nlines", false, true),
            ("two\rlines", false, true),
            ("runs at once\n", false, true),
            ("two\nlines", true, false),
            ("runs at once\n", true, false),
        ];
        for (text, bracketed, expected) in cases {
            assert_eq!(
                paste_needs_confirmation(text, bracketed),
                expected,
                "{text:?} {bracketed}"
            );
        }
    }
}
