//! From the bytes of a settings file to [`Settings`] and the list of what was
//! not taken.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::PathBuf;

use serde_json::{Map, Value};

use super::{
    CONFIRM_CLOSES, MAX_FILE_BYTES, PANE_HEADERS, Problem, Settings, TAB_BARS, VERSION,
    json_string, word,
};
use crate::command::Command;
use crate::keys::{self, Bindings, Chord};
use crate::{MAX_SCROLLBACK, ShellCommand, quote_program};

/// Problems listed before the rest is only counted.
pub(super) const MAX_PROBLEMS: usize = 100;
/// Shortcuts taken for one command.
pub(super) const MAX_SHORTCUTS: usize = 8;

/// One step of the file format: it rewrites the settings of one version into
/// those of the next.
type Migration = fn(&mut Map<String, Value>);

/// `MIGRATIONS[n]` turns version `n + 1` into version `n + 2`. A higher
/// [`VERSION`] does not compile without its step.
const MIGRATIONS: [Migration; VERSION as usize - 1] = [];

/// Turns the settings of version `from` into those of [`VERSION`].
pub(super) fn migrate(settings: &mut Map<String, Value>, from: u32) {
    let done = usize::try_from(from.saturating_sub(1)).unwrap_or(usize::MAX);
    for step in MIGRATIONS.iter().skip(done) {
        step(settings);
    }
}

pub(super) fn load(bytes: &[u8]) -> (Settings, Vec<Problem>) {
    let refused = |problem| (Settings::default(), vec![problem]);
    let mut root = match document(bytes) {
        Ok(root) => root,
        Err(problem) => return refused(problem),
    };
    let mut reader = Reader::default();
    let version = match root.get("version") {
        None => 1,
        Some(value) => match value.as_u64().and_then(|v| u32::try_from(v).ok()) {
            Some(version @ 1..=VERSION) => version,
            _ if value.as_f64().is_some_and(|v| v > f64::from(VERSION)) => {
                return refused(whole(
                    "version",
                    format!(
                        "written for a newer version of the program (this one reads up to \
                         {VERSION}); using the defaults"
                    ),
                ));
            }
            _ => {
                reader.report(
                    "version",
                    format!("expected {VERSION}; reading the file as 1"),
                );
                1
            }
        },
    };
    migrate(&mut root, version);
    for (key, value) in &root {
        reader.value(key, value);
    }
    reader.finish()
}

/// A problem that costs the whole file.
fn whole(at: impl Into<String>, text: impl Into<String>) -> Problem {
    Problem {
        at: at.into(),
        text: text.into(),
        warning: false,
        whole_file: true,
    }
}

fn position(line: usize, column: usize) -> String {
    format!("line {line}, column {column}")
}

/// The top-level object of the file.
fn document(bytes: &[u8]) -> Result<Map<String, Value>, Problem> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(whole("file", "larger than 1 MiB; using the defaults"));
    }
    // JSON starts with ASCII, so a zero beside it means two bytes to a letter.
    let utf_16 = matches!(bytes, [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..])
        || matches!(bytes, [a, b, ..] if (*a == 0) != (*b == 0));
    if utf_16 {
        return Err(whole("file", "this is UTF-16; save the file as UTF-8"));
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    if let Err(error) = std::str::from_utf8(bytes) {
        let good = bytes.get(..error.valid_up_to()).unwrap_or_default();
        let line = 1 + good.iter().filter(|&&b| b == b'\n').count();
        let column = 1 + good.iter().rev().take_while(|&&b| b != b'\n').count();
        return Err(whole(
            position(line, column),
            "not valid UTF-8; save the file as UTF-8",
        ));
    }
    match serde_json::from_slice(bytes) {
        Ok(Value::Object(root)) => Ok(root),
        Ok(_) => Err(whole("file", "expected an object: { .. }")),
        Err(error) => {
            // The place is given apart from the text.
            let text = error.to_string();
            let what = text
                .rsplit_once(" at line ")
                .map_or(text.as_str(), |(what, _)| what);
            Err(whole(position(error.line(), error.column()), what))
        }
    }
}

