//! Editing a JSON text where it stands: where each value is, cutting members and
//! elements out, and adding some, with every other byte left as it was.

use std::fmt::Write as _;
use std::ops::Range;

use serde_json::Value;

/// Longest indentation step that is taken over from a file.
const MAX_SPACES: usize = 8;

/// A value of the text.
#[derive(Debug)]
pub(super) struct Node {
    /// Where the value begins and ends, in bytes.
    pub start: usize,
    pub end: usize,
    /// The members of an object or the elements of an array, as written.
    pub children: Vec<Child>,
}

#[derive(Debug)]
pub(super) struct Child {
    /// The key of a member; `None` for an element of an array.
    pub key: Option<String>,
    /// Where the member or element begins: at the key of a member.
    pub start: usize,
    pub value: Node,
}

impl Node {
    /// The value of the member `key` of an object.
    pub fn member(&self, key: &str) -> Option<&Node> {
        self.children
            .iter()
            .find(|child| child.key.as_deref() == Some(key))
            .map(|child| &child.value)
    }
}

/// Where everything stands in `text`, which must have been read as valid JSON
/// before: that is what bounds the depth of the recursion here. `None` if the
/// text is not what that promises.
pub(super) fn scan(text: &str) -> Option<Node> {
    Scanner { text, at: 0 }.value()
}

struct Scanner<'a> {
    text: &'a str,
    at: usize,
}

impl Scanner<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.at += 1;
        }
    }

    /// Goes over the string that begins here.
    fn string(&mut self) -> Option<()> {
        self.at += 1;
        loop {
            match self.peek()? {
                b'"' => {
                    self.at += 1;
                    return Some(());
                }
                b'\\' => self.at += 2,
                _ => self.at += 1,
            }
        }
    }

    fn value(&mut self) -> Option<Node> {
        self.skip_space();
        let start = self.at;
        let mut children = Vec::new();
        match self.peek()? {
            open @ (b'{' | b'[') => {
                let close = if open == b'{' { b'}' } else { b']' };
                self.at += 1;
                loop {
                    self.skip_space();
                    match self.peek()? {
                        byte if byte == close => break,
                        b',' => self.at += 1,
                        _ => children.push(self.child(open == b'{')?),
                    }
                }
                self.at += 1;
            }
            b'"' => self.string()?,
            _ => {
                while !matches!(
                    self.peek(),
                    None | Some(b',' | b']' | b'}' | b' ' | b'\t' | b'\r' | b'\n')
                ) {
                    self.at += 1;
                }
                // Nothing that is a value: the text is not what was promised,
                // and going on would not move.
                if self.at == start {
                    return None;
                }
            }
        }
        Some(Node {
            start,
            end: self.at,
            children,
        })
    }

    fn child(&mut self, keyed: bool) -> Option<Child> {
        let start = self.at;
        let mut key = None;
        if keyed {
            if self.peek()? != b'"' {
                return None;
            }
            self.string()?;
            key = Some(serde_json::from_str(self.text.get(start..self.at)?).ok()?);
            self.skip_space();
            if self.peek()? != b':' {
                return None;
            }
            self.at += 1;
        }
        let value = self.value()?;
        Some(Child { key, start, value })
    }
}

/// One change of a text: these bytes give way to that.
#[derive(Debug)]
pub(super) struct Edit {
    pub range: Range<usize>,
    pub text: String,
}

/// `text` with `edits`, which do not overlap. `None` if they do or do not fit.
pub(super) fn apply(text: &str, mut edits: Vec<Edit>) -> Option<String> {
    edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
    let added: usize = edits.iter().map(|edit| edit.text.len()).sum();
    let mut out = String::with_capacity(text.len() + added);
    let mut done = 0;
    for edit in edits {
        out.push_str(text.get(done..edit.range.start)?);
        out.push_str(&edit.text);
        done = edit.range.end;
    }
    out.push_str(text.get(done..)?);
    Some(out)
}

/// The edits that take out the children of `node` for which `gone` is true,
/// each with the comma that belongs to it. Taking out what [`append`] added
/// gives the text from before.
pub(super) fn cut(node: &Node, gone: &[bool], edits: &mut Vec<Edit>) {
    let children = &node.children;
    let mut first = 0;
    while first < children.len() {
        if gone.get(first) != Some(&true) {
            first += 1;
            continue;
        }
        let mut after = first + 1;
        while after < children.len() && gone.get(after) == Some(&true) {
            after += 1;
        }
        let range = if let Some(next) = children.get(after) {
            // Up to the next one, which moves to where the first stood.
            children.get(first).map(|child| child.start..next.start)
        } else if let Some(before) = first.checked_sub(1).and_then(|at| children.get(at)) {
            children.last().map(|last| before.value.end..last.value.end)
        } else {
            // Nothing is left between the brackets.
            Some(node.start + 1..node.end.saturating_sub(1))
        };
        if let Some(range) = range {
            edits.push(Edit {
                range,
                text: String::new(),
            });
        }
        first = after;
    }
}

