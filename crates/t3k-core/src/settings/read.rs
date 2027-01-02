//! From the bytes of a settings file to [`Settings`] and the list of what was
//! not taken.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::PathBuf;

use alacritty_terminal::vte::ansi::Rgb;
use serde_json::{Map, Value};

use super::shell::bad_profile_name;
use super::{
    CLOSE_ON_EXITS, CONFIRM_CLOSES, MAX_FILE_BYTES, MAX_FONT_FAMILY_BYTES, MAX_WAIT_MARKER_BYTES,
    PANE_HEADERS, Problem, Settings, ShellRef, TAB_BARS, VERSION,
};
use crate::command::Command;
use crate::json::{
    self, MAX_PROBLEMS, Migration, alternatives, clean, json_string, lookup, member, word,
};
use crate::jsonc::{self, UnclosedComment};
use crate::keys::{self, Bindings, Chord};
use crate::model::Tint;
use crate::text_size::{MAX_FONT_SIZE, MIN_FONT_SIZE};
use crate::{COLOR_NAMES, MAX_SCROLLBACK, ShellCommand, disturbs, quote_program};

/// Shortcuts taken for one command.
pub(super) const MAX_SHORTCUTS: usize = 8;

/// `MIGRATIONS[n]` turns version `n + 1` into version `n + 2`. A higher
/// [`VERSION`] does not compile without its step.
const MIGRATIONS: [Migration; VERSION as usize - 1] = [];

/// Turns the settings of version `from` into those of [`VERSION`].
pub(super) fn migrate(settings: &mut Map<String, Value>, from: u32) {
    json::migrate(settings, from, &MIGRATIONS);
}

pub(super) fn load(bytes: &[u8]) -> (Settings, Vec<Problem>) {
    let refused = |problem| (Settings::default(), vec![problem]);
    let mut root = match document(bytes) {
        Ok(root) => root,
        Err((at, text)) => return refused(whole(at, text)),
    };
    let mut reader = Reader::default();
    let version = match root.get("version") {
        None => 1,
        Some(value) => match json::version(value, VERSION) {
            json::Version::Known(version) => version,
            json::Version::Newer => {
                return refused(whole(
                    "version",
                    format!(
                        "written for a newer version of the program (this one reads up to \
                         {VERSION}); using the defaults"
                    ),
                ));
            }
            json::Version::Invalid => {
                reader.report(
                    "version",
                    format!("expected {VERSION}; reading the file as 1"),
                );
                1
            }
        },
    };
    migrate(&mut root, version);
    // First, for `shell` may name one of them.
    if let Some(profiles) = root.get("profiles") {
        reader.profiles(profiles);
    }
    for (key, value) in &root {
        reader.value(key, value);
    }
    reader.finish()
}

