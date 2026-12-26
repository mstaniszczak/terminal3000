//! The line of a [`Request`] and of a [`Reply`]. Written by hand so that the
//! keys keep their order.

use std::fmt::Write;

use super::{
    Action, Answer, ErrorCode, FocusTarget, MAX_LINE_BYTES, PROTOCOL, Reply, Request, SIDES,
    WindowPanes,
};
use crate::json::{json_string, word};
use crate::layout::{PaneSpec, ShellRef};

type Members = Vec<(&'static str, String)>;

/// An object of values that are written already.
fn object(members: Members) -> String {
    let members: Vec<String> = members
        .into_iter()
        .map(|(key, value)| format!("{}:{value}", json_string(key)))
        .collect();
    format!("{{{}}}", members.join(","))
}

fn array(items: impl IntoIterator<Item = String>) -> String {
    let items: Vec<String> = items.into_iter().collect();
    format!("[{}]", items.join(","))
}

fn text(value: impl ToString) -> String {
    json_string(&value.to_string())
}

pub(super) fn request(request: &Request) -> String {
    let (command, args) = action(&request.action);
    let mut members = vec![
        ("v", PROTOCOL.to_string()),
        ("id", text(&request.id)),
        ("cmd", text(command)),
    ];
    if let Some(from) = &request.from {
        let from = vec![
            ("pane", text(&from.pane)),
            ("instance", text(&from.instance)),
        ];
        members.push(("from", object(from)));
    }
    if let Some(cwd) = &request.cwd {
        members.push(("cwd", text(cwd)));
    }
    members.push(("args", object(args)));
    object(members)
}

/// The `cmd` and the `args` of an action.
fn action(action: &Action) -> (&'static str, Members) {
    let mut args = Members::new();
    let command = match action {
        Action::Open {
            text: layout,
            title,
            layout: _,
        } => {
            args.push(("layout", text(layout)));
            args.extend(title.as_ref().map(|title| ("title", text(title))));
            "open"
        }
        Action::NewWindow { pane } => {
            pane_options(pane, &mut args);
            "new-window"
        }
        Action::NewTab {
            window,
            tab_name,
            tab_color,
            pane,
        } => {
            args.extend(window.map(|window| ("window", text(window))));
            args.extend(tab_name.as_ref().map(|name| ("tab_name", text(name))));
            args.extend(tab_color.map(|color| ("tab_color", text(color))));
            pane_options(pane, &mut args);
            "new-tab"
        }
        Action::Split {
            target,
            side,
            size,
            pane,
        } => {
            args.extend(target.map(|target| ("target", text(target))));
            args.push(("side", text(word(SIDES, side))));
            args.push(("size", size.to_string()));
            pane_options(pane, &mut args);
            "split"
        }
        Action::Focus(target) => {
            args.push(match target {
                FocusTarget::Pane(pane) => ("pane", text(pane)),
                FocusTarget::Tab(tab) => ("tab", text(tab)),
                FocusTarget::Window(window) => ("window", text(window)),
                FocusTarget::Jump(slot) => ("jump", slot.to_string()),
            });
            "focus"
        }
        Action::SaveLayout { window } => {
            args.extend(window.map(|window| ("window", text(window))));
            "save-layout"
        }
    };
    (command, args)
}

fn pane_options(pane: &PaneSpec, args: &mut Members) {
    args.extend(pane.name.as_ref().map(|name| ("name", text(name))));
    args.extend(pane.color.map(|color| ("color", text(color))));
    args.extend(pane.jump.map(|jump| ("jump", jump.to_string())));
    if !pane.focus {
        args.push(("focus", false.to_string()));
    }
    match &pane.shell {
        None => {}
        Some(ShellRef::Profile(name)) => args.push(("shell", text(name))),
        Some(ShellRef::Command(command)) => {
            let program = command
                .program
                .to_str()
                .map_or_else(|| "null".to_owned(), json_string);
            let mut shell = vec![("program", program)];
            if !command.args.is_empty() {
                shell.push(("args", array(command.args.iter().map(text))));
            }
            args.push(("shell", object(shell)));
        }
    }
    args.extend(pane.cwd.as_ref().map(|cwd| ("cwd", text(cwd))));
    args.extend(pane.run.as_ref().map(|run| ("run", text(run))));
}

pub(super) fn reply(reply: &Reply) -> String {
    let line = ascii(&whole(reply));
    if line.len() <= MAX_LINE_BYTES {
        return line;
    }
    let too_large = Reply::failure(
        reply.id.clone(),
        ErrorCode::TooLarge,
        "the reply is larger than 1 MiB",
    );
    ascii(&whole(&too_large))
}

pub(super) fn saved_reply(reply: &Reply, file: &str) -> String {
    let Ok(Answer::Saved {
        windows,
        tabs,
        panes,
        warnings,
        ..
    }) = &reply.outcome
    else {
        return self::reply(reply);
    };
    ascii(&object(vec![
        ("v", PROTOCOL.to_string()),
        ("id", text(&reply.id)),
        ("ok", true.to_string()),
        ("file", text(file)),
        ("windows", windows.to_string()),
        ("tabs", tabs.to_string()),
        ("panes", panes.to_string()),
        ("warnings", array(warnings.iter().map(text))),
    ]))
}

fn whole(reply: &Reply) -> String {
    let mut members = vec![
        ("v", PROTOCOL.to_string()),
        ("id", text(&reply.id)),
        ("ok", reply.outcome.is_ok().to_string()),
    ];
    match &reply.outcome {
        Ok(Answer::Pane { window, tab, pane }) => {
            members.push(("window", text(window)));
            members.push(("tab", text(tab)));
            members.push(("pane", text(pane)));
        }
        Ok(Answer::Opened { windows, warnings }) => {
            members.push(("windows", array(windows.iter().map(window_panes))));
            members.push(("warnings", array(warnings.iter().map(text))));
        }
        Ok(Answer::Saved {
            layout,
            windows,
            tabs,
            panes,
            warnings,
        }) => {
            members.push(("layout", text(layout)));
            members.push(("windows", windows.to_string()));
            members.push(("tabs", tabs.to_string()));
            members.push(("panes", panes.to_string()));
            members.push(("warnings", array(warnings.iter().map(text))));
        }
        Err(failure) => {
            let mut error = vec![
                ("code", text(failure.code.as_str())),
                ("message", text(&failure.message)),
            ];
            if !failure.problems.is_empty() {
                let problems = failure.problems.iter().map(|problem| {
                    object(vec![
                        ("at", text(&problem.at)),
                        ("text", text(&problem.text)),
                    ])
                });
                error.push(("problems", array(problems)));
            }
            members.push(("error", object(error)));
        }
    }
    object(members)
}

fn window_panes(window: &WindowPanes) -> String {
    let tabs = window.tabs.iter().map(|tab| {
        object(vec![
            ("tab", text(tab.tab)),
            ("panes", array(tab.panes.iter().map(text))),
        ])
    });
    object(vec![("window", text(window.window)), ("tabs", array(tabs))])
}

/// JSON with everything past ASCII, and DEL, written as `\uXXXX`. Such
/// characters only occur inside strings, where the escape means the same.
fn ascii(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if c < '\u{7f}' {
            out.push(c);
            continue;
        }
        for unit in c.encode_utf16(&mut [0; 2]) {
            // Writing to a string cannot fail.
            let _ = write!(out, "\\u{unit:04x}");
        }
    }
    out
}
