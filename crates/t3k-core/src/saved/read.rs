//! From the bytes of a file of saved sessions to its tree and the list of what
//! was not taken.

use std::collections::HashMap;
use std::collections::hash_map;
use std::net::Ipv6Addr;
use std::path::Path;

use serde_json::{Map, Value};

use super::{
    Entry, Jump, Kind, Loaded, MAX_COMMAND_CHARS, MAX_DEPTH, MAX_ENTRIES, MAX_FILE_BYTES,
    MAX_HOST_CHARS, MAX_JUMPS, MAX_USER_CHARS, Problem, Session, Ssh, Tree, Unusable, VERSION, X11,
};
use crate::json::{self, MAX_PROBLEMS, Migration, clean, member};
use crate::jsonc::{self, UnclosedComment};
use crate::layout::{MAX_NAME_CHARS, MAX_PATH_CHARS, Reader, check_name, starts_like_a_share};
use crate::model::Tint;
use crate::settings::{MAX_PROFILE_NAME, Settings};

/// `MIGRATIONS[n]` turns version `n + 1` into version `n + 2`. A higher
/// [`VERSION`] does not compile without its step.
const MIGRATIONS: [Migration; VERSION as usize - 1] = [];

const ROOT_KEYS: [&str; 2] = ["version", "sessions"];
const FOLDER_KEYS: [&str; 3] = ["folder", "color", "items"];
const LOCAL_KEYS: [&str; 5] = ["name", "color", "shell", "cwd", "run"];
const SSH_ENTRY_KEYS: [&str; 3] = ["name", "color", "ssh"];
const SSH_KEYS: [&str; 7] = ["host", "user", "port", "identity", "jump", "x11", "command"];
/// The keys of a local session that are read as those of a pane.
const PANE_OPTIONS: [&str; 3] = ["shell", "cwd", "run"];

/// Enough for [`MAX_JUMPS`] hosts of the longest kind.
const MAX_JUMP_CHARS: usize = MAX_JUMPS * (MAX_USER_CHARS + MAX_HOST_CHARS + 16);

const NO_PASSWORDS: &str = "passwords are not stored; ssh asks for it in the pane, or use a key";
const BAD_PORT: &str = "expected a whole number from 1 to 65535";
const TWICE: &str = "written twice in one object";

pub(super) fn load(bytes: &[u8], settings: &Settings) -> Result<Loaded, Problem> {
    let whole = |(at, text): (String, String)| Problem { at, text };
    let text = json::text(bytes, MAX_FILE_BYTES, "larger than 1 MiB").map_err(whole)?;
    let plain = jsonc::strip(text).map_err(|open| Problem {
        at: json::position(open.line, open.column),
        text: UnclosedComment::TEXT.to_owned(),
    })?;
    let mut root = json::object(&plain).map_err(whole)?;

    let mut file = Reading {
        settings,
        problems: Vec::new(),
        unlisted: 0,
        entries: 0,
        full: false,
        twice: HashMap::new(),
    };
    let version = match root.get("version").map(|v| json::version(v, VERSION)) {
        None => 1,
        Some(json::Version::Known(version)) => version,
        Some(json::Version::Newer) => {
            return Err(Problem {
                at: "version".to_owned(),
                text: format!(
                    "written for a newer version of the program (this one reads up to {VERSION})"
                ),
            });
        }
        Some(json::Version::Invalid) => {
            file.report(
                "version",
                format!("expected {VERSION}; reading the file as 1"),
            );
            1
        }
    };
    json::migrate(&mut root, version, &MIGRATIONS);

    // An entry with a key written twice must not be opened, so each of them has
    // to be known.
    let (places, unlisted) = json::duplicate_keys(&plain, MAX_PROBLEMS);
    if unlisted > 0 {
        return Err(Problem {
            at: places
                .into_iter()
                .next()
                .unwrap_or_else(|| "file".to_owned()),
            text: format!("{TWICE}, as are more than {MAX_PROBLEMS} other keys"),
        });
    }
    for place in places {
        match owner(&place).map(str::to_owned) {
            Some(entry) => file.twice.entry(entry).or_default().push(place),
            None => file.report(place, TWICE),
        }
    }

    let mut reader = Reader::keeping_unknown(settings, is_password);
    report_passwords(&mut reader, "", &root);
    reader.known_keys("", &root, &ROOT_KEYS);
    file.collect(reader);
    let entries = match root.get("sessions") {
        None => Vec::new(),
        Some(Value::Array(items)) => file.list("sessions", items, 0),
        Some(_) => {
            return Err(Problem {
                at: "sessions".to_owned(),
                text: "expected a list: [ .. ]".to_owned(),
            });
        }
    };
    Ok(file.finish(Tree {
        version: VERSION,
        entries,
    }))
}

