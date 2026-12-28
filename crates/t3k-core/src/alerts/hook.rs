//! The input of a hook: what of it the terminal needs, and what it means.
//!
//! Unknown fields are ignored and optional ones may be missing or `null`. A
//! field that is read and has the wrong kind of value makes the input no event.
//! An event with an `agent_id` comes from a task that the session handed on. It
//! counts only where it concerns the user (a question, a permission, a
//! notification): the end or failure of such a task says nothing about the
//! session in the pane.

use serde_json::{Map, Value};

use super::stop::{self, MESSAGE_TAIL_BYTES, Verdict};

/// Bytes kept of a session or agent identifier.
pub const MAX_ID_BYTES: usize = 128;
/// The longest line [`reduce`] returns: every byte of the message may become an
/// escape of six, and the rest is small.
pub const MAX_REDUCED_BYTES: usize = 6 * MESSAGE_TAIL_BYTES + 2048;

/// Background tasks written to the line; only whether there are any matters.
const MAX_TASKS: usize = 32;
/// The tool that asks the user a question.
const QUESTION_TOOL: &str = "AskUserQuestion";

const EVENT: &str = "hook_event_name";
const SESSION: &str = "session_id";
const AGENT: &str = "agent_id";
const TOOL: &str = "tool_name";
const NOTICE: &str = "notification_type";
const MESSAGE: &str = "last_assistant_message";
const TASKS: &str = "background_tasks";

/// What happened in a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    PromptSubmitted,
    /// The question tool shows a question.
    QuestionAsked,
    QuestionAnswered,
    PermissionRequested,
    /// The turn ended.
    Stopped(Verdict),
    /// The turn ended in an error.
    Failed,
    /// The user interrupted the turn.
    Interrupted,
    SessionEnded,
    /// A notification that a permission is asked for.
    PermissionNotice,
    /// A notification that input is needed.
    InputNotice,
}

/// One event of a hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub kind: EventKind,
    pub session: Option<String>,
    /// From a task that the session handed on: the input has an `agent_id`.
    pub from_agent: bool,
}

impl Event {
    /// Reads the line of [`reduce`], or the input of a hook as it is. A stop is
    /// classified here, with `marker` as the wait marker. `None` for anything
    /// that changes no pane.
    pub fn parse(text: &str, marker: &str) -> Option<Self> {
        let hook = read(text)?;
        let kind = match hook.name {
            Name::Prompt => EventKind::PromptSubmitted,
            Name::Ask => EventKind::QuestionAsked,
            Name::Answer => EventKind::QuestionAnswered,
            // Where the question tool asks for permission, it is the question
            // that waits, and typing does not end it.
            Name::Permission { question: true } => EventKind::QuestionAsked,
            Name::Permission { question: false } => EventKind::PermissionRequested,
            Name::Stop => EventKind::Stopped(stop::classify(&hook.message, hook.tasks > 0, marker)),
            Name::Failure => EventKind::Failed,
            Name::Interrupt => EventKind::Interrupted,
            Name::End => EventKind::SessionEnded,
            Name::PermissionNotice => EventKind::PermissionNotice,
            Name::InputNotice => EventKind::InputNotice,
        };
        Some(Self {
            kind,
            session: hook.session,
            from_agent: hook.agent.is_some(),
        })
    }
}

/// The input of a hook as one line of JSON with only what [`Event::parse`]
/// needs, under the names the hook uses: at most [`MAX_REDUCED_BYTES`] long,
/// the message cut to its last [`MESSAGE_TAIL_BYTES`]. `None` when the input
/// cannot change the state of a pane, so that nothing needs to be sent.
pub fn reduce(input: &str) -> Option<String> {
    let hook = read(input)?;
    let (event, tool, notice) = hook.name.words();
    let mut line = Map::new();
    let mut put = |key: &str, value: Value| {
        line.insert(key.to_owned(), value);
    };
    put(EVENT, event.into());
    if let Some(tool) = tool {
        put(TOOL, tool.into());
    }
    if let Some(notice) = notice {
        put(NOTICE, notice.into());
    }
    if let Some(session) = hook.session {
        put(SESSION, session.into());
    }
    if let Some(agent) = hook.agent {
        put(AGENT, agent.into());
    }
    if !hook.message.is_empty() {
        put(MESSAGE, hook.message.into());
    }
    if hook.tasks > 0 {
        let tasks = (0..hook.tasks).map(|_| Value::Object(Map::new()));
        put(TASKS, Value::Array(tasks.collect()));
    }
    Some(Value::Object(line).to_string())
}

