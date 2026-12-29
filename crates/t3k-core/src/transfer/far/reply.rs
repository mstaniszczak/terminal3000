//! The replies of the receiver, found in the raw output of a pane.
//!
//! Two framings are read: the text `@@MARKER:NONCE:payload:@@` and the string
//! `ESC ] 5379 ; MARKER ; NONCE : payload BEL`, the latter also ended by
//! `ESC \`, with the marker word of the typed text.
//! The output is hostile and is split anywhere. Inside a text frame line ends
//! and escape sequences are passed over, for a console host may wrap a long
//! reply or set the cursor within it.
//!
//! A frame that was garbled on the way is dropped when it can be told. A digit
//! that arrives twice cannot: `ack:1:1` then reads as `ack:1:11`, a number the
//! engine takes only if it is the one it waits for.

use super::Nonce;
use super::format::MARKER;
use crate::json::disturbs;

/// Longest payload of a frame, in bytes. A longer frame is dropped.
const FRAME_CAP: usize = 2048;
/// Longest folder of a `dir` reply, in bytes.
const DIRECTORY_CAP: usize = 1024;
/// Longest escape sequence passed over inside a text frame.
const ESCAPE_CAP: usize = 32;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

/// Why the receiver, or one file of it, failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    NoStty,
    NoMktemp,
    NoSha256,
    NoHead,
    NoTr,
    NoBase64,
    NotWritable,
    Frame,
    Name,
    Exists,
    Decode,
    Mismatch,
    Write,
    Rename,
}

/// Every reason of a failure with its word in a `fail` reply.
pub const WHYS: [(&str, Why); 14] = [
    ("no-stty", Why::NoStty),
    ("no-mktemp", Why::NoMktemp),
    ("no-sha256", Why::NoSha256),
    ("no-head", Why::NoHead),
    ("no-tr", Why::NoTr),
    ("no-base64", Why::NoBase64),
    ("not-writable", Why::NotWritable),
    ("frame", Why::Frame),
    ("name", Why::Name),
    ("exists", Why::Exists),
    ("decode", Why::Decode),
    ("mismatch", Why::Mismatch),
    ("write", Why::Write),
    ("rename", Why::Rename),
];

/// One reply. A file is named by its index in the drop, from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Boot,
    /// The folder the receiver runs in; empty if it was not told or cannot be
    /// shown.
    Dir(String),
    Ready,
    New(u32),
    Exists(u32),
    Other(u32),
    Go(u32),
    /// The file, and how many chunks of it have been read.
    Ack(u32, u32),
    Ok(u32),
    /// Index 0 is the receiver as a whole, which has ended then.
    Fail(u32, Why),
    Cancelled,
    Bye,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Outside,
    /// So many bytes of the start of a text frame have come.
    Text(usize),
    TextBody,
    /// So many bytes of the start of a string frame have come.
    String(usize),
    StringBody,
    /// An `ESC` in the payload of a string frame.
    StringEnd,
}

/// An escape sequence inside a text frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Escape {
    None,
    Started,
    /// A control sequence, with so many bytes of parameters.
    Control(usize),
}

/// Finds the replies that carry one nonce. It holds at most one frame.
#[derive(Debug)]
pub struct ReplyScanner {
    /// The start of a text frame.
    text: Vec<u8>,
    /// The start of a string frame.
    string: Vec<u8>,
    payload: Vec<u8>,
    state: State,
    escape: Escape,
}

impl ReplyScanner {
    pub fn new(nonce: Nonce) -> Self {
        Self {
            text: format!("@@{MARKER}:{nonce}:").into_bytes(),
            string: format!("\x1b]5379;{MARKER};{nonce}:").into_bytes(),
            payload: Vec::with_capacity(FRAME_CAP + 1),
            state: State::Outside,
            escape: Escape::None,
        }
    }

