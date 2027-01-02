//! From the bytes of a layout file to a [`Layout`], or to why there is none.
//!
//! Every function here returns a value also for what it refuses, so that the
//! rest is still looked at; the value is thrown away with the layout.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::path::PathBuf;

use serde_json::{Map, Value};

use super::{
    AXES, COLUMNS, CellSize, Child, Layout, MAX_ARG_CHARS, MAX_ARGS, MAX_DEPTH, MAX_FILE_BYTES,
    MAX_PANES, MAX_PANES_PER_TAB, MAX_PATH_CHARS, MAX_RUN_CHARS, MAX_TABS, MAX_WEIGHT, MAX_WINDOWS,
    Node, PaneSpec, Problem, ROWS, ShellRef, TabSpec, VERSION, WindowSpec, check_name,
};
use crate::json::{self, MAX_PROBLEMS, Migration, alternatives, clean, disturbs, lookup, member};
use crate::model::{Axis, Tint};
use crate::settings::{Settings, is_cmd, is_wsl};
use crate::{ShellCommand, quote_program};

/// `MIGRATIONS[n]` turns version `n + 1` into version `n + 2`. A higher
/// [`VERSION`] does not compile without its step.
pub(super) const MIGRATIONS: [Migration; VERSION as usize - 1] = [];

/// `keep_unknown` takes a profile name that `settings` do not have as it is
/// written, and any form of `cwd` for its pane.
pub(super) fn parse(
    bytes: &[u8],
    settings: &Settings,
    keep_unknown: bool,
) -> Result<Layout, Vec<Problem>> {
    let alone = |at: &str, text: String| {
        vec![Problem {
            at: at.to_owned(),
            text,
        }]
    };
    let too_large = "larger than 256 KiB";
    let (text, mut root) =
        json::document(bytes, MAX_FILE_BYTES, too_large).map_err(|(at, text)| alone(&at, text))?;
    let mut reader = Reader::new(settings);
    reader.keep_unknown = keep_unknown;
    match root.get("version").map(|v| json::version(v, VERSION)) {
        Some(json::Version::Known(version)) => {
            json::migrate(&mut root, version, &MIGRATIONS);
        }
        Some(json::Version::Newer) => {
            return Err(alone(
                "version",
                format!(
                    "written for a newer version of the program (this one reads up to {VERSION})"
                ),
            ));
        }
        Some(json::Version::Invalid) => reader.report("version", format!("expected {VERSION}")),
        None => reader.report(
            "version",
            format!("missing; expected \"version\": {VERSION}"),
        ),
    }
    let (places, unlisted) = json::duplicate_keys(text, MAX_PROBLEMS);
    for place in places {
        reader.report(place, "written twice in one object");
    }
    reader.unlisted += unlisted;
    let layout = reader.layout(&root);
    reader.finish(layout)
}

/// The keys of a pane, `size` apart.
pub(crate) const PANE_KEYS: [&str; 7] = ["name", "color", "jump", "focus", "shell", "cwd", "run"];

