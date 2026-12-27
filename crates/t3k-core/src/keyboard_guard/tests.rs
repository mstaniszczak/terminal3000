use alacritty_terminal::event::VoidListener;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;

use super::*;
use crate::osc::{OscReport, OscScanner, ScanSink};

/// The depth at which `alacritty_terminal` removes from the wrong stack.
const CRATE_LIMIT: usize = 4096;

struct Terminal {
    term: Term<VoidListener>,
    parser: Processor,
}

impl Terminal {
    fn new() -> Self {
        let config = Config {
            kitty_keyboard: true,
            scrolling_history: 100,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &TermSize::new(20, 5), VoidListener),
            parser: Processor::new(),
        }
    }

    /// Straight into the terminal, past the guard.
    fn raw(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    /// Through the guard, piece by piece.
    fn guarded(&mut self, guard: &mut KeyboardGuard, pieces: &[&[u8]]) {
        for piece in pieces {
            guard.feed(piece, |bytes| self.parser.advance(&mut self.term, bytes));
        }
    }

    fn keyboard(&self) -> TermMode {
        *self.term.mode() & TermMode::KITTY_KEYBOARD_PROTOCOL
    }

    /// Panics, as the crate does, if the stack of the screen that is shown
    /// holds more than [`STACK_LIMIT`] entries: the pushes below fill it up to
    /// exactly the depth of the crate then, and one more is one too many. The
    /// title stack is emptied first, or the crate would not panic.
    fn probe_depth(&mut self) {
        self.raw(&b"\x1b[23t".repeat(CRATE_LIMIT));
        self.raw(&b"\x1b[>1u".repeat(CRATE_LIMIT - usize::from(STACK_LIMIT)));
    }

    /// Both screens.
    fn probe_depths(&mut self) {
        self.probe_depth();
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            self.raw(b"\x1b[?1049l");
        } else {
            self.raw(b"\x1b[?1049h");
        }
        self.probe_depth();
    }
}

fn filtered(pieces: &[&[u8]]) -> Vec<u8> {
    let mut guard = KeyboardGuard::default();
    let mut out = Vec::new();
    for piece in pieces {
        guard.feed(piece, |bytes| out.extend_from_slice(bytes));
    }
    out
}

/// The regression: these pushes made the terminal panic.
#[test]
fn many_pushes_neither_panic_nor_grow() {
    let mut terminal = Terminal::new();
    let mut guard = KeyboardGuard::default();
    terminal.guarded(&mut guard, &[&b"\x1b[>1u".repeat(CRATE_LIMIT + 4)]);
    assert_eq!(terminal.keyboard(), TermMode::DISAMBIGUATE_ESC_CODES);
    terminal.probe_depths();
}

/// The probe itself: without the guard one entry too many is noticed.
#[test]
#[should_panic(expected = "removal index")]
fn the_probe_sees_a_stack_one_too_deep() {
    let mut terminal = Terminal::new();
    terminal.raw(&b"\x1b[>1u".repeat(usize::from(STACK_LIMIT) + 1));
    terminal.probe_depth();
}

/// With a title to remove the crate does not panic but lets the keyboard stack
/// grow, one entry for each title.
#[test]
fn titles_between_pushes_do_not_let_the_stack_grow() {
    let mut terminal = Terminal::new();
    let mut guard = KeyboardGuard::default();
    let output = b"\x1b[22t\x1b[>1u".repeat(CRATE_LIMIT + 100);
    terminal.guarded(&mut guard, &[&output]);
    terminal.probe_depths();
}

#[test]
fn a_push_onto_a_full_stack_replaces_the_newest_entry() {
    let mut terminal = Terminal::new();
    let mut guard = KeyboardGuard::default();
    let mut output = b"\x1b[>1u".repeat(usize::from(STACK_LIMIT));
    output.extend_from_slice(b"\x1b[>5u");
    terminal.guarded(&mut guard, &[&output]);
    assert_eq!(
        terminal.keyboard(),
        TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALTERNATE_KEYS
    );
    // One pop takes it away, and the entry below is in force again.
    terminal.guarded(&mut guard, &[b"\x1b[<u"]);
    assert_eq!(terminal.keyboard(), TermMode::DISAMBIGUATE_ESC_CODES);
    // There is room for one push again, which passes as it is.
    terminal.guarded(&mut guard, &[b"\x1b[>8u"]);
    assert_eq!(terminal.keyboard(), TermMode::REPORT_ALL_KEYS_AS_ESC);
    terminal.probe_depths();
}

