//! Why a turn ended, read from its last message: does it wait for the user?
//!
//! The message is taken as Markdown, roughly: fenced code blocks (``` and
//! `~~~`, also in a list item or a block quote, also never closed), inline code
//! spans, paragraphs and lists. Indented code blocks are not told apart from
//! indented text.

use std::borrow::Cow;

/// The wait marker unless the user chose another one.
pub const DEFAULT_WAIT_MARKER: &str = "[CZEKAM]";
/// Bytes of a message that are looked at, taken from its end.
pub const MESSAGE_TAIL_BYTES: usize = 16 * 1024;

/// The longest code fence written again at the start of a cut message.
const MAX_FENCE: usize = 32;
/// What a fence written again takes at most: the quote mark, the fence and the
/// line break.
const FENCE_ROOM: usize = MAX_FENCE + 3;

/// What the end of a turn says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The last line is the wait marker: waiting for the user.
    Marker,
    /// The last paragraph asks a question: waiting for the user.
    Question,
    /// Work goes on in the background.
    Background,
    /// Nothing is left to do.
    Done,
}

/// Classifies the last message of a turn; the first that holds wins:
///
/// 1. The last non-empty line is `marker`, spaces and `*`, `_` and backticks
///    around it apart, and is not part of a code block. An empty `marker`
///    switches this rule off.
/// 2. The last paragraph outside code blocks asks a question. Where it is a
///    list or a table, the lists and tables before it and the paragraph that
///    introduces them count too. A heading asks only as the last line of the
///    message: over content it names what follows. Inline code and URLs are
///    not read.
/// 3. `background`: there are tasks running in the background.
/// 4. Done.
pub fn classify(message: &str, background: bool, marker: &str) -> Verdict {
    let mut fences = Fences::default();
    let mut paragraphs: Vec<Vec<&str>> = Vec::new();
    let mut paragraph = Vec::new();
    // The last non-empty line and whether it is code.
    let mut last = None;
    // Whether the last line that says something is a heading.
    let mut ends_in_heading = false;
    for line in message.lines() {
        let code = fences.take(line);
        if !line.trim().is_empty() {
            last = Some((line, code));
        }
        let text = unquote(line).1;
        let says = !text.trim().is_empty() && !is_rule(text);
        if says {
            ends_in_heading = !code && is_heading(text);
        }
        if says && !code {
            paragraph.push(text);
        } else if !paragraph.is_empty() {
            paragraphs.push(std::mem::take(&mut paragraph));
        }
    }
    if !paragraph.is_empty() {
        paragraphs.push(paragraph);
    }

    if last.is_some_and(|(line, code)| !code && is_marker(line, marker)) {
        Verdict::Marker
    } else if asks(&paragraphs, ends_in_heading) {
        Verdict::Question
    } else if background {
        Verdict::Background
    } else {
        Verdict::Done
    }
}

/// The last [`MESSAGE_TAIL_BYTES`] of a message at most, from the start of a
/// line where there is one. A cut inside a code block opens the block again, so
/// that its end is not read as the start of one.
pub(super) fn tail(message: &str) -> Cow<'_, str> {
    if message.len() <= MESSAGE_TAIL_BYTES {
        return Cow::Borrowed(message);
    }
    let mut start = message.len() - (MESSAGE_TAIL_BYTES - FENCE_ROOM);
    while !message.is_char_boundary(start) {
        start += 1;
    }
    let (head, rest) = message.split_at(start);
    if !head.ends_with('\n')
        && let Some(end) = rest.find('\n')
        && rest
            .get(end + 1..)
            .is_some_and(|next| !next.trim().is_empty())
    {
        start += end + 1;
    }
    let (head, rest) = message.split_at(start);
    let mut fences = Fences::default();
    for line in head.lines() {
        fences.take(line);
    }
    match fences.open {
        None => Cow::Borrowed(rest),
        Some(fence) => {
            let quote = if fence.quoted { "> " } else { "" };
            let marks = String::from(fence.mark).repeat(fence.length.min(MAX_FENCE));
            Cow::Owned(format!("{quote}{marks}\n{rest}"))
        }
    }
}

/// The fence of a code block that is open.
#[derive(Debug, Clone, Copy)]
struct Fence {
    mark: char,
    length: usize,
    /// In a block quote, whose end ends the block.
    quoted: bool,
}

/// Which lines are code, one line after another.
#[derive(Debug, Default)]
struct Fences {
    open: Option<Fence>,
}

