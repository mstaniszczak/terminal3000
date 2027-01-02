//! What the readers of the JSON files share: getting the top-level object,
//! versions and migrations, words, and places and text fit for a message.

use std::collections::HashSet;

use serde_json::{Map, Value};

/// Problems listed before the rest is only counted.
pub(crate) const MAX_PROBLEMS: usize = 100;

/// One step of a file format: it rewrites the content of one version into that
/// of the next.
pub(crate) type Migration = fn(&mut Map<String, Value>);

/// Turns the content of version `from` into that of the newest one;
/// `steps[n]` turns version `n + 1` into version `n + 2`.
pub(crate) fn migrate(content: &mut Map<String, Value>, from: u32, steps: &[Migration]) {
    let done = usize::try_from(from.saturating_sub(1)).unwrap_or(usize::MAX);
    for step in steps.iter().skip(done) {
        step(content);
    }
}

/// What the value of a `version` key is.
pub(crate) enum Version {
    /// One this program reads.
    Known(u32),
    Newer,
    /// Not a version number.
    Invalid,
}

pub(crate) fn version(value: &Value, newest: u32) -> Version {
    match value.as_u64().and_then(|v| u32::try_from(v).ok()) {
        Some(version) if (1..=newest).contains(&version) => Version::Known(version),
        _ if value.as_f64().is_some_and(|v| v > f64::from(newest)) => Version::Newer,
        _ => Version::Invalid,
    }
}

pub(crate) fn position(line: usize, column: usize) -> String {
    format!("line {line}, column {column}")
}

/// The text of a file, without the byte order mark, and its top-level object.
pub(crate) type Document<'a> = (&'a str, Map<String, Value>);

/// Reads a file of at most `max_bytes`. An error is the place and what is
/// wrong there; `too_large` is the text for a file over the limit.
pub(crate) fn document<'a>(
    bytes: &'a [u8],
    max_bytes: usize,
    too_large: &str,
) -> Result<Document<'a>, (String, String)> {
    let text = text(bytes, max_bytes, too_large)?;
    Ok((text, object(text)?))
}

/// The first half of [`document`]: the text of the file, without the byte order
/// mark.
pub(crate) fn text<'a>(
    bytes: &'a [u8],
    max_bytes: usize,
    too_large: &str,
) -> Result<&'a str, (String, String)> {
    let file = |text: &str| ("file".to_owned(), text.to_owned());
    if bytes.len() > max_bytes {
        return Err(file(too_large));
    }
    // JSON starts with ASCII, so a zero beside it means two bytes to a letter.
    let utf_16 = matches!(bytes, [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..])
        || matches!(bytes, [a, b, ..] if (*a == 0) != (*b == 0));
    if utf_16 {
        return Err(file("this is UTF-16; save the file as UTF-8"));
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    std::str::from_utf8(bytes).map_err(|error| {
        let good = bytes.get(..error.valid_up_to()).unwrap_or_default();
        let line = 1 + good.iter().filter(|&&b| b == b'\n').count();
        let column = 1 + good.iter().rev().take_while(|&&b| b != b'\n').count();
        (
            position(line, column),
            "not valid UTF-8; save the file as UTF-8".to_owned(),
        )
    })
}

/// The second half of [`document`]: the top-level object of the text of a file.
pub(crate) fn object(text: &str) -> Result<Map<String, Value>, (String, String)> {
    match serde_json::from_str(text) {
        Ok(Value::Object(root)) => Ok(root),
        Ok(_) => Err(("file".to_owned(), "expected an object: { .. }".to_owned())),
        Err(error) => {
            // The place is given apart from the text.
            let message = error.to_string();
            let what = message
                .rsplit_once(" at line ")
                .map_or(message.as_str(), |(what, _)| what);
            Err((position(error.line(), error.column()), what.to_owned()))
        }
    }
}

/// A JSON string with its quotes.
pub(crate) fn json_string(text: &str) -> String {
    Value::from(text).to_string()
}