/// A value to be written.
#[derive(Debug, Clone)]
pub(super) enum New {
    Text(String),
    Number(u32),
    Flag(bool),
    List(Vec<New>),
    Map(Vec<(&'static str, New)>),
}

/// How a file is written.
#[derive(Debug)]
pub(super) struct Style {
    /// The line end.
    eol: &'static str,
    /// One step of indentation.
    unit: String,
    /// Everything on one line, without spaces.
    tight: bool,
}

impl Style {
    /// The style of `text`, whose top-level object is `root`.
    pub fn of(text: &str, root: &Node) -> Self {
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let step = text.lines().find_map(|line| {
            let rest = line.trim_start_matches([' ', '\t']);
            let indent = &line[..line.len() - rest.len()];
            (!indent.is_empty() && !rest.is_empty()).then_some(indent)
        });
        let unit = match step {
            Some(step) if step.starts_with('\t') => "\t".to_owned(),
            Some(step) => " ".repeat(step.len().min(MAX_SPACES)),
            None => "  ".to_owned(),
        };
        let tight = !root.children.is_empty()
            && text
                .get(root.start..root.end)
                .is_some_and(|root| !root.contains('\n'));
        Self { eol, unit, tight }
    }
}

/// Where a value is written.
#[derive(Clone, Copy)]
enum Layout<'a> {
    /// On lines of its own, the first of which has this indentation.
    Lines(&'a str),
    /// On the line, with a space after `:` and `,`.
    Spaced,
    Tight,
}

fn quoted(out: &mut String, text: &str) {
    // Writing into a `String` cannot fail.
    let _ = write!(out, "{}", Value::from(text));
}

fn write_value(out: &mut String, value: &New, layout: Layout<'_>, style: &Style) {
    match value {
        New::Text(text) => quoted(out, text),
        New::Number(number) => {
            let _ = write!(out, "{number}");
        }
        New::Flag(flag) => {
            let _ = write!(out, "{flag}");
        }
        New::List(items) => {
            let items = items.iter().map(|item| (None, item));
            write_group(out, ['[', ']'], items, layout, style);
        }
        New::Map(members) => {
            let members = members.iter().map(|(key, value)| (Some(*key), value));
            write_group(out, ['{', '}'], members, layout, style);
        }
    }
}

fn write_member(
    out: &mut String,
    key: Option<&str>,
    value: &New,
    layout: Layout<'_>,
    style: &Style,
) {
    if let Some(key) = key {
        quoted(out, key);
        out.push_str(if matches!(layout, Layout::Tight) {
            ":"
        } else {
            ": "
        });
    }
    write_value(out, value, layout, style);
}

fn write_group<'a>(
    out: &mut String,
    [open, close]: [char; 2],
    items: impl ExactSizeIterator<Item = (Option<&'a str>, &'a New)>,
    layout: Layout<'_>,
    style: &Style,
) {
    out.push(open);
    let empty = items.len() == 0;
    let inner = match layout {
        Layout::Lines(indent) => format!("{indent}{}", style.unit),
        Layout::Spaced | Layout::Tight => String::new(),
    };
    for (index, (key, value)) in items.enumerate() {
        match layout {
            Layout::Lines(_) => {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(style.eol);
                out.push_str(&inner);
                write_member(out, key, value, Layout::Lines(&inner), style);
            }
            Layout::Spaced | Layout::Tight => {
                if index > 0 {
                    out.push_str(if matches!(layout, Layout::Tight) {
                        ","
                    } else {
                        ", "
                    });
                }
                write_member(out, key, value, layout, style);
            }
        }
    }
    if let Layout::Lines(indent) = layout
        && !empty
    {
        out.push_str(style.eol);
        out.push_str(indent);
    }
    out.push(close);
}

/// The indentation of the line that `at` is on.
fn line_indent(text: &str, at: usize) -> &str {
    let before = text.get(..at).unwrap_or_default();
    let line = &before[before.rfind('\n').map_or(0, |end| end + 1)..];
    let rest = line.trim_start_matches([' ', '\t']);
    &line[..line.len() - rest.len()]
}

/// The edit that adds `items` at the end of the object or array `node`, written
/// like what is there.
pub(super) fn append(
    text: &str,
    node: &Node,
    items: &[(Option<&str>, New)],
    style: &Style,
) -> Edit {
    let open = node.start + 1;
    let inside = text
        .get(open..node.end.saturating_sub(1))
        .unwrap_or_default();
    let last = node.children.last();
    let one_line = last.is_some() && !inside.contains('\n');
    let mut out = String::new();
    if style.tight || one_line {
        let (layout, comma) = if style.tight {
            (Layout::Tight, ",")
        } else {
            (Layout::Spaced, ", ")
        };
        for (index, (key, value)) in items.iter().enumerate() {
            if index > 0 || last.is_some() {
                out.push_str(comma);
            }
            write_member(&mut out, *key, value, layout, style);
        }
    } else {
        let base = line_indent(text, node.start);
        let indent = match last {
            // Under the last one, if that begins its line.
            Some(last) => {
                let indent = line_indent(text, last.start);
                // Where the line would begin if the indentation of its line
                // stood right before the last one. In bytes: with something
                // else there, that may be inside of a character.
                let start_of_line = last.start.saturating_sub(indent.len());
                let before = text.as_bytes().get(..start_of_line).unwrap_or_default();
                if before.is_empty() || before.ends_with(b"\n") {
                    indent.to_owned()
                } else {
                    format!("{base}{}", style.unit)
                }
            }
            None => format!("{base}{}", style.unit),
        };
        for (index, (key, value)) in items.iter().enumerate() {
            if index > 0 || last.is_some() {
                out.push(',');
            }
            out.push_str(style.eol);
            out.push_str(&indent);
            write_member(&mut out, *key, value, Layout::Lines(&indent), style);
        }
        if last.is_none() && !inside.contains('\n') {
            out.push_str(style.eol);
            out.push_str(base);
        }
    }
    let at = last.map_or(open, |last| last.value.end);
    Edit {
        range: at..at,
        text: out,
    }
}