#[test]
fn pops_of_an_empty_stack_reset_the_flags() {
    let mut terminal = Terminal::new();
    let mut guard = KeyboardGuard::default();
    terminal.guarded(&mut guard, &[&b"\x1b[<u\x1b[<65535u\x1b[<0u".repeat(100)]);
    assert_eq!(terminal.keyboard(), TermMode::empty());
    // Flags set without a push go with a pop, as the protocol says.
    terminal.guarded(&mut guard, &[b"\x1b[=1u"]);
    assert_eq!(terminal.keyboard(), TermMode::DISAMBIGUATE_ESC_CODES);
    terminal.guarded(&mut guard, &[b"\x1b[<u"]);
    assert_eq!(terminal.keyboard(), TermMode::empty());
    terminal.probe_depths();
}

#[test]
fn each_screen_has_its_own_count() {
    let mut terminal = Terminal::new();
    let mut guard = KeyboardGuard::default();
    let full = b"\x1b[>1u".repeat(usize::from(STACK_LIMIT));
    terminal.guarded(&mut guard, &[&full, b"\x1b[?1049h"]);
    assert_eq!(terminal.keyboard(), TermMode::empty());
    // The alternate screen has room, so this passes as it is.
    terminal.guarded(&mut guard, &[&full]);
    // Pops there do not make room on the main screen.
    terminal.guarded(&mut guard, &[b"\x1b[<100u\x1b[?1049l"]);
    terminal.guarded(&mut guard, &[&b"\x1b[>3u".repeat(CRATE_LIMIT + 4)]);
    // Entering twice and leaving twice switches once, in the guard as well.
    terminal.guarded(&mut guard, &[b"\x1b[?1049h\x1b[?1049h", &full, &full]);
    terminal.guarded(&mut guard, &[b"\x1b[?25;1049l\x1b[?1049l", &full]);
    terminal.probe_depths();
}

#[test]
fn a_reset_empties_both_counts() {
    let mut terminal = Terminal::new();
    let mut guard = KeyboardGuard::default();
    let full = b"\x1b[>1u".repeat(usize::from(STACK_LIMIT));
    terminal.guarded(&mut guard, &[&full, b"\x1b[?1049h", &full, b"\x1bc"]);
    let mut output = full.clone();
    output.extend_from_slice(b"\x1b[?1049h");
    output.extend_from_slice(&full);
    // Nothing is over the limit, so nothing is rewritten.
    let mut out = Vec::new();
    guard.feed(&output, |bytes| out.extend_from_slice(bytes));
    assert_eq!(out, output);
}

/// A sequence that `vte` ignores pops nothing, so it must not be counted.
#[test]
fn an_ignored_sequence_makes_no_room() {
    let mut terminal = Terminal::new();
    let mut guard = KeyboardGuard::default();
    let mut output = b"\x1b[>1u".repeat(usize::from(STACK_LIMIT));
    for separator in [";", ":"] {
        output.extend_from_slice(format!("\x1b[<8{}u", separator.repeat(32)).as_bytes());
    }
    output.extend_from_slice(&b"\x1b[>1u".repeat(CRATE_LIMIT));
    terminal.guarded(&mut guard, &[&output]);
    terminal.probe_depths();
}

/// What `vte` passes over inside a sequence, the guard passes over too.
#[test]
fn bytes_that_do_not_interrupt_a_sequence_do_not_hide_it() {
    let pushes: [&[u8]; 5] = [
        b"\x1b\n[>1u",
        b"\x1b[\x07>1u",
        b"\x1b[>\x7f1u",
        "\u{1b}[>é1u".as_bytes(),
        b"\x1b]0;title\x1b[>1:9;3u",
    ];
    for push in pushes {
        let mut terminal = Terminal::new();
        let mut guard = KeyboardGuard::default();
        terminal.guarded(&mut guard, &[&push.repeat(CRATE_LIMIT + 4)]);
        assert_eq!(
            terminal.keyboard(),
            TermMode::DISAMBIGUATE_ESC_CODES,
            "{}",
            push.escape_ascii()
        );
        terminal.probe_depths();
    }
}

#[test]
fn output_within_the_limit_passes_unchanged() {
    let output: &[u8] = b"plain \x1b[1;31mred\x1b[0m \x1b]0;t\x07\x1b[?1049h\x1b[>5u\x1b[?u\
        \x1b[=1;2u\x1b[<u\x1b[?1049l\x1bc\x1b[u\x1b[s \xc5\x82 \x1b(B\x1bP1$r\x1b\\ \x1b";
    assert_eq!(filtered(&[output]), output);
    let long = vec![b'x'; 100_000];
    assert_eq!(filtered(&[&long]), long);
}