/// The word of a value in a table of words.
pub(crate) fn word<T: PartialEq>(words: &[(&'static str, T)], value: &T) -> &'static str {
    words
        .iter()
        .find(|(_, known)| known == value)
        .map_or("", |&(word, _)| word)
}

/// The value of the word that `value` is, if it is one of the table.
pub(crate) fn lookup<T: Copy>(words: &[(&'static str, T)], value: &Value) -> Option<T> {
    let text = value.as_str()?;
    words
        .iter()
        .find(|(word, _)| *word == text)
        .map(|&(_, value)| value)
}

/// The words of a table, for saying what was expected: `"a" or "b"`.
pub(crate) fn alternatives<T>(words: &[(&'static str, T)]) -> String {
    let quoted: Vec<String> = words.iter().map(|(word, _)| json_string(word)).collect();
    quoted.join(" or ")
}

/// Whether a character could break or reorder the line it is shown in: controls,
/// line and paragraph separators, and the invisible format characters, the
/// bidirectional ones among them.
pub fn disturbs(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}'
                | '\u{600}'..='\u{605}'
                | '\u{61c}'
                | '\u{6dd}'
                | '\u{70f}'
                | '\u{890}'..='\u{891}'
                | '\u{8e2}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{110bd}'
                | '\u{110cd}'
                | '\u{13430}'..='\u{1343f}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

/// Text from a file, fit for a message: short and free of what [`disturbs`].
pub(crate) fn clean(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut out: String = chars
        .by_ref()
        .take(limit)
        .map(|c| if disturbs(c) { '?' } else { c })
        .collect();
    if chars.next().is_some() {
        out.push_str("...");
    }
    out
}

/// The path of a member of an object: `shell.program`, `shortcuts."tab.new"`.
pub(crate) fn member(object: &str, key: &str) -> String {
    let plain = !key.is_empty()
        && key.len() <= 60
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let key = if plain {
        key.to_owned()
    } else {
        json_string(&clean(key, 60))
    };
    if object.is_empty() {
        key
    } else {
        format!("{object}.{key}")
    }
}

/// An object or a list that is open at some point of a text.
enum Open {
    Object {
        keys: HashSet<String>,
        /// Of the member being read.
        key: String,
        /// The next string is a key.
        at_key: bool,
    },
    List {
        index: usize,
    },
}

/// The place of the member being read in the innermost of `open`.
fn place(open: &[Open]) -> String {
    open.iter().fold(String::new(), |at, open| match open {
        Open::Object { key, .. } => member(&at, key),
        Open::List { index } => format!("{at}[{index}]"),
    })
}

/// The places of the keys written a second time in their object, at most
/// `limit`, and the number of those past it. `Value` keeps the last one without
/// a word. `text` must be valid JSON.
pub(crate) fn duplicate_keys(text: &str, limit: usize) -> (Vec<String>, usize) {
    let mut found = Vec::new();
    let mut unlisted = 0;
    let mut open: Vec<Open> = Vec::new();
    let mut chars = text.char_indices();
    while let Some((start, c)) = chars.next() {
        match c {
            '{' => open.push(Open::Object {
                keys: HashSet::new(),
                key: String::new(),
                at_key: true,
            }),
            '[' => open.push(Open::List { index: 0 }),
            '}' | ']' => {
                open.pop();
            }
            ',' => match open.last_mut() {
                Some(Open::Object { at_key, .. }) => *at_key = true,
                Some(Open::List { index }) => *index += 1,
                None => {}
            },
            '"' => {
                let mut end = start;
                while let Some((at, c)) = chars.next() {
                    match c {
                        '\\' => {
                            chars.next();
                        }
                        '"' => {
                            end = at;
                            break;
                        }
                        _ => {}
                    }
                }
                let Some(Open::Object { keys, key, at_key }) = open.last_mut() else {
                    continue;
                };
                if !std::mem::take(at_key) {
                    continue;
                }
                // Escapes can spell one key in two ways.
                let Some(Ok(name)) = text.get(start..=end).map(serde_json::from_str::<String>)
                else {
                    continue;
                };
                let repeated = !keys.insert(name.clone());
                *key = name;
                if repeated {
                    if found.len() < limit {
                        found.push(place(&open));
                    } else {
                        unlisted += 1;
                    }
                }
            }
            _ => {}
        }
    }
    (found, unlisted)
}