/// The place of the entry that the key at `place` belongs to, if to one:
/// `sessions[0].items[2]` of `sessions[0].items[2].ssh.host`.
fn owner(place: &str) -> Option<&str> {
    let mut end = 0;
    let mut step = "sessions[";
    while let Some(index) = place.get(end..).and_then(|rest| rest.strip_prefix(step)) {
        end += step.len() + index.find(']')? + 1;
        step = ".items[";
    }
    (end > 0).then(|| place.get(..end)).flatten()
}

/// What is read of the file as a whole.
struct Reading<'a> {
    settings: &'a Settings,
    problems: Vec<Problem>,
    /// Problems past [`MAX_PROBLEMS`].
    unlisted: usize,
    /// Folders and sessions so far.
    entries: usize,
    /// [`MAX_ENTRIES`] was passed and said so.
    full: bool,
    /// Keys written twice, by the entry they are in.
    twice: HashMap<String, Vec<String>>,
}

/// The names taken in one folder, in lower case, with the entry that has each.
type Names = HashMap<String, String>;

impl<'a> Reading<'a> {
    fn report(&mut self, at: impl Into<String>, text: impl Into<String>) {
        if self.problems.len() < MAX_PROBLEMS {
            self.problems.push(Problem {
                at: at.into(),
                text: text.into(),
            });
        } else {
            self.unlisted += 1;
        }
    }

    /// Takes what `reader` reported and returns the first of it.
    fn collect(&mut self, reader: Reader<'a>) -> Option<Problem> {
        let (problems, unlisted) = reader.into_problems();
        let first = problems.first().cloned();
        for problem in problems {
            self.report(problem.at, problem.text);
        }
        self.unlisted += unlisted;
        first
    }

    fn finish(mut self, tree: Tree) -> Loaded {
        if self.unlisted > 0 {
            self.problems.push(Problem {
                at: "file".to_owned(),
                text: format!("{} more problems not listed", self.unlisted),
            });
        }
        Loaded {
            tree,
            problems: self.problems,
        }
    }

    /// The entries of the list at `at`, which is inside `depth` folders.
    fn list(&mut self, at: &str, items: &[Value], depth: usize) -> Vec<Entry> {
        let mut names = Names::new();
        let mut entries = Vec::new();
        for (index, value) in items.iter().enumerate() {
            let at = format!("{at}[{index}]");
            if self.entries == MAX_ENTRIES {
                if !self.full {
                    self.full = true;
                    self.report(
                        at,
                        format!(
                            "more than {MAX_ENTRIES} entries; this one and those after it are \
                             left out"
                        ),
                    );
                }
                break;
            }
            self.entries += 1;
            entries.push(self.entry(&at, value, depth, &mut names));
        }
        entries
    }

    fn entry(&mut self, at: &str, value: &Value, depth: usize, names: &mut Names) -> Entry {
        let mut reader = Reader::keeping_unknown(self.settings, is_password);
        for place in self.twice.remove(at).into_iter().flatten() {
            reader.report(place, TWICE);
        }
        let Some(object) = reader.object(at, value) else {
            let problem = self.collect(reader).unwrap_or_else(|| Problem {
                at: at.to_owned(),
                text: "expected an object: { .. }".to_owned(),
            });
            return Entry {
                name: String::new(),
                color: None,
                kind: Kind::Unusable(Unusable {
                    problem,
                    addressable: false,
                }),
            };
        };
        report_passwords(&mut reader, at, object);
        let folder = object.contains_key("folder") || object.contains_key("items");
        let (key, known): (_, &[&str]) = if folder {
            ("folder", &FOLDER_KEYS)
        } else if object.contains_key("ssh") {
            ("name", &SSH_ENTRY_KEYS)
        } else {
            ("name", &LOCAL_KEYS)
        };
        reader.known_keys(at, object, known);
        let (name, refused) = name(at, key, object, names);
        if let Some(problem) = &refused {
            reader.report(problem.at.clone(), problem.text.clone());
        }
        let color = object
            .get("color")
            .and_then(|value| reader.color(&member(at, "color"), value));
        let kind = if folder {
            self.folder(reader, at, object, depth, refused)
        } else {
            let session = session(&mut reader, at, &name, color, object);
            match (self.collect(reader), session) {
                (None, Some(session)) => Kind::Session(session),
                // A session is missing only where something was reported.
                (problem, _) => Kind::Unusable(Unusable {
                    problem: problem.unwrap_or_else(|| Problem {
                        at: at.to_owned(),
                        text: "cannot be read".to_owned(),
                    }),
                    addressable: refused.is_none(),
                }),
            }
        };
        Entry { name, color, kind }
    }

