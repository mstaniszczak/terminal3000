//! From a line to a [`Request`] or a [`Reply`].

use std::str::FromStr;

use serde_json::{Map, Value};

use super::{
    Action, Answer, BadReply, CODES, DEFAULT_SHARE, ErrorCode, Failure, FocusTarget, MAX_ID_CHARS,
    MAX_LINE_BYTES, MAX_ORIGIN_CHARS, Origin, PROTOCOL, Reply, Request, SIDES, TabPanes,
    WindowPanes,
};
use crate::json::{self, alternatives, lookup, member};
use crate::layout::{self, MAX_PATH_CHARS, PANE_KEYS, PaneSpec, Problem, Reader};
use crate::model::{ParseIdError, Side};
use crate::settings::Settings;

const ARGS: &str = "args";

/// The top-level object of a line, and what is wrong if there is none.
fn object(line: &str) -> Result<Map<String, Value>, String> {
    match json::document(line.as_bytes(), MAX_LINE_BYTES, "larger than 1 MiB") {
        Ok((_, root)) => Ok(root),
        Err((at, what)) if at == "file" => Err(what),
        Err((at, what)) => Err(format!("{at}: {what}")),
    }
}

/// The first key written twice, if any.
fn written_twice(line: &str) -> Option<String> {
    let (places, _) = json::duplicate_keys(line, 1);
    places
        .first()
        .map(|place| format!("{place}: written twice in one object"))
}

/// One message for a list of problems, which is not empty.
fn summary(problems: &[Problem]) -> String {
    let first = match problems.first() {
        Some(problem) if problem.at == "file" => problem.text.clone(),
        Some(problem) => problem.to_string(),
        None => String::new(),
    };
    match problems.len().saturating_sub(1) {
        0 => first,
        more => format!("{first} (and {more} more)"),
    }
}

pub(super) fn request(line: &str, settings: &Settings) -> Result<Request, Reply> {
    let line = line.trim_end_matches(['\r', '\n']);
    if line.len() > MAX_LINE_BYTES {
        return Err(Reply::failure(
            "",
            ErrorCode::TooLarge,
            "the request is larger than 1 MiB",
        ));
    }
    let bad = |id: &str, message: String| Reply::failure(id, ErrorCode::BadRequest, message);
    let root = object(line).map_err(|what| bad("", what))?;
    let id = root
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| id.chars().nth(MAX_ID_CHARS).is_none());
    let echo = id.unwrap_or_default();
    // Before anything else: another version may have other keys.
    if root.get("v").and_then(Value::as_u64) != Some(u64::from(PROTOCOL)) {
        return Err(Reply::failure(
            echo,
            ErrorCode::Version,
            format!("this program speaks version {PROTOCOL}: expected \"v\": {PROTOCOL}"),
        ));
    }
    if let Some(what) = written_twice(line) {
        return Err(bad(echo, what));
    }

    let mut reader = Reader::for_request(settings);
    reader.known_keys("", &root, &["v", "id", "cmd", "from", "cwd", "args"]);
    if id.is_none() {
        reader.report(
            "id",
            format!("expected a string of at most {MAX_ID_CHARS} characters"),
        );
    }
    let from = root
        .get("from")
        .and_then(|value| origin(&mut reader, value));
    let cwd = root
        .get("cwd")
        .and_then(|value| reader.windows_directory("cwd", value));
    let empty = Map::new();
    let args = match root.get(ARGS) {
        Some(value) => reader.object(ARGS, value).unwrap_or(&empty),
        None => &empty,
    };
    let command = root.get("cmd").and_then(Value::as_str);
    let action = match command {
        Some("open") => Some(open(&mut reader, args, settings).map_err(|problems| Reply {
            id: echo.to_owned(),
            outcome: Err(Failure {
                code: ErrorCode::BadLayout,
                message: format!("the layout is not valid: {}", summary(&problems)),
                problems,
            }),
        })?),
        Some("new-window") => {
            known_args(&mut reader, args, &[]);
            Some(Some(Action::NewWindow {
                pane: pane(&mut reader, args),
            }))
        }
        Some("new-tab") => Some(Some(new_tab(&mut reader, args))),
        Some("split") => Some(Some(split(&mut reader, args))),
        Some("focus") => Some(focus(&mut reader, args)),
        Some("save-layout") => {
            reader.known_keys(ARGS, args, &["window"]);
            Some(Some(Action::SaveLayout {
                window: identifier(&mut reader, args, "window"),
            }))
        }
        _ => {
            reader.report(
                "cmd",
                "expected one of: open, new-window, new-tab, split, focus, save-layout",
            );
            None
        }
    };

    match reader.finish(action.flatten()) {
        Ok(Some(action)) => Ok(Request {
            id: echo.to_owned(),
            from,
            cwd,
            action,
        }),
        // Every way to no action reports why.
        Ok(None) => Err(bad(echo, "nothing to do".to_owned())),
        Err(problems) => {
            // Only where `shell` means something, and only when the name is
            // all that is wrong.
            let takes_shell = matches!(command, Some("new-window" | "new-tab" | "split"));
            let name = args.get("shell").and_then(Value::as_str);
            let shell = member(ARGS, "shell");
            let unknown_shell = takes_shell
                && name.is_some_and(|name| settings.check_profile(name).is_err())
                && matches!(problems.as_slice(), [only] if only.at == shell);
            let code = if unknown_shell {
                ErrorCode::UnknownShell
            } else {
                ErrorCode::BadRequest
            };
            Err(Reply::failure(echo, code, summary(&problems)))
        }
    }
}