#[test]
fn the_result_does_not_depend_on_where_the_stream_is_split() {
    let mut output = b"a\x1b[>1u".repeat(usize::from(STACK_LIMIT));
    output.extend_from_slice(
        b"b\x1b[>31;7u c\x1b[?1049h\x1b[>2u\x1b[?1;1049l\x1b[<2u\x1b[>9u\x1b[>9u\x1b[>9u\x1bc\x1b[>1u d",
    );
    let whole = filtered(&[&output]);
    assert_ne!(whole, output, "some pushes are over the limit");
    for at in 0..=output.len() {
        let (first, second) = output.split_at(at);
        assert_eq!(filtered(&[first, second]), whole, "split at {at}");
    }
    let bytes: Vec<&[u8]> = output.chunks(1).collect();
    assert_eq!(filtered(&bytes), whole);
}

/// Nothing is held back: all but the last byte of a sequence is forwarded as it
/// arrives.
#[test]
fn output_is_not_delayed() {
    let mut guard = KeyboardGuard::default();
    for piece in [&b"\x1b"[..], b"[", b">", b"1", b"text\x1b[>"] {
        let mut out = Vec::new();
        guard.feed(piece, |bytes| out.extend_from_slice(bytes));
        assert_eq!(out, piece);
    }
}

#[test]
fn random_streams_keep_the_stacks_small() {
    const PIECES: [&[u8]; 31] = [
        b"\x1b[>1u",
        b"\x1b[>31u",
        b"\x1b[>u",
        b"\x1b[>5;1u",
        b"\x1b[<u",
        b"\x1b[<3u",
        b"\x1b[=5;2u",
        b"\x1b[?u",
        b"\x1b[?1049h",
        b"\x1b[?1049l",
        b"\x1b[?2026h",
        b"\x1b[?2026l",
        b"\x1bc",
        b"\x1b[22t",
        b"\x1b[23t",
        b"\x1b",
        b"[",
        b">",
        b"<",
        b"?",
        b"1",
        b"1049",
        b";",
        b":",
        b"u",
        b"h",
        b"\x18",
        b"\n",
        b"\xc5",
        b"\x82",
        b" ",
    ];
    let mut seed = 0x2545_F491_4F6C_DD1D_u64;
    let mut random = move |below: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % u64::try_from(below).unwrap_or(1)).unwrap_or(0)
    };
    for _ in 0..60 {
        let mut output = Vec::new();
        for _ in 0..600 {
            // Pushes are the most frequent, so that the stacks fill.
            let piece = if random(3) == 0 {
                random(4)
            } else {
                random(PIECES.len())
            };
            output.extend_from_slice(PIECES[piece]);
        }
        let mut terminal = Terminal::new();
        let mut guard = KeyboardGuard::default();
        let mut rest = &output[..];
        while !rest.is_empty() {
            let take = (1 + random(40)).min(rest.len());
            let (piece, tail) = rest.split_at(take);
            terminal.guarded(&mut guard, &[piece]);
            rest = tail;
        }
        // A synchronized update that is still open would hold the probe back.
        terminal.parser.stop_sync(&mut terminal.term);
        terminal.raw(b"\x18");
        terminal.probe_depths();
    }
}

/// The way of the output of a pane: scanner, guard, parser.
struct Pane {
    terminal: Terminal,
    scanner: OscScanner,
    guard: KeyboardGuard,
}

struct Forward<'a> {
    terminal: &'a mut Terminal,
    guard: &'a mut KeyboardGuard,
}

impl ScanSink for Forward<'_> {
    fn forward(&mut self, bytes: &[u8]) {
        self.terminal.guarded(self.guard, &[bytes]);
    }

    fn report(&mut self, _: OscReport<'_>) {}
}

impl Pane {
    fn new() -> Self {
        Self {
            terminal: Terminal::new(),
            scanner: OscScanner::default(),
            guard: KeyboardGuard::default(),
        }
    }

    /// One read from the PTY.
    fn read(&mut self, bytes: &[u8]) {
        let mut sink = Forward {
            terminal: &mut self.terminal,
            guard: &mut self.guard,
        };
        self.scanner.scan(bytes, &mut sink);
    }

    /// The guard has counted exactly what the terminal holds, on both screens.
    #[track_caller]
    fn agrees(mut self, stream: &[u8], cuts: &dyn std::fmt::Debug) {
        let (depth, alt_screen) = self.terminal.depths();
        assert_eq!(
            (self.guard.depth, self.guard.alt_screen),
            (depth, alt_screen),
            "guard and terminal, for \"{}\" cut at {cuts:?}",
            stream.escape_ascii()
        );
        assert!(depth.iter().all(|&entries| entries <= STACK_LIMIT));
    }
}