/// The top-level object of the file, which may hold comments and trailing
/// commas.
fn document(bytes: &[u8]) -> Result<Map<String, Value>, (String, String)> {
    let too_large = "larger than 1 MiB; using the defaults";
    let text = json::text(bytes, MAX_FILE_BYTES, too_large)?;
    let plain = jsonc::strip(text).map_err(|open| {
        (
            json::position(open.line, open.column),
            UnclosedComment::TEXT.to_owned(),
        )
    })?;
    json::object(&plain)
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
            // Read before the migrations, and before the others.
            "version" | "profiles" => {}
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
            "font_size" => {
                let points = value
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(n));
                match points {
                    Some(points) => self.settings.font_size = points,
                    None => self.report(
                        key,
                        format!(
                            "expected a whole number from {MIN_FONT_SIZE} to {MAX_FONT_SIZE}; \
                             using {}",
                            self.settings.font_size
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
            "close_on_exit" => {
                self.settings.close_on_exit =
                    self.one_of(key, value, CLOSE_ON_EXITS, self.settings.close_on_exit);
            }
            "restore_session" => match value.as_bool() {
                Some(on) => self.settings.restore_session = on,
                None => self.report(
                    key,
                    format!(
                        "expected true or false; using {}",
                        self.settings.restore_session
                    ),
                ),
            },
            "menu_bar" => match value.as_bool() {
                Some(shown) => self.settings.menu_bar = shown,
                None => self.report(
                    key,
                    format!("expected true or false; using {}", self.settings.menu_bar),
                ),
            },
            "shell_integration" => match value.as_bool() {
                Some(on) => self.settings.shell_integration = on,
                None => self.report(
                    key,
                    format!(
                        "expected true or false; using {}",
                        self.settings.shell_integration
                    ),
                ),
            },
            "kitty_keyboard" => match value.as_bool() {
                Some(on) => self.settings.kitty_keyboard = on,
                None => self.report(
                    key,
                    format!(
                        "expected true or false; using {}",
                        self.settings.kitty_keyboard
                    ),
                ),
            },
            "font_family" => self.font_family(value),
            "colors" => self.colors(value),
            "alerts" => self.alerts(value),
            "shortcuts" => self.shortcuts(value),
            _ => self.report(member("", key), "unknown key, ignored"),
        }
    }

    fn font_family(&mut self, value: &Value) {
        if value.is_null() {
            return;
        }
        let name = value.as_str().filter(|name| {
            !name.is_empty()
                && name.len() <= MAX_FONT_FAMILY_BYTES
                && !name.chars().any(|c| c.is_control() || disturbs(c))
        });
        match name {
            Some(name) => self.settings.font_family = Some(name.to_owned()),
            None => self.report(
                "font_family",
                "expected the name of an installed font, or null; using the default font",
            ),
        }
    }

    fn colors(&mut self, value: &Value) {
        let Some(entries) = value.as_object() else {
            self.report(
                "colors",
                "expected an object of color names and \"#rrggbb\"; using the defaults",
            );
            return;
        };
        for (name, value) in entries {
            if !COLOR_NAMES.contains(&name.as_str()) {
                self.report(member("colors", name), "unknown key, ignored");
                continue;
            }
            // A palette name parses too, and is not what is asked for here.
            let color = value.as_str().and_then(|text| text.parse::<Tint>().ok());
            if let Some(Tint::Custom(r, g, b)) = color {
                self.settings.colors.set(name, Rgb { r, g, b });
            } else {
                self.report(
                    format!("colors.{name}"),
                    "expected a color as \"#rrggbb\"; using the default",
                );
            }
        }
    }

    fn alerts(&mut self, value: &Value) {
        let Some(entries) = value.as_object() else {
            self.report(
                "alerts",
                "expected an object with \"blink\", \"wait_marker\" and \"flash_taskbar\"; \
                 using the defaults",
            );
            return;
        };
        for (key, value) in entries {
            match key.as_str() {
                "blink" => match value.as_bool() {
                    Some(blink) => self.settings.alerts.blink = blink,
                    None => self.report(
                        "alerts.blink",
                        format!(
                            "expected true or false; using {}",
                            self.settings.alerts.blink
                        ),
                    ),
                },
                "flash_taskbar" => match value.as_bool() {
                    Some(flash) => self.settings.alerts.flash_taskbar = flash,
                    None => self.report(
                        "alerts.flash_taskbar",
                        format!(
                            "expected true or false; using {}",
                            self.settings.alerts.flash_taskbar
                        ),
                    ),
                },
                "wait_marker" => {
                    let marker = value.as_str().filter(|marker| {
                        marker.len() <= MAX_WAIT_MARKER_BYTES
                            && !marker.contains(['\n', '\r', '\0'])
                    });
                    match marker {
                        Some(marker) => marker.clone_into(&mut self.settings.alerts.wait_marker),
                        None => self.report(
                            "alerts.wait_marker",
                            format!(
                                "expected one line of at most {MAX_WAIT_MARKER_BYTES} bytes, \
                                 empty for none; using {}",
                                json_string(&self.settings.alerts.wait_marker)
                            ),
                        ),
                    }
                }
                _ => self.report(member("alerts", key), "unknown key, ignored"),
            }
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
        if let Some(found) = lookup(words, value) {
            return found;
        }
        let used = json_string(word(words, &default));
        self.report(
            key,
            format!("expected {}; using {used}", alternatives(words)),
        );
        default
    }

    fn shell(&mut self, value: &Value) {
        if value.is_null() {
            return;
        }
        if let Some(name) = value.as_str() {
            match self.settings.check_profile(name) {
                Ok(()) => self.settings.shell = Some(ShellRef::Profile(name.to_owned())),
                Err(error) => self.report("shell", format!("{error}; using the default shell")),
            }
            return;
        }
        let Some(object) = value.as_object() else {
            self.report(
                "shell",
                "expected a profile name, an object with \"program\" and \"args\", or null; \
                 using the default shell",
            );
            return;
        };
        if let Some(command) = self.command("shell", object, "using the default shell") {
            self.settings.shell = Some(ShellRef::Command(command));
        }
    }

    fn profiles(&mut self, value: &Value) {
        let Some(entries) = value.as_object() else {
            self.report(
                "profiles",
                "expected an object of names and shells, ignored",
            );
            return;
        };
        for (name, value) in entries {
            let at = format!("profiles.{}", json_string(&clean(name, 60)));
            if let Some(why) = bad_profile_name(name) {
                self.report(at, format!("{why}; profile ignored"));
            } else if let Some(object) = value.as_object() {
                if let Some(command) = self.command(&at, object, "profile ignored") {
                    self.settings.profiles.insert(name.clone(), command);
                }
            } else {
                self.report(
                    at,
                    "expected an object with \"program\" and \"args\"; profile ignored",
                );
            }
        }
    }

    /// The program and arguments of the object at `at`. `instead` ends the text
    /// of a problem, any of which costs the whole object.
    fn command(
        &mut self,
        at: &str,
        object: &Map<String, Value>,
        instead: &str,
    ) -> Option<ShellCommand> {
        // A misspelt `args` must not run the program without them.
        let mut known = true;
        for key in object.keys() {
            if key != "program" && key != "args" {
                known = false;
                self.report(member(at, key), format!("unknown key; {instead}"));
            }
        }
        match shell_command(at, object) {
            Ok(command) => known.then_some(command),
            Err((at, text)) => {
                self.report(at, format!("{text}; {instead}"));
                None
            }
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

fn shell_command(at: &str, shell: &Map<String, Value>) -> Result<ShellCommand, (String, String)> {
    let program = shell
        .get("program")
        .and_then(Value::as_str)
        .filter(|program| !program.is_empty())
        .ok_or_else(|| {
            (
                format!("{at}.program"),
                "expected a non-empty string".to_owned(),
            )
        })?;
    let program = PathBuf::from(program);
    // What would stop every new pane is said now.
    quote_program(&program)
        .map_err(|error| (format!("{at}.program"), clean(&error.to_string(), 250)))?;
    let args = match shell.get("args") {
        None => &[][..],
        Some(Value::Array(args)) => args.as_slice(),
        Some(_) => {
            return Err((
                format!("{at}.args"),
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
                format!("{at}.args[{index}]"),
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
