//! Where the events of the Claude Code sessions in the panes arrive. A hook
//! sends an event over the control pipe; its thread keeps it, and a turn of the
//! loop takes all that wait, checks each against the pane it names and hands it
//! to [`App::hook_event`].
//!
//! An event counts only if it is of this run of the application, about a pane
//! that is there, and shows the secret of that pane. Any other is dropped, and
//! its sender is told nothing of why.

use std::collections::VecDeque;

use t3k_core::alerts::{Envelope, Token};
use t3k_core::model::PaneId;

use super::App;

/// Delivered events kept for the developer report.
const KEPT: usize = 64;
/// How much of the line of each is kept, in bytes: a line can hold the end of a
/// long answer.
const KEPT_BYTES: usize = 512;

/// Why an event is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rejected {
    /// Not an envelope of an event.
    Unreadable,
    /// Of another run of the application.
    WrongInstance,
    /// The pane is not there, or not any more.
    UnknownPane,
    WrongToken,
}

/// The pane, time and line of the event in `envelope`. `token_of` says what the
/// secret of a pane is, and nothing for a pane that is not there.
fn checked<'a, 't>(
    envelope: &'a str,
    instance: &str,
    token_of: impl FnOnce(PaneId) -> Option<&'t Token>,
) -> Result<(PaneId, u64, &'a str), Rejected> {
    let envelope = Envelope::parse(envelope).ok_or(Rejected::Unreadable)?;
    if envelope.instance != instance {
        return Err(Rejected::WrongInstance);
    }
    let pane: PaneId = envelope.pane.parse().map_err(|_| Rejected::UnknownPane)?;
    let token = token_of(pane).ok_or(Rejected::UnknownPane)?;
    if !token.matches(envelope.token) {
        return Err(Rejected::WrongToken);
    }
    Ok((pane, envelope.at, envelope.event))
}

/// What became of the events so far, for the developer report. No token is in
/// it.
#[derive(Debug, Default)]
pub struct Record {
    pub delivered: u64,
    /// The last [`KEPT`] delivered: pane, time of the hook and the start of the
    /// line.
    recent: VecDeque<(PaneId, u64, String)>,
    pub unreadable: u64,
    pub wrong_instance: u64,
    pub unknown_pane: u64,
    pub wrong_token: u64,
    /// Pushed out of the queue of the pipe before the loop took them.
    pub overflowed: u64,
}

impl Record {
    pub fn recent(&self) -> impl Iterator<Item = (PaneId, u64, &str)> {
        self.recent
            .iter()
            .map(|(pane, at, line)| (*pane, *at, line.as_str()))
    }

    fn keep(&mut self, pane: PaneId, at: u64, line: &str) {
        self.delivered += 1;
        if self.recent.len() == KEPT {
            self.recent.pop_front();
        }
        let mut end = line.len().min(KEPT_BYTES);
        while !line.is_char_boundary(end) {
            end -= 1;
        }
        self.recent.push_back((pane, at, line[..end].to_owned()));
    }

    fn reject(&mut self, why: Rejected) {
        let count = match why {
            Rejected::Unreadable => &mut self.unreadable,
            Rejected::WrongInstance => &mut self.wrong_instance,
            Rejected::UnknownPane => &mut self.unknown_pane,
            Rejected::WrongToken => &mut self.wrong_token,
        };
        *count += 1;
    }
}

/// What the application keeps of the events.
#[derive(Debug, Default)]
pub(super) struct Events {
    record: Record,
    /// Those being handed out; kept so that taking them allocates nothing.
    taken: VecDeque<String>,
}

impl App {
    /// Takes all events that wait, in the order they came.
    pub(super) fn take_events(&mut self) {
        let Some(serving) = &self.serving else {
            return;
        };
        let mut taken = std::mem::take(&mut self.events.taken);
        self.events.record.overflowed += serving.take_events(&mut taken);
        for envelope in taken.drain(..) {
            let token_of = |pane| {
                let mut windows = self.win.iter();
                let slot = windows.find_map(|window| window.panes.get(pane))?;
                slot.token.as_ref()
            };
            match checked(&envelope, self.host.instance(), token_of) {
                Ok((pane, at, line)) => self.hook_event(pane, at, line),
                Err(why) => self.events.record.reject(why),
            }
        }
        self.events.taken = taken;
    }

    /// Where an event of a pane's Claude Code session arrives: `at` is when its
    /// hook started, in milliseconds since the Unix epoch, and `line` is what
    /// [`t3k_core::alerts::Event::parse`] reads. The pane is there and the
    /// event is its own.
    pub(super) fn hook_event(&mut self, pane: PaneId, at: u64, line: &str) {
        self.events.record.keep(pane, at, line);
        self.alert_event(pane, at, line);
    }

    /// What became of the events, for the developer commands.
    pub fn event_record(&self) -> &Record {
        &self.events.record
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(number: u32) -> PaneId {
        PaneId::new(number).expect("not zero")
    }

    fn token(byte: u8) -> Token {
        Token::from_random([byte; t3k_core::alerts::TOKEN_BYTES])
    }

    fn envelope(pane: &str, token: &Token, instance: &str) -> String {
        Envelope {
            pane,
            token: token.as_str(),
            instance,
            at: 5,
            event: "{}",
        }
        .to_line()
        .expect("a line")
    }

    #[test]
    fn only_the_event_of_a_pane_that_shows_its_token_counts() {
        let own = token(1);
        let other = token(2);
        let token_of = |id| (id == pane(3)).then_some(&own);
        let check = |line: &str| checked(line, "1-a", token_of).map(|(pane, at, _)| (pane, at));
        assert_eq!(check(&envelope("p3", &own, "1-a")), Ok((pane(3), 5)));
        for (line, why) in [
            (envelope("p3", &other, "1-a"), Rejected::WrongToken),
            (envelope("p4", &own, "1-a"), Rejected::UnknownPane),
            (envelope("p03", &own, "1-a"), Rejected::UnknownPane),
            (envelope("w3", &own, "1-a"), Rejected::UnknownPane),
            (envelope("p3", &own, "1-b"), Rejected::WrongInstance),
            ("p3".to_owned(), Rejected::Unreadable),
            (String::new(), Rejected::Unreadable),
        ] {
            assert_eq!(check(&line), Err(why), "{line}");
        }
    }

    #[test]
    fn the_record_keeps_the_last_events_and_counts_all() {
        let mut record = Record::default();
        for at in 0..KEPT as u64 + 3 {
            record.keep(pane(1), at, "{}");
        }
        assert_eq!(record.delivered, KEPT as u64 + 3);
        assert_eq!(record.recent().count(), KEPT);
        assert_eq!(record.recent().next(), Some((pane(1), 3, "{}")));
        // Of a long line only the start is kept, cut between characters.
        record.keep(pane(1), 0, &"ż".repeat(KEPT_BYTES));
        let kept = record.recent().last().expect("the last").2;
        assert_eq!(kept.len(), KEPT_BYTES);
        assert!(kept.chars().all(|c| c == 'ż'));
        record.reject(Rejected::WrongToken);
        record.reject(Rejected::WrongToken);
        record.reject(Rejected::UnknownPane);
        assert_eq!((record.wrong_token, record.unknown_pane), (2, 1));
        assert_eq!((record.unreadable, record.wrong_instance), (0, 0));
    }
}
