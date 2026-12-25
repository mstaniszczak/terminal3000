//! Whether a character is shown as colour emoji or as text in the cell's
//! colour, as Unicode Technical Standard #51 decides it.

/// VARIATION SELECTOR-15 asks for text, VARIATION SELECTOR-16 for emoji.
const TEXT_SELECTOR: char = '\u{FE0E}';
const EMOJI_SELECTOR: char = '\u{FE0F}';
const ENCLOSING_KEYCAP: char = '\u{20E3}';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presentation {
    Text,
    Emoji,
    /// Emoji that a base and U+20E3 make together.
    Keycap,
}

/// The bases that U+20E3 turns into a keycap emoji. After any other character it
/// is an ordinary combining mark.
fn is_keycap_base(ch: char) -> bool {
    matches!(ch, '#' | '*' | '0'..='9')
}

/// The presentation of a cell: a variation selector among the attached
/// characters decides, otherwise the default of the base character.
pub fn presentation(ch: char, attached: impl IntoIterator<Item = char>) -> Presentation {
    let (mut selected, mut keycap) = (None, false);
    for next in attached {
        match next {
            TEXT_SELECTOR => selected = selected.or(Some(false)),
            EMOJI_SELECTOR => selected = selected.or(Some(true)),
            ENCLOSING_KEYCAP => keycap = true,
            _ => {}
        }
    }
    match selected.unwrap_or_else(|| is_emoji_presentation(ch)) {
        false => Presentation::Text,
        true if keycap && is_keycap_base(ch) => Presentation::Keycap,
        true => Presentation::Emoji,
    }
}

/// The Unicode property `Emoji_Presentation`.
fn is_emoji_presentation(ch: char) -> bool {
    let code = u32::from(ch);
    let next = EMOJI_PRESENTATION.partition_point(|&(_, last)| last < code);
    EMOJI_PRESENTATION
        .get(next)
        .is_some_and(|&(first, _)| first <= code)
}

