//! Bytes waiting to be written to the PTY: user input, pastes and terminal
//! replies, in the order they were produced.

use std::collections::VecDeque;

use crate::input::{PASTE_END, PASTE_START};

/// Most bytes of automatic replies that may wait to be written. A program that
/// keeps asking and never reads loses the surplus replies.
pub const REPLY_CAP: usize = 64 * 1024;

/// Capacity kept after the queue runs empty.
const KEEP_CAPACITY: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Input,
    Paste,
    Reply,
}

/// How much of a written piece was which kind of user data.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Consumed {
    pub(crate) input: usize,
    pub(crate) paste: usize,
}

/// What [`WriteQueue::interrupt_paste`] gave up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Interrupted {
    /// Bytes of the paste that had been written.
    pub(crate) sent: usize,
    /// Bytes of the paste as it was queued.
    pub(crate) total: usize,
    /// Bytes taken out of the queue.
    pub(crate) dropped: usize,
}

#[derive(Debug, Default)]
pub(crate) struct WriteQueue {
    bytes: VecDeque<u8>,
    /// Who the bytes belong to, run by run; adjacent runs are merged.
    runs: VecDeque<(Kind, usize)>,
    reply_bytes: usize,
    /// The length of the paste queued last, and whether it has the markers of a
    /// bracketed one.
    paste_len: usize,
    bracketed: bool,
}

impl WriteQueue {
    /// Queues user input. Its limit is enforced by the sender.
    pub(crate) fn push_input(&mut self, bytes: &[u8]) {
        self.push(Kind::Input, bytes);
    }

    /// Queues a paste, counted apart from typed input so that a large one does
    /// not use up the room for keys. Its limit is enforced by the sender, and so
    /// is that one paste waits at a time.
    pub(crate) fn push_paste(&mut self, bytes: &[u8]) {
        self.paste_len = bytes.len();
        self.bracketed = bytes.starts_with(PASTE_START) && bytes.ends_with(PASTE_END);
        self.push(Kind::Paste, bytes);
    }

    /// Gives up what has not been written of the paste; everything else keeps
    /// its place. What the program needs is kept: a bracketed paste that has
    /// begun is still ended, so that the program leaves paste mode, and a
    /// character written in part is completed. `None` if there was nothing to
    /// give up, as when the paste was interrupted before.
    pub(crate) fn interrupt_paste(&mut self) -> Option<Interrupted> {
        let index = self
            .runs
            .iter()
            .position(|&(kind, _)| kind == Kind::Paste)?;
        let start: usize = self.runs.iter().take(index).map(|&(_, len)| len).sum();
        let left = self.runs.get(index)?.1;
        let sent = self.paste_len.saturating_sub(left);
        // What must still be written, at the front and at the end.
        let (mut head, tail) = if sent > 0 && self.bracketed {
            (PASTE_START.len().saturating_sub(sent), PASTE_END.len())
        } else {
            (0, 0)
        };
        while sent > 0
            && head + tail < left
            && self
                .bytes
                .get(start + head)
                .is_some_and(|&b| b & 0xc0 == 0x80)
        {
            head += 1;
        }
        let dropped = left.checked_sub(head + tail).filter(|&n| n > 0)?;
        self.bytes.drain(start + head..start + head + dropped);
        if self.bytes.capacity() > KEEP_CAPACITY {
            self.bytes.shrink_to(KEEP_CAPACITY);
        }
        if head + tail == 0 {
            self.runs.remove(index);
        } else if let Some(run) = self.runs.get_mut(index) {
            run.1 = head + tail;
        }
        // What is left is a shorter paste, `sent` bytes of which are written.
        let total = std::mem::replace(&mut self.paste_len, sent + head + tail);
        Some(Interrupted {
            sent,
            total,
            dropped,
        })
    }

    /// Queues a terminal reply, or drops it whole if too many are waiting.
    pub(crate) fn push_reply(&mut self, bytes: &[u8]) -> bool {
        if bytes.len() > REPLY_CAP - self.reply_bytes {
            return false;
        }
        self.reply_bytes += bytes.len();
        self.push(Kind::Reply, bytes);
        true
    }

    fn push(&mut self, kind: Kind, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.bytes.extend(bytes);
        match self.runs.back_mut() {
            Some((last, len)) if *last == kind => *len += bytes.len(),
            _ => self.runs.push_back((kind, bytes.len())),
        }
    }

    /// The next contiguous piece to write; empty when nothing waits.
    pub(crate) fn front(&self) -> &[u8] {
        self.bytes.as_slices().0
    }