impl Fences {
    /// Takes the next line; true when it is part of a code block, the fences
    /// included.
    fn take(&mut self, line: &str) -> bool {
        let (quoted, text) = unquote(line);
        if let Some(fence) = self.open {
            if quoted || !fence.quoted {
                let body = if fence.quoted { text } else { line }.trim();
                if body.len() >= fence.length && body.chars().all(|c| c == fence.mark) {
                    self.open = None;
                }
                return true;
            }
            self.open = None;
        }
        let text = text.trim_start();
        let text = after_list_marker(text).unwrap_or(text).trim_start();
        let Some(mark @ ('`' | '~')) = text.chars().next() else {
            return false;
        };
        let info = text.trim_start_matches(mark);
        let length = text.len() - info.len();
        // Backticks in the rest of the line make it inline code.
        if length < 3 || (mark == '`' && info.contains('`')) {
            return false;
        }
        self.open = Some(Fence {
            mark,
            length,
            quoted,
        });
        true
    }
}

/// Whether the line is in a block quote, and what it says there.
fn unquote(line: &str) -> (bool, &str) {
    let mut text = line;
    let mut quoted = false;
    while let Some(rest) = text.trim_start().strip_prefix('>') {
        text = rest.strip_prefix(' ').unwrap_or(rest);
        quoted = true;
    }
    (quoted, text)
}

/// A horizontal rule, which separates paragraphs and is none.
fn is_rule(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    match marks.next() {
        Some(first @ ('-' | '*' | '_')) => {
            let mut more = 0;
            marks.all(|c| {
                more += 1;
                c == first
            }) && more >= 2
        }
        _ => false,
    }
}

/// What follows the list marker that `text` starts with: `-`, `*`, `+`, a
/// bullet, `1.`, `1)`, `a)`, `A.`, `A)` or `(a)`. A number or letter may be in
/// emphasis marks.
fn after_list_marker(text: &str) -> Option<&str> {
    let ends_marker = |rest: &str| {
        rest.is_empty() || rest.starts_with(|c: char| c.is_whitespace() || c == '*' || c == '_')
    };
    if let Some(rest) = text.strip_prefix(['-', '*', '+', '•'])
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return Some(rest);
    }
    let emphasis = ['*', '_'];
    let text = text.trim_start_matches(emphasis);
    let (open, label) = match text.strip_prefix('(') {
        Some(label) => (true, label),
        None => (false, text),
    };
    let after_digits = label.trim_start_matches(|c: char| c.is_ascii_digit());
    let (after, delimiters): (&str, &[char]) = match label.len() - after_digits.len() {
        0 => {
            let mut chars = label.chars();
            let letter = chars.next().filter(char::is_ascii_alphabetic)?;
            // A small letter with a period is more often an abbreviation.
            let delimiters: &[char] = if letter.is_ascii_uppercase() {
                &['.', ')']
            } else {
                &[')']
            };
            (chars.as_str(), delimiters)
        }
        1..=3 => (after_digits, &['.', ')']),
        _ => return None,
    };
    let delimiters = if open { &[')'] } else { delimiters };
    let rest = after
        .trim_start_matches(emphasis)
        .strip_prefix(delimiters)?;
    ends_marker(rest).then_some(rest)
}

/// Whether a paragraph is a list, every line starting an item or continuing
/// one, or a table: what may follow a question as its options.
fn holds_options(paragraph: &[&str]) -> bool {
    let list = paragraph.iter().all(|line| {
        line.starts_with("  ")
            || line.starts_with('\t')
            || after_list_marker(line.trim_start()).is_some()
    });
    list || paragraph
        .iter()
        .all(|line| line.trim_start().starts_with('|'))
}

/// A `#` heading.
fn is_heading(line: &str) -> bool {
    let line = line.trim_start();
    let title = line.trim_start_matches('#');
    (1..=6).contains(&(line.len() - title.len()))
        && (title.is_empty() || title.starts_with(char::is_whitespace))
}

fn is_marker(line: &str, marker: &str) -> bool {
    let marker = marker.trim();
    let line = line.trim();
    let bare = line.trim_matches(['*', '_', '`']).trim();
    !marker.is_empty() && (line == marker || bare == marker)
}

/// Whether the last paragraph asks, or one that options at the end follow.
/// With `ends_in_heading` the very last line is a heading, which may ask.
fn asks(paragraphs: &[Vec<&str>], ends_in_heading: bool) -> bool {
    let mut heading_may_ask = ends_in_heading;
    for paragraph in paragraphs.iter().rev() {
        let lines: Vec<&str> = paragraph
            .iter()
            .enumerate()
            .filter(|&(at, line)| {
                !is_heading(line) || (heading_may_ask && at + 1 == paragraph.len())
            })
            // A backslash at the end of a line only breaks it.
            .map(|(_, line)| line.strip_suffix('\\').unwrap_or(line))
            .collect();
        heading_may_ask = false;
        let text = without_urls(&without_code(&lines.join("\n")));
        if text.lines().any(line_asks) {
            return true;
        }
        if !holds_options(paragraph) {
            break;
        }
    }
    false
}

