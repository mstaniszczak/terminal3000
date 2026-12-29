//! The hook entries in a settings file of Claude Code, which make it report its
//! state to the terminal: what they are, and the text of a file with them added
//! or removed.
//!
//! A file is a user's: everything in it that is not an entry of this program
//! stays, byte for byte, in its order. A hook entry is this program's by what
//! it runs, not by where it was installed from, see [`change`]. Everything here
//! works on the text alone and never touches the file system.

mod diff;
mod location;
#[cfg(test)]
mod tests;
mod text;

use std::fmt;

use serde_json::{Map, Value};

use crate::json;
use text::{Edit, New, Node, Style};

pub use diff::{diff, diff_cut};
pub use location::{CONFIG_DIR_VARIABLE, backup_suffix, linux_file, windows_file};

/// The word of the command line by which Claude Code reports to the program:
/// the one argument of every hook entry.
pub const HOOK_SUBCOMMAND: &str = "hook";

/// How long Claude Code gives a hook, in seconds.
pub const HOOK_TIMEOUT_SECONDS: u32 = 5;

/// The largest settings file that is edited.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

/// The keys a group may have and still go with its last hook.
const GROUP_KEYS: [&str; 2] = ["matcher", "hooks"];

/// An event of Claude Code that is reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookEvent {
    pub name: &'static str,
    /// Which of its occurrences: the tools or kinds. `None` is all.
    pub matcher: Option<&'static str>,
}

const fn every(name: &'static str) -> HookEvent {
    HookEvent {
        name,
        matcher: None,
    }
}

const fn only(name: &'static str, matcher: &'static str) -> HookEvent {
    HookEvent {
        name,
        matcher: Some(matcher),
    }
}

/// The events that get a hook, in the order in which they are added.
pub const HOOK_EVENTS: &[HookEvent] = &[
    every("UserPromptSubmit"),
    only("PreToolUse", "AskUserQuestion"),
    only("PostToolUse", "AskUserQuestion"),
    every("PermissionRequest"),
    every("Stop"),
    every("StopFailure"),
    every("Interrupt"),
    every("SessionEnd"),
    only("Notification", "permission_prompt|agent_needs_input"),
];

/// What is done to a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation<'a> {
    /// Add the hooks, which run `command`, in place of any of this program.
    Install { command: &'a str },
    /// Take the hooks of this program out.
    Uninstall,
    /// Take out the hooks of this program that run `command`, and leave those
    /// that run it under another path.
    UninstallOf { command: &'a str },
}

/// What an operation does to a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The new content, or `None` if the file is to stay as it is.
    pub after: Option<String>,
    /// The file switches all hooks off.
    pub hooks_off: bool,
}

/// Why a file is left alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(String);

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refusal {}

/// A check of this module failed on its own work. Nothing is to be written.
fn internal() -> Refusal {
    Refusal(
        "internal error: the new content would not keep what is in the file, so nothing was \
         changed"
            .to_owned(),
    )
}

/// What `operation` makes of a file with the content `before`, `None` for a
/// file that is not there.
///
/// A hook is this program's if it is of the type `command`, its only argument
/// is [`HOOK_SUBCOMMAND`] and the file it runs is named like one of
/// `program_names`, in any case and in any folder, written with `\` or `/`.
/// For [`Operation::UninstallOf`] its command must be the given one as well,
/// where again neither the case nor the kind of slash counts.
pub fn change(
    before: Option<&[u8]>,
    operation: Operation<'_>,
    program_names: &[&str],
) -> Result<Change, Refusal> {
    change_with(HOOK_EVENTS, before, operation, program_names)
}

