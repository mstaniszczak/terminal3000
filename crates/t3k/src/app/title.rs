//! The window title. A program chooses the title of its pane, so it is treated
//! as untrusted text.

use crate::branding::APP_NAME;

/// Longest part of a program's title that is shown, in characters.
const MAX_TITLE: usize = 200;

/// Characters that reorder or hide the text around them.
pub(super) fn is_direction_control(ch: char) -> bool {
    matches!(ch, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// The title of the window: that of the pane, cleaned up, and the name of the
/// program. `problem` replaces the former while something is wrong with the
/// window itself and cannot be drawn into it.
pub fn window_title(pane: Option<&str>, problem: Option<&str>) -> String {
    let text = problem.or(pane).unwrap_or_default();
    let cleaned: String = text
        .chars()
        .filter(|&ch| !ch.is_control() && !is_direction_control(ch))
        .take(MAX_TITLE)
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        APP_NAME.to_owned()
    } else {
        format!("{cleaned} - {APP_NAME}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_cleaned_and_bounded() {
        assert_eq!(window_title(None, None), APP_NAME);
        assert_eq!(window_title(Some(" \x07\r\n "), None), APP_NAME);
        assert_eq!(
            window_title(Some("a\x1b]0;b\x07\u{202E}c\u{9b}"), None),
            format!("a]0;bc - {APP_NAME}")
        );
        let long = window_title(Some(&"ż".repeat(10_000)), None);
        assert_eq!(
            long.chars().count(),
            MAX_TITLE + APP_NAME.len() + " - ".len()
        );
    }

    #[test]
    fn a_problem_takes_the_place_of_the_title() {
        assert_eq!(
            window_title(Some("shell"), Some("drawing failed")),
            format!("drawing failed - {APP_NAME}")
        );
    }
}