/// Reads values and collects what is wrong with them. Also for what else takes
/// the keys of a layout.
pub(crate) struct Reader<'a> {
    settings: &'a Settings,
    problems: Vec<Problem>,
    /// Problems past [`MAX_PROBLEMS`].
    unlisted: usize,
    tabs: usize,
    panes: usize,
    /// Panes of the tab being read.
    tab_panes: usize,
    /// The place of the pane of the tab being read that has the focus.
    focus: Option<String>,
    /// The place of the pane that has each jump slot.
    jumps: HashMap<u8, String>,
    /// A pane without `shell` may get any shell, not only that of the
    /// settings.
    shell_chosen_later: bool,
    /// A profile that the settings do not have is not a problem.
    keep_unknown: bool,
    /// Keys that are not reported as unknown, for they are reported otherwise.
    passed_over: fn(&str) -> bool,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(settings: &'a Settings) -> Self {
        Self {
            settings,
            problems: Vec::new(),
            unlisted: 0,
            tabs: 0,
            panes: 0,
            tab_panes: 0,
            focus: None,
            jumps: HashMap::new(),
            shell_chosen_later: false,
            keep_unknown: false,
            passed_over: |_| false,
        }
    }

    /// For a request: the shell of a pane without `shell` is chosen by whoever
    /// carries it out, so every form of `cwd` is taken for it, and
    /// [`check_cwd`] is left to be asked once the shell is known.
    pub(crate) fn for_request(settings: &'a Settings) -> Self {
        Self {
            shell_chosen_later: true,
            ..Self::new(settings)
        }
    }

    /// For a file in which a profile that the settings lack is not a mistake:
    /// it is kept as named, and any form of `cwd` is taken for its pane. The
    /// keys that `passed_over` picks are for the caller to report.
    pub(crate) fn keeping_unknown(settings: &'a Settings, passed_over: fn(&str) -> bool) -> Self {
        Self {
            keep_unknown: true,
            passed_over,
            ..Self::new(settings)
        }
    }

    /// What was reported, and the number of what was only counted.
    pub(crate) fn into_problems(self) -> (Vec<Problem>, usize) {
        (self.problems, self.unlisted)
    }

    pub(crate) fn report(&mut self, at: impl Into<String>, text: impl Into<String>) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(Problem {
                at: at.into(),
                text: text.into(),
            });
        } else {
            self.unlisted += 1;
        }
    }

    /// `value` if nothing was reported.
    pub(crate) fn finish<T>(mut self, value: T) -> Result<T, Vec<Problem>> {
        if self.unlisted > 0 {
            self.problems.push(Problem {
                at: "file".to_owned(),
                text: format!("{} more problems not listed", self.unlisted),
            });
        }
        if self.problems.is_empty() {
            Ok(value)
        } else {
            Err(self.problems)
        }
    }

    pub(crate) fn known_keys(&mut self, at: &str, object: &Map<String, Value>, known: &[&str]) {
        for key in object.keys() {
            if !known.contains(&key.as_str()) && !(self.passed_over)(key) {
                self.report(
                    member(at, key),
                    format!("unknown key; expected one of: {}", known.join(", ")),
                );
            }
        }
    }

    pub(crate) fn object<'v>(
        &mut self,
        at: &str,
        value: &'v Value,
    ) -> Option<&'v Map<String, Value>> {
        let object = value.as_object();
        if object.is_none() {
            self.report(at, "expected an object: { .. }");
        }
        object
    }

    /// The list `key` of the object at `at`, which must have at least `least`
    /// items; at most `most` of them are returned.
    fn list<'v>(
        &mut self,
        at: &str,
        object: &'v Map<String, Value>,
        key: &str,
        least: usize,
        most: usize,
    ) -> (&'v [Value], String) {
        let at = member(at, key);
        let items = match object.get(key) {
            Some(Value::Array(items)) => items.as_slice(),
            Some(_) => {
                self.report(at.clone(), "expected a list: [ .. ]");
                return (&[], at);
            }
            None => {
                self.report(at.clone(), "missing");
                return (&[], at);
            }
        };
        if items.len() < least {
            self.report(at.clone(), format!("needs {least} or more items"));
        }
        if items.len() > most {
            self.report(at.clone(), format!("more than {most} items"));
        }
        (items.get(..most).unwrap_or(items), at)
    }

    fn layout(&mut self, root: &Map<String, Value>) -> Layout {
        self.known_keys("", root, &["version", "windows"]);
        let (windows, at) = self.list("", root, "windows", 1, MAX_WINDOWS);
        let windows = windows
            .iter()
            .enumerate()
            .map(|(index, window)| self.window(&format!("{at}[{index}]"), window))
            .collect();
        Layout { windows }
    }

    fn window(&mut self, at: &str, value: &Value) -> WindowSpec {
        let mut window = WindowSpec {
            size: None,
            maximized: false,
            active_tab: 0,
            tabs: Vec::new(),
        };
        let Some(object) = self.object(at, value) else {
            return window;
        };
        self.known_keys(at, object, &["size", "maximized", "active_tab", "tabs"]);
        window.size = object
            .get("size")
            .and_then(|size| self.size(&member(at, "size"), size));
        if let Some(value) = object.get("maximized") {
            window.maximized = self.boolean(&member(at, "maximized"), value);
        }
        let (tabs, tabs_at) = self.list(at, object, "tabs", 1, MAX_TABS);
        if let Some(value) = object.get("active_tab") {
            let tab = value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| (1..=tabs.len()).contains(n));
            match tab {
                Some(tab) => window.active_tab = tab - 1,
                None => self.report(
                    member(at, "active_tab"),
                    format!(
                        "expected the number of a tab of this window, from 1 to {}",
                        tabs.len()
                    ),
                ),
            }
        }
        for (index, tab) in tabs.iter().enumerate() {
            self.tabs += 1;
            if self.tabs > MAX_TABS {
                if self.tabs == MAX_TABS + 1 {
                    self.report(tabs_at.clone(), format!("more than {MAX_TABS} tabs in all"));
                }
                continue;
            }
            window
                .tabs
                .push(self.tab(&format!("{tabs_at}[{index}]"), tab));
        }
        window
    }

    fn size(&mut self, at: &str, value: &Value) -> Option<CellSize> {
        let object = self.object(at, value)?;
        self.known_keys(at, object, &["columns", "rows"]);
        let columns = self.cells(at, object, "columns", COLUMNS);
        let rows = self.cells(at, object, "rows", ROWS);
        Some(CellSize {
            columns: columns?,
            rows: rows?,
        })
    }

    fn cells(
        &mut self,
        at: &str,
        object: &Map<String, Value>,
        key: &str,
        range: RangeInclusive<u16>,
    ) -> Option<u16> {
        let cells = object
            .get(key)
            .and_then(Value::as_u64)
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| range.contains(n));
        if cells.is_none() {
            self.report(
                member(at, key),
                format!(
                    "expected a whole number from {} to {}",
                    range.start(),
                    range.end()
                ),
            );
        }
        cells
    }

    pub(crate) fn boolean(&mut self, at: &str, value: &Value) -> bool {
        value.as_bool().unwrap_or_else(|| {
            self.report(at, "expected true or false");
            false
        })
    }

    /// A string of 1 to `most` characters, none of which [`disturbs`].
    pub(crate) fn text(&mut self, at: &str, value: &Value, most: usize) -> Option<String> {
        match value.as_str() {
            Some("") => self.report(at, "must not be empty; leave it out instead"),
            Some(text) => return self.checked(at, text, most),
            None => self.report(at, "expected a string"),
        }
        None
    }

    fn checked(&mut self, at: &str, text: &str, most: usize) -> Option<String> {
        match one_line(text, most) {
            Ok(()) => Some(text.to_owned()),
            Err(why) => {
                self.report(at, why);
                None
            }
        }
    }

    /// The name of a tab or a pane, by the rule of [`check_name`].
    pub(crate) fn name(&mut self, at: &str, value: &Value) -> Option<String> {
        let Some(name) = value.as_str() else {
            self.report(at, "expected a string");
            return None;
        };
        match check_name(name) {
            Ok(()) => Some(name.to_owned()),
            Err(why) => {
                self.report(at, why);
                None
            }
        }
    }

    /// `name` and `color`, which tabs and panes have.
    fn name_and_color(
        &mut self,
        at: &str,
        object: &Map<String, Value>,
    ) -> (Option<String>, Option<Tint>) {
        let name = object
            .get("name")
            .and_then(|value| self.name(&member(at, "name"), value));
        let color = object
            .get("color")
            .and_then(|value| self.color(&member(at, "color"), value));
        (name, color)
    }

    pub(crate) fn color(&mut self, at: &str, value: &Value) -> Option<Tint> {
        let color = value.as_str().and_then(|text| text.parse::<Tint>().ok());
        if color.is_none() {
            self.report(
                at,
                format!("expected #rrggbb or one of: {}", Tint::names().join(", ")),
            );
        }
        color
    }

    /// A directory of Windows, a distribution's `\\wsl.localhost` path among
    /// them, by the rules of `cwd`.
    pub(crate) fn windows_directory(&mut self, at: &str, value: &Value) -> Option<String> {
        let directory = self.text(at, value, MAX_PATH_CHARS)?;
        if let Err(why) = check_form(&directory, OF_WINDOWS) {
            self.report(at, why);
        }
        Some(directory)
    }

    fn tab(&mut self, at: &str, value: &Value) -> TabSpec {
        let mut tab = TabSpec {
            name: None,
            color: None,
            root: Node::Pane(Box::default()),
        };
        let Some(object) = self.object(at, value) else {
            return tab;
        };
        self.known_keys(at, object, &["name", "color", "root"]);
        (tab.name, tab.color) = self.name_and_color(at, object);
        self.tab_panes = 0;
        self.focus = None;
        let root_at = member(at, "root");
        match object.get("root") {
            Some(root) => {
                if root.get("size").is_some() {
                    self.report(
                        member(&root_at, "size"),
                        "only a child of a split has a size",
                    );
                }
                tab.root = self.node(&root_at, root, 0);
            }
            None => self.report(root_at, "missing"),
        }
        tab
    }

    /// A split or a pane inside `depth` splits. The `size` of a child is read by
    /// its split.
    fn node(&mut self, at: &str, value: &Value, depth: usize) -> Node {
        let empty = || Node::Pane(Box::default());
        let Some(object) = self.object(at, value) else {
            return empty();
        };
        if object.contains_key("split") || object.contains_key("children") {
            if depth >= MAX_DEPTH {
                self.report(at, format!("splits nested more than {MAX_DEPTH} deep"));
                return empty();
            }
            return self.split(at, object, depth + 1);
        }
        self.panes += 1;
        self.tab_panes += 1;
        if self.panes == MAX_PANES + 1 {
            self.report(at, format!("more than {MAX_PANES} panes in the layout"));
        }
        if self.tab_panes == MAX_PANES_PER_TAB + 1 {
            self.report(at, format!("more than {MAX_PANES_PER_TAB} panes in a tab"));
        }
        if self.panes > MAX_PANES || self.tab_panes > MAX_PANES_PER_TAB {
            return empty();
        }
        Node::Pane(Box::new(self.pane(at, object)))
    }

    fn split(&mut self, at: &str, object: &Map<String, Value>, depth: usize) -> Node {
        self.known_keys(at, object, &["split", "children", "size"]);
        let axis = object.get("split").and_then(|value| lookup(AXES, value));
        if axis.is_none() {
            self.report(
                member(at, "split"),
                format!("expected {}", alternatives(AXES)),
            );
        }
        // No more than the panes a tab may have, each child being one or more.
        let (items, items_at) = self.list(at, object, "children", 2, MAX_PANES_PER_TAB);
        let children = items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let at = format!("{items_at}[{index}]");
                let size = item.get("size").map_or(1, |value| {
                    let size = value
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|n| (1..=MAX_WEIGHT).contains(n));
                    size.unwrap_or_else(|| {
                        self.report(
                            member(&at, "size"),
                            format!("expected a whole number from 1 to {MAX_WEIGHT}"),
                        );
                        1
                    })
                });
                let node = self.node(&at, item, depth);
                Child { size, node }
            })
            .collect();
        Node::Split {
            axis: axis.unwrap_or(Axis::Row),
            children,
        }
    }

    pub(crate) fn pane(&mut self, at: &str, object: &Map<String, Value>) -> PaneSpec {
        self.known_keys(
            at,
            object,
            &[
                "name", "color", "jump", "focus", "shell", "cwd", "run", "size",
            ],
        );
        let mut pane = PaneSpec::default();
        (pane.name, pane.color) = self.name_and_color(at, object);
        if let Some(value) = object.get("jump") {
            pane.jump = self.jump(at, value);
        }
        if let Some(value) = object.get("focus") {
            let focus_at = member(at, "focus");
            pane.focus = self.boolean(&focus_at, value);
            if pane.focus {
                match &self.focus {
                    Some(first) => {
                        let text = format!("the pane at {first} of this tab has the focus already");
                        self.report(focus_at, text);
                    }
                    None => self.focus = Some(at.to_owned()),
                }
            }
        }
        // What the shell of the pane allows as a `cwd`. A shell that is refused
        // is one problem, not also a complaint about the directory.
        let mut takes = Takes {
            distribution_path: true,
            network_path: true,
        };
        let shell = object.get("shell");
        if let Some(value) = shell {
            pane.shell = self.shell(&member(at, "shell"), value);
        }
        let chosen_later = shell.is_none() && self.shell_chosen_later;
        // Nor does a name that stands for nothing say what its shell takes.
        let unknown = matches!(
            &pane.shell,
            Some(ShellRef::Profile(name)) if self.settings.check_profile(name).is_err()
        );
        if !chosen_later && !unknown && (shell.is_none() || pane.shell.is_some()) {
            let shell = pane.shell.as_ref();
            takes.distribution_path = self.settings.runs_wsl(shell);
            takes.network_path = !self.settings.runs_cmd(shell);
        }
        if let Some(value) = object.get("cwd") {
            let cwd_at = member(at, "cwd");
            pane.cwd = self.text(&cwd_at, value, MAX_PATH_CHARS);
            if let Some(Err(why)) = pane.cwd.as_deref().map(|cwd| check_form(cwd, takes)) {
                self.report(cwd_at, why);
            }
        }
        pane.run = object
            .get("run")
            .and_then(|value| self.text(&member(at, "run"), value, MAX_RUN_CHARS));
        pane
    }

    pub(crate) fn jump(&mut self, pane_at: &str, value: &Value) -> Option<u8> {
        let at = member(pane_at, "jump");
        let slot = value
            .as_u64()
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| (1..=9).contains(n));
        match slot {
            None => self.report(at, "expected a slot from 1 to 9"),
            Some(slot) => match self.jumps.get(&slot) {
                Some(first) => {
                    let text = format!("slot {slot} is taken by the pane at {first}");
                    self.report(at, text);
                }
                None => {
                    self.jumps.insert(slot, pane_at.to_owned());
                }
            },
        }
        slot
    }

    fn shell(&mut self, at: &str, value: &Value) -> Option<ShellRef> {
        match value {
            Value::String(name) => match self.settings.check_profile(name) {
                Ok(()) => Some(ShellRef::Profile(name.clone())),
                Err(_) if self.keep_unknown => Some(ShellRef::Profile(name.clone())),
                Err(error) => {
                    self.report(at, error.to_string());
                    None
                }
            },
            Value::Object(object) => self.command(at, object).map(ShellRef::Command),
            _ => {
                self.report(
                    at,
                    "expected a profile name or an object with \"program\" and \"args\"",
                );
                None
            }
        }
    }

    fn command(&mut self, at: &str, object: &Map<String, Value>) -> Option<ShellCommand> {
        self.known_keys(at, object, &["program", "args"]);
        let program_at = member(at, "program");
        let program = match object.get("program") {
            Some(value) => self.text(&program_at, value, MAX_PATH_CHARS),
            None => {
                self.report(program_at.clone(), "missing");
                None
            }
        };
        // A layout may come from anywhere and must not start what is on
        // another machine.
        if program.as_deref().is_some_and(starts_like_a_share) {
            self.report(
                program_at.clone(),
                "a program on a network share is not started",
            );
        }
        let program = program.map(PathBuf::from);
        if let Some(Err(error)) = program.as_deref().map(quote_program) {
            self.report(program_at, clean(&error.to_string(), 250));
        }
        let mut args = Vec::new();
        if object.contains_key("args") {
            let (items, items_at) = self.list(at, object, "args", 0, MAX_ARGS);
            for (index, item) in items.iter().enumerate() {
                let at = format!("{items_at}[{index}]");
                match item.as_str() {
                    Some(arg) => args.extend(self.checked(&at, arg, MAX_ARG_CHARS)),
                    None => self.report(at, "expected a string"),
                }
            }
        }
        Some(ShellCommand {
            program: program?,
            args,
        })
    }
}

