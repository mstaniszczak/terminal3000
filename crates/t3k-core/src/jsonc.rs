//! Comments and trailing commas in the files that the user writes by hand, as
//! editors allow them in "JSON with comments". The settings file and layout
//! files are read this way; what the program writes for itself and what its
//! copies send each other is plain JSON.

use std::fmt;
use std::ops::Range;

/// A `/*` comment without its `*/`, and where it starts: lines and columns from
/// 1, the columns counted in bytes as `serde_json` counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnclosedComment {
    pub line: usize,
    pub column: usize,
}

impl UnclosedComment {
    /// What is wrong, without the place.
    pub const TEXT: &'static str = "a comment opened with /* is not closed";
}

impl fmt::Display for UnclosedComment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { line, column } = self;
        write!(f, "line {line}, column {column}: {}", Self::TEXT)
    }
}

impl std::error::Error for UnclosedComment {}

/// `text` as `serde_json` takes it: every `//` comment, every `/* */` comment
/// (which do not nest) and every comma after the last member of an object or
/// list is overwritten with spaces. Line breaks stay, so what is left is on the
/// line and in the column it was in. Strings are not looked into, and anything
/// else that is wrong is left for the parser to report.
pub fn strip(text: &str) -> Result<String, UnclosedComment> {
    let mut out = text.as_bytes().to_vec();
    let mark = if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let mut at = mark;
    // A comma that is a trailing one if `]` or `}` comes next.
    let mut comma = None;
    // The last byte that is neither blank nor of a comment; 0 before the first.
    let mut last = 0;
    while let Some(&byte) = out.get(at) {
        let next = out.get(at + 1).copied();
        match byte {
            b' ' | b'\t' | b'\r' | b'\n' => at += 1,
            b'/' if next == Some(b'/') => {
                let rest = out.get(at..).unwrap_or_default();
                let length = rest.iter().position(|&b| is_break(b));
                let end = length.map_or(out.len(), |length| at + length);
                blank(&mut out, at..end);
                at = end;
            }
            b'/' if next == Some(b'*') => {
                let inside = out.get(at + 2..).unwrap_or_default();
                let Some(length) = inside.windows(2).position(|pair| pair == b"*/") else {
                    return Err(unclosed(text.as_bytes(), mark, at));
                };
                let end = at + length + 4;
                blank(&mut out, at..end);
                at = end;
            }
            _ => {
                match byte {
                    // Not one that no value stands before: `[,]` stays wrong.
                    b',' => {
                        comma = (!matches!(last, 0 | b'[' | b'{' | b',' | b':')).then_some(at);
                    }
                    b']' | b'}' => {
                        if let Some(trailing) = comma.take() {
                            blank(&mut out, trailing..trailing + 1);
                        }
                    }
                    _ => comma = None,
                }
                last = byte;
                at = if byte == b'"' {
                    after_string(&out, at)
                } else {
                    at + 1
                };
            }
        }
    }
    // Only whole comments and commas were overwritten, so no character is cut
    // in two and this does not fail.
    Ok(String::from_utf8(out).unwrap_or_else(|_| text.to_owned()))
}

fn is_break(byte: u8) -> bool {
    matches!(byte, b'\n' | b'\r')
}

fn blank(bytes: &mut [u8], range: Range<usize>) {
    for byte in bytes.get_mut(range).into_iter().flatten() {
        if !is_break(*byte) {
            *byte = b' ';
        }
    }
}

/// Where the string that opens at `quote` has ended. A string cannot hold a
/// line break, so one that is not closed ends with its line.
fn after_string(bytes: &[u8], quote: usize) -> usize {
    let mut at = quote + 1;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'"' => return at + 1,
            b'\\' if bytes.get(at + 1).is_some_and(|&next| !is_break(next)) => at += 2,
            _ if is_break(byte) => return at,
            _ => at += 1,
        }
    }
    at
}