/// [`change`] with the events that get a hook, each of which is named once.
fn change_with(
    events: &[HookEvent],
    before: Option<&[u8]>,
    operation: Operation<'_>,
    names: &[&str],
) -> Result<Change, Refusal> {
    let bytes = match (before, operation) {
        (Some(bytes), _) => bytes,
        (None, Operation::Install { .. }) => b"{}\n",
        (None, Operation::Uninstall | Operation::UninstallOf { .. }) => {
            return Ok(Change {
                after: None,
                hooks_off: false,
            });
        }
    };
    let marked = bytes.starts_with(b"\xEF\xBB\xBF");
    let (text, root) = read(bytes)?;
    let tree = text::scan(text).ok_or_else(internal)?;
    check_shape(text, &tree, &root)?;
    let hooks_off = root.get("disableAllHooks") == Some(&Value::Bool(true));

    let ours = match operation {
        Operation::UninstallOf { command } => OurHooks::new(names).running(command),
        Operation::Install { .. } | Operation::Uninstall => OurHooks::new(names),
    };
    let found = ours.all(&root);
    let done = match operation {
        Operation::Install { command } => is_installed(events, &found, command),
        Operation::Uninstall | Operation::UninstallOf { .. } => found.is_empty(),
    };
    if done {
        return Ok(Change {
            after: None,
            hooks_off,
        });
    }

    let install = matches!(operation, Operation::Install { .. });
    let mut edits = Vec::new();
    let removed = remove(events, install, &ours, &tree, &root, &mut edits);
    // Each step is read again and checked against what was there before it, by
    // values only, so that a mistake in the editing of the text cannot get into
    // the file.
    let mut after = text::apply(text, edits).ok_or_else(internal)?;
    let without: Map<String, Value> = serde_json::from_str(&after).map_err(|_| internal())?;
    check_removal(&ours, &root, &without, &removed)?;
    let done = match operation {
        Operation::Install { command } => {
            let (text, added) = add(events, &after, command)?;
            let with: Map<String, Value> = serde_json::from_str(&text).map_err(|_| internal())?;
            check_addition(&ours, &without, &with, &added)?;
            after = text;
            is_installed(events, &ours.all(&with), command)
        }
        Operation::Uninstall | Operation::UninstallOf { .. } => ours.all(&without).is_empty(),
    };
    if !done {
        return Err(internal());
    }
    if marked {
        after.insert(0, '\u{feff}');
    }
    // What could not be read again must not be written.
    if install && after.len() > MAX_BYTES {
        return Err(Refusal(format!(
            "with the hooks it would be larger than {} MiB, more than is edited here",
            MAX_BYTES / (1024 * 1024)
        )));
    }
    Ok(Change {
        after: Some(after),
        hooks_off,
    })
}

/// The text without a byte order mark and the object it says.
fn read(bytes: &[u8]) -> Result<json::Document<'_>, Refusal> {
    let content = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if content.iter().all(u8::is_ascii_whitespace) {
        return Err(Refusal(
            "the file is empty; write {} into it, or delete it".to_owned(),
        ));
    }
    let too_large = format!(
        "larger than {} MiB, more than is edited here",
        MAX_BYTES / (1024 * 1024)
    );
    let (text, root) = json::document(bytes, MAX_BYTES, &too_large).map_err(|(place, what)| {
        let what = if what.starts_with("recursion limit") {
            "nested too deeply to be edited".to_owned()
        } else {
            what
        };
        Refusal(if place == "file" {
            what
        } else {
            format!("{place}: {what}")
        })
    })?;
    let (twice, _) = json::duplicate_keys(text, 1);
    if let Some(place) = twice.first() {
        return Err(Refusal(format!(
            "{place}: written twice in one object; remove one of the two"
        )));
    }
    Ok((text, root))
}

/// Refuses what is where a hook would be, in a form Claude Code does not have.
fn check_shape(text: &str, tree: &Node, root: &Map<String, Value>) -> Result<(), Refusal> {
    let at = |node: Option<&Node>, what: String| {
        let start = node.map_or(0, |node| node.start);
        let before = text.get(..start).unwrap_or_default();
        let line = 1 + before.matches('\n').count();
        let column = 1 + before.len() - before.rfind('\n').map_or(0, |end| end + 1);
        Err(Refusal(format!("line {line}, column {column}: {what}")))
    };
    let Some(hooks) = root.get("hooks") else {
        return Ok(());
    };
    let node = tree.member("hooks");
    let Value::Object(events) = hooks else {
        return at(node, "hooks: expected an object".to_owned());
    };
    for child in node.into_iter().flat_map(|node| &node.children) {
        let Some(name) = child.key.as_deref() else {
            continue;
        };
        let place = json::member("hooks", &json::clean(name, 60));
        let Some(Value::Array(groups)) = events.get(name) else {
            return at(
                Some(&child.value),
                format!("{place}: expected an array of objects"),
            );
        };
        if let Some(index) = groups.iter().position(|group| !group.is_object()) {
            let group = child.value.children.get(index).map(|group| &group.value);
            return at(group, format!("{place}[{index}]: expected an object"));
        }
    }
    Ok(())
}

