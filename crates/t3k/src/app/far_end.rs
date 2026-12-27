//! The shell at the far end of a remote session, which cannot be seen from
//! here: what the user is asked about it, which keys answer and how long the
//! answer holds.

use t3k_core::foreground::Session;
use t3k_core::quote::Target;

/// What the user said reads the typed text at the far end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FarShell {
    /// bash, zsh, fish or another shell of their kind.
    Linux,
    PowerShell,
    Cmd,
}

/// The question, longest wording first. The shortest one fits the narrowest
/// pane a split makes.
pub const QUESTION: [&str; 7] = [
    "Shell at the far end? L = Linux, P = PowerShell, C = cmd, Esc = cancel",
    "Shell at the far end? L = Linux, P = PowerShell, C = cmd",
    "Far shell? L = Linux, P = PowerShell, C = cmd",
    "L = Linux, P = PowerShell, C = cmd",
    "Shell? L/P/C, Esc = cancel",
    "Shell? L/P/C",
    "L/P/C?",
];

/// What the zone that pastes says while no answer is remembered.
pub const ASKS: &str = "asks which shell is at the far end";

impl FarShell {
    /// The shell the key with this virtual key code answers with.
    pub fn of_key(vk: u16) -> Option<Self> {
        match u8::try_from(vk) {
            Ok(b'L') => Some(Self::Linux),
            Ok(b'P') => Some(Self::PowerShell),
            Ok(b'C') => Some(Self::Cmd),
            _ => None,
        }
    }

    /// How a path is written for it.
    pub fn target(self) -> Target {
        match self {
            Self::Linux => Target::FarPosix,
            Self::PowerShell => Target::PowerShell,
            Self::Cmd => Target::Cmd,
        }
    }

    /// What the zone that pastes says while this answer is remembered.
    pub fn note(self) -> &'static str {
        match self {
            Self::Linux => "for a Linux shell at the far end",
            Self::PowerShell => "for PowerShell at the far end",
            Self::Cmd => "for cmd at the far end",
        }
    }

    /// Its name in the reports of the developer commands.
    pub fn name(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::PowerShell => "powershell",
            Self::Cmd => "cmd",
        }
    }
}

/// The answer, which holds for one run of the remote program and no other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answered {
    pub session: Session,
    pub shell: FarShell,
}

impl Answered {
    /// What is kept of an answer now that `session` was found in front: an
    /// answer about another one, or with none there, is forgotten.
    pub fn still(kept: Option<Self>, session: Option<Session>) -> Option<Self> {
        kept.filter(|answered| Some(answered.session) == session)
    }
}

/// What the zone that pastes says of the far end for a pane in which `session`
/// is in front; `None` where there is no far end.
pub fn note(kept: Option<Answered>, session: Option<Session>) -> Option<&'static str> {
    session?;
    Some(Answered::still(kept, session).map_or(ASKS, |answered| answered.shell.note()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Session = Session {
        id: 7,
        created: 100,
    };

    #[test]
    fn three_letters_answer() {
        for (key, shell) in [
            (b'L', Some(FarShell::Linux)),
            (b'P', Some(FarShell::PowerShell)),
            (b'C', Some(FarShell::Cmd)),
            (b'N', None),
            (b'Y', None),
            (0x0D, None),
            (0x1B, None),
        ] {
            assert_eq!(FarShell::of_key(u16::from(key)), shell, "{key}");
        }
        // Not by the low byte of another key.
        assert_eq!(FarShell::of_key(0x100 + u16::from(b'L')), None);
    }

    #[test]
    fn the_narrowest_pane_still_names_the_keys() {
        let widths: Vec<usize> = QUESTION.iter().map(|text| text.len()).collect();
        assert!(widths.is_sorted_by(|a, b| a > b), "{widths:?}");
        assert_eq!(QUESTION.last(), Some(&"L/P/C?"));
    }

    #[test]
    fn an_answer_holds_for_one_run_of_one_program() {
        let kept = Some(Answered {
            session: ONE,
            shell: FarShell::Cmd,
        });
        assert_eq!(Answered::still(kept, Some(ONE)), kept);
        assert_eq!(note(kept, Some(ONE)), Some("for cmd at the far end"));
        for other in [
            Some(Session { id: 8, ..ONE }),
            // The same identifier, taken by a later program.
            Some(Session {
                created: 101,
                ..ONE
            }),
            None,
        ] {
            assert_eq!(Answered::still(kept, other), None, "{other:?}");
            assert_eq!(note(kept, other), other.map(|_| ASKS), "{other:?}");
        }
        assert_eq!(note(None, Some(ONE)), Some(ASKS));
        assert_eq!(note(None, None), None);
    }
}
