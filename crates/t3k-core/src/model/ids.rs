//! Identifiers of windows, tabs, panes and splits.
//!
//! They are `u32`s that grow and are never used again within a process, so a
//! late message about a closed pane finds nothing instead of another pane. In
//! text they are a prefix and the number: `w1`, `t3`, `p12`, `s4`. The text is
//! canonical: one spelling per identifier.

use std::fmt;
use std::marker::PhantomData;
use std::num::NonZeroU32;
use std::str::FromStr;

/// An identifier type that [`Ids`] can hand out.
pub trait Id: Copy {
    /// What the identifier starts with in text.
    const PREFIX: char;

    /// The identifier with this number; `None` for zero.
    fn from_raw(raw: u32) -> Option<Self>;
}

/// A text that is not an identifier of the expected kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseIdError {
    /// The prefix that was expected.
    pub prefix: char,
}

impl fmt::Display for ParseIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expected an identifier like {}1", self.prefix)
    }
}

impl std::error::Error for ParseIdError {}

/// The number after `prefix`: digits only, no sign, no leading zero, not zero
/// and within `u32`.
fn parse_number(text: &str, prefix: char) -> Result<NonZeroU32, ParseIdError> {
    text.strip_prefix(prefix)
        // `u32::from_str` alone would accept a leading `+`.
        .filter(|digits| !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
        .ok_or(ParseIdError { prefix })
}

macro_rules! identifier {
    ($(#[$doc:meta])* $name:ident, $prefix:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(NonZeroU32);

        impl $name {
            /// The identifier with this number; `None` for zero. For numbers
            /// that travelled as plain integers, such as in a window message.
            pub const fn new(raw: u32) -> Option<Self> {
                match NonZeroU32::new(raw) {
                    Some(raw) => Some(Self(raw)),
                    None => None,
                }
            }

            /// The number, never zero.
            pub const fn get(self) -> u32 {
                self.0.get()
            }
        }

        impl Id for $name {
            const PREFIX: char = $prefix;

            fn from_raw(raw: u32) -> Option<Self> {
                Self::new(raw)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}{}", $prefix, self.0)
            }
        }

        impl FromStr for $name {
            type Err = ParseIdError;

            fn from_str(text: &str) -> Result<Self, ParseIdError> {
                parse_number(text, $prefix).map(Self)
            }
        }
    };
}

identifier!(
    /// A window of the application.
    WindowId,
    'w'
);
identifier!(
    /// A tab of a window.
    TabId,
    't'
);
identifier!(
    /// A pane: one shell and its screen.
    PaneId,
    'p'
);
identifier!(
    /// A split of a tab's tree. Unique within its tree only, and not part of
    /// any interface outside the program.
    SplitId,
    's'
);

/// Hands out the identifiers of one kind: 1, 2, 3 and so on, none twice. Once
/// `u32::MAX` has been given there are no more; it never wraps.
///
/// A copy would hand out the same identifiers again, so clone it only along
/// with everything that holds them.
#[derive(Debug, Clone)]
pub struct Ids<T> {
    last: u32,
    kind: PhantomData<fn() -> T>,
}

impl<T: Id> Ids<T> {
    pub const fn new() -> Self {
        Self::starting_after(0)
    }

    /// For identifiers that exist already: the next one is above `last`.
    pub(crate) const fn starting_after(last: u32) -> Self {
        Self {
            last,
            kind: PhantomData,
        }
    }

    /// The next identifier, or `None` when they are used up.
    pub fn allocate(&mut self) -> Option<T> {
        let next = self.last.checked_add(1)?;
        let id = T::from_raw(next)?;
        self.last = next;
        Some(id)
    }
}

impl<T: Id> Default for Ids<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_shown_with_their_prefix_and_read_back() {
        let pane = PaneId::new(12).expect("not zero");
        assert_eq!(pane.to_string(), "p12");
        assert_eq!("p12".parse(), Ok(pane));
        assert_eq!(pane.get(), 12);
        assert_eq!("w1".parse::<WindowId>().map(WindowId::get), Ok(1));
        assert_eq!("t3".parse::<TabId>().map(TabId::get), Ok(3));
        assert_eq!("s4".parse::<SplitId>().map(SplitId::get), Ok(4));
        assert_eq!(
            "p4294967295".parse::<PaneId>().map(PaneId::get),
            Ok(u32::MAX)
        );
        assert!(PaneId::new(0).is_none());
    }

    #[test]
    fn anything_else_is_refused() {
        for text in [
            "",
            "p",
            "12",
            "t12",
            "P12",
            "p0",
            "p012",
            "p+1",
            "p-1",
            " p1",
            "p1 ",
            "p 1",
            "p1x",
            "pp1",
            "p4294967296",
            "p99999999999999999999",
            "p\u{661}",
        ] {
            assert_eq!(
                text.parse::<PaneId>(),
                Err(ParseIdError { prefix: 'p' }),
                "{text:?}"
            );
        }
        assert!("p1".parse::<TabId>().is_err());
    }

    #[test]
    fn identifiers_grow_and_run_out_instead_of_wrapping() {
        let mut ids = Ids::<PaneId>::new();
        assert_eq!(ids.allocate(), PaneId::new(1));
        assert_eq!(ids.allocate(), PaneId::new(2));

        let mut ids = Ids::<TabId>::starting_after(u32::MAX - 1);
        assert_eq!(ids.allocate(), TabId::new(u32::MAX));
        assert_eq!(ids.allocate(), None);
        assert_eq!(ids.allocate(), None);
    }
}