    /// Reads the next bytes of the output and gives `sink` every reply that
    /// ends in them.
    pub fn feed(&mut self, bytes: &[u8], sink: &mut dyn FnMut(Reply)) {
        let mut rest = bytes;
        while let Some((&byte, after)) = rest.split_first() {
            if self.state == State::Outside {
                // Nearly all output: nothing but the search for a start.
                let Some(at) = rest.iter().position(|&b| b == b'@' || b == ESC) else {
                    return;
                };
                self.outside(rest[at]);
                rest = &rest[at + 1..];
                continue;
            }
            self.take(byte, sink);
            rest = after;
        }
    }

    fn outside(&mut self, byte: u8) {
        self.escape = Escape::None;
        self.state = match byte {
            b'@' => State::Text(1),
            ESC => State::String(1),
            _ => State::Outside,
        };
    }

    fn take(&mut self, byte: u8, sink: &mut dyn FnMut(Reply)) {
        match self.state {
            State::Outside => self.outside(byte),
            State::Text(_) | State::TextBody if self.escape != Escape::None => self.pass(byte),
            State::Text(_) | State::TextBody if byte == ESC => self.escape = Escape::Started,
            State::Text(_) | State::TextBody if byte == b'\r' || byte == b'\n' => {}
            State::Text(at) => {
                if self.text.get(at) == Some(&byte) {
                    if at + 1 == self.text.len() {
                        self.payload.clear();
                        self.state = State::TextBody;
                    } else {
                        self.state = State::Text(at + 1);
                    }
                } else if !(at == 2 && byte == b'@') {
                    self.outside(byte);
                }
            }
            State::TextBody => self.text_payload(byte, sink),
            State::String(at) => {
                if self.string.get(at) == Some(&byte) {
                    if at + 1 == self.string.len() {
                        self.payload.clear();
                        self.state = State::StringBody;
                    } else {
                        self.state = State::String(at + 1);
                    }
                } else {
                    self.outside(byte);
                }
            }
            State::StringBody => match byte {
                BEL => self.complete(self.payload.len(), sink),
                ESC => self.state = State::StringEnd,
                0x21..=0x7e if self.payload.len() < FRAME_CAP => self.payload.push(byte),
                _ => self.outside(byte),
            },
            State::StringEnd => {
                if byte == b'\\' {
                    self.complete(self.payload.len(), sink);
                } else {
                    // The `ESC` began something else.
                    self.state = State::String(1);
                    self.take(byte, sink);
                }
            }
        }
    }

    fn text_payload(&mut self, byte: u8, sink: &mut dyn FnMut(Reply)) {
        if !(0x21..=0x7e).contains(&byte) || self.payload.len() >= FRAME_CAP {
            self.outside(byte);
            return;
        }
        self.payload.push(byte);
        // The start of a text frame without the nonce: `@@MARKER:`.
        let opening = MARKER.len() + 3;
        if byte == b'@' && self.payload.ends_with(b":@@") {
            self.complete(self.payload.len() - 3, sink);
            // The `@@` may be the start of the next frame instead, after one
            // that was cut off behind a `:`.
            self.state = State::Text(2);
        } else if byte == b':' && self.payload.ends_with(&self.text[..opening]) {
            // A frame that was cut off, and the start of the next one.
            self.state = State::Text(opening);
        }
    }

    /// One more byte of an escape sequence inside a text frame.
    fn pass(&mut self, byte: u8) {
        match (self.escape, byte) {
            (Escape::Started, b'[') => self.escape = Escape::Control(0),
            // A string: the text frame is over, and this may be a string frame.
            (Escape::Started, b']') => {
                self.escape = Escape::None;
                self.state = State::String(2);
            }
            (Escape::Started, ESC | 0x20..=0x2f) => {}
            (Escape::Control(length), 0x20..=0x3f) if length < ESCAPE_CAP => {
                self.escape = Escape::Control(length + 1);
            }
            (Escape::Started, _) | (Escape::Control(_), 0x40..=0x7e) => self.escape = Escape::None,
            _ => self.outside(byte),
        }
    }