/// The text with `x` in place of every inline code span: a run of backticks up
/// to the next run of the same length.
fn without_code(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        let (before, from) = rest.split_at(start);
        out.push_str(before);
        let after = from.trim_start_matches('`');
        let ticks = from.len() - after.len();
        match closing_run(after, ticks) {
            Some(end) => {
                out.push('x');
                rest = after.get(end..).unwrap_or_default();
            }
            None => {
                out.push_str(from.get(..ticks).unwrap_or_default());
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The end of the first run of exactly `ticks` backticks.
fn closing_run(text: &str, ticks: usize) -> Option<usize> {
    let mut run = 0;
    for (at, byte) in text.bytes().enumerate() {
        if byte == b'`' {
            run += 1;
        } else if run == ticks {
            return Some(at);
        } else {
            run = 0;
        }
    }
    (run == ticks).then_some(text.len())
}

/// The text with `x` in place of every URL, the punctuation at its end kept: a
/// question may end in one.
fn without_urls(text: &str) -> String {
    let ends_url =
        |c: char| c.is_whitespace() || matches!(c, ')' | ']' | '}' | '>' | '<' | '"' | '`');
    let mut out = String::with_capacity(text.len());
    for piece in text.split_inclusive(ends_url) {
        let word = piece.strip_suffix(ends_url).unwrap_or(piece);
        match url_start(word) {
            Some(start) => {
                let (before, url) = word.split_at(start);
                let kept = url.trim_end_matches([
                    '?', '？', '!', '.', ',', ';', ':', '*', '_', '~', '\'', '”', '“', '’', '»',
                    '…', '|',
                ]);
                out.push_str(before);
                out.push('x');
                out.push_str(url.get(kept.len()..).unwrap_or_default());
                out.push_str(piece.get(word.len()..).unwrap_or_default());
            }
            None => out.push_str(piece),
        }
    }
    out
}

/// Where a URL starts in a word: a scheme with `://`, or `www.`.
fn url_start(word: &str) -> Option<usize> {
    let scheme = word.find("://").and_then(|at| {
        let before = word.get(..at)?;
        let start = before
            .trim_end_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
            .len();
        (start < at).then_some(start)
    });
    let www = word.match_indices("www.").map(|(at, _)| at).find(|&at| {
        !word
            .get(..at)
            .is_some_and(|before| before.ends_with(char::is_alphanumeric))
    });
    scheme.into_iter().chain(www).min()
}

/// Whether a line has a question mark that ends a sentence: one followed, after
/// closing marks and punctuation, by nothing, a space or a symbol. Operators do
/// not count: `??` and `?.` set off by a space, and a single `?` between spaces
/// with ` : ` later in the line (a ternary).
fn line_asks(line: &str) -> bool {
    // The full-width mark has no other use.
    if line.contains('？') {
        return true;
    }
    let colon = line.rfind(" : ");
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if c != '?' {
            continue;
        }
        while chars.next_if(|&(_, c)| may_follow(c)).is_some() {}
        let ends = chars.peek().is_none_or(|&(_, next)| {
            next.is_whitespace() || next == '<' || (!next.is_ascii() && !next.is_alphanumeric())
        });
        if !ends || is_operator(line, at) {
            continue;
        }
        let ternary = line
            .get(..at)
            .is_some_and(|before| before.ends_with(char::is_whitespace))
            && line
                .get(at + 1..)
                .is_some_and(|after| after.starts_with(char::is_whitespace))
            && colon.is_some_and(|colon| colon > at);
        if !ternary {
            return true;
        }
    }
    false
}

/// Whether the question marks at `at` are `??` or `?.` written as an operator.
fn is_operator(line: &str, at: usize) -> bool {
    let (before, from) = line.split_at(at);
    let after = from.trim_start_matches('?');
    let spaced = before.ends_with(char::is_whitespace);
    match from.len() - after.len() {
        // At the start of a line, as `git status` writes it, or within it.
        2 => spaced || (before.is_empty() && after.starts_with(char::is_whitespace)),
        1 => spaced && after.starts_with('.'),
        _ => false,
    }
}

/// Closing quotes, brackets, emphasis and punctuation that may stand between a
/// question mark and the end of its sentence.
fn may_follow(c: char) -> bool {
    matches!(
        c,
        '?' | '!'
            | '.'
            | ','
            | '…'
            | ')'
            | ']'
            | '}'
            | '>'
            | '"'
            | '\''
            | '”'
            | '“'
            | '’'
            | '‘'
            | '»'
            | '«'
            | '*'
            | '_'
            | '~'
            | '|'
    )
}

#[cfg(test)]
mod tests;