fn origin(reader: &mut Reader<'_>, value: &Value) -> Option<Origin> {
    let object = reader.object("from", value)?;
    reader.known_keys("from", object, &["pane", "instance"]);
    let mut text = |key: &str| {
        let at = member("from", key);
        match object.get(key) {
            Some(value) => reader.text(&at, value, MAX_ORIGIN_CHARS),
            None => {
                reader.report(at, "missing");
                None
            }
        }
    };
    let pane = text("pane");
    let instance = text("instance");
    Some(Origin {
        pane: pane?,
        instance: instance?,
    })
}

/// The problems are those of the layout; what is wrong with the request itself
/// is reported to `reader`.
fn open(
    reader: &mut Reader<'_>,
    args: &Map<String, Value>,
    settings: &Settings,
) -> Result<Option<Action>, Vec<Problem>> {
    reader.known_keys(ARGS, args, &["layout", "title"]);
    let title = args
        .get("title")
        .and_then(|value| reader.text(&member(ARGS, "title"), value, MAX_PATH_CHARS));
    let Some(text) = args.get("layout").and_then(Value::as_str) else {
        reader.report(member(ARGS, "layout"), "expected the text of a layout file");
        return Ok(None);
    };
    let layout = layout::parse(text.as_bytes(), settings)?;
    Ok(Some(Action::Open {
        text: text.to_owned(),
        layout: Some(Box::new(layout)),
        title,
    }))
}

/// Refuses what is neither a pane option nor one of `own`.
fn known_args(reader: &mut Reader<'_>, args: &Map<String, Value>, own: &[&str]) {
    let known: Vec<&str> = own.iter().chain(&PANE_KEYS).copied().collect();
    reader.known_keys(ARGS, args, &known);
}

/// The pane options, read as the keys of a pane of a layout.
fn pane(reader: &mut Reader<'_>, args: &Map<String, Value>) -> Box<PaneSpec> {
    let options: Map<String, Value> = PANE_KEYS
        .iter()
        .filter_map(|&key| Some((key.to_owned(), args.get(key)?.clone())))
        .collect();
    let mut pane = reader.pane(ARGS, &options);
    if !options.contains_key("focus") {
        pane.focus = true;
    }
    Box::new(pane)
}

fn new_tab(reader: &mut Reader<'_>, args: &Map<String, Value>) -> Action {
    known_args(reader, args, &["window", "tab_name", "tab_color"]);
    Action::NewTab {
        window: identifier(reader, args, "window"),
        tab_name: args
            .get("tab_name")
            .and_then(|value| reader.name(&member(ARGS, "tab_name"), value)),
        tab_color: args
            .get("tab_color")
            .and_then(|value| reader.color(&member(ARGS, "tab_color"), value)),
        pane: pane(reader, args),
    }
}

