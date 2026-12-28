//! Keeps the keyboard mode stacks of `alacritty_terminal` small.
//!
//! In 0.26.0 `push_keyboard_mode` (`term/mod.rs`) looks at the length of the
//! keyboard mode stack, 4096 at most, but removes the oldest entry from the
//! **title** stack. So a push onto a full keyboard stack panics while the title
//! stack is empty, and lets the keyboard stack grow without bound for as long as
//! titles are pushed in between. Nothing else about keyboard modes can panic or
//! grow: popping saturates, setting and querying use no stack, and the title
//! stack limits itself.
//!
//! The guard reads the bytes on their way to the parser, counts the depth of the
//! stack of each screen, and never lets either exceed [`STACK_LIMIT`]. A push
//! onto a full stack takes the place of the newest entry, so the flags that were
//! asked for still apply. Every other byte passes through as it came, at once:
//! nothing is held back.
//!
//! It reads control sequences as `vte` 0.15 does: C0 controls, `DEL` and bytes
//! above `0x7F` inside a sequence do not interrupt it, `CAN` and `SUB` abort it,
//! `ESC` starts a new one from any state, and a sequence with 32 or more
//! parameter separators is ignored.
//!
//! Reading alike is not enough where `vte` loses bytes. A character that a
//! piece of output cut off, it completes through a window of four bytes
//! (`advance_partial_utf8`), and if that window holds more than the character
//! and ends in something unfinished or invalid, the other complete characters
//! in it are dropped. An `ESC` among them would hide from the terminal a
//! sequence that the guard counts. So a continuation byte at the start of a
//! piece is passed on by itself. That is enough: for another character and then
//! an unfinished one to fit in the window, the first must have two bytes, and
//! it lacks only one.
//!
//! The tests compare the count with the stacks of the terminal after streams of
//! sequences, cut characters and invalid bytes, read in pieces of many lengths.

/// Entries a keyboard mode stack may hold. The protocol asks for a limit
/// without naming one; this is far more than programs that restore what they
/// push ever nest, and far below the depth at which the crate fails.
pub const STACK_LIMIT: u8 = 8;

/// Parameter separators from which on `vte` ignores a sequence.
const MAX_SEPARATORS: u8 = 32;

const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ESC: u8 = 0x1b;

/// Parameters of a sequence that starts with a private marker.
#[derive(Debug, Clone, Copy)]
struct Sequence {
    /// `<`, `>` or `?`.
    marker: u8,
    /// The first number of the parameter being read.
    value: u16,
    /// A `:` was read, so further digits are a sub-parameter.
    sub: bool,
    /// Separators read so far.
    separators: u8,
    /// The first parameter, once it is complete.
    first: Option<u16>,
    /// One of the parameters is 1049, the alternate screen.
    alt_screen: bool,
}

impl Sequence {
    fn new(marker: u8) -> Self {
        Self {
            marker,
            value: 0,
            sub: false,
            separators: 0,
            first: None,
            alt_screen: false,
        }
    }

    fn end_parameter(&mut self) {
        self.first.get_or_insert(self.value);
        self.alt_screen |= self.value == 1049;
    }
}

#[derive(Debug, Default, Clone, Copy)]
enum State {
    #[default]
    Ground,
    /// After ESC.
    Escape,
    /// After `ESC [`.
    Entry,
    Private(Sequence),
}

/// The state of one terminal's stream of output.
#[derive(Debug, Default)]
pub struct KeyboardGuard {
    state: State,
    /// Entries on the stack of the main and of the alternate screen. Never
    /// less than the terminal holds.
    depth: [u8; 2],
    alt_screen: bool,
    /// How often the output has asked to leave the alternate screen.
    alternate_left: u32,
}

impl KeyboardGuard {
    /// How often what has passed has left the alternate screen, by the mode or
    /// by a reset. Wraps around.
    pub fn alternate_left(&self) -> u32 {
        self.alternate_left
    }