/// Ranges of `Emoji_Presentation`, both ends included, Unicode 17.0. Generated
/// with the `\p{Emoji_Presentation}` expression of Node.js 24, which answers from
/// ICU's copy of the Unicode Character Database (`emoji-data.txt`); not compared
/// with the file itself.
#[rustfmt::skip]
const EMOJI_PRESENTATION: [(u32, u32); 81] = [
    (0x231A, 0x231B),
    (0x23E9, 0x23EC),
    (0x23F0, 0x23F0),
    (0x23F3, 0x23F3),
    (0x25FD, 0x25FE),
    (0x2614, 0x2615),
    (0x2648, 0x2653),
    (0x267F, 0x267F),
    (0x2693, 0x2693),
    (0x26A1, 0x26A1),
    (0x26AA, 0x26AB),
    (0x26BD, 0x26BE),
    (0x26C4, 0x26C5),
    (0x26CE, 0x26CE),
    (0x26D4, 0x26D4),
    (0x26EA, 0x26EA),
    (0x26F2, 0x26F3),
    (0x26F5, 0x26F5),
    (0x26FA, 0x26FA),
    (0x26FD, 0x26FD),
    (0x2705, 0x2705),
    (0x270A, 0x270B),
    (0x2728, 0x2728),
    (0x274C, 0x274C),
    (0x274E, 0x274E),
    (0x2753, 0x2755),
    (0x2757, 0x2757),
    (0x2795, 0x2797),
    (0x27B0, 0x27B0),
    (0x27BF, 0x27BF),
    (0x2B1B, 0x2B1C),
    (0x2B50, 0x2B50),
    (0x2B55, 0x2B55),
    (0x1F004, 0x1F004),
    (0x1F0CF, 0x1F0CF),
    (0x1F18E, 0x1F18E),
    (0x1F191, 0x1F19A),
    (0x1F1E6, 0x1F1FF),
    (0x1F201, 0x1F201),
    (0x1F21A, 0x1F21A),
    (0x1F22F, 0x1F22F),
    (0x1F232, 0x1F236),
    (0x1F238, 0x1F23A),
    (0x1F250, 0x1F251),
    (0x1F300, 0x1F320),
    (0x1F32D, 0x1F335),
    (0x1F337, 0x1F37C),
    (0x1F37E, 0x1F393),
    (0x1F3A0, 0x1F3CA),
    (0x1F3CF, 0x1F3D3),
    (0x1F3E0, 0x1F3F0),
    (0x1F3F4, 0x1F3F4),
    (0x1F3F8, 0x1F43E),
    (0x1F440, 0x1F440),
    (0x1F442, 0x1F4FC),
    (0x1F4FF, 0x1F53D),
    (0x1F54B, 0x1F54E),
    (0x1F550, 0x1F567),
    (0x1F57A, 0x1F57A),
    (0x1F595, 0x1F596),
    (0x1F5A4, 0x1F5A4),
    (0x1F5FB, 0x1F64F),
    (0x1F680, 0x1F6C5),
    (0x1F6CC, 0x1F6CC),
    (0x1F6D0, 0x1F6D2),
    (0x1F6D5, 0x1F6D8),
    (0x1F6DC, 0x1F6DF),
    (0x1F6EB, 0x1F6EC),
    (0x1F6F4, 0x1F6FC),
    (0x1F7E0, 0x1F7EB),
    (0x1F7F0, 0x1F7F0),
    (0x1F90C, 0x1F93A),
    (0x1F93C, 0x1F945),
    (0x1F947, 0x1F9FF),
    (0x1FA70, 0x1FA7C),
    (0x1FA80, 0x1FA8A),
    (0x1FA8E, 0x1FAC6),
    (0x1FAC8, 0x1FAC8),
    (0x1FACD, 0x1FADC),
    (0x1FADF, 0x1FAEA),
    (0x1FAEF, 0x1FAF8),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_sorted_and_holds_what_was_generated() {
        let mut count = 0;
        for (index, &(first, last)) in EMOJI_PRESENTATION.iter().enumerate() {
            assert!(first <= last);
            if let Some(&(next, _)) = EMOJI_PRESENTATION.get(index + 1) {
                assert!(last + 1 < next, "{last:#X} touches {next:#X}");
            }
            count += last - first + 1;
        }
        assert_eq!(count, 1219);
    }

    #[test]
    fn the_ends_of_ranges_are_inside_them() {
        for ch in ['\u{231A}', '\u{231B}', '\u{2705}', '\u{26A1}', '\u{1F600}'] {
            assert!(is_emoji_presentation(ch), "{ch:?}");
        }
        for &(first, last) in &EMOJI_PRESENTATION {
            for (code, inside) in [
                (first, true),
                (last, true),
                (first - 1, false),
                (last + 1, false),
            ] {
                let found = char::from_u32(code).is_some_and(is_emoji_presentation);
                assert_eq!(found, inside, "{code:#X}");
            }
        }
        for ch in ['\0', 'a', '#', '1', '\u{2319}', '\u{231C}', '\u{10FFFF}'] {
            assert!(!is_emoji_presentation(ch), "{ch:?}");
        }
    }

    /// Characters Claude Code draws that have an emoji form but are text unless
    /// a selector says otherwise.
    #[test]
    fn symbols_are_text_until_a_selector_asks_for_emoji() {
        for ch in [
            '\u{23FA}', '\u{2733}', '\u{2736}', '\u{26A0}', '\u{263A}', '\u{2764}', '\u{2714}',
            '\u{23F5}', '\u{23F8}', '\u{2722}', '\u{273B}', '\u{273D}', '\u{23BF}', '\u{276F}',
        ] {
            assert_eq!(presentation(ch, []), Presentation::Text, "{ch:?}");
            assert_eq!(
                presentation(ch, ['\u{FE0F}']),
                Presentation::Emoji,
                "{ch:?}"
            );
        }
        assert_eq!(presentation('\u{2705}', []), Presentation::Emoji);
        assert_eq!(presentation('\u{2705}', ['\u{FE0E}']), Presentation::Text);
        // A keycap: the selector is not the only attached character.
        assert_eq!(
            presentation('1', ['\u{FE0F}', '\u{20E3}']),
            Presentation::Keycap
        );
        assert_eq!(presentation('1', ['\u{20E3}']), Presentation::Text);
        assert_eq!(presentation('e', ['\u{301}']), Presentation::Text);
    }

    /// Regression: U+20E3 after any base made a keycap, which skips the check
    /// that the glyph has colours at all.
    #[test]
    fn only_keycap_bases_make_a_keycap() {
        let keycap = ['\u{FE0F}', '\u{20E3}'];
        for ch in "#*0123456789".chars() {
            assert_eq!(presentation(ch, keycap), Presentation::Keycap, "{ch:?}");
        }
        for ch in ['a', ' ', '/', ':', '+', '\u{FF11}', '\u{26A0}'] {
            assert_eq!(presentation(ch, keycap), Presentation::Emoji, "{ch:?}");
            assert_eq!(presentation(ch, ['\u{20E3}']), Presentation::Text, "{ch:?}");
        }
        assert_eq!(
            presentation('\u{2705}', ['\u{20E3}']),
            Presentation::Emoji,
            "the default of the base still holds"
        );
    }
}
