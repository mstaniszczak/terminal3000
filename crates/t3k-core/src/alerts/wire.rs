//! What carries one event from the process of a hook to the terminal: the pane
//! it is about, the token that proves it comes from that pane, the run of the
//! application, the time the hook started and the line of
//! [`reduce`](super::reduce), separated by single spaces.
//!
//! ```text
//! p12 6f1c…9a0e 4321-1dc0ffee 1767000000123 {"hook_event_name":"Stop"}
//! ```

use std::fmt;

use super::hook::MAX_REDUCED_BYTES;

/// Random bytes of a token.
pub const TOKEN_BYTES: usize = 16;
/// The longest pane, token or instance of an envelope.
pub const MAX_FIELD_BYTES: usize = 64;
/// The longest line [`Envelope::to_line`] returns: three fields, a time of up
/// to twenty digits, the event and four spaces.
pub const MAX_ENVELOPE_BYTES: usize = 3 * MAX_FIELD_BYTES + 20 + MAX_REDUCED_BYTES + 4;

/// The secret of one pane: random bytes in hexadecimal. Its `Debug` form shows
/// nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl Token {
    /// The token of bytes from a secure random source.
    pub fn from_random(bytes: [u8; TOKEN_BYTES]) -> Self {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let digits = bytes.iter().flat_map(|byte| [byte >> 4, byte & 0xf]);
        Self(
            digits
                .map(|digit| char::from(DIGITS[usize::from(digit)]))
                .collect(),
        )
    }

    /// As the pane is told it.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether `given` is this token. The time it takes does not tell how much
    /// of it is right.
    pub fn matches(&self, given: &str) -> bool {
        let own = self.0.as_bytes();
        let given = given.as_bytes();
        if given.len() != own.len() {
            return false;
        }
        let difference = own
            .iter()
            .zip(given)
            .fold(0, |difference, (a, b)| difference | (a ^ b));
        std::hint::black_box(difference) == 0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

/// One event on its way. It has no `Debug`, as it holds a token.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Envelope<'a> {
    /// The pane, such as `p12`.
    pub pane: &'a str,
    pub token: &'a str,
    /// The run of the application that started the pane.
    pub instance: &'a str,
    /// When the hook started, in milliseconds since the Unix epoch.
    pub at: u64,
    /// The line of [`reduce`](super::reduce).
    pub event: &'a str,
}

/// Whether `text` can be a pane, token or instance of an envelope.
fn is_field(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_FIELD_BYTES && text.bytes().all(|b| b.is_ascii_graphic())
}

fn is_event(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_REDUCED_BYTES && !text.contains(['\n', '\r'])
}

impl<'a> Envelope<'a> {
    /// The envelope as one line, without a line end. `None` when a part of it
    /// cannot be written so that [`Envelope::parse`] reads it back.
    pub fn to_line(&self) -> Option<String> {
        let fields = [self.pane, self.token, self.instance];
        (fields.into_iter().all(is_field) && is_event(self.event)).then(|| {
            format!(
                "{} {} {} {} {}",
                self.pane, self.token, self.instance, self.at, self.event
            )
        })
    }

    /// Reads a line of [`Envelope::to_line`]; `None` for anything else.
    pub fn parse(line: &'a str) -> Option<Self> {
        let mut parts = line.splitn(5, ' ');
        let mut field = || parts.next().filter(|text| is_field(text));
        let (pane, token, instance) = (field()?, field()?, field()?);
        let at = parts.next()?;
        // `u64::from_str` alone would accept a leading `+`.
        let at = at.bytes().all(|b| b.is_ascii_digit()).then_some(at)?;
        let at = at.parse().ok()?;
        let event = parts.next().filter(|text| is_event(text))?;
        Some(Self {
            pane,
            token,
            instance,
            at,
            event,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVENT: &str = r#"{"hook_event_name":"Stop","last_assistant_message":"a b"}"#;

    fn envelope() -> Envelope<'static> {
        Envelope {
            pane: "p12",
            token: "00ff",
            instance: "4321-1dc0ffee",
            at: 1_767_000_000_123,
            event: EVENT,
        }
    }

    #[test]
    fn a_line_reads_back_with_the_spaces_of_the_event() {
        let line = envelope().to_line().expect("a line");
        assert_eq!(
            line,
            format!("p12 00ff 4321-1dc0ffee 1767000000123 {EVENT}")
        );
        assert!(Envelope::parse(&line) == Some(envelope()));
    }

    #[test]
    fn what_is_no_envelope_is_not_read() {
        for line in [
            "",
            "p1",
            "p1 t i",
            "p1 t i 5",
            "p1 t i 5 ",
            "p1  t i 5 {}",
            " p1 t i 5 {}",
            "p1 t i x {}",
            "p1 t i +5 {}",
            "p1 t i -5 {}",
            "p1 t i  {}",
            "p1 t i 99999999999999999999 {}",
            "p1 t\ti i 5 {}",
            "p1 ż i 5 {}",
            "p1 t i 5 {}\n{}",
            r#"{"v":1,"id":"c1","action":"focus"}"#,
        ] {
            assert!(Envelope::parse(line).is_none(), "{line:?}");
        }
        let long = "x".repeat(MAX_FIELD_BYTES + 1);
        assert!(Envelope::parse(&format!("{long} t i 5 {{}}")).is_none());
        let event = "x".repeat(MAX_REDUCED_BYTES + 1);
        assert!(Envelope::parse(&format!("p1 t i 5 {event}")).is_none());
    }

    #[test]
    fn a_part_that_would_not_read_back_is_not_written() {
        let whole = envelope();
        for broken in [
            Envelope { pane: "", ..whole },
            Envelope {
                token: "a b",
                ..whole
            },
            Envelope {
                instance: "a\nb",
                ..whole
            },
            Envelope { event: "", ..whole },
            Envelope {
                event: "{\r\n}",
                ..whole
            },
        ] {
            assert!(broken.to_line().is_none());
        }
    }

    /// The limit of the transport is made of this.
    #[test]
    fn the_longest_envelope_is_within_its_limit() {
        let field = "f".repeat(MAX_FIELD_BYTES);
        let event = "e".repeat(MAX_REDUCED_BYTES);
        let line = Envelope {
            pane: &field,
            token: &field,
            instance: &field,
            at: u64::MAX,
            event: &event,
        }
        .to_line()
        .expect("a line");
        assert_eq!(line.len(), MAX_ENVELOPE_BYTES);
        assert!(Envelope::parse(&line).is_some());
    }

    #[test]
    fn a_token_is_its_bytes_in_hexadecimal_and_matches_only_itself() {
        let mut bytes = [0u8; TOKEN_BYTES];
        bytes[0] = 0x01;
        bytes[TOKEN_BYTES - 1] = 0xfe;
        let token = Token::from_random(bytes);
        assert_eq!(token.as_str(), "010000000000000000000000000000fe");
        assert!(token.matches("010000000000000000000000000000fe"));
        for other in [
            "",
            "010000000000000000000000000000f",
            "010000000000000000000000000000ff",
            "110000000000000000000000000000fe",
            "010000000000000000000000000000fe0",
            "010000000000000000000000000000FE",
        ] {
            assert!(!token.matches(other), "{other}");
        }
        assert_eq!(format!("{token:?}"), "Token(..)");
        assert!(is_field(token.as_str()));
    }
}