/// Whether a character could break or reorder the line it is shown in: controls,
/// line and paragraph separators, and the invisible format characters, the
/// bidirectional ones among them.
pub(super) fn disturbs(c: char) -> bool {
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

/// Text from the file, fit for a message: short and free of what [`disturbs`].
fn clean(text: &str, limit: usize) -> String {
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
fn member(object: &str, key: &str) -> String {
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

#[derive(Default)]
struct Reader {
    settings: Settings,
    problems: Vec<Problem>,
    /// Listed after the problems, so that they never push one out.
    warnings: Vec<Problem>,
    /// Problems and warnings past [`MAX_PROBLEMS`].
    unlisted_problems: usize,
    unlisted_warnings: usize,
}

impl Reader {
    fn report(&mut self, at: impl Into<String>, text: impl Into<String>) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(Problem {
                at: at.into(),
                text: text.into(),
                warning: false,
                whole_file: false,
            });
        } else {
            self.unlisted_problems += 1;
        }
    }

    fn warn(&mut self, at: String, text: String) {
        if self.warnings.len() < MAX_PROBLEMS {
            self.warnings.push(Problem {
                at,
                text,
                warning: true,
                whole_file: false,
            });
        } else {
            self.unlisted_warnings += 1;
        }
    }

    fn finish(mut self) -> (Settings, Vec<Problem>) {
        let room = MAX_PROBLEMS.saturating_sub(self.problems.len());
        let listed = self.warnings.len().min(room);
        self.unlisted_warnings += self.warnings.len() - listed;
        self.problems.extend(self.warnings.drain(..listed));
        let unlisted = self.unlisted_problems + self.unlisted_warnings;
        if unlisted > 0 {
            self.problems.push(Problem {
                at: "file".to_owned(),
                text: format!("{unlisted} more problems not listed"),
                warning: self.unlisted_problems == 0,
                whole_file: false,
            });
        }
        (self.settings, self.problems)
    }

    /// One top-level key.
    fn value(&mut self, key: &str, value: &Value) {
        match key {
            // Read before the migrations.
            "version" => {}
            "shell" => self.shell(value),
            "scrollback" => {
                let lines = value
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .filter(|&n| n <= MAX_SCROLLBACK);
                match lines {
                    Some(lines) => self.settings.scrollback = lines,
                    None => self.report(
                        key,
                        format!(
                            "expected a whole number from 0 to {MAX_SCROLLBACK}; using {}",
                            self.settings.scrollback
                        ),
                    ),
                }
            }
            "tab_bar" => {
                self.settings.tab_bar = self.one_of(key, value, TAB_BARS, self.settings.tab_bar);
            }
            "pane_header" => {
                self.settings.pane_header =
                    self.one_of(key, value, PANE_HEADERS, self.settings.pane_header);
            }
            "confirm_close" => {
                self.settings.confirm_close =
                    self.one_of(key, value, CONFIRM_CLOSES, self.settings.confirm_close);
            }
            "menu_bar" => match value.as_bool() {
                Some(shown) => self.settings.menu_bar = shown,
                None => self.report(
                    key,
                    format!("expected true or false; using {}", self.settings.menu_bar),
                ),
            },
            "shortcuts" => self.shortcuts(value),
            _ => self.report(member("", key), "unknown key, ignored"),
        }
    }

    /// A value that is one of a few words.
    fn one_of<T: Copy + PartialEq>(
        &mut self,
        key: &str,
        value: &Value,
        words: &[(&'static str, T)],
        default: T,
    ) -> T {
        let found = value
            .as_str()
            .and_then(|text| words.iter().find(|(word, _)| *word == text));
        if let Some(&(_, found)) = found {
            return found;
        }
        let allowed: Vec<String> = words.iter().map(|(word, _)| json_string(word)).collect();
        let used = json_string(word(words, &default));
        self.report(
            key,
            format!("expected {}; using {used}", allowed.join(" or ")),
        );
        default
    }

    fn shell(&mut self, value: &Value) {
        if value.is_null() {
            return;
        }
        let Some(object) = value.as_object() else {
            self.report(
                "shell",
                "expected an object with \"program\" and \"args\", or null; \
                 using the default shell",
            );
            return;
        };
        // A misspelt `args` must not run the program without them.
        let mut known = true;
        for key in object.keys() {
            if key != "program" && key != "args" {
                known = false;
                self.report(member("shell", key), "unknown key; using the default shell");
            }
        }
        match shell_command(object) {
            Ok(command) if known => self.settings.shell = Some(command),
            Ok(_) => {}
            Err((at, text)) => self.report(at, format!("{text}; using the default shell")),
        }
    }

    fn shortcuts(&mut self, value: &Value) {
        let Some(entries) = value.as_object() else {
            self.report(
                "shortcuts",
                "expected an object of command names and shortcuts; using the defaults",
            );
            return;
        };
        // Where each command is in the list, and where each shortcut was
        // written, for the conflicts and the warnings.
        let mut listed: HashMap<Command, usize> = HashMap::new();
        let mut places: HashMap<(Command, Chord), String> = HashMap::new();
        let mut warned: Vec<(Command, Chord, &str)> = Vec::new();
        for (name, value) in entries {
            let path = format!("shortcuts.{}", json_string(&clean(name, 60)));
            let command = match Command::parse(name) {
                Ok(command) => command,
                Err(error) => {
                    self.report(path, clean(&error.to_string(), 100));
                    continue;
                }
            };
            let items = match value {
                Value::Array(items) => items.as_slice(),
                Value::String(_) => std::slice::from_ref(value),
                _ => {
                    self.report(path, "expected a list of shortcuts; keeping the default");
                    continue;
                }
            };
            if items.len() > MAX_SHORTCUTS {
                self.report(
                    path.clone(),
                    format!("more than {MAX_SHORTCUTS} shortcuts; the others are ignored"),
                );
            }
            let mut chords = Vec::new();
            for (index, item) in items.iter().take(MAX_SHORTCUTS).enumerate() {
                let place = if value.is_array() {
                    format!("{path}[{index}]")
                } else {
                    path.clone()
                };
                match shortcut(command, item) {
                    Ok((chord, _)) if chords.contains(&chord) => {}
                    Ok((chord, warning)) => {
                        if let Entry::Vacant(free) = places.entry((command, chord)) {
                            free.insert(place);
                            warned.extend(warning.map(|text| (command, chord, text)));
                        }
                        chords.push(chord);
                    }
                    Err(text) => self.report(place, text),
                }
            }
            // An empty list unbinds; a list of mistakes does not.
            if chords.is_empty() && !items.is_empty() {
                continue;
            }
            // Two names may mean one command, such as a colour in either case.
            let shortcuts = &mut self.settings.shortcuts;
            let at = *listed.entry(command).or_insert_with(|| {
                shortcuts.push((command, Vec::new()));
                shortcuts.len() - 1
            });
            if let Some((_, all)) = shortcuts.get_mut(at) {
                all.extend(chords);
            }
        }
        let bindings = Bindings::new(&self.settings.shortcuts);
        for conflict in bindings.conflicts() {
            if conflict.loser_is_default {
                continue;
            }
            if let Some(place) = places.remove(&(conflict.loser, conflict.chord)) {
                self.report(
                    place,
                    format!(
                        "'{}' is already used by '{}'",
                        conflict.chord,
                        conflict.winner.id()
                    ),
                );
            }
        }
        // Advice is only for what was taken in the end.
        for (command, chord, warning) in warned {
            if bindings.chords(command).contains(&chord)
                && let Some(place) = places.remove(&(command, chord))
            {
                self.warn(place, format!("'{chord}': {warning}"));
            }
        }
    }
}

fn shell_command(shell: &Map<String, Value>) -> Result<ShellCommand, (String, String)> {
    let program = shell
        .get("program")
        .and_then(Value::as_str)
        .filter(|program| !program.is_empty())
        .ok_or_else(|| {
            (
                "shell.program".to_owned(),
                "expected a non-empty string".to_owned(),
            )
        })?;
    let program = PathBuf::from(program);
    // What would stop every new pane is said now.
    quote_program(&program)
        .map_err(|error| ("shell.program".to_owned(), clean(&error.to_string(), 250)))?;
    let args = match shell.get("args") {
        None => &[][..],
        Some(Value::Array(args)) => args.as_slice(),
        Some(_) => {
            return Err((
                "shell.args".to_owned(),
                "expected a list of strings".to_owned(),
            ));
        }
    };
    let args = args
        .iter()
        .enumerate()
        .map(|(index, arg)| match arg.as_str() {
            Some(arg) if !arg.contains('\0') => Ok(arg.to_owned()),
            _ => Err((
                format!("shell.args[{index}]"),
                "expected a string without NUL characters".to_owned(),
            )),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ShellCommand { program, args })
}

/// One shortcut of the list of `command` with its warning, or why it is not
/// taken.
fn shortcut(command: Command, value: &Value) -> Result<(Chord, Option<&'static str>), String> {
    let text = value
        .as_str()
        .ok_or_else(|| "expected a string such as \"Ctrl+Shift+T\"".to_owned())?;
    let chord = Chord::parse(text).map_err(|error| clean(&error.to_string(), 100))?;
    match keys::check_for(command, chord) {
        Ok(warning) => Ok((chord, warning)),
        Err(refusal) => Err(format!("'{chord}' is refused: {refusal}")),
    }
}