impl Terminal {
    /// The entries on the stack of the screen that is shown, counted by taking
    /// them off. Every entry must hold a flag.
    fn take_entries(&mut self) -> u8 {
        let mut entries = 0;
        while !self.keyboard().is_empty() {
            self.raw(b"\x1b[<u");
            entries += 1;
        }
        entries
    }

    /// The exact depth of the main and of the alternate screen, and which of
    /// the two is shown. Empties both.
    fn depths(&mut self) -> ([u8; 2], bool) {
        self.parser.stop_sync(&mut self.term);
        // Whatever the stream left unfinished.
        self.parser = Processor::new();
        let alt_screen = self.term.mode().contains(TermMode::ALT_SCREEN);
        let mut depth = [0; 2];
        depth[usize::from(alt_screen)] = self.take_entries();
        self.raw(if alt_screen {
            b"\x1b[?1049l"
        } else {
            b"\x1b[?1049h"
        });
        depth[usize::from(!alt_screen)] = self.take_entries();
        (depth, alt_screen)
    }
}

#[test]
fn the_depths_are_measured_exactly() {
    let mut terminal = Terminal::new();
    terminal.raw(&b"\x1b[>1u".repeat(11));
    terminal.raw(b"\x1b[?1049h\x1b[>2u\x1b[>8u");
    assert_eq!(terminal.depths(), ([11, 2], true));
}

/// Regression: `vte` completes a character that the previous read cut off
/// through a window of four bytes, and drops what else is complete in it. The
/// ESC of the input below went that way, so the terminal printed `[<u` where
/// the guard counted a pop, and the stack grew past the limit.
#[test]
fn a_character_cut_before_an_escape_hides_nothing_from_the_terminal() {
    for tail in [&b"\x1b\xc5\x82[<u\x1b[>1u"[..], b"\x1b\xc5\x82c\x1b[>1u"] {
        let full = b"\x1b[>1u".repeat(usize::from(STACK_LIMIT));
        let mut second = b"\x82".to_vec();
        second.extend_from_slice(tail);
        let mut pane = Pane::new();
        pane.read(&full);
        pane.read(b"\xc5");
        pane.read(&second);
        pane.agrees(tail, &"after C5");
    }
}

/// Every way to begin a character and every four bytes that may follow the
/// cut, of those that matter: an ESC, a letter, bytes that continue a character,
/// start one or are never valid.
#[test]
fn guard_and_terminal_agree_whatever_follows_a_cut_character() {
    const STARTS: [&[u8]; 8] = [
        b"\xc5",
        b"\xe2",
        b"\xe2\x82",
        b"\xe0",
        b"\xed",
        b"\xf0",
        b"\xf0\x9f",
        b"\xf0\x9f\x98",
    ];
    const BYTES: [u8; 10] = [0x1b, b'a', 0x80, 0x82, 0xa0, 0xac, 0xc5, 0xe2, 0xf0, 0xff];
    let mut pane = Pane::new();
    for start in STARTS {
        for number in 0..BYTES.len().pow(4) {
            let mut follows: Vec<u8> = (0..4)
                .map(|place| BYTES[number / BYTES.len().pow(place) % BYTES.len()])
                .collect();
            follows.extend_from_slice(b"[<u");
            // One push, which the pop takes away only if the terminal sees it.
            pane.read(b"\x1bc\x1b[>1u");
            pane.read(start);
            pane.read(&follows);
            let counted = pane.guard.depth[0];
            let held = u8::from(!pane.terminal.keyboard().is_empty());
            assert_eq!(
                counted,
                held,
                "\"{}\" then \"{}\"",
                start.escape_ascii(),
                follows.escape_ascii()
            );
        }
    }
}

/// The same fault without the protocol: an `a` between two characters.
#[test]
fn a_character_cut_by_a_read_hides_no_text() {
    let row = |terminal: &Terminal| -> String {
        (0..4)
            .map(|column| terminal.term.grid()[Line(0)][Column(column)].c)
            .collect()
    };
    let mut alone = Terminal::new();
    alone.raw(b"\xc5");
    alone.raw(b"\x82a\xc5\x82");
    assert_eq!(row(&alone), "łł  ", "the library no longer needs help");

    let mut pane = Pane::new();
    pane.read(b"\xc5");
    pane.read(b"\x82a\xc5\x82");
    assert_eq!(row(&pane.terminal), "łał ");
}