    /// What the folder at `at` is; `refused` says why its name cannot be used.
    fn folder(
        &mut self,
        mut reader: Reader<'a>,
        at: &str,
        object: &Map<String, Value>,
        depth: usize,
        refused: Option<Problem>,
    ) -> Kind {
        if depth >= MAX_DEPTH {
            let problem = Problem {
                at: at.to_owned(),
                text: format!("folders nested more than {MAX_DEPTH} deep"),
            };
            reader.report(problem.at.clone(), problem.text.clone());
            self.collect(reader);
            let addressable = refused.is_none();
            return Kind::Unusable(Unusable {
                problem: refused.unwrap_or(problem),
                addressable,
            });
        }
        let items_at = member(at, "items");
        let items = match object.get("items") {
            Some(Value::Array(items)) => items.as_slice(),
            Some(_) => {
                reader.report(items_at.clone(), "expected a list: [ .. ]");
                &[]
            }
            None => {
                reader.report(items_at.clone(), "missing");
                &[]
            }
        };
        // Before what is wrong inside it.
        self.collect(reader);
        // Read also when the folder is refused, for what is wrong in there.
        let entries = self.list(&items_at, items, depth + 1);
        match refused {
            None => Kind::Folder(entries),
            Some(problem) => Kind::Unusable(Unusable {
                problem,
                addressable: false,
            }),
        }
    }
}

/// The name under `key` as the entry shows it, and why it cannot be used if it
/// cannot. One that can is taken in `names`.
fn name(
    at: &str,
    key: &str,
    object: &Map<String, Value>,
    names: &mut Names,
) -> (String, Option<Problem>) {
    let refused = |text: String| {
        Some(Problem {
            at: member(at, key),
            text,
        })
    };
    let name = match object.get(key) {
        Some(Value::String(name)) => name,
        Some(_) => return (String::new(), refused("expected a string".to_owned())),
        None => return (String::new(), refused("missing".to_owned())),
    };
    if let Err(why) = check_entry_name(name) {
        return (clean(name, MAX_NAME_CHARS), refused(why));
    }
    let taken = match names.entry(name.to_lowercase()) {
        hash_map::Entry::Vacant(free) => {
            free.insert(at.to_owned());
            None
        }
        hash_map::Entry::Occupied(first) => refused(format!(
            "{} is there already, at {}",
            json::json_string(name),
            first.get()
        )),
    };
    (name.clone(), taken)
}

/// The rules of the name of a pane, and those that keep an address clear.
fn check_entry_name(name: &str) -> Result<(), String> {
    // A name is required here, so it is not said to leave it out.
    if name.is_empty() {
        return Err("must not be empty".to_owned());
    }
    if name.trim().is_empty() {
        return Err("must not be blank".to_owned());
    }
    check_name(name)?;
    // It would look like the name without them, and be another one.
    if name.trim() != name {
        return Err("must not start or end with white space".to_owned());
    }
    if name.contains('/') {
        return Err("must not contain \"/\", which separates the folders of an address".to_owned());
    }
    if name.to_ascii_lowercase().starts_with("ssh:") {
        return Err(
            "must not start with \"ssh:\", which names a host of the ssh configuration".to_owned(),
        );
    }
    Ok(())
}

/// Reports the keys of `object` that would hold a password. What they hold is
/// never looked at, and the check for unknown keys passes them over.
fn report_passwords(reader: &mut Reader<'_>, at: &str, object: &Map<String, Value>) {
    for key in object.keys().filter(|key| is_password(key)) {
        reader.report(member(at, key), NO_PASSWORDS);
    }
}

fn is_password(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["password", "passphrase", "passwd"]
        .iter()
        .any(|word| key.contains(word))
        || key == "pass"
        || key == "pwd"
}