/// Two separators in any mix, as `\\server\share` and `//server/share` start.
pub(crate) fn starts_like_a_share(path: &str) -> bool {
    matches!(path.as_bytes(), [b'\\' | b'/', b'\\' | b'/', ..])
}

/// What the shell of a pane can start in besides a path with a drive.
#[derive(Clone, Copy)]
struct Takes {
    /// A path of a distribution, such as `/home/user`: WSL.
    distribution_path: bool,
    /// `\\wsl.localhost\..`: all but the command prompt, which starts in the
    /// Windows directory instead.
    network_path: bool,
}

/// Whether `text` is at most `most` characters, none of which [`disturbs`].
fn one_line(text: &str, most: usize) -> Result<(), String> {
    if text.chars().nth(most).is_some() {
        Err(format!("longer than {most} characters"))
    } else if let Some(c) = text.chars().find(|&c| disturbs(c)) {
        Err(format!(
            "contains a control or invisible character (U+{:04X}); it must be one line of \
             visible text",
            u32::from(c)
        ))
    } else {
        Ok(())
    }
}

/// What a directory of Windows may be when no shell is known yet.
const OF_WINDOWS: Takes = Takes {
    distribution_path: false,
    network_path: true,
};

/// Whether a request can name `cwd` as the directory its command was typed in.
/// A program can be started in directories that this leaves out, a network
/// folder among them; it then sends none, and what it asks for starts in the
/// default directory.
pub fn is_request_cwd(cwd: &str) -> bool {
    !cwd.is_empty() && one_line(cwd, MAX_PATH_CHARS).is_ok() && check_form(cwd, OF_WINDOWS).is_ok()
}