    /// Passes the next piece of output to `forward`. The result does not depend
    /// on how the stream is split into pieces.
    pub fn feed(&mut self, bytes: &[u8], mut forward: impl FnMut(&[u8])) {
        // What may complete a character of the piece before goes alone, see
        // above. The guard passes over such a byte in every state.
        let continues = bytes.first().is_some_and(|byte| byte & 0xC0 == 0x80);
        let (alone, bytes) = bytes.split_at(usize::from(continues));
        if !alone.is_empty() {
            forward(alone);
        }
        // Start of the bytes that are not forwarded yet.
        let mut start = 0;
        let mut i = 0;
        while i < bytes.len() {
            if matches!(self.state, State::Ground) {
                let Some(at) = find_escape(&bytes[i..]) else {
                    break;
                };
                i += at + 1;
                self.state = State::Escape;
                continue;
            }
            if let Some(flags) = self.step(bytes[i]) {
                // The sequence is complete but for its last byte, which CAN
                // cancels. Then the newest entry goes and the push follows.
                if start < i {
                    forward(&bytes[start..i]);
                }
                forward(format!("\x18\x1b[<u\x1b[>{flags}u").as_bytes());
                start = i + 1;
            }
            i += 1;
        }
        if start < bytes.len() {
            forward(&bytes[start..]);
        }
    }

    /// Takes one byte of an escape sequence. Returns the flags of a push for
    /// which there is no room.
    fn step(&mut self, byte: u8) -> Option<u16> {
        match byte {
            ESC => self.state = State::Escape,
            CAN | SUB => self.state = State::Ground,
            // Executed or ignored in the middle of a sequence.
            0x00..=0x1f | 0x7f.. => {}
            _ => return self.advance(byte),
        }
        None
    }

    /// [`Self::step`] for a printable byte.
    fn advance(&mut self, byte: u8) -> Option<u16> {
        match std::mem::take(&mut self.state) {
            State::Ground => {}
            State::Escape => match byte {
                b'[' => self.state = State::Entry,
                // RIS, which empties both stacks.
                b'c' => {
                    self.depth = [0; 2];
                    self.alt_screen = false;
                    self.alternate_left = self.alternate_left.wrapping_add(1);
                }
                _ => {}
            },
            // Only sequences with a private marker concern the stacks.
            State::Entry => {
                if matches!(byte, b'<' | b'>' | b'?') {
                    self.state = State::Private(Sequence::new(byte));
                }
            }
            State::Private(mut sequence) => match byte {
                b'0'..=b'9' => {
                    if !sequence.sub {
                        sequence.value = sequence
                            .value
                            .saturating_mul(10)
                            .saturating_add(u16::from(byte - b'0'));
                    }
                    self.state = State::Private(sequence);
                }
                b':' | b';' => {
                    sequence.separators = sequence.separators.saturating_add(1);
                    if byte == b';' {
                        sequence.end_parameter();
                        sequence.value = 0;
                    }
                    sequence.sub = byte == b':';
                    self.state = State::Private(sequence);
                }
                0x40..=0x7e if sequence.separators < MAX_SEPARATORS => {
                    sequence.end_parameter();
                    return self.dispatch(sequence, byte);
                }
                // An intermediate or a second marker: nothing of interest.
                _ => {}
            },
        }
        None
    }

    fn dispatch(&mut self, sequence: Sequence, action: u8) -> Option<u16> {
        let depth = &mut self.depth[usize::from(self.alt_screen)];
        let first = sequence.first.unwrap_or(0);
        match (sequence.marker, action) {
            (b'>', b'u') => {
                if *depth >= STACK_LIMIT {
                    return Some(first);
                }
                *depth += 1;
            }
            (b'<', b'u') => {
                let count = u8::try_from(first.max(1)).unwrap_or(u8::MAX);
                *depth = depth.saturating_sub(count);
            }
            (b'?', b'h') if sequence.alt_screen => self.alt_screen = true,
            (b'?', b'l') if sequence.alt_screen => {
                self.alt_screen = false;
                self.alternate_left = self.alternate_left.wrapping_add(1);
            }
            _ => {}
        }
        None
    }
}

/// The place of the first ESC. Looks at a block at a time, which the compiler
/// turns into vector instructions: this runs over all output.
fn find_escape(bytes: &[u8]) -> Option<usize> {
    const BLOCK: usize = 32;
    let mut skipped = 0;
    for block in bytes.as_chunks::<BLOCK>().0 {
        if block.iter().fold(false, |found, &b| found | (b == ESC)) {
            break;
        }
        skipped += BLOCK;
    }
    let at = bytes[skipped..].iter().position(|&b| b == ESC)?;
    Some(skipped + at)
}

#[cfg(test)]
mod tests;
