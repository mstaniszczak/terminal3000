//! The hand-over of a request, which makes sure that the sender and the program
//! never both think that the other does what was asked, or that they do.
//!
//! ```text
//! sender                      program
//! request line + MARK  ----->
//!                      <----- WAIT     (at once, then every interval)
//!                      <----- READY    (the program is about to do it)
//! GO                   ----->
//!                      <----- WAIT     (every interval, while it is done)
//!                      <----- reply
//! ```
//!
//! The program acts only once it has read [`GO`], and the sender commits itself
//! by sending it. Until then the sender may give up at any moment by closing its
//! end, and whatever it does instead cannot be done twice; and a connection that
//! is lost before has left nothing done. From then on the sender never does the
//! work itself, unless the program says that it did none: the reply `busy` or
//! `closing`, which it sends without waiting for anything.
//!
//! All this holds once the sender has heard a line of the hand-over. Before that
//! it cannot tell the program from one that knows nothing of the hand-over and
//! may be acting already, so a loss then counts as one that may have been acted
//! on. The program sends [`WAIT`] as soon as it has the request, which keeps
//! that time short.
//!
//! A request without [`MARK`] is answered with the reply line alone, and is
//! acted on without a `GO`. The mark is white space to a reader of the request,
//! so a program that knows nothing of it replies at once in that way.
//!
//! An event is a third kind of line, which nobody waits to have acted on:
//!
//! ```text
//! sender                      program
//! EVENT + event     ----->
//!                   <-----    EVENT_TAKEN   (at once, by the pipe thread)
//! ```
//!
//! No request starts like it: a request is a JSON object. So a program that
//! knows nothing of events takes the line for a request that cannot be read,
//! says so to the sender and does nothing; or, when the sender has left before
//! the UI comes to it, drops it.

use crate::platform::types::ClientError;

/// What ends a request line whose sender takes part in the hand-over.
pub const MARK: char = '\t';
/// The program still has the request and is making progress.
pub const WAIT: &str = "+wait";
/// The program is about to act on the request and waits for [`GO`].
pub const READY: &str = "+ready";
/// The sender says to act: from here on it leaves the work to the program.
pub const GO: &str = "+go";
/// What an event line starts with.
pub const EVENT: &str = "+event ";
/// The program has the event.
pub const EVENT_TAKEN: &str = "+ok";

/// What the sender does after a line of the program.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// Wait for the next line, with the full patience again.
    Wait,
    /// Send [`GO`], then wait.
    Go,
    /// The line is the reply.
    Reply,
}

/// The sender's side of one hand-over.
#[derive(Debug, Default)]
pub struct Sender {
    /// A line of the hand-over has come: the program takes part.
    heard: bool,
    committed: bool,
}

impl Sender {
    pub fn hear(&mut self, line: &str) -> Next {
        self.heard |= line == WAIT || line == READY;
        match line {
            WAIT => Next::Wait,
            READY if !self.committed => Next::Go,
            READY => Next::Wait,
            _ => Next::Reply,
        }
    }

    /// [`GO`] has been written.
    pub fn went(&mut self) {
        self.committed = true;
    }

    /// What it means that no reply came: of a program that takes part and was
    /// not sent `GO`, that nothing was done, whatever became of the connection.
    pub fn lost(&self, error: ClientError) -> ClientError {
        let untouched = self.heard && !self.committed;
        match error {
            ClientError::Dropped if untouched => ClientError::NotSent,
            ClientError::TimedOut if untouched => ClientError::Silent,
            ClientError::Failed(why) if untouched => ClientError::Other(why),
            error => error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_keeps_a_sender_waiting_and_ready_commits_it_once() {
        let mut sender = Sender::default();
        assert_eq!(sender.hear(WAIT), Next::Wait);
        assert_eq!(sender.hear(WAIT), Next::Wait);
        assert_eq!(sender.hear(READY), Next::Go);
        sender.went();
        assert_eq!(sender.hear(READY), Next::Wait);
        assert_eq!(sender.hear(WAIT), Next::Wait);
        assert_eq!(sender.hear(r#"{"v":1}"#), Next::Reply);
    }

    #[test]
    fn without_go_nothing_was_done_however_the_wait_ends() {
        let mut sender = Sender::default();
        assert_eq!(sender.hear(WAIT), Next::Wait);
        assert_eq!(sender.lost(ClientError::Dropped), ClientError::NotSent);
        assert_eq!(sender.lost(ClientError::TimedOut), ClientError::Silent);
        let lost = sender.lost(ClientError::Failed("why".to_owned()));
        assert!(lost.nothing_was_sent(), "{lost:?}");
    }

    /// Regression: a program that knows nothing of the hand-over acts on a
    /// request at once, and was reported as having done nothing.
    #[test]
    fn before_any_line_it_is_not_known_whether_it_was_acted_on() {
        let sender = Sender::default();
        for error in [ClientError::Dropped, ClientError::TimedOut] {
            let lost = sender.lost(error.clone());
            assert_eq!(lost, error);
            assert!(!lost.nothing_was_sent());
        }
    }

    #[test]
    fn after_go_a_lost_reply_may_have_been_acted_on() {
        let mut sender = Sender::default();
        assert_eq!(sender.hear(READY), Next::Go);
        sender.went();
        for error in [ClientError::Dropped, ClientError::TimedOut] {
            let lost = sender.lost(error.clone());
            assert_eq!(lost, error);
            assert!(!lost.nothing_was_sent());
        }
    }
}
