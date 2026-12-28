//! OSC scanner in front of the ANSI processor.
//!
//! `vte` collects the body of an OSC sequence in a `Vec` without a limit and
//! `alacritty_terminal` drops most of the sequences this terminal cares about.
//! The scanner holds every OSC until its terminator, then forwards it whole or
//! drops it whole, and reports the ones the application wants to see.
//!
//! It follows the state machine of `vte` 0.15 exactly: an OSC starts with `]`
//! after ESC (control bytes may come in between) and ends at BEL, CAN, SUB or
//! ESC. Cutting a sequence short is never an option, because a truncated
//! OSC 52 would put half of a text on the clipboard.

/// Largest body of an OSC sequence, the number and separators included.
pub const OSC_CAP: usize = 4 * 1024;
/// Largest body of a title sequence (OSC 0, 1, 2).
pub const TITLE_CAP: usize = 1024;
/// Largest body of a clipboard sequence (OSC 52).
pub const CLIPBOARD_CAP: usize = 1024 * 1024;

/// Body capacity kept between sequences.
const KEEP_CAPACITY: usize = 64 * 1024;

const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ESC: u8 = 0x1b;

/// A sequence the application is interested in. The payload is what follows
/// the numbers, as sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OscReport<'a> {
    /// OSC 7: working directory as a URL.
    WorkingDirectory(&'a [u8]),
    /// OSC 9: notification text.
    Notification(&'a [u8]),
    /// OSC 9;9: working directory as a path.
    CurrentDirectory(&'a [u8]),
    /// OSC 9;4: progress.
    Progress(&'a [u8]),
    /// OSC 133: shell integration mark.
    PromptMark(&'a [u8]),
    /// OSC 777: notification.
    Notify(&'a [u8]),
    /// An OSC 52 copy to the clipboard that was dropped for being longer than
    /// [`CLIPBOARD_CAP`]. `len` is the length of its body.
    ClipboardDropped { len: usize },
}

/// Receiver of the scanner output. Calls come in stream order: every byte
/// before a sequence's terminator is forwarded before the sequence is reported,
/// and so is a BEL terminator. An ESC, CAN or SUB terminator has a meaning of
/// its own and is forwarded after the report.
pub trait ScanSink {
    /// Bytes for the terminal.
    fn forward(&mut self, bytes: &[u8]);
    fn report(&mut self, report: OscReport<'_>);
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    /// After ESC, which has already been forwarded.
    Escape,
    /// Inside an OSC body, which is held back.
    Osc,
}

#[derive(Debug, Default)]
pub struct OscScanner {
    state: State,
    body: Vec<u8>,
    /// Limit of the current body, once its number is known.
    cap: Option<usize>,
    over_cap: bool,
    /// Length so far of the body, if the one over its limit is a copy to the
    /// clipboard.
    lost_copy: Option<usize>,
}

impl OscScanner {
    /// Processes the next piece of output. The result does not depend on how
    /// the stream is split into pieces.
    pub fn scan(&mut self, input: &[u8], sink: &mut impl ScanSink) {
        // Start of the bytes that are not yet forwarded (outside a body).
        let mut pending = 0;
        let mut i = 0;
        while i < input.len() {
            match self.state {
                State::Ground => match input[i..].iter().position(|&b| b == ESC) {
                    Some(at) => {
                        i += at + 1;
                        self.state = State::Escape;
                    }
                    None => i = input.len(),
                },
                State::Escape => {
                    match input[i] {
                        b']' => {
                            forward(sink, &input[pending..i]);
                            self.state = State::Osc;
                            self.body.clear();
                            self.cap = None;
                            self.over_cap = false;
                        }
                        // These leave the parser waiting for the next byte.
                        0x00..=0x17 | 0x19 | ESC..=0x1f | 0x7f.. => {}
                        _ => self.state = State::Ground,
                    }
                    i += 1;
                }
                State::Osc => {
                    let run = input[i..]
                        .iter()
                        .position(|&b| b < 0x20)
                        .unwrap_or(input.len() - i);
                    self.collect(&input[i..i + run]);
                    i += run;
                    let Some(&byte) = input.get(i) else {
                        break;
                    };
                    match byte {
                        BEL => {
                            self.finish(sink, true);
                            i += 1;
                            pending = i;
                        }
                        // The terminator also has a meaning of its own, so it
                        // stays in the stream.
                        CAN | SUB | ESC => {
                            self.finish(sink, false);
                            pending = i;
                        }
                        // Other control bytes are ignored inside a body.
                        _ => i += 1,
                    }
                }
            }
        }
        if self.state != State::Osc {
            forward(sink, &input[pending..]);
        }
    }

    fn collect(&mut self, run: &[u8]) {
        if run.is_empty() {
            return;
        }
        if self.over_cap {
            if let Some(len) = &mut self.lost_copy {
                *len = len.saturating_add(run.len());
            }
            return;
        }
        if self.cap.is_none()
            && let Some(at) = run.iter().position(|&b| b == b';')
        {
            self.cap = Some(cap_for(&self.body, &run[..at]));
        }
        let cap = self.cap.unwrap_or(OSC_CAP);
        let len = self.body.len() + run.len();
        if len > cap {
            self.over_cap = true;
            // `52;c;` or `52;;`. Other targets never reach the clipboard.
            let target = self.body.iter().chain(run).nth(3);
            self.lost_copy =
                (cap == CLIPBOARD_CAP && matches!(target, Some(b'c' | b';'))).then_some(len);
            self.release_body();
        } else {
            self.body.extend_from_slice(run);
        }
    }

    fn finish(&mut self, sink: &mut impl ScanSink, bell: bool) {
        self.state = State::Ground;
        if self.over_cap {
            // ESC has already reached the parser; CAN takes it back to the
            // ground state and has no other effect.
            sink.forward(&[CAN]);
            if let Some(len) = self.lost_copy.take() {
                sink.report(OscReport::ClipboardDropped { len });
            }
        } else {
            sink.forward(b"]");
            forward(sink, &self.body);
            if bell {
                sink.forward(&[BEL]);
            }
            if let Some(report) = parse_report(&self.body) {
                sink.report(report);
            }
        }
        self.release_body();
    }

    fn release_body(&mut self) {
        self.body.clear();
        if self.body.capacity() > KEEP_CAPACITY {
            self.body.shrink_to(KEEP_CAPACITY);
        }
    }
}

fn forward(sink: &mut impl ScanSink, bytes: &[u8]) {
    if !bytes.is_empty() {
        sink.forward(bytes);
    }
}

/// The limit for a body whose number is `head` followed by `tail`.
fn cap_for(head: &[u8], tail: &[u8]) -> usize {
    let number = || head.iter().chain(tail).copied();
    if number().eq(*b"52") {
        CLIPBOARD_CAP
    } else if [b"0", b"1", b"2"]
        .iter()
        .any(|title| number().eq(title.iter().copied()))
    {
        TITLE_CAP
    } else {
        OSC_CAP
    }
}

impl OscReport<'_> {
    /// Whether this is a notification for the user. The numbers have other
    /// uses, which are not: `OSC 9` followed by a number is a function of
    /// ConEmu (progress, directory, prompt mark), and `OSC 777` has further
    /// subcommands than `notify`.
    pub fn asks_for_attention(&self) -> bool {
        match self {
            Self::Notification(message) => {
                let first = message.split(|&b| b == b';').next().unwrap_or_default();
                !first.iter().all(u8::is_ascii_digit)
            }
            Self::Notify(rest) => rest.starts_with(b"notify;"),
            _ => false,
        }
    }
}

fn split_parameter(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let at = bytes.iter().position(|&b| b == b';')?;
    Some((&bytes[..at], &bytes[at + 1..]))
}

fn parse_report(body: &[u8]) -> Option<OscReport<'_>> {
    let (number, rest) = split_parameter(body)?;
    match number {
        b"7" => Some(OscReport::WorkingDirectory(rest)),
        b"9" => Some(match split_parameter(rest) {
            Some((b"9", path)) => OscReport::CurrentDirectory(path),
            Some((b"4", progress)) => OscReport::Progress(progress),
            _ => OscReport::Notification(rest),
        }),
        b"133" => Some(OscReport::PromptMark(rest)),
        b"777" => Some(OscReport::Notify(rest)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::vte::{Params, Parser, Perform};

    use super::*;

    #[derive(Default)]
    struct Collected {
        forwarded: Vec<u8>,
        /// Report and the number of bytes forwarded before it.
        reports: Vec<(String, usize)>,
    }

    impl ScanSink for Collected {
        fn forward(&mut self, bytes: &[u8]) {
            self.forwarded.extend_from_slice(bytes);
        }

        fn report(&mut self, report: OscReport<'_>) {
            self.reports
                .push((format!("{report:?}"), self.forwarded.len()));
        }
    }

    fn scan_chunks(chunks: &[&[u8]]) -> Collected {
        let mut scanner = OscScanner::default();
        let mut out = Collected::default();
        for chunk in chunks {
            scanner.scan(chunk, &mut out);
        }
        out
    }

    fn scan(input: &[u8]) -> Collected {
        scan_chunks(&[input])
    }

    /// Everything `vte` does with a stream, as text.
    #[derive(Default)]
    struct Actions(Vec<String>);

    impl Perform for Actions {
        fn print(&mut self, c: char) {
            self.0.push(format!("print {c:?}"));
        }
        fn execute(&mut self, byte: u8) {
            self.0.push(format!("execute {byte}"));
        }
        fn hook(&mut self, params: &Params, inter: &[u8], ignore: bool, action: char) {
            self.0
                .push(format!("hook {params:?} {inter:?} {ignore} {action}"));
        }
        fn put(&mut self, byte: u8) {
            self.0.push(format!("put {byte}"));
        }
        fn unhook(&mut self) {
            self.0.push("unhook".to_owned());
        }
        fn osc_dispatch(&mut self, params: &[&[u8]], bell: bool) {
            self.0.push(format!("osc {params:?} {bell}"));
        }
        fn csi_dispatch(&mut self, params: &Params, inter: &[u8], ignore: bool, action: char) {
            self.0
                .push(format!("csi {params:?} {inter:?} {ignore} {action}"));
        }
        fn esc_dispatch(&mut self, inter: &[u8], ignore: bool, byte: u8) {
            self.0.push(format!("esc {inter:?} {ignore} {byte}"));
        }
    }

    fn actions(bytes: &[u8]) -> Vec<String> {
        let mut parser = Parser::new();
        let mut actions = Actions::default();
        parser.advance(&mut actions, bytes);
        actions.0
    }

    /// xorshift64*, seeded, so failures reproduce.
    struct Random(u64);

    impl Random {
        fn below(&mut self, bound: usize) -> usize {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % bound
        }
    }

    fn random_stream(random: &mut Random) -> Vec<u8> {
        const PIECES: &[&[u8]] = &[
            b"\x1b",
            b"\x1b]",
            b"]",
            b"\x07",
            b"\x1b\\",
            b"\x18",
            b"\x1a",
            b";",
            b"0",
            b"2",
            b"7",
            b"9",
            b"52",
            b"133",
            b"777",
            b"a",
            b"text",
            b"\r\n",
            b"\x00",
            b"\x7f",
            b"[",
            b"31m",
            b"P",
            b"q",
            b"X",
            b"^",
            b"_",
            b"(",
            b"?",
            b" ",
            "zażółć".as_bytes(),
            "界".as_bytes(),
            b"\x9c",
            b"\xc3",
        ];
        let mut stream = Vec::new();
        for _ in 0..random.below(60) {
            stream.extend_from_slice(PIECES[random.below(PIECES.len())]);
        }
        stream
    }

    fn random_chunks<'a>(random: &mut Random, mut stream: &'a [u8]) -> Vec<&'a [u8]> {
        let mut chunks = Vec::new();
        while !stream.is_empty() {
            let (chunk, rest) = stream.split_at((1 + random.below(9)).min(stream.len()));
            chunks.push(chunk);
            stream = rest;
        }
        chunks
    }

    #[test]
    fn matches_vte_for_random_streams_and_splits() {
        let mut random = Random(0x5eed_1234_abcd_ef01);
        for case in 0..20_000 {
            let stream = random_stream(&mut random);
            let whole = scan(&stream);
            let chunks = random_chunks(&mut random, &stream);
            let split = scan_chunks(&chunks);
            assert_eq!(
                split.forwarded, whole.forwarded,
                "case {case}: {stream:?} {chunks:?}"
            );
            assert_eq!(split.reports, whole.reports, "case {case}: {stream:?}");
            // Nothing here reaches a cap, so `vte` must not see a difference.
            // An unterminated body is still held by the scanner, and `vte`
            // has not acted on it either.
            assert_eq!(
                actions(&split.forwarded),
                actions(&stream),
                "case {case}: {stream:?}"
            );
        }
    }

    #[test]
    fn splitting_a_long_sequence_changes_nothing() {
        let mut stream = b"before\x1b]9;".to_vec();
        stream.extend(std::iter::repeat_n(b'n', 3000));
        stream.extend_from_slice(b"\x1b\\middle\x1b]0;title\x07after");
        let whole = scan(&stream);
        for split in 1..stream.len() {
            let (a, b) = stream.split_at(split);
            let parts = scan_chunks(&[a, b]);
            assert_eq!(parts.forwarded, whole.forwarded, "split at {split}");
            assert_eq!(parts.reports, whole.reports, "split at {split}");
        }
        assert_eq!(actions(&whole.forwarded), actions(&stream));
    }

    fn sequence(number: &str, body_len: usize, terminator: &[u8]) -> Vec<u8> {
        let mut bytes = format!("\x1b]{number};").into_bytes();
        bytes.extend(std::iter::repeat_n(b'x', body_len - number.len() - 1));
        bytes.extend_from_slice(terminator);
        bytes
    }

    #[test]
    fn caps_keep_or_drop_the_whole_sequence() {
        for (number, cap) in [
            ("9", OSC_CAP),
            ("8", OSC_CAP),
            ("0", TITLE_CAP),
            ("1", TITLE_CAP),
            ("2", TITLE_CAP),
            ("52", CLIPBOARD_CAP),
            ("520", OSC_CAP),
        ] {
            for terminator in [&b"\x07"[..], b"\x1b\\"] {
                let mut fits = sequence(number, cap, terminator);
                fits.push(b'!');
                let out = scan(&fits);
                assert_eq!(out.forwarded, fits, "OSC {number} at the cap");

                let mut over = sequence(number, cap + 1, terminator);
                over.push(b'!');
                let out = scan(&over);
                assert!(
                    out.forwarded.len() < 8,
                    "OSC {number} over the cap leaked {} bytes",
                    out.forwarded.len()
                );
                assert!(out.reports.is_empty());
                // ESC is closed with CAN; BEL is consumed, ST stays.
                let expected: &[u8] = if terminator == b"\x07" {
                    b"\x1b\x18!"
                } else {
                    b"\x1b\x18\x1b\\!"
                };
                assert_eq!(out.forwarded, expected, "OSC {number}");
                let printed: Vec<String> = actions(&out.forwarded)
                    .into_iter()
                    .filter(|a| a.starts_with("print") || a.starts_with("osc"))
                    .collect();
                assert_eq!(printed, ["print '!'"]);
            }
        }
    }

    #[test]
    fn an_endless_sequence_does_not_grow() {
        let mut scanner = OscScanner::default();
        let mut out = Collected::default();
        scanner.scan(b"\x1b]52;c;", &mut out);
        let chunk = vec![b'A'; 64 * 1024];
        for _ in 0..200 {
            scanner.scan(&chunk, &mut out);
        }
        assert!(scanner.body.capacity() <= KEEP_CAPACITY);
        assert_eq!(out.forwarded, b"\x1b");
        scanner.scan(b"\x07ok", &mut out);
        assert_eq!(out.forwarded, b"\x1b\x18ok");
        let len = b"52;c;".len() + 200 * chunk.len();
        let dropped = format!("{:?}", OscReport::ClipboardDropped { len });
        assert_eq!(out.reports, [(dropped, b"\x1b\x18".len())]);
    }

    #[test]
    fn a_dropped_clipboard_copy_is_reported() {
        let over = |target: &str, terminator: &[u8]| {
            let mut bytes = format!("\x1b]52;{target};").into_bytes();
            bytes.extend(std::iter::repeat_n(b'x', CLIPBOARD_CAP));
            bytes.extend_from_slice(terminator);
            bytes
        };
        for target in ["c", ""] {
            for terminator in [&b"\x07"[..], b"\x1b\\", b"\x18", b"\x1a"] {
                let stream = over(target, terminator);
                let len = "52;;".len() + target.len() + CLIPBOARD_CAP;
                let expected = format!("{:?}", OscReport::ClipboardDropped { len });
                // Whole, and in pieces that cross the limit.
                for piece in [stream.len(), 4096, 3] {
                    let chunks: Vec<&[u8]> = stream.chunks(piece).collect();
                    let out = scan_chunks(&chunks);
                    assert_eq!(out.reports.len(), 1, "{target:?} {terminator:?} {piece}");
                    assert_eq!(out.reports[0].0, expected, "{piece}");
                }
            }
        }
        // These would not have reached the clipboard anyway.
        for target in ["p", "s"] {
            assert!(scan(&over(target, b"\x07")).reports.is_empty());
        }
        // An earlier drop says nothing about a later sequence.
        let mut stream = over("c", b"\x07");
        stream.extend(sequence("9", OSC_CAP + 1, b"\x07"));
        assert_eq!(scan(&stream).reports.len(), 1);
    }

    #[test]
    fn ignored_control_bytes_do_not_count() {
        let mut stream = b"\x1b]9;a".to_vec();
        stream.extend(std::iter::repeat_n(0u8, 3 * OSC_CAP));
        stream.extend_from_slice(b"b\x07");
        assert_eq!(scan(&stream).forwarded, b"\x1b]9;ab\x07");
    }

    #[test]
    fn only_notifications_ask_for_attention() {
        for message in [&b"done"[..], b"done; ok", b"4 files copied"] {
            assert!(OscReport::Notification(message).asks_for_attention());
        }
        assert!(OscReport::Notify(b"notify;t;b").asks_for_attention());
        for other in [&b""[..], b"4", b"9", b"12", b"1;100"] {
            assert!(!OscReport::Notification(other).asks_for_attention());
        }
        assert!(!OscReport::Notify(b"precmd").asks_for_attention());
        assert!(!OscReport::Progress(b"1;50").asks_for_attention());
        assert!(!OscReport::CurrentDirectory(b"C:\\").asks_for_attention());
    }

    #[test]
    fn reports_each_kind() {
        let cases: [(&[u8], OscReport<'_>); 8] = [
            (
                b"\x1b]7;file://host/dir\x07",
                OscReport::WorkingDirectory(b"file://host/dir"),
            ),
            (b"\x1b]9;done; ok\x07", OscReport::Notification(b"done; ok")),
            (
                b"\x1b]9;9;C:\\work\x1b\\",
                OscReport::CurrentDirectory(b"C:\\work"),
            ),
            (b"\x1b]9;4;1;50\x07", OscReport::Progress(b"1;50")),
            (b"\x1b]9;4\x07", OscReport::Notification(b"4")),
            (b"\x1b]133;A\x07", OscReport::PromptMark(b"A")),
            (b"\x1b]133;D;0\x1b\\", OscReport::PromptMark(b"D;0")),
            (b"\x1b]777;notify;t;b\x07", OscReport::Notify(b"notify;t;b")),
        ];
        for (input, expected) in cases {
            let out = scan(input);
            assert_eq!(out.reports.len(), 1, "{input:?}");
            assert_eq!(out.reports[0].0, format!("{expected:?}"));
        }
    }

    #[test]
    fn report_follows_the_bytes_before_it() {
        let out = scan(b"abc\x1b]133;B\x07def");
        assert_eq!(out.reports[0].1, b"abc\x1b]133;B\x07".len());
    }

    #[test]
    fn other_sequences_are_forwarded_without_a_report() {
        let input = b"\x1b]0;title\x07\x1b]8;;http://example.invalid\x1b\\\x1b]7\x07";
        let out = scan(input);
        assert_eq!(out.forwarded, input);
        assert!(out.reports.is_empty());
    }
}