    fn complete(&mut self, length: usize, sink: &mut dyn FnMut(Reply)) {
        self.state = State::Outside;
        if let Some(reply) = self.payload.get(..length).and_then(parse) {
            sink(reply);
        }
    }
}

fn parse(payload: &[u8]) -> Option<Reply> {
    let text = std::str::from_utf8(payload).ok()?;
    let (word, rest) = match text.split_once(':') {
        Some((word, rest)) => (word, Some(rest)),
        None => (text, None),
    };
    let index = |text: &str| number(text).filter(|&index| index > 0);
    Some(match (word, rest) {
        ("boot", None) => Reply::Boot,
        ("ready", None) => Reply::Ready,
        ("cancelled", None) => Reply::Cancelled,
        ("bye", None) => Reply::Bye,
        ("dir", Some(folder)) => Reply::Dir(directory(folder)),
        ("new", Some(rest)) => Reply::New(index(rest)?),
        ("exists", Some(rest)) => Reply::Exists(index(rest)?),
        ("other", Some(rest)) => Reply::Other(index(rest)?),
        ("go", Some(rest)) => Reply::Go(index(rest)?),
        ("ok", Some(rest)) => Reply::Ok(index(rest)?),
        ("ack", Some(rest)) => {
            let (file, chunks) = rest.split_once(':')?;
            Reply::Ack(index(file)?, index(chunks)?)
        }
        ("fail", Some(rest)) => {
            let (file, why) = rest.split_once(':')?;
            let why = WHYS.iter().find(|(word, _)| *word == why)?.1;
            Reply::Fail(number(file)?, why)
        }
        _ => return None,
    })
}

/// A decimal number as the receiver writes it: digits, with no zero in front.
fn number(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let plain = text == "0" || !text.starts_with('0');
    if digits && plain {
        text.parse().ok()
    } else {
        None
    }
}

/// The folder of a `dir` reply, or nothing if it is not fit to be shown.
fn directory(base64: &str) -> String {
    decode(base64.as_bytes())
        .filter(|bytes| bytes.len() <= DIRECTORY_CAP)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|folder| !folder.chars().any(disturbs))
        .unwrap_or_default()
}

