//! A bounded record of the bytes sent to the program, for `dev pane`
//! (`--trace-input`). The terminal itself keeps none.

use std::collections::VecDeque;

/// Bytes kept from the start and from the end.
const HEAD: usize = 4096;
const TAIL: usize = 64;

#[derive(Debug, Default)]
pub struct InputTrace {
    total: u64,
    head: Vec<u8>,
    tail: VecDeque<u8>,
}

impl InputTrace {
    pub fn record(&mut self, bytes: &[u8]) {
        self.total = self.total.saturating_add(bytes.len() as u64);
        let room = HEAD.saturating_sub(self.head.len()).min(bytes.len());
        self.head.extend_from_slice(&bytes[..room]);
        let last = &bytes[bytes.len().saturating_sub(TAIL)..];
        self.tail.extend(last);
        let surplus = self.tail.len().saturating_sub(TAIL);
        self.tail.drain(..surplus);
    }

    /// Bytes sent in all.
    pub fn total(&self) -> u64 {
        self.total
    }

    pub fn head_hex(&self) -> String {
        hex(self.head.iter())
    }

    pub fn tail_hex(&self) -> String {
        hex(self.tail.iter())
    }
}

fn hex<'a>(bytes: impl Iterator<Item = &'a u8>) -> String {
    bytes
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_start_and_the_end_are_kept() {
        let mut trace = InputTrace::default();
        trace.record(b"\x1b\r");
        assert_eq!((trace.head_hex().as_str(), trace.total()), ("1b 0d", 2));
        assert_eq!(trace.tail_hex(), "1b 0d");
        trace.record(&vec![b'a'; 1_000_000]);
        trace.record(b"z");
        assert_eq!(trace.total(), 1_000_003);
        assert_eq!(trace.head.len(), HEAD);
        assert_eq!(trace.tail.len(), TAIL);
        assert!(trace.tail_hex().ends_with("61 7a"));
    }
}
