//! Judges one OSC test case against what the tap recorded. Pure logic.

use crate::tap::{Osc, Transcript};

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

pub struct Case {
    /// Two digits; the child prints `<<Bid>>` before and `<<Aid>>` after.
    pub id: &'static str,
    pub payload: String,
    /// Terminated by `ESC \` instead of BEL.
    pub st: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Verdict {
    /// An OSC carrying this case's code reached the tap.
    pub reached: bool,
    /// Parameters and terminator are exactly what the child wrote.
    pub identical: bool,
    /// The untouched `ESC ] payload terminator` bytes are in the raw stream.
    pub raw_exact: bool,
    /// It arrived after the marker before it and before the marker after it.
    pub ordered: bool,
    /// What arrived instead, if not identical.
    pub got: Option<String>,
}

impl Case {
    pub fn markers(&self) -> (String, String) {
        (format!("<<B{}>>", self.id), format!("<<A{}>>", self.id))
    }

    fn bytes(&self) -> Vec<u8> {
        let mut bytes = vec![ESC, b']'];
        bytes.extend_from_slice(self.payload.as_bytes());
        if self.st {
            bytes.extend_from_slice(&[ESC, b'\\']);
        } else {
            bytes.push(BEL);
        }
        bytes
    }

    fn matches(&self, osc: &Osc) -> bool {
        osc.joined() == self.payload.as_bytes() && osc.bell_terminated != self.st
    }

    fn code(&self) -> &[u8] {
        self.payload
            .split(';')
            .next()
            .unwrap_or_default()
            .as_bytes()
    }

    pub fn judge(&self, transcript: &Transcript, raw: &[u8]) -> Verdict {
        let (before, after) = self.markers();
        let text = transcript.text.as_str();
        // The span of printed text between the two markers.
        let span = text.find(&before).and_then(|b| {
            let start = b + before.len();
            text[start..].find(&after).map(|a| (start, start + a))
        });
        let between = |osc: &&Osc| {
            span.is_some_and(|(start, end)| osc.text_pos >= start && osc.text_pos <= end)
        };
        let same_code = |osc: &&Osc| osc.params.first().map(Vec::as_slice) == Some(self.code());

        let in_place = transcript.oscs.iter().filter(between).find(same_code);
        // Not between the markers: it may have overtaken the text before it,
        // back to the end marker of the previous case.
        let overtook = || {
            let b = text.find(&before)?;
            let from = text[..b].rfind("<<A").unwrap_or(0);
            transcript
                .oscs
                .iter()
                .filter(|o| o.text_pos >= from && o.text_pos <= b)
                .find(same_code)
        };
        let found = in_place
            .or_else(overtook)
            .or_else(|| transcript.oscs.iter().find(|o| self.matches(o)));
        let identical = found.is_some_and(|o| self.matches(o));
        let needle = self.bytes();
        Verdict {
            reached: found.is_some(),
            identical,
            raw_exact: raw.windows(needle.len()).any(|w| w == needle),
            ordered: in_place.is_some(),
            got: found.filter(|_| !identical).map(|o| {
                let joined = o.joined();
                let head = &joined[..joined.len().min(80)];
                format!(
                    "{} bytes, bell={}: {}",
                    joined.len(),
                    o.bell_terminated,
                    head.escape_ascii()
                )
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tap::Tap;

    fn case(st: bool) -> Case {
        Case {
            id: "01",
            payload: "9;hi".to_owned(),
            st,
        }
    }

    fn judge(case: &Case, stream: &[u8]) -> Verdict {
        let mut tap = Tap::default();
        tap.feed(stream);
        case.judge(&tap.transcript, &tap.raw)
    }

    #[test]
    fn passes_an_untouched_sequence() {
        let v = judge(&case(false), b"<<B01>>\x1b]9;hi\x07<<A01>>");
        assert!(v.reached && v.identical && v.raw_exact && v.ordered);
        let v = judge(&case(true), b"<<B01>>\x1b]9;hi\x1b\\<<A01>>");
        assert!(v.reached && v.identical && v.raw_exact && v.ordered);
    }

    #[test]
    fn detects_a_sequence_that_moved_before_its_marker() {
        let v = judge(&case(false), b"\x1b]9;hi\x07<<B01>><<A01>>");
        assert!(v.reached && v.identical);
        assert!(!v.ordered);
    }

    #[test]
    fn reports_a_sequence_that_both_moved_and_changed() {
        let v = judge(&case(false), b"<<A00>>\x1b]9;ho\x07PS> <<B01>><<A01>>");
        assert!(v.reached && !v.identical && !v.ordered);
        assert!(v.got.is_some_and(|got| got.contains("9;ho")));
    }

    #[test]
    fn detects_a_rewritten_terminator() {
        let v = judge(&case(true), b"<<B01>>\x1b]9;hi\x07<<A01>>");
        assert!(v.reached && v.ordered);
        assert!(!v.identical && !v.raw_exact);
    }

    #[test]
    fn the_echo_of_a_typed_command_is_not_a_sequence() {
        let v = judge(&case(false), b"PS> t3kb '01' '9;hi'\r\n<<B01>><<A01>>");
        assert!(!v.reached && !v.identical && !v.ordered);
    }

    #[test]
    fn a_sequence_split_across_reads_is_still_seen() {
        let mut tap = Tap::default();
        for byte in b"<<B01>>\x1b]9;hi\x07<<A01>>" {
            tap.feed(&[*byte]);
        }
        let v = case(false).judge(&tap.transcript, &tap.raw);
        assert!(v.reached && v.identical && v.raw_exact && v.ordered);
    }
}