    /// Removes written bytes and returns how many of them were user data.
    pub(crate) fn consume(&mut self, written: usize) -> Consumed {
        let written = written.min(self.bytes.len());
        self.bytes.drain(..written);
        let mut left = written;
        let mut consumed = Consumed::default();
        while left > 0 {
            let Some((kind, len)) = self.runs.front_mut() else {
                break;
            };
            let taken = left.min(*len);
            match kind {
                Kind::Input => consumed.input += taken,
                Kind::Paste => consumed.paste += taken,
                Kind::Reply => self.reply_bytes -= taken,
            }
            *len -= taken;
            left -= taken;
            if *len == 0 {
                self.runs.pop_front();
            }
        }
        if self.bytes.is_empty() && self.bytes.capacity() > KEEP_CAPACITY {
            self.bytes.shrink_to(KEEP_CAPACITY);
        }
        consumed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(queue: &mut WriteQueue, step: usize) -> (Vec<u8>, usize) {
        let mut out = Vec::new();
        let mut input = 0;
        while !queue.front().is_empty() {
            let n = queue.front().len().min(step);
            out.extend_from_slice(&queue.front()[..n]);
            input += queue.consume(n).input;
        }
        (out, input)
    }

    #[test]
    fn keeps_order_and_counts_input() {
        let mut queue = WriteQueue::default();
        queue.push_input(b"ab");
        assert!(queue.push_reply(b"RR"));
        queue.push_input(b"cd");
        queue.push_input(b"ef");
        let (out, input) = drain(&mut queue, 3);
        assert_eq!(out, b"abRRcdef");
        assert_eq!(input, 6);
    }

    #[test]
    fn replies_over_the_cap_are_dropped_whole() {
        let mut queue = WriteQueue::default();
        assert!(queue.push_reply(&vec![b'r'; REPLY_CAP - 1]));
        assert!(!queue.push_reply(b"ab"));
        assert!(queue.push_reply(b"a"));
        assert!(!queue.push_reply(b"b"));
        // Input is not affected by the reply limit.
        queue.push_input(b"i");
        let (out, input) = drain(&mut queue, 1000);
        assert_eq!(out.len(), REPLY_CAP + 1);
        assert_eq!(input, 1);
        assert!(queue.push_reply(b"again"));
    }

    #[test]
    fn pastes_keep_their_place_and_are_counted_apart() {
        let mut queue = WriteQueue::default();
        queue.push_input(b"ab");
        queue.push_paste(b"PASTE");
        queue.push_input(b"c");
        let mut out = Vec::new();
        let mut total = Consumed::default();
        while !queue.front().is_empty() {
            let n = queue.front().len().min(4);
            out.extend_from_slice(&queue.front()[..n]);
            let consumed = queue.consume(n);
            total.input += consumed.input;
            total.paste += consumed.paste;
        }
        assert_eq!(out, b"abPASTEc");
        assert_eq!(total, Consumed { input: 3, paste: 5 });
    }

    /// What comes out after `sent` bytes were written of "before", `paste` and
    /// "after" and the paste was then interrupted.
    fn interrupted(paste: &[u8], sent: usize) -> (Vec<u8>, Option<Interrupted>) {
        let mut queue = WriteQueue::default();
        queue.push_input(b"ab");
        queue.push_paste(paste);
        queue.push_input(b"cd\x03");
        let mut out = Vec::new();
        let mut before = 2 + sent;
        while before > 0 {
            let n = queue.front().len().min(before);
            out.extend_from_slice(&queue.front()[..n]);
            queue.consume(n);
            before -= n;
        }
        let cut = queue.interrupt_paste();
        let (rest, _) = drain(&mut queue, 3);
        out.extend(rest);
        (out, cut)
    }

    #[test]
    fn an_interrupted_paste_that_has_not_begun_is_gone_whole() {
        for paste in [&b"PASTE"[..], b"\x1b[200~PASTE\x1b[201~"] {
            let (out, cut) = interrupted(paste, 0);
            assert_eq!(out, b"abcd\x03");
            let all = paste.len();
            assert_eq!(
                cut,
                Some(Interrupted {
                    sent: 0,
                    total: all,
                    dropped: all
                })
            );
        }
    }

    #[test]
    fn an_interrupted_plain_paste_stops_where_it_is() {
        let (out, cut) = interrupted(b"PASTE", 2);
        assert_eq!(out, b"abPAcd\x03");
        assert_eq!(
            cut,
            Some(Interrupted {
                sent: 2,
                total: 5,
                dropped: 3
            })
        );
    }

    #[test]
    fn an_interrupted_bracketed_paste_is_still_ended() {
        let paste = b"\x1b[200~PASTE\x1b[201~";
        let cases: [(usize, &[u8]); 4] = [
            // A start marker written in part is completed as well.
            (1, b"\x1b[200~\x1b[201~"),
            (5, b"\x1b[200~\x1b[201~"),
            (6, b"\x1b[200~\x1b[201~"),
            (8, b"\x1b[200~PA\x1b[201~"),
        ];
        for (sent, written) in cases {
            let (out, cut) = interrupted(paste, sent);
            assert_eq!(out, [b"ab", written, b"cd\x03"].concat(), "{sent}");
            let kept = written.len().saturating_sub(sent);
            assert_eq!(
                cut.map(|cut| cut.dropped),
                Some(paste.len() - sent - kept),
                "{sent}"
            );
        }
        // Only the end marker is left, all of it or a part: nothing to give up.
        for sent in [11, 13, paste.len()] {
            let (out, cut) = interrupted(paste, sent);
            assert_eq!(out, [b"ab", &paste[..], b"cd\x03"].concat(), "{sent}");
            assert_eq!(cut, None, "{sent}");
        }
    }

    /// Writes `more` bytes of the queue, adding them to `out`.
    fn write(queue: &mut WriteQueue, out: &mut Vec<u8>, mut more: usize) {
        while more > 0 && !queue.front().is_empty() {
            let n = queue.front().len().min(more);
            out.extend_from_slice(&queue.front()[..n]);
            queue.consume(n);
            more -= n;
        }
    }

    #[test]
    fn a_second_interrupt_takes_nothing_more() {
        let paste = "\x1b[200~a\u{1f600}b\x1b[201~".as_bytes();
        for first in 0..=paste.len() {
            for more in 0..=paste.len() {
                let case = format!("{first} then {more}");
                let mut queue = WriteQueue::default();
                queue.push_paste(paste);
                queue.push_input(b"\x03");
                let mut out = Vec::new();
                write(&mut queue, &mut out, first);
                let cut = queue.interrupt_paste();
                write(&mut queue, &mut out, more);
                assert_eq!(queue.interrupt_paste(), None, "{case}");
                write(&mut queue, &mut out, usize::MAX);

                assert_eq!(out.pop(), Some(0x03), "{case}");
                if first == 0 {
                    assert_eq!(out, b"", "{case}");
                } else {
                    assert!(out.starts_with(PASTE_START), "{case}: {out:?}");
                    assert!(out.ends_with(PASTE_END), "{case}: {out:?}");
                    let middle = &out[PASTE_START.len()..out.len() - PASTE_END.len()];
                    assert!(std::str::from_utf8(middle).is_ok(), "{case}");
                    assert!("a\u{1f600}b".as_bytes().starts_with(middle), "{case}");
                }
                if let Some(cut) = cut {
                    assert_eq!((cut.sent, cut.total), (first, paste.len()), "{case}");
                    assert_eq!(cut.dropped, paste.len() - out.len(), "{case}");
                } else {
                    assert_eq!(out.len(), paste.len(), "{case}");
                }
            }
        }
    }

    #[test]
    fn an_interrupt_releases_the_memory_of_the_paste() {
        let mut queue = WriteQueue::default();
        queue.push_paste(&vec![b'p'; 4 * 1024 * 1024]);
        queue.push_input(b"\x03");
        queue.consume(1);
        assert!(queue.interrupt_paste().is_some());
        assert!(queue.bytes.capacity() < 1024 * 1024);
        assert_eq!(drain(&mut queue, 100).0, b"\x03");
    }

    #[test]
    fn a_character_written_in_part_is_completed() {
        let paste = "\x1b[200~a\u{1f600}b\x1b[201~".as_bytes();
        let (out, _) = interrupted(paste, 8);
        assert_eq!(out, "ab\x1b[200~a\u{1f600}\x1b[201~cd\x03".as_bytes());
        let (out, _) = interrupted("\u{17c}xyz".as_bytes(), 1);
        assert_eq!(out, "ab\u{17c}cd\x03".as_bytes());
    }

    #[test]
    fn without_a_paste_there_is_nothing_to_interrupt() {
        let mut queue = WriteQueue::default();
        queue.push_input(b"ab");
        assert_eq!(queue.interrupt_paste(), None);
        queue.push_paste(b"PASTE");
        drain(&mut queue, 100);
        queue.push_input(b"cd");
        assert_eq!(queue.interrupt_paste(), None);
        assert_eq!(drain(&mut queue, 100).0, b"cd");
    }

    #[test]
    fn releases_the_memory_of_a_large_paste() {
        let mut queue = WriteQueue::default();
        queue.push_paste(&vec![0; 4 * 1024 * 1024]);
        drain(&mut queue, usize::MAX);
        assert!(queue.bytes.capacity() < 1024 * 1024);
    }
}
