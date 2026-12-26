//! What may be the name of a tab or a pane: what the in-place editor of the
//! application keeps of one. A name is one line of visible text, in which the
//! characters that show nothing by themselves stand only where they make an
//! emoji or choose the look of the character before them.

use super::MAX_NAME_CHARS;

/// Joins the emoji around it into one.
const ZERO_WIDTH_JOINER: char = '\u{200D}';
/// Starts the flags of regions, which spell them out in tag characters.
const BLACK_FLAG: char = '\u{1F3F4}';
/// Ends such a flag.
const CANCEL_TAG: char = '\u{E007F}';

/// Controls, separators of lines and paragraphs, what reorders the text around
/// it and what only hides in it. The joiner, the variation selectors and the
/// tags of flags are not among them; where they may stand depends on what is
/// around them.
fn never(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{0600}'..='\u{0605}'
                | '\u{061C}'
                | '\u{06DD}'
                | '\u{070F}'
                | '\u{0890}'..='\u{0891}'
                | '\u{08E2}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180B}'..='\u{180F}'
                | '\u{200B}'..='\u{200C}'
                | '\u{200E}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{3164}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFFB}'
                | '\u{110BD}'
                | '\u{110CD}'
                | '\u{13430}'..='\u{1343F}'
                | '\u{1BCA0}'..='\u{1BCA3}'
                | '\u{1D173}'..='\u{1D17A}'
                | '\u{E0000}'..='\u{E001F}'
                | '\u{E0080}'..='\u{E00FF}'
                | '\u{E01F0}'..='\u{E0FFF}'
        )
}

fn is_variation_selector(c: char) -> bool {
    matches!(c, '\u{FE00}'..='\u{FE0F}' | '\u{E0100}'..='\u{E01EF}')
}

fn is_tag(c: char) -> bool {
    matches!(c, '\u{E0020}'..=CANCEL_TAG)
}

fn is_skin_tone(c: char) -> bool {
    matches!(c, '\u{1F3FB}'..='\u{1F3FF}')
}

/// The symbols and emoji a joiner can join, by the blocks they are in; neither
/// the letters of flags nor the skin tones.
fn is_pictograph(c: char) -> bool {
    matches!(
        c,
        '\u{2194}'..='\u{21AA}'
            | '\u{2300}'..='\u{27BF}'
            | '\u{2B00}'..='\u{2BFF}'
            | '\u{1F000}'..='\u{1F1E5}'
            | '\u{1F200}'..='\u{1F3FA}'
            | '\u{1F400}'..='\u{1FAFF}'
    )
}

/// The Han characters.
fn is_ideograph(c: char) -> bool {
    matches!(
        c,
        '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{3FFFF}'
    )
}

/// Whether `selector` can change how `base` looks.
fn selects(selector: char, base: char) -> bool {
    is_ideograph(base)
        || selector <= '\u{FE0F}'
            && (is_pictograph(base)
                || matches!(
                    base,
                    '0'..='9'
                        | '#'
                        | '*'
                        | '\u{00A9}'
                        | '\u{00AE}'
                        | '\u{203C}'
                        | '\u{2049}'
                        | '\u{2122}'
                        | '\u{2139}'
                        | '\u{2934}'
                        | '\u{2935}'
                        | '\u{3030}'
                        | '\u{303D}'
                        | '\u{3297}'
                        | '\u{3299}'
                ))
}

fn misplaced(c: char) -> String {
    format!(
        "U+{:04X} shows nothing here; it stands only where it makes an emoji or changes the \
         look of the character before it",
        u32::from(c)
    )
}

/// Whether `name` can be the name of a tab or a pane: 1 to
/// [`MAX_NAME_CHARS`] characters (`char`s, not what is seen as one), not
/// white space alone, without
/// control characters, line breaks, characters that reorder the text around
/// them or hide in it. A zero width joiner stands only between two emoji, a
/// variation selector only after a character it can change, and tags only as
/// the whole flag of a region.
///
/// The error says what is wrong.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("must not be empty; leave it out instead".to_owned());
    }
    if name.trim().is_empty() {
        return Err("must not be blank; leave it out instead".to_owned());
    }
    if name.chars().nth(MAX_NAME_CHARS).is_some() {
        return Err(format!("longer than {MAX_NAME_CHARS} characters"));
    }
    let mut before = None;
    // What is before ends in an emoji, with or without selector or skin tone.
    let mut emoji = false;
    // The tags of a flag have begun and its end has not come.
    let mut in_flag = false;
    for (at, c) in name.char_indices() {
        if in_flag && !is_tag(c) {
            return Err(misplaced('\u{E0020}'));
        }
        let stands = if c == ZERO_WIDTH_JOINER {
            let after = name.get(at + c.len_utf8()..).unwrap_or_default();
            emoji && after.starts_with(is_pictograph)
        } else if is_variation_selector(c) {
            before.is_some_and(|base| selects(c, base))
        } else if is_tag(c) {
            let starts = before == Some(BLACK_FLAG) && c != CANCEL_TAG;
            let stands = in_flag || starts;
            in_flag = stands && c != CANCEL_TAG;
            stands
        } else if never(c) {
            return Err(format!(
                "contains a control or invisible character (U+{:04X}); it must be one line of \
                 visible text",
                u32::from(c)
            ));
        } else {
            true
        };
        if !stands {
            return Err(misplaced(c));
        }
        emoji = is_pictograph(c) || emoji && (is_variation_selector(c) || is_skin_tone(c));
        before = Some(c);
    }
    if in_flag {
        return Err(misplaced('\u{E0020}'));
    }
    Ok(())
}
