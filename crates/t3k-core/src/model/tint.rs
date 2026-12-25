//! The colour a user gives a tab or a pane. "No colour" is `Option::None`, not
//! a value of this type.

use std::fmt;
use std::str::FromStr;

/// A named colour of the palette, or one written as `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tint {
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Blue,
    Purple,
    Pink,
    Gray,
    /// Red, green, blue.
    Custom(u8, u8, u8),
}

/// The palette in the order menus show it.
const PALETTE: [(Tint, &str); 9] = [
    (Tint::Red, "red"),
    (Tint::Orange, "orange"),
    (Tint::Yellow, "yellow"),
    (Tint::Green, "green"),
    (Tint::Teal, "teal"),
    (Tint::Blue, "blue"),
    (Tint::Purple, "purple"),
    (Tint::Pink, "pink"),
    (Tint::Gray, "gray"),
];

const NAMES: [&str; 9] = {
    let mut names = [""; 9];
    let mut at = 0;
    while at < names.len() {
        names[at] = PALETTE[at].1;
        at += 1;
    }
    names
};

impl Tint {
    /// The names of the palette colours, in the order menus show them. Each one
    /// parses into its colour.
    pub fn names() -> &'static [&'static str] {
        &NAMES
    }

    /// Red, green, blue.
    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Red => (0xD1, 0x34, 0x38),
            Self::Orange => (0xDA, 0x6B, 0x1E),
            Self::Yellow => (0xC9, 0xA4, 0x00),
            Self::Green => (0x2E, 0x9E, 0x4F),
            Self::Teal => (0x1E, 0x9C, 0x9C),
            Self::Blue => (0x3D, 0x7D, 0xD8),
            Self::Purple => (0x8A, 0x5C, 0xD6),
            Self::Pink => (0xC9, 0x4F, 0x9B),
            Self::Gray => (0x7A, 0x7A, 0x85),
            Self::Custom(red, green, blue) => (red, green, blue),
        }
    }
}

impl fmt::Display for Tint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some((_, name)) = PALETTE.iter().find(|(tint, _)| tint == self) {
            return f.write_str(name);
        }
        let (red, green, blue) = self.rgb();
        write!(f, "#{red:02x}{green:02x}{blue:02x}")
    }
}

/// A text that is neither a palette name nor `#rrggbb`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseTintError;

impl fmt::Display for ParseTintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expected #rrggbb or one of: {}", NAMES.join(", "))
    }
}

impl std::error::Error for ParseTintError {}

/// `rrggbb`, in either case.
fn hex(digits: &str) -> Option<Tint> {
    // `from_str_radix` alone would accept a sign.
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    let [_, red, green, blue] = value.to_be_bytes();
    Some(Tint::Custom(red, green, blue))
}

impl FromStr for Tint {
    type Err = ParseTintError;

    /// Names are lower case; the digits of `#rrggbb` may be in either case.
    fn from_str(text: &str) -> Result<Self, ParseTintError> {
        match text.strip_prefix('#') {
            Some(digits) => hex(digits),
            None => PALETTE
                .iter()
                .find(|(_, name)| *name == text)
                .map(|(tint, _)| *tint),
        }
        .ok_or(ParseTintError)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palette_has_its_names_and_colours() {
        let expected = [
            ("red", 0x00D1_3438_u32),
            ("orange", 0x00DA_6B1E),
            ("yellow", 0x00C9_A400),
            ("green", 0x002E_9E4F),
            ("teal", 0x001E_9C9C),
            ("blue", 0x003D_7DD8),
            ("purple", 0x008A_5CD6),
            ("pink", 0x00C9_4F9B),
            ("gray", 0x007A_7A85),
        ];
        assert_eq!(Tint::names(), expected.map(|(name, _)| name));
        for (name, rgb) in expected {
            let tint: Tint = name.parse().expect("a palette name");
            assert!(!matches!(tint, Tint::Custom(..)), "{name}");
            assert_eq!(tint.to_string(), name);
            let [_, red, green, blue] = rgb.to_be_bytes();
            assert_eq!(tint.rgb(), (red, green, blue), "{name}");
        }
    }

    #[test]
    fn a_custom_colour_is_written_in_lower_case() {
        let tint: Tint = "#AbCd0F".parse().expect("hex");
        assert_eq!(tint, Tint::Custom(0xAB, 0xCD, 0x0F));
        assert_eq!(tint.rgb(), (0xAB, 0xCD, 0x0F));
        assert_eq!(tint.to_string(), "#abcd0f");
        assert_eq!("#abcd0f".parse(), Ok(tint));
        assert_eq!("#000000".parse(), Ok(Tint::Custom(0, 0, 0)));
    }

    #[test]
    fn anything_else_is_refused() {
        for text in [
            "",
            "#",
            "none",
            "Red",
            "grey",
            " red",
            "red ",
            "#rgb",
            "#abc",
            "abcdef",
            "#abcde",
            "#abcdef0",
            "#abcdeg",
            "#+bcdef",
            "#-bcdef",
            "#abcd\u{e9}",
            "##abcdef",
        ] {
            assert_eq!(text.parse::<Tint>(), Err(ParseTintError), "{text:?}");
        }
    }
}
