//! Lists the distinct control sequences in a byte stream: mode sets, queries
//! and OSC codes. Plain text, colours and cursor movement are left out. Pure.

use std::collections::BTreeMap;

use vte::{Params, Parser, Perform};

#[derive(Default)]
struct Summary(BTreeMap<String, u32>);

impl Summary {
    fn add(&mut self, name: String) {
        *self.0.entry(name).or_default() += 1;
    }
}

impl Perform for Summary {
    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        // Without a marker or intermediate these are only modes and queries.
        if intermediates.is_empty() && !matches!(action, 'c' | 'h' | 'l' | 'n' | 't' | 'u') {
            return;
        }
        // Private markers come before the parameters, the rest after them.
        let (markers, tail): (Vec<u8>, Vec<u8>) = intermediates
            .iter()
            .partition(|b| (0x3c..=0x3f).contains(*b));
        let params: Vec<String> = params
            .iter()
            .map(|p| {
                let parts: Vec<String> = p.iter().map(u16::to_string).collect();
                parts.join(":")
            })
            .collect();
        self.add(format!(
            "CSI {}{}{}{action}",
            markers.escape_ascii(),
            params.join(";"),
            tail.escape_ascii()
        ));
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        // `ESC \` only terminates a string.
        if byte != b'\\' {
            self.add(format!(
                "ESC {}{}",
                intermediates.escape_ascii(),
                char::from(byte)
            ));
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        let code = params.first().copied().unwrap_or_default();
        // Titles and links can carry private text: only the code is kept, plus
        // the second field where it is a sub-command or a query.
        let second = params
            .get(1)
            .copied()
            .filter(|s| code == b"9" && s.len() <= 2 || *s == b"?");
        let mut name = format!("OSC {}", code.escape_ascii());
        if let Some(second) = second {
            name.push_str(&format!(";{}", second.escape_ascii()));
        }
        self.add(name);
    }

    fn hook(&mut self, _params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        self.add(format!("DCS {}{action}", intermediates.escape_ascii()));
    }
}

/// Sequence name to the number of times it occurred.
pub fn summarize(bytes: &[u8]) -> BTreeMap<String, u32> {
    let mut summary = Summary::default();
    Parser::new().advance(&mut summary, bytes);
    summary.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(bytes: &[u8]) -> Vec<String> {
        summarize(bytes).into_keys().collect()
    }

    #[test]
    fn keeps_modes_and_queries_with_their_markers() {
        assert_eq!(
            names(b"\x1b[>1u\x1b[?u\x1b[?2026$p\x1b[>4;2m\x1b[c\x1b[6n\x1b[?2004h\x1b[<u"),
            [
                "CSI 6n",
                "CSI <0u",
                "CSI >1u",
                "CSI >4;2m",
                "CSI ?0u",
                "CSI ?2004h",
                "CSI ?2026$p",
                "CSI 0c",
            ]
            .map(str::to_owned)
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>()
        );
    }

    #[test]
    fn drops_text_colours_and_cursor_movement() {
        assert!(names(b"hi\x1b[31m\x1b[2;3H\x1b[2J\x1b[K\r\n").is_empty());
    }

    #[test]
    fn keeps_osc_codes_but_not_their_text() {
        assert_eq!(
            names(b"\x1b]0;secret title\x07\x1b]11;?\x07\x1b]9;4;0;\x07"),
            ["OSC 0", "OSC 11;?", "OSC 9;4"]
        );
    }

    #[test]
    fn counts_repeats() {
        assert_eq!(summarize(b"\x1b[?25l\x1b[?25l")["CSI ?25l"], 2);
    }
}