/// One hook of this program that a file holds.
struct Found<'a> {
    event: &'a str,
    matcher: Option<&'a Value>,
    handler: &'a Value,
}

/// Recognises the hooks of this program.
struct OurHooks {
    /// The names of the program's file, in lower case.
    names: Vec<String>,
    /// The one command that counts, as [`comparable`] has it; `None` is any
    /// that runs a file of these names.
    command: Option<String>,
}

impl OurHooks {
    fn new(names: &[&str]) -> Self {
        Self {
            names: names.iter().map(|name| name.to_lowercase()).collect(),
            command: None,
        }
    }

    /// Only those that run `command`.
    fn running(mut self, command: &str) -> Self {
        self.command = Some(comparable(command));
        self
    }

    fn is(&self, handler: &Value) -> bool {
        let text = |key| handler.get(key).and_then(Value::as_str);
        let one_argument = matches!(
            handler.get("args").and_then(Value::as_array).map(Vec::as_slice),
            Some([argument]) if argument.as_str() == Some(HOOK_SUBCOMMAND)
        );
        let named = text("command").is_some_and(|command| {
            let file = command.rsplit(['\\', '/']).next().unwrap_or(command);
            self.names.contains(&file.to_lowercase())
                && self
                    .command
                    .as_ref()
                    .is_none_or(|wanted| comparable(command) == *wanted)
        });
        text("type") == Some("command") && one_argument && named
    }

    /// All of them in the file, whose shape was checked.
    fn all<'a>(&self, root: &'a Map<String, Value>) -> Vec<Found<'a>> {
        let mut found = Vec::new();
        let events = root.get("hooks").and_then(Value::as_object);
        for (event, groups) in events.into_iter().flatten() {
            for group in groups.as_array().into_iter().flatten() {
                for handler in handlers(group).into_iter().flatten() {
                    if self.is(handler) {
                        found.push(Found {
                            event,
                            matcher: group.get("matcher"),
                            handler,
                        });
                    }
                }
            }
        }
        found
    }
}

/// A command in the form in which two are compared: in lower case, with `/`
/// for `\`.
fn comparable(command: &str) -> String {
    command.to_lowercase().replace('\\', "/")
}

/// The handlers of a matcher group, if it has a list of them.
fn handlers(group: &Value) -> Option<&Vec<Value>> {
    group.get("hooks").and_then(Value::as_array)
}

/// Whether a group is the one a hook for `matcher` is added to.
fn takes(group: &Value, matcher: Option<&str>) -> bool {
    let same = match (group.get("matcher"), matcher) {
        (None, None) => true,
        (Some(Value::String(text)), Some(matcher)) => text == matcher,
        _ => false,
    };
    same && handlers(group).is_some()
}

/// The handler as a value to compare with.
fn handler_value(command: &str) -> Value {
    Value::Object(Map::from_iter([
        ("type".to_owned(), Value::from("command")),
        ("command".to_owned(), Value::from(command)),
        (
            "args".to_owned(),
            Value::Array(vec![Value::from(HOOK_SUBCOMMAND)]),
        ),
        ("timeout".to_owned(), Value::from(HOOK_TIMEOUT_SECONDS)),
        ("async".to_owned(), Value::from(true)),
    ]))
}

/// The handler as it is written, with its keys in this order.
fn new_handler(command: &str) -> New {
    New::Map(vec![
        ("type", New::Text("command".to_owned())),
        ("command", New::Text(command.to_owned())),
        (
            "args",
            New::List(vec![New::Text(HOOK_SUBCOMMAND.to_owned())]),
        ),
        ("timeout", New::Number(HOOK_TIMEOUT_SECONDS)),
        ("async", New::Flag(true)),
    ])
}

fn new_group(matcher: Option<&str>, command: &str) -> New {
    let mut members = Vec::with_capacity(2);
    if let Some(matcher) = matcher {
        members.push(("matcher", New::Text(matcher.to_owned())));
    }
    members.push(("hooks", New::List(vec![new_handler(command)])));
    New::Map(members)
}