/// The place of the comment that opens at `at`; the byte order mark, `mark`
/// bytes long, is not a column.
fn unclosed(bytes: &[u8], mark: usize, at: usize) -> UnclosedComment {
    let before = bytes.get(mark..at).unwrap_or_default();
    UnclosedComment {
        line: 1 + before.iter().filter(|&&b| b == b'\n').count(),
        column: 1 + before.iter().rev().take_while(|&&b| b != b'\n').count(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// Texts and what they are read as.
    const READ: &[(&str, &str)] = &[
        // Nothing to remove.
        ("", ""),
        ("{\"a\": [1, 2], \"b\": {}}", "{\"a\": [1, 2], \"b\": {}}"),
        // Line comments.
        ("// all of it", "            "),
        ("1 // one", "1       "),
        ("1 // one\n", "1       \n"),
        ("1//a\r\n2", "1   \r\n2"),
        ("1//a\r2", "1   \r2"),
        ("1 // /* not opened\n2", "1                 \n2"),
        // Block comments.
        ("/**/", "    "),
        ("/***/1", "     1"),
        ("1/**/2", "1    2"),
        ("[1, /* two */ 3]", "[1,           3]"),
        ("/* a\r\nb\n// */1", "    \r\n \n     1"),
        ("/* /* */1", "        1"),
        ("/* zażółć */\"ł\"", "                \"ł\""),
        ("// zażółć\n1", "             \n1"),
        // Strings are left as they are.
        ("\"http://x\"", "\"http://x\""),
        ("\"/* a */\"", "\"/* a */\""),
        ("\",}\" ,]", "\",}\"  ]"),
        (r#""a\"//b" //c"#, r#""a\"//b"    "#),
        (r#""a\\" //c"#, r#""a\\"    "#),
        (r#""\\\"/*" 1"#, r#""\\\"/*" 1"#),
        // A string that is not closed ends with its line.
        ("\"a\n//b", "\"a\n   "),
        ("\"a\\\n//b", "\"a\\\n   "),
        ("\"a\\", "\"a\\"),
        // Trailing commas.
        ("[1,]", "[1 ]"),
        ("{\"a\": 1,}", "{\"a\": 1 }"),
        ("[[],{},]", "[[],{} ]"),
        ("[\"a\",\n]", "[\"a\" \n]"),
        ("[1, // a\n /* b */ ]", "[1      \n         ]"),
        ("{\"a\": true, /* */ }", "{\"a\": true        }"),
        ("[1 /* */ ,]", "[1        ]"),
        // A lone slash, and an end without an opening, are for the parser.
        ("1 / 2", "1 / 2"),
        ("/", "/"),
        ("*/ 1", "*/ 1"),
        // Commas that follow no value stay.
        ("[,]", "[,]"),
        ("{,}", "{,}"),
        ("[1,,]", "[1,,]"),
        ("[1,/* */,]", "[1,     ,]"),
        ("{\"a\":,}", "{\"a\":,}"),
        (",]", ",]"),
        ("/* */ ,", "      ,"),
        // The byte order mark stays.
        ("\u{feff}// a\n[1,]", "\u{feff}    \n[1 ]"),
    ];

    fn breaks(text: &str) -> Vec<(usize, u8)> {
        text.bytes()
            .enumerate()
            .filter(|&(_, byte)| is_break(byte))
            .collect()
    }

    #[test]
    fn comments_and_trailing_commas_become_spaces() {
        for &(text, plain) in READ {
            assert_eq!(strip(text).as_deref(), Ok(plain), "{text:?}");
        }
    }

    #[test]
    fn nothing_moves() {
        for &(text, _) in READ {
            let plain = strip(text).expect("read");
            assert_eq!(plain.len(), text.len(), "{text:?}");
            assert_eq!(breaks(&plain), breaks(text), "{text:?}");
        }
    }

    #[test]
    fn what_is_left_is_json() {
        let text = "// head\n{\n  /* a */ \"a\": [1, /* 2, */ 3,],\n  // \"b\": 2,\n}\n// tail";
        let value: Value = serde_json::from_str(&strip(text).expect("read")).expect("JSON");
        assert_eq!(value, json!({"a": [1, 3]}));
        for wrong in ["[1,,]", "[,]", "{,}", "1/**/2", "/", "// only a comment"] {
            let plain = strip(wrong).expect("read");
            assert!(serde_json::from_str::<Value>(&plain).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_comment_that_is_not_closed_is_named_by_where_it_opens() {
        for (text, line, column) in [
            ("/*", 1, 1),
            ("/*/", 1, 1),
            ("{}\n  /* a\n b", 2, 3),
            ("\r\n\"ł\" /*", 2, 6),
            ("\u{feff}  /* *", 1, 3),
        ] {
            assert_eq!(
                strip(text),
                Err(UnclosedComment { line, column }),
                "{text:?}"
            );
        }
        assert_eq!(
            UnclosedComment { line: 2, column: 3 }.to_string(),
            "line 2, column 3: a comment opened with /* is not closed"
        );
    }

    /// No recursion: depth costs nothing.
    #[test]
    fn deep_nesting_is_only_text() {
        let text = format!("{}{}", "[".repeat(1_000_000), ",]".repeat(1_000_000));
        assert_eq!(strip(&text).map(|plain| plain.len()), Ok(text.len()));
    }
}