pub(super) fn decode(text: &[u8]) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(4) {
        return None;
    }
    let padding = text.iter().rev().take_while(|&&b| b == b'=').count();
    if padding > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut held, mut bits) = (0_u32, 0);
    for &byte in &text[..text.len() - padding] {
        let six = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        held = (held << 6) | u32::from(six);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits).to_le_bytes()[0]);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::format;
    use super::*;

    const NONCE: Nonce = Nonce([0x01, 0x23, 0x45, 0x67, 0x89, 0xab]);

    /// The start of a text frame, and of a string frame.
    fn opening() -> String {
        format!("@@{MARKER}:0123456789ab:")
    }

    fn introducer() -> String {
        format!("\x1b]5379;{MARKER};0123456789ab:")
    }

    fn text(payload: &str) -> String {
        format!("\r{}{payload}:@@\x1b[K", opening())
    }

    fn string(payload: &str, end: &str) -> String {
        format!("{}{payload}{end}", introducer())
    }

    fn scan(parts: &[&[u8]]) -> Vec<Reply> {
        let mut scanner = ReplyScanner::new(NONCE);
        let mut replies = Vec::new();
        for part in parts {
            scanner.feed(part, &mut |reply| replies.push(reply));
        }
        replies
    }

    fn one(input: &str) -> Vec<Reply> {
        scan(&[input.as_bytes()])
    }

    #[test]
    fn every_payload() {
        for (payload, reply) in [
            ("boot", Reply::Boot),
            ("dir:L2hvbWUvbWU=", Reply::Dir("/home/me".to_owned())),
            ("dir:", Reply::Dir(String::new())),
            ("ready", Reply::Ready),
            ("new:1", Reply::New(1)),
            ("exists:2", Reply::Exists(2)),
            ("other:100", Reply::Other(100)),
            ("go:3", Reply::Go(3)),
            ("ack:3:8517", Reply::Ack(3, 8517)),
            ("ok:3", Reply::Ok(3)),
            ("fail:0:no-base64", Reply::Fail(0, Why::NoBase64)),
            ("cancelled", Reply::Cancelled),
            ("bye", Reply::Bye),
        ] {
            assert_eq!(
                one(&text(payload)),
                std::slice::from_ref(&reply),
                "{payload}"
            );
            assert_eq!(
                one(&string(payload, "\x07")),
                std::slice::from_ref(&reply),
                "{payload}"
            );
            assert_eq!(one(&string(payload, "\x1b\\")), [reply], "{payload}");
        }
        for (word, why) in WHYS {
            assert_eq!(one(&text(&format!("fail:7:{word}"))), [Reply::Fail(7, why)]);
        }
    }

    #[test]
    fn what_is_no_reply() {
        for payload in [
            "",
            "boot:1",
            "bye:",
            "new",
            "new:",
            "new:0",
            "new:01",
            "new:+1",
            "new:-1",
            "new:1a",
            "new:4294967296",
            "ack:1",
            "ack:1:0",
            "ack::1",
            "ack:1:1:1",
            "fail:1",
            "fail:1:other",
            "go::1",
            "hello",
        ] {
            assert_eq!(one(&text(payload)), [], "{payload:?}");
            assert_eq!(one(&string(payload, "\x07")), [], "{payload:?}");
        }
        for nonce in [
            "0123456789ac",
            "0123456789a",
            "0123456789abc",
            "0123456789AB",
        ] {
            assert_eq!(one(&format!("@@{MARKER}:{nonce}:bye:@@")), [], "{nonce}");
            assert_eq!(one(&format!("\x1b]5379;{MARKER};{nonce}:bye\x07")), []);
        }
    }

    #[test]
    fn every_split_of_a_stream() {
        // The echo of what is typed first is no reply.
        let echo = String::from_utf8(format::start(NONCE).line).unwrap();
        let stream = [
            "me@host:~$ ",
            &echo,
            "\n",
            "\x1b]0;me@host\x07\x1b[32m",
            &text("boot"),
            &text("dir:L3RtcA=="),
            &format!("user@@{MARKER}\r\n"),
            &string("ready", "\x1b\\"),
            "\x1b[0m@",
            &text("new:1"),
            &string("go:1", "\x07"),
            "@@",
            &text("bye"),
        ]
        .concat();
        let bytes = stream.as_bytes();
        let expected = [
            Reply::Boot,
            Reply::Dir("/tmp".to_owned()),
            Reply::Ready,
            Reply::New(1),
            Reply::Go(1),
            Reply::Bye,
        ];
        assert_eq!(scan(&[bytes]), expected);
        for at in 0..=bytes.len() {
            let (first, second) = bytes.split_at(at);
            assert_eq!(scan(&[first, second]), expected, "split at {at}");
        }
        let single: Vec<&[u8]> = bytes.chunks(1).collect();
        assert_eq!(scan(&single), expected);
    }

    #[test]
    fn a_frame_wrapped_or_coloured_by_the_console() {
        for frame in [
            format!("@@{MARKER}:0123456789ab:ack:\r\n1:2:@@"),
            format!("@@{MARKER}:01234567\x1b[5;1H89ab:ack:1:2:@@"),
            format!("@@{MARKER}:0123456789ab:ack\x1b[0;33m:1:2:\x1b[m@\x1b(B@"),
            format!("@@@{MARKER}:0123456789ab:ack:1:2:@@@"),
        ] {
            assert_eq!(one(&frame), [Reply::Ack(1, 2)], "{frame:?}");
        }
    }

    /// Cut off after every one of its characters, behind each `:` too.
    #[test]
    fn a_cut_frame_does_not_hide_the_next_one() {
        let next = [text("ok:1"), string("ok:1", "\x07")];
        for frame in [text("ack:1:1"), text("dir:"), string("ack:1:1", "\x07")] {
            for at in 1..frame.len() {
                for next in &next {
                    for between in ["", " ", "\r\n"] {
                        let input = format!("{}{between}{next}", &frame[..at]);
                        let replies = one(&input);
                        let (last, earlier) = replies.split_last().expect(&input);
                        assert_eq!(*last, Reply::Ok(1), "{input:?}");
                        // The cut frame itself, where nothing of it that
                        // tells is missing.
                        assert!(
                            matches!(earlier, [] | [Reply::Ack(1, 1) | Reply::Dir(_)]),
                            "{input:?}: {earlier:?}"
                        );
                    }
                }
            }
        }
        assert_eq!(one(&format!("@{}", string("bye", "\x07"))), [Reply::Bye]);
    }

    /// Every character of a frame that arrives twice.
    #[test]
    fn a_doubled_character() {
        let frame = format!("{}ack:3:4:@@", opening());
        for at in 0..frame.len() {
            let mut doubled = frame.clone();
            doubled.insert(at, char::from(frame.as_bytes()[at]));
            let replies = one(&doubled);
            // Only a digit can change what a reply says.
            let changed = [Reply::Ack(33, 4), Reply::Ack(3, 44)];
            assert!(
                replies.is_empty()
                    || replies == [Reply::Ack(3, 4)]
                    || changed.iter().any(|r| replies == std::slice::from_ref(r)),
                "{doubled}: {replies:?}"
            );
        }
    }

    #[test]
    fn a_folder_that_cannot_be_shown() {
        let folder = |base64: &str| match one(&text(&format!("dir:{base64}"))).as_slice() {
            [Reply::Dir(folder)] => folder.clone(),
            other => panic!("{other:?}"),
        };
        // Not base64, not UTF-8, a control, a character that reorders text.
        for base64 in ["abc", "a?==", "a===", "//4=", "YQpi", "4oCu"] {
            assert_eq!(folder(base64), "", "{base64}");
        }
        assert_eq!(folder("xbzDs8WCxIc="), "żółć");
        assert_eq!(folder(&"YWFh".repeat(341)).len(), 1023);
        assert_eq!(folder(&"YWFh".repeat(342)), "");
    }

    #[test]
    fn an_endless_frame_is_dropped() {
        let long = "a".repeat(100_000);
        let mut scanner = ReplyScanner::new(NONCE);
        let mut replies = Vec::new();
        let mut sink = |reply| replies.push(reply);
        for start in [opening(), introducer()] {
            scanner.feed(start.as_bytes(), &mut sink);
            scanner.feed(long.as_bytes(), &mut sink);
            scanner.feed(b":@@\x07", &mut sink);
            assert!(scanner.payload.len() <= FRAME_CAP);
        }
        // An escape sequence that does not end.
        scanner.feed(format!("{}ok\x1b[", opening()).as_bytes(), &mut sink);
        scanner.feed("1;".repeat(1000).as_bytes(), &mut sink);
        scanner.feed(text("bye").as_bytes(), &mut sink);
        assert_eq!(replies, [Reply::Bye]);
    }

    #[test]
    fn a_flood_of_other_output() {
        let noise = "word @ me@host \x1b[1m@@ @@T3 \x1b]8;;x\x07 text\r\n".repeat(150_000);
        assert!(noise.len() > 4 * 1024 * 1024);
        let mut scanner = ReplyScanner::new(NONCE);
        let capacity = scanner.payload.capacity();
        let mut replies = Vec::new();
        scanner.feed(noise.as_bytes(), &mut |reply| replies.push(reply));
        scanner.feed(text("bye").as_bytes(), &mut |reply| replies.push(reply));
        assert_eq!(replies, [Reply::Bye]);
        assert_eq!(scanner.payload.capacity(), capacity);
    }
}
