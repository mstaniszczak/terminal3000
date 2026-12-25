//! Focus reports (xterm ctlseqs, "FocusIn/FocusOut").

use alacritty_terminal::term::TermMode;

/// `CSI I` or `CSI O`, only for a program that enabled focus reporting.
pub fn encode_focus(focused: bool, mode: TermMode) -> Option<&'static [u8]> {
    if !mode.contains(TermMode::FOCUS_IN_OUT) {
        return None;
    }
    Some(if focused { b"\x1b[I" } else { b"\x1b[O" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_focus_only_when_the_mode_is_set() {
        let on = TermMode::default() | TermMode::FOCUS_IN_OUT;
        let cases: &[(bool, TermMode, Option<&[u8]>)] = &[
            (true, on, Some(b"\x1b[I")),
            (false, on, Some(b"\x1b[O")),
            (true, TermMode::default(), None),
            (false, TermMode::default(), None),
        ];
        for &(focused, mode, expected) in cases {
            assert_eq!(encode_focus(focused, mode), expected, "{focused} {mode:?}");
        }
    }
}