/// Whether a pane running `shell` can start in `cwd`, by the rules of the `cwd`
/// of a layout file: one line of at most [`MAX_PATH_CHARS`] characters that
/// names one directory, in a form the shell understands. Whether it exists is
/// not looked at.
///
/// For a request whose pane names no shell, once the shell is known. The error
/// says what is wrong.
pub fn check_cwd(cwd: &str, shell: &ShellCommand) -> Result<(), String> {
    one_line(cwd, MAX_PATH_CHARS)?;
    let takes = Takes {
        distribution_path: is_wsl(shell),
        network_path: !is_cmd(shell),
    };
    check_form(cwd, takes).map_err(str::to_owned)
}

/// [`check_cwd`] for a pane as a layout file writes it: what `shell` may start
/// in is judged as [`parse`](super::parse) judges it with the same `settings`.
pub fn check_written_cwd(
    cwd: &str,
    shell: Option<&ShellRef>,
    settings: &Settings,
) -> Result<(), String> {
    one_line(cwd, MAX_PATH_CHARS)?;
    let takes = Takes {
        distribution_path: settings.runs_wsl(shell),
        network_path: !settings.runs_cmd(shell),
    };
    check_form(cwd, takes).map_err(str::to_owned)
}

/// Whether `cwd` names one directory whatever the current one is, and one that
/// the shell can start in.
fn check_form(cwd: &str, takes: Takes) -> Result<(), &'static str> {
    const NETWORK: &str = "network folders are not supported";
    let wsl = takes.distribution_path;
    if cwd.contains('"') {
        return Err("a directory cannot contain a quote character");
    }
    if cwd == "~" {
        return if wsl {
            Ok(())
        } else {
            Err("\"~\" is only understood by a WSL shell")
        };
    }
    if cwd.starts_with('~') {
        return Err("of the paths with \"~\" only \"~\" alone is understood; write the full path");
    }
    let windows = cwd.replace('/', "\\");
    if windows.starts_with(r"\\?\") || windows.starts_with(r"\\.\") {
        return Err("paths starting with \\\\?\\ or \\\\.\\ are not supported");
    }
    let components: Vec<&str> = if let Some(share) = windows.strip_prefix(r"\\") {
        let mut parts = share.split('\\');
        let host = parts.next().unwrap_or_default();
        if !host.eq_ignore_ascii_case("wsl.localhost") && !host.eq_ignore_ascii_case("wsl$") {
            return Err(NETWORK);
        }
        // With "/" first it would pass for a path of the distribution.
        if !cwd.starts_with(r"\\") {
            return Err("write a \\\\wsl.localhost or \\\\wsl$ path with backslashes");
        }
        if !takes.network_path {
            return Err("cmd cannot start in a network folder");
        }
        let parts: Vec<&str> = parts.collect();
        if parts
            .first()
            .is_none_or(|distribution| distribution.is_empty())
        {
            return Err("the name of the distribution is missing: \\\\wsl.localhost\\<name>\\..");
        }
        parts
    } else if cwd.starts_with('/') {
        if !wsl {
            return Err(
                "a path starting with \"/\" needs a WSL shell; write a path such as D:\\work",
            );
        }
        // It becomes an argument of `wsl.exe`, which does not read the usual
        // Windows quoting.
        if cwd.contains('\\') {
            return Err("a path of a distribution cannot contain a backslash");
        }
        cwd.split('/').collect()
    } else {
        match windows.as_bytes() {
            [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic() => {
                windows.split('\\').skip(1).collect()
            }
            [drive, b':', ..] if drive.is_ascii_alphabetic() => {
                return Err("relative to the current folder of its drive; write D:\\..");
            }
            _ => return Err("not a full path; write one such as D:\\work"),
        }
    };
    if components.iter().any(|&part| part == "." || part == "..") {
        return Err("\".\" and \"..\" are not supported in a directory; write the full path");
    }
    Ok(())
}