/// The events that can change the state of a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Name {
    Prompt,
    Ask,
    Answer,
    Permission { question: bool },
    Stop,
    Failure,
    Interrupt,
    End,
    PermissionNotice,
    InputNotice,
}

impl Name {
    /// The event name, and the tool and notification type where they decide.
    fn words(self) -> (&'static str, Option<&'static str>, Option<&'static str>) {
        match self {
            Self::Prompt => ("UserPromptSubmit", None, None),
            Self::Ask => ("PreToolUse", Some(QUESTION_TOOL), None),
            Self::Answer => ("PostToolUse", Some(QUESTION_TOOL), None),
            Self::Permission { question } => {
                ("PermissionRequest", question.then_some(QUESTION_TOOL), None)
            }
            Self::Stop => ("Stop", None, None),
            Self::Failure => ("StopFailure", None, None),
            Self::Interrupt => ("Interrupt", None, None),
            Self::End => ("SessionEnd", None, None),
            Self::PermissionNotice => ("Notification", None, Some("permission_prompt")),
            Self::InputNotice => ("Notification", None, Some("agent_needs_input")),
        }
    }
}

/// What is read of an input.
struct Hook {
    name: Name,
    session: Option<String>,
    agent: Option<String>,
    /// Of a stop only, already cut to its tail.
    message: String,
    /// Of a stop only, at most [`MAX_TASKS`].
    tasks: usize,
}

fn read(input: &str) -> Option<Hook> {
    let input = input.trim_start_matches('\u{feff}');
    let Ok(Value::Object(root)) = serde_json::from_str(input) else {
        return None;
    };
    let name = match root.get(EVENT)?.as_str()? {
        "UserPromptSubmit" => Name::Prompt,
        "PreToolUse" if text(&root, TOOL)? == Some(QUESTION_TOOL) => Name::Ask,
        "PostToolUse" if text(&root, TOOL)? == Some(QUESTION_TOOL) => Name::Answer,
        "PermissionRequest" => Name::Permission {
            question: text(&root, TOOL)? == Some(QUESTION_TOOL),
        },
        "Stop" => Name::Stop,
        "StopFailure" => Name::Failure,
        "Interrupt" => Name::Interrupt,
        "SessionEnd" => Name::End,
        "Notification" => match text(&root, NOTICE)? {
            Some("permission_prompt") => Name::PermissionNotice,
            Some("agent_needs_input") => Name::InputNotice,
            _ => return None,
        },
        _ => return None,
    };
    let session = identifier(&root, SESSION)?;
    let agent = identifier(&root, AGENT)?;
    let about_the_user = matches!(
        name,
        Name::Ask
            | Name::Answer
            | Name::Permission { .. }
            | Name::PermissionNotice
            | Name::InputNotice
    );
    if agent.is_some() && !about_the_user {
        return None;
    }
    let (mut message, mut tasks) = (String::new(), 0);
    if name == Name::Stop {
        if let Some(whole) = text(&root, MESSAGE)? {
            message = stop::tail(whole).into_owned();
        }
        tasks = match root.get(TASKS) {
            None | Some(Value::Null) => 0,
            Some(value) => value.as_array()?.len().min(MAX_TASKS),
        };
    }
    Some(Hook {
        name,
        session,
        agent,
        message,
        tasks,
    })
}

/// A member that holds text. `None` when it holds something else,
/// `Some(None)` when it is missing or `null`.
fn text<'a>(root: &'a Map<String, Value>, key: &str) -> Option<Option<&'a str>> {
    match root.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(value) => value.as_str().map(Some),
    }
}

/// Like [`text`] for an identifier: cut to [`MAX_ID_BYTES`], an empty one is
/// none.
fn identifier(root: &Map<String, Value>, key: &str) -> Option<Option<String>> {
    Some(text(root, key)?.and_then(|id| {
        let mut end = id.len().min(MAX_ID_BYTES);
        while !id.is_char_boundary(end) {
            end -= 1;
        }
        let id = id.get(..end).unwrap_or_default();
        (!id.is_empty()).then(|| id.to_owned())
    }))
}

#[cfg(test)]
mod tests;