/// Whether the file holds exactly the hooks of the table, as they would be
/// written, and no other of this program.
fn is_installed(events: &[HookEvent], found: &[Found<'_>], command: &str) -> bool {
    let wanted = handler_value(command);
    found.len() == events.len()
        && events.iter().all(|event| {
            found.iter().any(|found| {
                found.event == event.name
                    && found.matcher.and_then(Value::as_str) == event.matcher
                    && found.matcher.is_some() == event.matcher.is_some()
                    && *found.handler == wanted
            })
        })
}

/// A container of hooks that an edit takes out, or puts in, as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Container {
    /// `hooks` of the file.
    Hooks,
    /// The list of an event.
    Event(String),
    /// The group at this place in the list of an event.
    Group(String, usize),
}

/// Whether a group says nothing beside what it runs and for what.
fn only_hooks(group: &Value) -> bool {
    group
        .as_object()
        .is_some_and(|group| group.keys().all(|key| GROUP_KEYS.contains(&key.as_str())))
}

/// Collects the cuts that take the hooks of this program out, and with them
/// what becomes empty through that: a group without handlers that has no key of
/// its own, an event without groups, `hooks` without events. With `install`,
/// what gets a new hook right after stays where it is. Returns the containers
/// that go.
fn remove(
    events: &[HookEvent],
    install: bool,
    ours: &OurHooks,
    tree: &Node,
    root: &Map<String, Value>,
    edits: &mut Vec<Edit>,
) -> Vec<Container> {
    let mut removed = Vec::new();
    let (Some(hooks), Some(values)) = (
        tree.member("hooks"),
        root.get("hooks").and_then(Value::as_object),
    ) else {
        return removed;
    };
    // The cuts inside of what stays; inside of what goes there is nothing to do.
    let mut inside = Vec::new();
    let mut events_gone = vec![false; hooks.children.len()];
    for (child, event_gone) in hooks.children.iter().zip(&mut events_gone) {
        let Some(name) = child.key.as_deref() else {
            continue;
        };
        let Some(groups) = values.get(name).and_then(Value::as_array) else {
            continue;
        };
        let wanted = events.iter().find(|event| install && event.name == name);
        let kept =
            wanted.and_then(|event| groups.iter().position(|group| takes(group, event.matcher)));
        let mut in_event = Vec::new();
        let mut groups_gone = vec![false; groups.len()];
        for (index, (group, node)) in groups.iter().zip(&child.value.children).enumerate() {
            let Some(list) = handlers(group) else {
                continue;
            };
            let gone: Vec<bool> = list.iter().map(|handler| ours.is(handler)).collect();
            if !gone.contains(&true) {
                continue;
            }
            if !gone.contains(&false) && kept != Some(index) && only_hooks(group) {
                groups_gone[index] = true;
                removed.push(Container::Group(name.to_owned(), index));
            } else if let Some(list) = node.value.member("hooks") {
                text::cut(list, &gone, &mut in_event);
            }
        }
        let emptied = groups_gone.contains(&true) && !groups_gone.contains(&false);
        if emptied && wanted.is_none() {
            *event_gone = true;
            removed.push(Container::Event(name.to_owned()));
        } else {
            text::cut(&child.value, &groups_gone, &mut in_event);
            inside.append(&mut in_event);
        }
    }
    let emptied = events_gone.contains(&true) && !events_gone.contains(&false);
    if emptied && !install {
        let gone: Vec<bool> = tree
            .children
            .iter()
            .map(|child| child.key.as_deref() == Some("hooks"))
            .collect();
        text::cut(tree, &gone, edits);
        removed.push(Container::Hooks);
    } else {
        text::cut(hooks, &events_gone, &mut inside);
        edits.append(&mut inside);
    }
    removed
}