/// The session of an entry that is no folder. `None` only if something was
/// reported; and one that is returned may still have something wrong with it.
fn session(
    reader: &mut Reader<'_>,
    at: &str,
    name: &str,
    color: Option<Tint>,
    object: &Map<String, Value>,
) -> Option<Session> {
    if let Some(value) = object.get("ssh") {
        let at = member(at, "ssh");
        let object = reader.object(&at, value)?;
        report_passwords(reader, &at, object);
        return ssh(reader, &at, object).map(|ssh| Session::Ssh(Box::new(ssh)));
    }
    let mut options: Map<String, Value> = PANE_OPTIONS
        .iter()
        .filter_map(|&key| Some((key.to_owned(), object.get(key)?.clone())))
        .collect();
    match options.get("shell") {
        Some(Value::Object(shell)) => report_passwords(reader, &member(at, "shell"), shell),
        // A name that no profile has is kept, so it must be fit to be shown.
        Some(name @ Value::String(_)) => {
            let most = "wsl:".len() + MAX_PROFILE_NAME;
            if reader.text(&member(at, "shell"), name, most).is_none() {
                // Nor is its `cwd` judged by the rules of another shell.
                options.remove("shell");
                options.remove("cwd");
            }
        }
        _ => {}
    }
    let mut pane = reader.pane(at, &options);
    pane.name = Some(name.to_owned());
    pane.color = color;
    Some(Session::Local(Box::new(pane)))
}

fn ssh(reader: &mut Reader<'_>, at: &str, object: &Map<String, Value>) -> Option<Ssh> {
    reader.known_keys(at, object, &SSH_KEYS);
    let host = match object.get("host") {
        None => {
            reader.report(member(at, "host"), "missing");
            None
        }
        Some(Value::String(host)) if host.is_empty() => {
            reader.report(member(at, "host"), "must not be empty");
            None
        }
        Some(_) => field(reader, at, object, "host", MAX_HOST_CHARS, check_host_field),
    };
    let user = field(reader, at, object, "user", MAX_USER_CHARS, check_user);
    let port = object.get("port").and_then(|value| {
        let port = value
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|&n| n > 0);
        if port.is_none() {
            reader.report(member(at, "port"), BAD_PORT);
        }
        port
    });
    let identity = field(
        reader,
        at,
        object,
        "identity",
        MAX_PATH_CHARS,
        check_identity,
    );
    let jump = object.get("jump").and_then(|value| {
        let at = member(at, "jump");
        let text = reader.text(&at, value, MAX_JUMP_CHARS)?;
        match jumps(&text) {
            Ok(jumps) => Some(jumps),
            Err(why) => {
                reader.report(at, why);
                None
            }
        }
    });
    let x11 = match object.get("x11") {
        None | Some(Value::Bool(false)) => X11::Off,
        Some(Value::Bool(true)) => X11::Untrusted,
        Some(Value::String(word)) if word == "trusted" => X11::Trusted,
        Some(_) => {
            reader.report(member(at, "x11"), "expected true, false or \"trusted\"");
            X11::Off
        }
    };
    let command = field(
        reader,
        at,
        object,
        "command",
        MAX_COMMAND_CHARS,
        check_command,
    );
    Some(Ssh {
        host: host?,
        user,
        port,
        identity,
        jump: jump.unwrap_or_default(),
        x11,
        command,
    })
}

/// The string under `key`, if there is one that passes `check`.
fn field(
    reader: &mut Reader<'_>,
    at: &str,
    object: &Map<String, Value>,
    key: &str,
    most: usize,
    check: fn(&str) -> Result<(), String>,
) -> Option<String> {
    let value = object.get(key)?;
    let at = member(at, key);
    let text = reader.text(&at, value, most)?;
    match check(&text) {
        Ok(()) => Some(text),
        Err(why) => {
            reader.report(at, why);
            None
        }
    }
}

// The two sets of characters below are what protects `-J`: its users and hosts
// end up inside a proxy command, which on Unix goes through a shell. Do not widen
// them without looking at what a shell would make of the new character.

fn check_host(host: &str) -> Result<(), String> {
    check_word(
        host,
        MAX_HOST_CHARS,
        |c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'),
        "a host name is ASCII letters, digits, '.', '-', '_' and ':'",
    )?;
    if host.contains(':') && host.parse::<Ipv6Addr>().is_err() {
        return Err("has a \":\" and is no IPv6 address".to_owned());
    }
    Ok(())
}

/// [`check_host`] for `host`, beside which the port has its own key.
fn check_host_field(host: &str) -> Result<(), String> {
    check_host(host).map_err(|why| {
        if why.ends_with("IPv6 address") {
            format!("{why}; the port has a key of its own, \"port\"")
        } else {
            why
        }
    })
}

fn check_user(user: &str) -> Result<(), String> {
    check_word(
        user,
        MAX_USER_CHARS,
        |c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '@' | '\\' | '+'),
        "a user name is ASCII letters, digits, '.', '-', '_', '@', '\\' and '+'",
    )?;
    // At the end it would take what follows along.
    if user.ends_with('\\') {
        return Err("must not end with \"\\\"".to_owned());
    }
    Ok(())
}