/// A synchronized update that grows too large is parsed in one go, and the
/// read that made it too large in another: a cut that no read made.
#[test]
fn a_synchronized_update_that_overflows_hides_nothing() {
    /// `SYNC_BUFFER_SIZE` of `vte`.
    const SYNC_BUFFER: usize = 0x20_0000;
    let tail = b"\x82\x1b\xc5\x82[<u\x1b[>1u";
    for short in 1..=tail.len() + 1 {
        let mut pane = Pane::new();
        pane.read(&b"\x1b[>1u".repeat(usize::from(STACK_LIMIT)));
        pane.read(b"\x1b[?2026h");
        let mut filling = vec![b'.'; SYNC_BUFFER - 2 - short];
        filling.push(0xc5);
        pane.read(&filling);
        pane.read(tail);
        pane.agrees(tail, &short);
    }
}

/// Pieces from which the streams of the differential tests are made. Every push
/// holds a flag, which the measurement needs.
const FRAGMENTS: [&[u8]; 32] = [
    b"\x1b[>1u",
    b"\x1b[>5u",
    b"\x1b[<u",
    b"\x1b[<3u",
    b"\x1bc",
    b"\x1b[?1049h",
    b"\x1b[?1049l",
    b"\x1b[?2026h",
    b"\x1b[?2026l",
    b"\x1b",
    b"[<u",
    b"[>1u",
    b"c",
    b"a",
    b"\n",
    b"\x18",
    b"\x1a",
    b"\x07",
    b"\x1b]0;t\x07",
    b"\x1b]0;t\x1b\\",
    b"\x1b]0;t",
    b"\xc5",
    b"\x82",
    b"\xc5\x82",
    b"\xe2\x82",
    b"\xe2\x82\xac",
    b"\xf0\x9f",
    b"\xf0\x9f\x98\x80",
    b"\x80",
    b"\xbf",
    b"\xe0\x80",
    b"\xff",
];

fn generator(mut seed: u64) -> impl FnMut(usize) -> usize {
    move |below| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        usize::try_from(seed % u64::try_from(below).unwrap_or(1)).unwrap_or(0)
    }
}

/// Short streams, cut into three reads at every pair of places.
#[test]
fn guard_and_terminal_agree_for_every_cut_of_short_streams() {
    let mut random = generator(0x9E37_79B9_7F4A_7C15);
    let mut streams: Vec<Vec<u8>> = vec![
        b"\x1b[>1u\xc5\x82\x1b\xc5\x82[<u".to_vec(),
        b"\x1b[>1u\xe2\x82\xac\x1b\xc5\x82c".to_vec(),
        b"\x1b[>1u\xf0\x9f\x98\x80\x1b\xe2\x82\xac[<u".to_vec(),
        b"\xf0\x9f\x1b\x82\x82\x82\x82[>1u".to_vec(),
    ];
    for _ in 0..150 {
        let mut stream = Vec::new();
        for _ in 0..5 {
            // Characters and what an escape needs, more often than the rest.
            let fragment = match random(4) {
                0 => 9 + random(4),
                1 => 21 + random(11),
                _ => random(FRAGMENTS.len()),
            };
            stream.extend_from_slice(FRAGMENTS[fragment]);
        }
        streams.push(stream);
    }
    for stream in &streams {
        for first in 0..=stream.len() {
            for second in first..=stream.len() {
                let mut pane = Pane::new();
                pane.read(&b"\x1b[>1u".repeat(3));
                pane.read(&stream[..first]);
                pane.read(&stream[first..second]);
                pane.read(&stream[second..]);
                pane.agrees(stream, &(first, second));
            }
        }
    }
}

/// Long streams, cut at random.
#[test]
fn guard_and_terminal_agree_for_long_streams_cut_at_random() {
    let mut random = generator(0x2545_F491_4F6C_DD1D);
    for round in 0..600 {
        let mut stream = Vec::new();
        for _ in 0..20 + random(300) {
            // Pushes, characters and what makes an escape, more often than
            // the rest.
            let fragment = match random(6) {
                0 => random(2),
                1 => 9 + random(3),
                2 | 3 => 21 + random(11),
                _ => random(FRAGMENTS.len()),
            };
            stream.extend_from_slice(FRAGMENTS[fragment]);
        }
        let mut pane = Pane::new();
        let longest = 1 + random(12);
        let mut rest = &stream[..];
        while !rest.is_empty() {
            let (read, tail) = rest.split_at((1 + random(longest)).min(rest.len()));
            pane.read(read);
            rest = tail;
        }
        pane.agrees(&stream, &round);
    }
}