/// `text`, which holds no hook of this program, with those of the table, and
/// the containers that were put in for them.
fn add(
    events: &[HookEvent],
    text: &str,
    command: &str,
) -> Result<(String, Vec<Container>), Refusal> {
    let tree = text::scan(text).ok_or_else(internal)?;
    let root: Map<String, Value> = serde_json::from_str(text).map_err(|_| internal())?;
    let style = Style::of(text, &tree);
    let group = |event: &HookEvent| New::List(vec![new_group(event.matcher, command)]);
    let new_event = |event: &HookEvent| {
        let name = event.name.to_owned();
        [Container::Event(name.clone()), Container::Group(name, 0)]
    };
    let mut edits = Vec::new();
    let mut added = Vec::new();
    match tree.member("hooks") {
        None => {
            let all = events.iter().map(|event| (event.name, group(event)));
            let hooks = [(Some("hooks"), New::Map(all.collect()))];
            edits.push(text::append(text, &tree, &hooks, &style));
            added.push(Container::Hooks);
            added.extend(events.iter().flat_map(new_event));
        }
        Some(hooks) => {
            let mut missing = Vec::new();
            for event in events {
                let Some(node) = hooks.member(event.name) else {
                    missing.push((Some(event.name), group(event)));
                    added.extend(new_event(event));
                    continue;
                };
                let groups = root
                    .get("hooks")
                    .and_then(|hooks| hooks.get(event.name))
                    .and_then(Value::as_array)
                    .ok_or_else(internal)?;
                let kept = groups
                    .iter()
                    .position(|group| takes(group, event.matcher))
                    .and_then(|index| node.children.get(index))
                    .and_then(|group| group.value.member("hooks"));
                edits.push(match kept {
                    Some(list) => text::append(text, list, &[(None, new_handler(command))], &style),
                    None => {
                        added.push(Container::Group(event.name.to_owned(), groups.len()));
                        let group = [(None, new_group(event.matcher, command))];
                        text::append(text, node, &group, &style)
                    }
                });
            }
            if !missing.is_empty() {
                edits.push(text::append(text, hooks, &missing, &style));
            }
        }
    }
    let text = text::apply(text, edits).ok_or_else(internal)?;
    Ok((text, added))
}

/// `root` with the hooks of this program taken out of the lists of handlers,
/// and nothing else: what that leaves empty stays.
fn without_ours(ours: &OurHooks, root: &Map<String, Value>) -> Map<String, Value> {
    let mut root = root.clone();
    let events = root.get_mut("hooks").and_then(Value::as_object_mut);
    for (_, groups) in events.into_iter().flatten() {
        for group in groups.as_array_mut().into_iter().flatten() {
            if let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                list.retain(|handler| !ours.is(handler));
            }
        }
    }
    root
}

/// [`without_ours`] of `root`, without the `containers`. `None` if one of them
/// is not there, held nothing to begin with, or holds anything beside hooks of
/// this program and other containers of the list.
fn without_containers(
    ours: &OurHooks,
    root: &Map<String, Value>,
    containers: &[Container],
) -> Option<Map<String, Value>> {
    let mut left = without_ours(ours, root);
    let mut groups = Vec::new();
    let mut events = Vec::new();
    let mut hooks = false;
    for container in containers {
        match container {
            Container::Group(event, index) => groups.push((event, *index)),
            Container::Event(event) => events.push(event),
            Container::Hooks => hooks = true,
        }
    }
    // From the back, so that the places of the others hold.
    groups.sort_by_key(|&(_, index)| std::cmp::Reverse(index));
    let had = root.get("hooks");
    for (event, index) in groups {
        let held = had?.get(event)?.get(index)?.get("hooks")?.as_array()?;
        let list = left.get_mut("hooks")?.get_mut(event)?.as_array_mut()?;
        let group = list.get(index)?;
        let empty = handlers(group).is_some_and(Vec::is_empty);
        if held.is_empty() || !empty || !only_hooks(group) {
            return None;
        }
        list.remove(index);
    }
    for event in events {
        let held = had?.get(event)?.as_array()?;
        let list = left.get_mut("hooks")?.as_object_mut()?.remove(event)?;
        if held.is_empty() || !list.as_array()?.is_empty() {
            return None;
        }
    }
    if hooks {
        let held = had?.as_object()?;
        if held.is_empty() || !left.remove("hooks")?.as_object()?.is_empty() {
            return None;
        }
    }
    Some(left)
}

/// Checks the taking out: what is there `after` is what was there `before`
/// without the hooks of this program and without the `removed` containers, each
/// of which held nothing else.
fn check_removal(
    ours: &OurHooks,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    removed: &[Container],
) -> Result<(), Refusal> {
    let expected = without_containers(ours, before, removed).ok_or_else(internal)?;
    if expected == without_ours(ours, after) {
        Ok(())
    } else {
        Err(internal())
    }
}

/// Checks the putting in: what is there `after` without the hooks of this
/// program and without the `added` containers, each of which holds nothing
/// else, is what was there `before`.
fn check_addition(
    ours: &OurHooks,
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    added: &[Container],
) -> Result<(), Refusal> {
    // The same check, seen from the other side.
    check_removal(ours, after, before, added)
}
