//! The text of a layout file. Written by hand so that the keys keep their
//! order and a pane stays on one line.

use super::{
    AXES, Layout, MAX_DEPTH, Node, PaneSpec, Problem, ShellRef, TabSpec, VERSION, WindowSpec,
};
use crate::json::{json_string, word};

/// The indentation stops growing here, so that deep nesting does not make a
/// file of little but spaces.
const MAX_INDENT: usize = 32;

enum Out {
    /// Written as it is.
    Plain(String),
    List(Vec<Out>),
    Object(Vec<(&'static str, Out)>),
}

fn text(value: &str) -> Out {
    Out::Plain(json_string(value))
}

fn number(value: impl ToString) -> Out {
    Out::Plain(value.to_string())
}

impl Out {
    /// A list or an object of plain values goes on one line.
    fn is_one_line(&self) -> bool {
        let plain = |out: &Out| matches!(out, Out::Plain(_));
        match self {
            Out::Plain(_) => true,
            Out::List(items) => items.iter().all(plain),
            Out::Object(members) => members.iter().all(|(_, value)| plain(value)),
        }
    }

    fn write(&self, indent: usize, to: &mut String) {
        let (open, close, items): (char, char, Vec<(Option<&str>, &Out)>) = match self {
            Out::Plain(value) => {
                to.push_str(value);
                return;
            }
            Out::List(items) => ('[', ']', items.iter().map(|item| (None, item)).collect()),
            Out::Object(members) => (
                '{',
                '}',
                members.iter().map(|(k, v)| (Some(*k), v)).collect(),
            ),
        };
        let one_line = self.is_one_line();
        // Braces stand off their content, brackets do not.
        let pad = one_line && open == '{' && !items.is_empty();
        let new_line = |to: &mut String, indent: usize| {
            to.push('\n');
            to.extend(std::iter::repeat_n(' ', indent.min(MAX_INDENT)));
        };
        to.push(open);
        for (at, (key, value)) in items.iter().enumerate() {
            if at > 0 {
                to.push(',');
            }
            if !one_line {
                new_line(to, indent + 2);
            } else if at > 0 || pad {
                to.push(' ');
            }
            if let Some(key) = key {
                to.push_str(&json_string(key));
                to.push_str(": ");
            }
            value.write(indent + 2, to);
        }
        if !one_line {
            new_line(to, indent);
        } else if pad {
            to.push(' ');
        }
        to.push(close);
    }
}

/// The file of `layout`. What the file cannot say is a problem; everything
/// else is left to the reader to judge.
pub(super) fn render(layout: &Layout) -> Result<String, Problem> {
    let windows = layout
        .windows
        .iter()
        .enumerate()
        .map(|(index, spec)| window(&format!("windows[{index}]"), spec))
        .collect::<Result<_, _>>()?;
    let file = Out::Object(vec![
        ("version", number(VERSION)),
        ("windows", Out::List(windows)),
    ]);
    let mut out = String::new();
    file.write(0, &mut out);
    out.push('\n');
    Ok(out)
}

fn window(at: &str, window: &WindowSpec) -> Result<Out, Problem> {
    let mut members = Vec::new();
    if let Some(size) = window.size {
        let size = vec![
            ("columns", number(size.columns)),
            ("rows", number(size.rows)),
        ];
        members.push(("size", Out::Object(size)));
    }
    if window.maximized {
        members.push(("maximized", number(true)));
    }
    if window.active_tab != 0 {
        members.push(("active_tab", number(window.active_tab.saturating_add(1))));
    }
    let tabs = window
        .tabs
        .iter()
        .enumerate()
        .map(|(index, spec)| tab(&format!("{at}.tabs[{index}]"), spec))
        .collect::<Result<_, _>>()?;
    members.push(("tabs", Out::List(tabs)));
    Ok(Out::Object(members))
}

fn tab(at: &str, tab: &TabSpec) -> Result<Out, Problem> {
    let mut members = Vec::new();
    if let Some(name) = &tab.name {
        members.push(("name", text(name)));
    }
    if let Some(color) = tab.color {
        members.push(("color", text(&color.to_string())));
    }
    members.push(("root", node(&format!("{at}.root"), 1, &tab.root, 0)?));
    Ok(Out::Object(members))
}

/// A node inside `depth` splits, with `size` in its parent.
fn node(at: &str, size: u32, node_: &Node, depth: usize) -> Result<Out, Problem> {
    let mut members = Vec::new();
    if size != 1 {
        members.push(("size", number(size)));
    }
    match node_ {
        Node::Pane(spec) => pane(at, spec, &mut members)?,
        Node::Split { axis, children } => {
            // Also bounds the recursion.
            if depth >= MAX_DEPTH {
                return Err(Problem {
                    at: at.to_owned(),
                    text: format!("splits nested more than {MAX_DEPTH} deep"),
                });
            }
            members.push(("split", text(word(AXES, axis))));
            let children = children
                .iter()
                .enumerate()
                .map(|(index, child)| {
                    let at = format!("{at}.children[{index}]");
                    node(&at, child.size, &child.node, depth + 1)
                })
                .collect::<Result<_, _>>()?;
            members.push(("children", Out::List(children)));
        }
    }
    Ok(Out::Object(members))
}

fn pane(at: &str, pane: &PaneSpec, members: &mut Vec<(&'static str, Out)>) -> Result<(), Problem> {
    if let Some(name) = &pane.name {
        members.push(("name", text(name)));
    }
    if let Some(color) = pane.color {
        members.push(("color", text(&color.to_string())));
    }
    if let Some(jump) = pane.jump {
        members.push(("jump", number(jump)));
    }
    if pane.focus {
        members.push(("focus", number(true)));
    }
    match &pane.shell {
        None => {}
        Some(ShellRef::Profile(name)) => members.push(("shell", text(name))),
        Some(ShellRef::Command(command)) => {
            let program = command.program.to_str().ok_or_else(|| Problem {
                at: format!("{at}.shell.program"),
                text: "is not valid Unicode".to_owned(),
            })?;
            let mut shell = vec![("program", text(program))];
            if !command.args.is_empty() {
                let args = command.args.iter().map(|arg| text(arg)).collect();
                shell.push(("args", Out::List(args)));
            }
            members.push(("shell", Out::Object(shell)));
        }
    }
    if let Some(cwd) = &pane.cwd {
        members.push(("cwd", text(cwd)));
    }
    if let Some(run) = &pane.run {
        members.push(("run", text(run)));
    }
    Ok(())
}