/// The user of a host of `jump`, which goes through a shell.
fn check_jump_user(user: &str) -> Result<(), String> {
    check_user(user)?;
    if user.contains('\\') {
        return Err("must not contain \"\\\", which a shell would read on the way".to_owned());
    }
    Ok(())
}

/// A word that becomes an argument of `ssh`, or a part of one.
fn check_word(word: &str, most: usize, taken: fn(char) -> bool, rule: &str) -> Result<(), String> {
    if word.is_empty() {
        return Err("must not be empty".to_owned());
    }
    // `ssh` would take it for an option.
    if word.starts_with('-') {
        return Err("must not start with \"-\"".to_owned());
    }
    if word.chars().nth(most).is_some() {
        return Err(format!("longer than {most} characters"));
    }
    match word.chars().find(|&c| !taken(c)) {
        None => Ok(()),
        Some(c) if c.is_whitespace() => Err("must not contain white space".to_owned()),
        // What cannot be seen or told apart is named by its number.
        Some(c) if c.is_ascii_graphic() => Err(format!("contains '{c}'; {rule}")),
        Some(c) => Err(format!("contains U+{:04X}; {rule}", u32::from(c))),
    }
}

fn check_identity(identity: &str) -> Result<(), String> {
    if identity.contains('"') {
        return Err("must not contain a quote character".to_owned());
    }
    // `ssh` replaces `%h` and its like, and `${NAME}`, in the name of the file.
    for replaced in ["%", "${"] {
        if identity.contains(replaced) {
            return Err(format!(
                "must not contain \"{replaced}\", which ssh would replace"
            ));
        }
    }
    // Reading a file there would make `ssh` speak to that machine.
    if starts_like_a_share(identity) {
        return Err("a file on a network share or a device is not read".to_owned());
    }
    match identity.strip_prefix("~/") {
        Some("") => {}
        // What follows must stay in the home folder, and is no path of its own.
        Some(rest)
            if rest.starts_with(['/', '\\'])
                || matches!(rest.as_bytes(), [drive, b':', ..] if drive.is_ascii_alphabetic()) =>
        {
            return Err("after \"~/\" comes a path inside the home folder".to_owned());
        }
        Some(_) => return Ok(()),
        None if Path::new(identity).is_absolute() => return Ok(()),
        None => {}
    }
    Err("expected a full path, or one starting with \"~/\"".to_owned())
}

fn check_command(command: &str) -> Result<(), String> {
    // `ssh` may read what follows the host as its options.
    if command.starts_with('-') {
        Err("must not start with \"-\"".to_owned())
    } else {
        Ok(())
    }
}

/// `[user@]host[:port]`, one or more with commas between them. An error names
/// the host by its number, from 1.
fn jumps(text: &str) -> Result<Vec<Jump>, String> {
    if text.split(',').nth(MAX_JUMPS).is_some() {
        return Err(format!("names more than {MAX_JUMPS} hosts"));
    }
    text.split(',')
        .enumerate()
        .map(|(index, part)| jump(part).map_err(|why| format!("host {}{why}", index + 1)))
        .collect()
}

/// One of [`jumps`]; an error starts with what follows the number of the host.
fn jump(part: &str) -> Result<Jump, String> {
    let named = |why: String| format!(": {why}");
    // A user name may hold "@", a host name cannot.
    let (user, rest) = match part.rsplit_once('@') {
        Some((user, rest)) => (Some(user), rest),
        None => (None, part),
    };
    let (host, port) = if let Some(bracketed) = rest.strip_prefix('[') {
        let (host, after) = bracketed
            .split_once(']')
            .ok_or_else(|| ": \"[\" is not closed".to_owned())?;
        match after.strip_prefix(':') {
            Some(port) => (host, Some(port)),
            None if after.is_empty() => (host, None),
            None => return Err(": expected \":\" and a port after \"]\"".to_owned()),
        }
    } else {
        match rest.split_once(':') {
            // More than one colon is an address of IPv6, without a port.
            Some((host, port)) if !port.contains(':') => (host, Some(port)),
            _ => (rest, None),
        }
    };
    if let Some(user) = user {
        check_jump_user(user).map_err(|why| format!(", user: {why}"))?;
    }
    check_host(host).map_err(named)?;
    let port = port
        .map(|port| {
            port.parse::<u16>()
                .ok()
                .filter(|&n| n > 0 && port.bytes().all(|b| b.is_ascii_digit()))
                .ok_or_else(|| format!(", port: {BAD_PORT}"))
        })
        .transpose()?;
    Ok(Jump {
        user: user.map(str::to_owned),
        host: host.to_owned(),
        port,
    })
}
