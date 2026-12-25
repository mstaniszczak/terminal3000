//! Bytes waiting to be written to the PTY: user input, pastes and terminal
//! replies, in the order they were produced.

use std::collections::VecDeque;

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

#[derive(Debug, Default)]
pub(crate) struct WriteQueue {
    bytes: VecDeque<u8>,
    /// Who the bytes belong to, run by run; adjacent runs are merged.
    runs: VecDeque<(Kind, usize)>,
    reply_bytes: usize,
}

impl WriteQueue {
    /// Queues user input. Its limit is enforced by the sender.
    pub(crate) fn push_input(&mut self, bytes: &[u8]) {
        self.push(Kind::Input, bytes);
    }

    /// Queues a paste, counted apart from typed input so that a large one does
    /// not use up the room for keys. Its limit is enforced by the sender.
    pub(crate) fn push_paste(&mut self, bytes: &[u8]) {
        self.push(Kind::Paste, bytes);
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

    #[test]
    fn releases_the_memory_of_a_large_paste() {
        let mut queue = WriteQueue::default();
        queue.push_paste(&vec![0; 4 * 1024 * 1024]);
        drain(&mut queue, usize::MAX);
        assert!(queue.bytes.capacity() < 1024 * 1024);
    }
}