fn split(reader: &mut Reader<'_>, args: &Map<String, Value>) -> Action {
    known_args(reader, args, &["target", "side", "size"]);
    let side = args.get("side").map(|value| {
        lookup(SIDES, value).unwrap_or_else(|| {
            reader.report(
                member(ARGS, "side"),
                format!("expected {}", alternatives(SIDES)),
            );
            Side::Right
        })
    });
    let size = args.get("size").map(|value| {
        let share = value
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| (1..=99).contains(n));
        share.unwrap_or_else(|| {
            reader.report(member(ARGS, "size"), "expected a percentage from 1 to 99");
            DEFAULT_SHARE
        })
    });
    Action::Split {
        target: identifier(reader, args, "target"),
        side: side.unwrap_or(Side::Right),
        size: size.unwrap_or(DEFAULT_SHARE),
        pane: pane(reader, args),
    }
}

fn focus(reader: &mut Reader<'_>, args: &Map<String, Value>) -> Option<Action> {
    const TARGETS: [&str; 4] = ["pane", "tab", "window", "jump"];
    reader.known_keys(ARGS, args, &TARGETS);
    if TARGETS
        .iter()
        .filter(|&&key| args.contains_key(key))
        .count()
        != 1
    {
        reader.report(ARGS, "expected exactly one of: pane, tab, window, jump");
        return None;
    }
    let target = if args.contains_key("pane") {
        FocusTarget::Pane(identifier(reader, args, "pane")?)
    } else if args.contains_key("tab") {
        FocusTarget::Tab(identifier(reader, args, "tab")?)
    } else if args.contains_key("window") {
        FocusTarget::Window(identifier(reader, args, "window")?)
    } else {
        FocusTarget::Jump(reader.jump(ARGS, args.get("jump")?)?)
    };
    Some(Action::Focus(target))
}

/// The identifier `key` of `args`, if it is there.
fn identifier<T: FromStr<Err = ParseIdError>>(
    reader: &mut Reader<'_>,
    args: &Map<String, Value>,
    key: &str,
) -> Option<T> {
    let value = args.get(key)?;
    let Some(text) = value.as_str() else {
        reader.report(member(ARGS, key), "expected an identifier as a string");
        return None;
    };
    text.parse()
        .map_err(|error: ParseIdError| reader.report(member(ARGS, key), error.to_string()))
        .ok()
}

fn bad(what: impl Into<String>) -> BadReply {
    BadReply(what.into())
}

/// The members of an object of a reply: these keys and no others.
fn members<'v>(value: &'v Value, keys: &[&str]) -> Result<&'v Map<String, Value>, BadReply> {
    let object = value.as_object().ok_or_else(|| bad("expected an object"))?;
    only(object, keys)?;
    Ok(object)
}

fn only(object: &Map<String, Value>, keys: &[&str]) -> Result<(), BadReply> {
    match object.keys().find(|key| !keys.contains(&key.as_str())) {
        Some(key) => Err(bad(format!("unknown key {}", member("", key)))),
        None => Ok(()),
    }
}

fn value<'v>(object: &'v Map<String, Value>, key: &str) -> Result<&'v Value, BadReply> {
    object.get(key).ok_or_else(|| bad(format!("no {key}")))
}

fn string<'v>(object: &'v Map<String, Value>, key: &str) -> Result<&'v str, BadReply> {
    value(object, key)?
        .as_str()
        .ok_or_else(|| bad(format!("{key} is not a string")))
}

fn list<'v>(object: &'v Map<String, Value>, key: &str) -> Result<&'v [Value], BadReply> {
    value(object, key)?
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| bad(format!("{key} is not a list")))
}

fn count(object: &Map<String, Value>, key: &str) -> Result<usize, BadReply> {
    value(object, key)?
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| bad(format!("{key} is not a count")))
}

fn id_of<T: FromStr<Err = ParseIdError>>(value: &Value) -> Result<T, BadReply> {
    value
        .as_str()
        .ok_or_else(|| bad("an identifier is not a string"))?
        .parse()
        .map_err(|error: ParseIdError| bad(error.to_string()))
}

fn id<T: FromStr<Err = ParseIdError>>(
    object: &Map<String, Value>,
    key: &str,
) -> Result<T, BadReply> {
    id_of(value(object, key)?)
}

pub(super) fn reply(line: &str) -> Result<Reply, BadReply> {
    let line = line.trim_end_matches(['\r', '\n']);
    let root = object(line).map_err(BadReply)?;
    if root.get("v").and_then(Value::as_u64) != Some(u64::from(PROTOCOL)) {
        return Err(bad(format!("not of version {PROTOCOL}")));
    }
    if let Some(what) = written_twice(line) {
        return Err(BadReply(what));
    }
    let reply_id = string(&root, "id")?.to_owned();
    let outcome = match value(&root, "ok")?.as_bool() {
        Some(true) => Ok(answer(&root)?),
        Some(false) => {
            only(&root, &["v", "id", "ok", "error"])?;
            Err(failure(value(&root, "error")?)?)
        }
        None => return Err(bad("ok is not true or false")),
    };
    Ok(Reply {
        id: reply_id,
        outcome,
    })
}

/// Which answer it is shows in its keys.
fn answer(root: &Map<String, Value>) -> Result<Answer, BadReply> {
    if root.contains_key("layout") {
        only(
            root,
            &[
                "v", "id", "ok", "layout", "windows", "tabs", "panes", "warnings",
            ],
        )?;
        Ok(Answer::Saved {
            layout: string(root, "layout")?.to_owned(),
            windows: count(root, "windows")?,
            tabs: count(root, "tabs")?,
            panes: count(root, "panes")?,
            warnings: warnings(root)?,
        })
    } else if root.contains_key("windows") {
        only(root, &["v", "id", "ok", "windows", "warnings"])?;
        Ok(Answer::Opened {
            windows: list(root, "windows")?
                .iter()
                .map(window_panes)
                .collect::<Result<_, _>>()?,
            warnings: warnings(root)?,
        })
    } else {
        only(root, &["v", "id", "ok", "window", "tab", "pane"])?;
        Ok(Answer::Pane {
            window: id(root, "window")?,
            tab: id(root, "tab")?,
            pane: id(root, "pane")?,
        })
    }
}

fn warnings(root: &Map<String, Value>) -> Result<Vec<String>, BadReply> {
    list(root, "warnings")?
        .iter()
        .map(|warning| {
            let text = warning.as_str().ok_or_else(|| bad("a warning"))?;
            Ok(text.to_owned())
        })
        .collect()
}

fn window_panes(value: &Value) -> Result<WindowPanes, BadReply> {
    let window = members(value, &["window", "tabs"])?;
    Ok(WindowPanes {
        window: id(window, "window")?,
        tabs: list(window, "tabs")?
            .iter()
            .map(|value| {
                let tab = members(value, &["tab", "panes"])?;
                Ok(TabPanes {
                    tab: id(tab, "tab")?,
                    panes: list(tab, "panes")?
                        .iter()
                        .map(id_of)
                        .collect::<Result<_, _>>()?,
                })
            })
            .collect::<Result<_, BadReply>>()?,
    })
}

fn failure(value_: &Value) -> Result<Failure, BadReply> {
    let error = members(value_, &["code", "message", "problems"])?;
    let code = lookup(CODES, value(error, "code")?).ok_or_else(|| bad("unknown error code"))?;
    let problems = if error.contains_key("problems") {
        list(error, "problems")?
            .iter()
            .map(|value| {
                let problem = members(value, &["at", "text"])?;
                Ok(Problem {
                    at: string(problem, "at")?.to_owned(),
                    text: string(problem, "text")?.to_owned(),
                })
            })
            .collect::<Result<_, BadReply>>()?
    } else {
        Vec::new()
    };
    Ok(Failure {
        code,
        message: string(error, "message")?.to_owned(),
        problems,
    })
}
