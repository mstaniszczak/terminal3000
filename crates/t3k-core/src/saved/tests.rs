use std::path::{Path, PathBuf};

use super::*;
use crate::ShellCommand;
use crate::json::MAX_PROBLEMS;
use crate::settings::ShellRef;

/// A whole file with every kind of entry and every key.
const EXAMPLE: &str = r#"{
  "version": 1,
  "sessions": [
    { "folder": "Work", "color": "blue", "items": [
      // The shell is a profile of the settings or a built-in one.
      { "name": "project-a", "shell": "wsl:Ubuntu", "cwd": "/home/user/project-a", "run": "git status" },
      { "folder": "Servers", "items": [
        {
          "name": "web1",
          "color": "red",
          "ssh": {
            "host": "web1.example.com",
            "user": "deploy",
            "port": 2222,
            "identity": "~/.ssh/id_web",
            "jump": "bastion.example.com",
            "x11": false,
            "command": "cd /srv/app && exec $SHELL -l",
          },
        },
      ]},
    ]},
    { "name": "notes", "cwd": "D:\\work\\notes" },
  ],
}
"#;

fn load(text: &str) -> Loaded {
    parse(text, &Settings::default()).expect("read")
}

fn refusal(text: &str) -> String {
    parse(text, &Settings::default())
        .expect_err("refused")
        .to_string()
}

fn problems(text: &str) -> Vec<String> {
    load(text)
        .problems
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// A full path of a program, as this system writes one.
const PROGRAM: &str = if cfg!(windows) {
    r"C:\tools\sh.exe"
} else {
    "/usr/bin/sh"
};

/// A file with these entries.
fn file(entries: &str) -> String {
    format!("{{\"sessions\": [{entries}]}}")
}

/// A file with one ssh session whose `ssh` is this.
fn with_ssh(ssh: &str) -> String {
    file(&format!("{{\"name\": \"web1\", \"ssh\": {ssh}}}"))
}

/// A file with one ssh session to `web1` with these keys besides the host.
fn with_key(key: &str, value: impl Into<serde_json::Value>) -> String {
    let value = value.into();
    with_ssh(&format!("{{\"host\": \"web1\", \"{key}\": {value}}}"))
}

/// The one thing wrong with an ssh session, which it makes unusable.
fn ssh_problem(text: &str) -> String {
    let loaded = load(text);
    assert_eq!(loaded.problems.len(), 1, "{text}: {:?}", loaded.problems);
    assert!(
        matches!(loaded.tree.entries[0].kind, Kind::Unusable(_)),
        "{text}"
    );
    loaded.problems[0].to_string()
}

fn ssh_of(text: &str) -> Ssh {
    let loaded = load(text);
    assert_eq!(loaded.problems, [], "{text}");
    match &loaded.tree.entries[0].kind {
        Kind::Session(Session::Ssh(ssh)) => (**ssh).clone(),
        other => panic!("{other:?}"),
    }
}

fn local(name: &str, color: Option<Tint>, pane: PaneSpec) -> Entry {
    Entry {
        name: name.to_owned(),
        color,
        kind: Kind::Session(Session::Local(Box::new(PaneSpec {
            name: Some(name.to_owned()),
            color,
            ..pane
        }))),
    }
}

fn folder(name: &str, color: Option<Tint>, entries: Vec<Entry>) -> Entry {
    Entry {
        name: name.to_owned(),
        color,
        kind: Kind::Folder(entries),
    }
}

fn items(entry: &Entry) -> &[Entry] {
    match &entry.kind {
        Kind::Folder(items) => items,
        other => panic!("{other:?}"),
    }
}

fn unusable(entry: &Entry) -> &Unusable {
    match &entry.kind {
        Kind::Unusable(unusable) => unusable,
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_example_is_the_tree_it_says() {
    let web1 = Entry {
        name: "web1".to_owned(),
        color: Some(Tint::Red),
        kind: Kind::Session(Session::Ssh(Box::new(Ssh {
            host: "web1.example.com".to_owned(),
            user: Some("deploy".to_owned()),
            port: Some(2222),
            identity: Some("~/.ssh/id_web".to_owned()),
            jump: vec![Jump {
                user: None,
                host: "bastion.example.com".to_owned(),
                port: None,
            }],
            x11: X11::Off,
            command: Some("cd /srv/app && exec $SHELL -l".to_owned()),
        }))),
    };
    let project = local(
        "project-a",
        None,
        PaneSpec {
            shell: Some(ShellRef::Profile("wsl:Ubuntu".to_owned())),
            cwd: Some("/home/user/project-a".to_owned()),
            run: Some("git status".to_owned()),
            ..PaneSpec::default()
        },
    );
    let notes = local(
        "notes",
        None,
        PaneSpec {
            cwd: Some(r"D:\work\notes".to_owned()),
            ..PaneSpec::default()
        },
    );
    let servers = folder("Servers", None, vec![web1]);
    let work = folder("Work", Some(Tint::Blue), vec![project, servers]);
    assert_eq!(
        load(EXAMPLE),
        Loaded {
            tree: Tree {
                version: 1,
                entries: vec![work, notes],
            },
            problems: Vec::new(),
        }
    );
}

#[test]
fn a_byte_order_mark_and_other_line_ends_change_nothing() {
    let expected = load(EXAMPLE);
    assert_eq!(load(&format!("\u{feff}{EXAMPLE}")), expected);
    let windows = EXAMPLE.replace('\n', "\r\n");
    assert_eq!(load(&windows), expected);
    assert_eq!(load(&format!("\u{feff}{windows}")), expected);
}

#[test]
fn comments_and_a_trailing_comma_are_taken() {
    let text = "// head\n{ /* a */ \"sessions\": [ { \"name\": \"a\", }, /* b */ ], }\n// tail";
    let loaded = load(text);
    assert_eq!(loaded.problems, []);
    assert_eq!(loaded.tree.entries, [local("a", None, PaneSpec::default())]);
}

#[test]
fn a_file_may_leave_everything_out() {
    for text in ["{}", "{\"version\": 1}", "{\"sessions\": []}"] {
        assert_eq!(
            load(text),
            Loaded {
                tree: Tree::default(),
                problems: Vec::new(),
            },
            "{text}"
        );
    }
}

#[test]
fn what_costs_the_whole_file() {
    for (text, message) in [
        ("", "line 1, column 0: EOF while parsing a value"),
        ("// nothing", "line 1, column 10: EOF while parsing a value"),
        (
            "{}\n /* a",
            "line 2, column 2: a comment opened with /* is not closed",
        ),
        (
            "{\"sessions\": [\n  {\"name\": \"a\" \"cwd\": 1}]}",
            "line 2, column 16: expected `,` or `}`",
        ),
        ("[]", "file: expected an object: { .. }"),
        (
            "{\"version\": 2, \"sessions\": []}",
            "version: written for a newer version of the program (this one reads up to 1)",
        ),
        ("{\"sessions\": {}}", "sessions: expected a list: [ .. ]"),
        ("{\0", "file: this is UTF-16; save the file as UTF-8"),
    ] {
        assert_eq!(refusal(text), message, "{text:?}");
    }
    let too_large = " ".repeat(MAX_FILE_BYTES + 1);
    assert_eq!(refusal(&too_large), "file: larger than 1 MiB");
    let mut largest = "{}".to_owned();
    largest.push_str(&" ".repeat(MAX_FILE_BYTES - largest.len()));
    assert_eq!(load(&largest).problems, []);
}

#[test]
fn a_version_that_is_no_number_is_read_as_one() {
    let loaded = load("{\"version\": \"one\", \"sessions\": [{\"name\": \"a\"}]}");
    assert_eq!(
        loaded
            .problems
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["version: expected 1; reading the file as 1"]
    );
    assert_eq!(loaded.tree.entries.len(), 1);
}

#[test]
fn an_unknown_key_makes_its_entry_unusable() {
    let text = file(
        "{\"folder\": \"Work\", \"items\": [
           {\"name\": \"a\"},
           {\"name\": \"b\", \"shel\": \"cmd\", \"cwd\": \"D:\\\\work\"},
           {\"name\": \"c\"}]}",
    );
    let loaded = load(&text);
    let message = "sessions[0].items[1].shel: unknown key; expected one of: name, color, shell, \
                   cwd, run";
    assert_eq!(problems(&text), [message]);
    let entries = items(&loaded.tree.entries[0]);
    assert!(matches!(entries[0].kind, Kind::Session(_)));
    assert_eq!(entries[1].name, "b");
    assert_eq!(unusable(&entries[1]).problem.to_string(), message);
    assert!(unusable(&entries[1]).addressable);
    assert!(matches!(entries[2].kind, Kind::Session(_)));
}

#[test]
fn the_keys_each_kind_takes() {
    for (entry, message) in [
        (
            "{\"name\": \"a\", \"jump\": 1}",
            "sessions[0].jump: unknown key; expected one of: name, color, shell, cwd, run",
        ),
        (
            "{\"name\": \"a\", \"focus\": true}",
            "sessions[0].focus: unknown key; expected one of: name, color, shell, cwd, run",
        ),
        (
            "{\"name\": \"a\", \"ssh\": {\"host\": \"web1\"}, \"cwd\": \"D:\\\\\"}",
            "sessions[0].cwd: unknown key; expected one of: name, color, ssh",
        ),
        (
            "{\"name\": \"a\", \"ssh\": {\"host\": \"web1\", \"options\": \"-v\"}}",
            "sessions[0].ssh.options: unknown key; expected one of: host, user, port, identity, \
             jump, x11, command",
        ),
    ] {
        assert_eq!(problems(&file(entry)), [message]);
        assert!(matches!(
            load(&file(entry)).tree.entries[0].kind,
            Kind::Unusable(_)
        ));
    }
    assert_eq!(
        problems("{\"session\": []}"),
        ["session: unknown key; expected one of: version, sessions"]
    );
}

/// A folder runs nothing, so what is in it stays.
#[test]
fn a_folder_with_something_wrong_keeps_what_is_in_it() {
    let text = file(
        "{\"folder\": \"Work\", \"colour\": \"red\", \"color\": \"mauve\",
          \"items\": [{\"name\": \"a\"}]},
         {\"folder\": \"Empty\"},
         {\"folder\": \"Odd\", \"items\": 5}",
    );
    assert_eq!(
        problems(&text),
        [
            "sessions[0].colour: unknown key; expected one of: folder, color, items",
            "sessions[0].color: expected #rrggbb or one of: red, orange, yellow, green, teal, \
             blue, purple, pink, gray",
            "sessions[1].items: missing",
            "sessions[2].items: expected a list: [ .. ]",
        ]
    );
    let tree = load(&text).tree;
    assert_eq!(items(&tree.entries[0]).len(), 1);
    assert_eq!(tree.entries[0].color, None);
    assert_eq!(items(&tree.entries[1]), []);
    assert_eq!(items(&tree.entries[2]), []);
}

#[test]
fn the_values_of_a_local_session_follow_the_rules_of_a_pane() {
    for (keys, message) in [
        (
            "\"cwd\": \"/home/user\"",
            "sessions[0].cwd: a path starting with \"/\" needs a WSL shell; write a path such as \
             D:\\work",
        ),
        (
            "\"cwd\": \"work\"",
            "sessions[0].cwd: not a full path; write one such as D:\\work",
        ),
        (
            "\"cwd\": \"\"",
            "sessions[0].cwd: must not be empty; leave it out instead",
        ),
        (
            "\"run\": \"a\\nb\"",
            "sessions[0].run: contains a control or invisible character (U+000A); it must be one \
             line of visible text",
        ),
        (
            "\"shell\": 5",
            "sessions[0].shell: expected a profile name or an object with \"program\" and \"args\"",
        ),
        (
            "\"color\": \"mauve\"",
            "sessions[0].color: expected #rrggbb or one of: red, orange, yellow, green, teal, \
             blue, purple, pink, gray",
        ),
    ] {
        let text = file(&format!("{{\"name\": \"a\", {keys}}}"));
        assert_eq!(problems(&text), [message]);
        assert_eq!(
            unusable(&load(&text).tree.entries[0]).problem.to_string(),
            message
        );
    }
    assert_eq!(
        problems(&file("5")),
        ["sessions[0]: expected an object: { .. }"]
    );
}

/// Elsewhere such a path is also no full path, which is a problem of its own.
#[cfg(windows)]
#[test]
fn a_program_on_a_share_is_not_started() {
    let shell = serde_json::json!({"program": r"\\host\share\a.exe"});
    assert_eq!(
        problems(&file(&format!("{{\"name\": \"a\", \"shell\": {shell}}}"))),
        ["sessions[0].shell.program: a program on a network share is not started"]
    );
}

#[test]
fn a_shell_may_be_written_out() {
    let shell = serde_json::json!({"program": PROGRAM, "args": ["-l"]});
    let text = file(&format!("{{\"name\": \"a\", \"shell\": {shell}}}"));
    let command = ShellCommand {
        program: PathBuf::from(PROGRAM),
        args: vec!["-l".to_owned()],
    };
    let pane = PaneSpec {
        shell: Some(ShellRef::Command(command)),
        ..PaneSpec::default()
    };
    assert_eq!(load(&text).tree.entries, [local("a", None, pane)]);
}

/// Kept even when no profile has it, so it has to be fit to be shown.
#[test]
fn a_shell_name_that_cannot_be_one_is_refused() {
    let long = "a".repeat(69);
    let control = |code: &str| {
        format!(
            "contains a control or invisible character ({code}); it must be one line of visible \
             text"
        )
    };
    for (name, why) in [
        ("", "must not be empty; leave it out instead".to_owned()),
        ("no\u{1b}[31mde", control("U+001B")),
        ("no\u{202e}de", control("U+202E")),
        (long.as_str(), "longer than 68 characters".to_owned()),
    ] {
        let shell = serde_json::Value::from(name);
        // Its `cwd` is not judged as that of the default shell.
        let text = file(&format!(
            "{{\"name\": \"a\", \"shell\": {shell}, \"cwd\": \"/srv\"}}"
        ));
        assert_eq!(
            problems(&text),
            [format!("sessions[0].shell: {why}")],
            "{name:?}"
        );
        assert!(matches!(
            load(&text).tree.entries[0].kind,
            Kind::Unusable(_)
        ));
    }
    let longest = "a".repeat(68);
    let text = file(&format!("{{\"name\": \"a\", \"shell\": \"{longest}\"}}"));
    assert_eq!(problems(&text), [""; 0]);
}

/// The settings may change; the file is not wrong for it.
#[test]
fn a_profile_that_is_missing_is_kept_as_named() {
    let text = file("{\"name\": \"a\", \"shell\": \"node\", \"cwd\": \"/srv\"}");
    let pane = PaneSpec {
        shell: Some(ShellRef::Profile("node".to_owned())),
        cwd: Some("/srv".to_owned()),
        ..PaneSpec::default()
    };
    let loaded = load(&text);
    assert_eq!(loaded.problems, []);
    assert_eq!(loaded.tree.entries, [local("a", None, pane)]);
}

#[test]
fn a_password_is_never_a_key() {
    let said = "passwords are not stored; ssh asks for it in the pane, or use a key";
    for (text, at) in [
        (with_key("password", "x"), "sessions[0].ssh.password"),
        (with_key("Passphrase", "x"), "sessions[0].ssh.Passphrase"),
        (
            with_key("key_passphrase", "x"),
            "sessions[0].ssh.key_passphrase",
        ),
        (with_key("passwd", "x"), "sessions[0].ssh.passwd"),
        (with_key("pwd", "x"), "sessions[0].ssh.pwd"),
        (with_key("pass", "x"), "sessions[0].ssh.pass"),
        (
            file("{\"name\": \"a\", \"password\": \"x\"}"),
            "sessions[0].password",
        ),
        (
            file(&format!(
                "{{\"name\": \"a\", \"shell\": {}}}",
                serde_json::json!({"program": PROGRAM, "password": "x"})
            )),
            "sessions[0].shell.password",
        ),
    ] {
        assert_eq!(problems(&text), [format!("{at}: {said}")], "{text}");
        assert!(matches!(
            load(&text).tree.entries[0].kind,
            Kind::Unusable(_)
        ));
    }
    assert_eq!(
        problems("{\"password\": \"x\"}"),
        [format!("password: {said}")]
    );
    assert_eq!(
        problems(&file(
            "{\"folder\": \"F\", \"items\": [], \"password\": \"x\"}"
        )),
        [format!("sessions[0].password: {said}")]
    );
}

#[test]
fn a_name_is_required_and_keeps_an_address_clear() {
    let long = "a".repeat(61);
    let slash = "must not contain \"/\", which separates the folders of an address";
    let reserved = "must not start with \"ssh:\", which names a host of the ssh configuration";
    for (name, why, shown) in [
        ("5", "expected a string", ""),
        ("\"\"", "must not be empty", ""),
        ("\"  \"", "must not be blank", "  "),
        ("\"a/b\"", slash, "a/b"),
        ("\"ssh:web1\"", reserved, "ssh:web1"),
        ("\"SSH:web1\"", reserved, "SSH:web1"),
        ("\" a\"", "must not start or end with white space", " a"),
        ("\"a \"", "must not start or end with white space", "a "),
        (
            "\"a\\u00a0\"",
            "must not start or end with white space",
            "a\u{a0}",
        ),
        (
            "\"a\\u0007\"",
            "contains a control or invisible character (U+0007); it must be one line of visible \
             text",
            "a?",
        ),
    ] {
        for (key, rest) in [("name", ""), ("folder", ", \"items\": []")] {
            let text = file(&format!("{{\"{key}\": {name}{rest}}}"));
            assert_eq!(problems(&text), [format!("sessions[0].{key}: {why}")]);
            let tree = load(&text).tree;
            assert_eq!(tree.entries[0].name, shown, "{text}");
            assert!(!unusable(&tree.entries[0]).addressable, "{text}");
        }
    }
    assert_eq!(
        problems(&file(&format!("{{\"name\": \"{long}\"}}"))),
        ["sessions[0].name: longer than 60 characters"]
    );
    assert_eq!(problems(&file("{}")), ["sessions[0].name: missing"]);
    assert_eq!(
        problems(&file("{\"items\": []}")),
        ["sessions[0].folder: missing"]
    );
}

#[test]
fn an_emoji_stays_whole_in_a_name() {
    let name = "\u{1F469}\u{200D}\u{1F4BB} work";
    let loaded = load(&file(&format!("{{\"name\": \"{name}\"}}")));
    assert_eq!(
        loaded.tree.entries,
        [local(name, None, PaneSpec::default())]
    );
}

#[test]
fn a_name_is_once_in_its_folder() {
    let text = file(
        "{\"name\": \"x\"},
         {\"name\": \"web1\"},
         {\"name\": \"Web1\"},
         {\"folder\": \"WEB1\", \"items\": [{\"name\": \"inner\"}]},
         {\"folder\": \"Other\", \"items\": [{\"name\": \"web1\"}]},
         {\"name\": \"Łódź\"},
         {\"name\": \"łÓDŹ\"}",
    );
    assert_eq!(
        problems(&text),
        [
            "sessions[2].name: \"Web1\" is there already, at sessions[1]",
            "sessions[3].folder: \"WEB1\" is there already, at sessions[1]",
            "sessions[6].name: \"łÓDŹ\" is there already, at sessions[5]",
        ]
    );
    let tree = load(&text).tree;
    assert!(!unusable(&tree.entries[2]).addressable);
    // With what is in it: it has no address of its own.
    assert!(!unusable(&tree.entries[3]).addressable);
    assert_eq!(items(&tree.entries[4]).len(), 1);
}

#[test]
fn a_key_written_twice_makes_its_entry_unusable() {
    let text = file(
        "{\"folder\": \"F\", \"items\": [
           {\"name\": \"a\", \"cwd\": \"D:\\\\one\", \"cwd\": \"D:\\\\two\"},
           {\"name\": \"b\", \"ssh\": {\"host\": \"one\", \"host\": \"two\"}},
           {\"name\": \"c\"}]}",
    );
    assert_eq!(
        problems(&text),
        [
            "sessions[0].items[0].cwd: written twice in one object",
            "sessions[0].items[1].ssh.host: written twice in one object",
        ]
    );
    let tree = load(&text).tree;
    let entries = items(&tree.entries[0]);
    assert!(matches!(entries[0].kind, Kind::Unusable(_)));
    assert!(matches!(entries[1].kind, Kind::Unusable(_)));
    assert!(matches!(entries[2].kind, Kind::Session(_)));
    assert_eq!(
        problems("{\"sessions\": [], \"sessions\": []}"),
        ["sessions: written twice in one object"]
    );
    let folder = file("{\"folder\": \"F\", \"items\": [], \"items\": [{\"name\": \"a\"}]}");
    assert_eq!(
        problems(&folder),
        ["sessions[0].items: written twice in one object"]
    );
    assert_eq!(items(&load(&folder).tree.entries[0]).len(), 1);
}

#[test]
fn too_many_keys_written_twice_cost_the_file() {
    let entry = "{\"name\": \"a\", \"name\": \"a\"}";
    let text = file(&vec![entry; MAX_PROBLEMS + 1].join(","));
    assert_eq!(
        refusal(&text),
        "sessions[0].name: written twice in one object, as are more than 100 other keys"
    );
}

#[test]
fn only_so_many_problems_are_listed() {
    let entries: Vec<String> = (0..MAX_PROBLEMS + 5)
        .map(|n| format!("{{\"name\": \"s{n}\", \"x\": 1}}"))
        .collect();
    let loaded = load(&file(&entries.join(",")));
    assert_eq!(loaded.problems.len(), MAX_PROBLEMS + 1);
    assert_eq!(
        loaded.problems[MAX_PROBLEMS].to_string(),
        "file: 5 more problems not listed"
    );
    // Each entry still knows what is wrong with it.
    let last = unusable(loaded.tree.entries.last().expect("entries"));
    assert_eq!(last.problem.at, "sessions[104].x");
}

#[test]
fn entries_past_the_limit_are_left_out() {
    let named = |n: usize| format!("{{\"name\": \"s{n}\"}}");
    let all: Vec<String> = (0..MAX_ENTRIES).map(named).collect();
    let loaded = load(&file(&all.join(",")));
    assert_eq!(loaded.problems, []);
    assert_eq!(loaded.tree.entries.len(), MAX_ENTRIES);

    // A folder counts as one, and so does what it holds.
    let inside: Vec<String> = (0..MAX_ENTRIES).map(named).collect();
    let text = file(&format!(
        "{{\"folder\": \"F\", \"items\": [{}]}}, {{\"name\": \"after\"}}",
        inside.join(",")
    ));
    assert_eq!(
        problems(&text),
        [
            "sessions[0].items[1999]: more than 2000 entries; this one and those after it are \
             left out"
        ]
    );
    let tree = load(&text).tree;
    assert_eq!(tree.entries.len(), 1);
    assert_eq!(items(&tree.entries[0]).len(), MAX_ENTRIES - 1);
}

/// `folders` inside one another around one session.
fn nested(folders: usize) -> String {
    let mut entry = "{\"name\": \"deep\"}".to_owned();
    for n in (0..folders).rev() {
        entry = format!("{{\"folder\": \"f{n}\", \"items\": [{entry}]}}");
    }
    file(&entry)
}

#[test]
fn folders_nest_so_deep() {
    let path: Vec<String> = (0..MAX_DEPTH).map(|n| format!("f{n}")).collect();
    let path = path.join("/");
    let loaded = load(&nested(MAX_DEPTH));
    assert_eq!(loaded.problems, []);
    let deepest = format!("{path}/deep");
    assert_eq!(loaded.tree.find(&deepest).expect("found").path, deepest);

    let loaded = load(&nested(MAX_DEPTH + 1));
    let at = format!("sessions[0]{}", ".items[0]".repeat(MAX_DEPTH));
    let message = format!("{at}: folders nested more than 16 deep");
    assert_eq!(
        loaded
            .problems
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        std::slice::from_ref(&message)
    );
    let too_deep = format!("{path}/f16/deep");
    assert_eq!(
        loaded
            .tree
            .find(&too_deep)
            .expect_err("refused")
            .to_string(),
        format!("'{path}/f16' cannot be opened: {message}")
    );
}

/// Folders, two of them with a session of one name, and one of each on top.
fn addresses() -> Tree {
    let loaded = load(&file(
        "{\"folder\": \"Work\", \"items\": [
           {\"folder\": \"Servers\", \"items\": [
             {\"name\": \"web1\", \"color\": \"red\", \"ssh\": {\"host\": \"web1.example.com\"}}]},
           {\"name\": \"notes\"},
           {\"name\": \"broken\", \"cwd\": 5}]},
         {\"folder\": \"Test\", \"items\": [
           {\"name\": \"web1\"},
           {\"name\": \"Lab\"},
           {\"name\": \"notes\"},
           {\"name\": \"a/b\"}]},
         {\"name\": \"notes\"},
         {\"folder\": \"lab\", \"items\": []}",
    ));
    loaded.tree
}

#[test]
fn a_session_is_found_by_its_path_or_by_a_name_of_its_own() {
    let tree = addresses();
    for (address, path) in [
        ("Work/Servers/web1", "Work/Servers/web1"),
        ("work/SERVERS/Web1", "Work/Servers/web1"),
        ("Test/web1", "Test/web1"),
        // A path goes before a name.
        ("notes", "notes"),
        ("Work/notes", "Work/notes"),
        // A folder is no session, so the name alone is looked for.
        ("lab", "Test/Lab"),
    ] {
        assert_eq!(tree.find(address).expect(address).path, path, "{address}");
    }
    let found = tree.find("Work/Servers/web1").expect("found");
    assert_eq!(found.color, Some(Tint::Red));
    assert!(matches!(found.session, Session::Ssh(ssh) if ssh.host == "web1.example.com"));
    let listed: Vec<String> = tree.sessions().into_iter().map(|l| l.path).collect();
    assert_eq!(
        listed,
        [
            "Work/Servers/web1",
            "Work/notes",
            "Work/broken",
            "Test/web1",
            "Test/Lab",
            "Test/notes",
            "notes",
        ]
    );
}

#[test]
fn an_address_that_gives_no_session_says_why() {
    let tree = addresses();
    let said = |address: &str| tree.find(address).expect_err(address).to_string();
    assert_eq!(
        said("web1"),
        "'web1' is the name of 2 sessions: Work/Servers/web1, Test/web1"
    );
    for address in [
        "web9",
        "Work",
        "Work/Servers",
        "Work/web1",
        "Test/a/b",
        "a/b",
        "Work/notes/more",
        "/notes",
        "notes/",
        "ssh:web1",
        "",
    ] {
        assert_eq!(
            said(address),
            format!("there is no saved session '{address}'")
        );
    }
    assert_eq!(said("a\nb"), "there is no saved session 'a?b'");
    let broken = "'Work/broken' cannot be opened: sessions[0].items[2].cwd: expected a string";
    assert_eq!(said("broken"), broken);
    assert_eq!(said("work/broken"), broken);
}

#[test]
fn only_so_many_sessions_of_one_name_are_named() {
    let folders: Vec<String> = (0..10)
        .map(|n| format!("{{\"folder\": \"f{n}\", \"items\": [{{\"name\": \"a\"}}]}}"))
        .collect();
    let tree = load(&file(&folders.join(","))).tree;
    assert_eq!(
        tree.find("a").expect_err("ambiguous").to_string(),
        "'a' is the name of 10 sessions: f0/a, f1/a, f2/a, f3/a, f4/a, f5/a, f6/a, f7/a and 2 \
         more"
    );
}

#[test]
fn an_ssh_session_needs_only_a_host() {
    let bare = Ssh {
        host: "web1".to_owned(),
        user: None,
        port: None,
        identity: None,
        jump: Vec::new(),
        x11: X11::Off,
        command: None,
    };
    assert_eq!(ssh_of(&with_ssh("{\"host\": \"web1\"}")), bare);
    for host in ["web1.example.com", "192.0.2.1", "2001:db8::1", "a_b-c"] {
        let text = with_ssh(&format!("{{\"host\": \"{host}\"}}"));
        assert_eq!(ssh_of(&text).host, host);
    }
    for user in ["deploy", "user@example.com", r"domain\user", "a+b_c.d-e"] {
        assert_eq!(ssh_of(&with_key("user", user)).user.as_deref(), Some(user));
    }
    assert_eq!(ssh_of(&with_key("port", 1)).port, Some(1));
    assert_eq!(ssh_of(&with_key("port", 65535)).port, Some(65535));
    assert_eq!(ssh_of(&with_key("x11", false)).x11, X11::Off);
    assert_eq!(ssh_of(&with_key("x11", true)).x11, X11::Untrusted);
    assert_eq!(ssh_of(&with_key("x11", "trusted")).x11, X11::Trusted);
    let full = if cfg!(windows) {
        r"C:\keys\id web"
    } else {
        "/keys/id web"
    };
    for identity in [full, "~/.ssh/id_web"] {
        assert_eq!(
            ssh_of(&with_key("identity", identity)).identity.as_deref(),
            Some(identity)
        );
    }
}

#[test]
fn what_a_host_and_a_user_must_not_be() {
    let host = |value: &str| {
        ssh_problem(&with_ssh(&format!(
            "{{\"host\": {}}}",
            serde_json::Value::from(value)
        )))
    };
    let at = "sessions[0].ssh.host";
    let rule = "a host name is ASCII letters, digits, '.', '-', '_' and ':'";
    let colon = "has a \":\" and is no IPv6 address; the port has a key of its own, \"port\"";
    let control = |code: &str| {
        format!(
            "contains a control or invisible character ({code}); it must be one line of visible \
             text"
        )
    };
    for (value, why) in [
        ("", "must not be empty".to_owned()),
        ("-oProxyCommand=x", "must not start with \"-\"".to_owned()),
        ("web 1", "must not contain white space".to_owned()),
        (" web1", "must not contain white space".to_owned()),
        ("web\u{a0}1", "must not contain white space".to_owned()),
        ("web\t1", control("U+0009")),
        ("web1\n", control("U+000A")),
        ("web1\0", control("U+0000")),
        ("web\u{202e}1", control("U+202E")),
        ("user@web1", format!("contains '@'; {rule}")),
        ("[::1]", format!("contains '['; {rule}")),
        ("web1;x", format!("contains ';'; {rule}")),
        ("wéb1", format!("contains U+00E9; {rule}")),
        ("web%1", format!("contains '%'; {rule}")),
        ("web$1", format!("contains '$'; {rule}")),
        ("web=1", format!("contains '='; {rule}")),
        ("fe80::1%eth0", format!("contains '%'; {rule}")),
        ("web1:22", colon.to_owned()),
        ("a:b:c", colon.to_owned()),
        (":", colon.to_owned()),
    ] {
        assert_eq!(host(value), format!("{at}: {why}"), "{value:?}");
    }
    assert_eq!(
        host(&"a".repeat(256)),
        format!("{at}: longer than 255 characters")
    );
    assert_eq!(
        ssh_of(&with_ssh(&format!("{{\"host\": \"{}\"}}", "a".repeat(255))))
            .host
            .len(),
        255
    );
    assert_eq!(ssh_problem(&with_ssh("{}")), format!("{at}: missing"));
    assert_eq!(
        ssh_problem(&with_ssh("{\"host\": 5}")),
        format!("{at}: expected a string")
    );
    assert_eq!(
        ssh_problem(&with_ssh("\"web1\"")),
        "sessions[0].ssh: expected an object: { .. }"
    );

    let user = |value: &str| ssh_problem(&with_key("user", value));
    let at = "sessions[0].ssh.user";
    let rule = "a user name is ASCII letters, digits, '.', '-', '_', '@', '\\' and '+'";
    for (value, why) in [
        ("", "must not be empty; leave it out instead".to_owned()),
        ("-l", "must not start with \"-\"".to_owned()),
        ("de ploy", "must not contain white space".to_owned()),
        ("de\rploy", control("U+000D")),
        ("a:b", format!("contains ':'; {rule}")),
        ("a\"b", format!("contains '\"'; {rule}")),
        ("a%b", format!("contains '%'; {rule}")),
        ("a$b", format!("contains '$'; {rule}")),
        ("a=b", format!("contains '='; {rule}")),
        ("a;b", format!("contains ';'; {rule}")),
        ("zoë", format!("contains U+00EB; {rule}")),
        ("a\\", "must not end with \"\\\"".to_owned()),
        (r"domain\a\", "must not end with \"\\\"".to_owned()),
    ] {
        assert_eq!(user(value), format!("{at}: {why}"), "{value:?}");
    }
    assert_eq!(
        user(&"a".repeat(65)),
        format!("{at}: longer than 64 characters")
    );
}

#[test]
fn what_the_other_ssh_values_must_be() {
    let port = "sessions[0].ssh.port: expected a whole number from 1 to 65535";
    for value in [
        serde_json::json!(0),
        serde_json::json!(65536),
        serde_json::json!(-22),
        serde_json::json!(22.5),
        serde_json::json!("22"),
    ] {
        assert_eq!(ssh_problem(&with_key("port", value)), port);
    }
    let x11 = "sessions[0].ssh.x11: expected true, false or \"trusted\"";
    for value in [serde_json::json!("yes"), serde_json::json!(1)] {
        assert_eq!(ssh_problem(&with_key("x11", value)), x11);
    }

    let identity = |value: &str| ssh_problem(&with_key("identity", value));
    let at = "sessions[0].ssh.identity";
    let full = "expected a full path, or one starting with \"~/\"";
    let share = "a file on a network share or a device is not read";
    let inside = "after \"~/\" comes a path inside the home folder";
    for (value, why) in [
        ("", "must not be empty; leave it out instead"),
        ("id_web", full),
        (".ssh/id_web", full),
        ("-oProxyCommand=x", full),
        ("~", full),
        ("~/", full),
        ("~other/id", full),
        (r"~\id", full),
        (r"\\host\share\key", share),
        ("//host/share/key", share),
        (r"\/host/share/key", share),
        (r"\\?\UNC\host\share\key", share),
        (r"\\?\C:\key", share),
        (r"\\.\pipe\key", share),
        (r"~/\\host\share\k", inside),
        ("~///host/share/k", inside),
        (r"~/\k", inside),
        ("~//k", inside),
        ("~/C:/k", inside),
        ("~/c:k", inside),
        (
            "~/${HOME}/k",
            "must not contain \"${\", which ssh would replace",
        ),
        ("~/id\"x", "must not contain a quote character"),
        ("~/%h", "must not contain \"%\", which ssh would replace"),
        (
            "~/id\n",
            "contains a control or invisible character (U+000A); it must be one line of visible \
             text",
        ),
    ] {
        assert_eq!(identity(value), format!("{at}: {why}"), "{value:?}");
    }
    assert_eq!(
        identity(&format!("~/{}", "a".repeat(1023))),
        format!("{at}: longer than 1024 characters")
    );

    let command = |value: &str| ssh_problem(&with_key("command", value));
    let at = "sessions[0].ssh.command";
    for (value, why) in [
        ("", "must not be empty; leave it out instead"),
        ("-v", "must not start with \"-\""),
        (
            "a\nb",
            "contains a control or invisible character (U+000A); it must be one line of visible \
             text",
        ),
    ] {
        assert_eq!(command(value), format!("{at}: {why}"), "{value:?}");
    }
    assert_eq!(
        command(&"a".repeat(MAX_COMMAND_CHARS + 1)),
        format!("{at}: longer than 4096 characters")
    );
    let longest = "a".repeat(MAX_COMMAND_CHARS);
    assert_eq!(
        ssh_of(&with_key("command", longest.as_str())).command,
        Some(longest)
    );
}

#[test]
fn a_jump_is_a_list_of_hosts() {
    let jump = |value: &str| ssh_of(&with_key("jump", value)).jump;
    let to = |user: Option<&str>, host: &str, port| Jump {
        user: user.map(str::to_owned),
        host: host.to_owned(),
        port,
    };
    assert_eq!(
        jump("bastion,deploy@gate.example.com:2222,a@b@c"),
        [
            to(None, "bastion", None),
            to(Some("deploy"), "gate.example.com", Some(2222)),
            to(Some("a@b"), "c", None),
        ]
    );
    assert_eq!(
        jump("2001:db8::1,[2001:db8::2],deploy@[::1]:22"),
        [
            to(None, "2001:db8::1", None),
            to(None, "2001:db8::2", None),
            to(Some("deploy"), "::1", Some(22)),
        ]
    );
    assert_eq!(jump(&["a"; MAX_JUMPS].join(",")).len(), MAX_JUMPS);
    let longest = format!("{}@{}", "u".repeat(64), "h".repeat(255));
    assert_eq!(jump(&longest).len(), 1);

    let refused = |value: &str| ssh_problem(&with_key("jump", value));
    let at = "sessions[0].ssh.jump";
    let many = ["a"; MAX_JUMPS + 1].join(",");
    let port = "expected a whole number from 1 to 65535";
    for (value, why) in [
        (many.as_str(), "names more than 8 hosts".to_owned()),
        ("-J", "host 1: must not start with \"-\"".to_owned()),
        ("a,-b", "host 2: must not start with \"-\"".to_owned()),
        ("user@-b", "host 1: must not start with \"-\"".to_owned()),
        ("-u@b", "host 1, user: must not start with \"-\"".to_owned()),
        ("a,", "host 2: must not be empty".to_owned()),
        ("@b", "host 1, user: must not be empty".to_owned()),
        ("a, b", "host 2: must not contain white space".to_owned()),
        ("a:0", format!("host 1, port: {port}")),
        ("a:+22", format!("host 1, port: {port}")),
        ("a:65536", format!("host 1, port: {port}")),
        ("a:", format!("host 1, port: {port}")),
        ("[::1", "host 1: \"[\" is not closed".to_owned()),
        (
            "[::1]22",
            "host 1: expected \":\" and a port after \"]\"".to_owned(),
        ),
    ] {
        assert_eq!(refused(value), format!("{at}: {why}"), "{value:?}");
    }
    let host = "a host name is ASCII letters, digits, '.', '-', '_' and ':'";
    let user = "a user name is ASCII letters, digits, '.', '-', '_', '@', '\\' and '+'";
    for c in ['%', '$', '=', ';'] {
        for (value, why) in [
            (
                format!("ok,u{c}@h"),
                format!("host 2, user: contains '{c}'; {user}"),
            ),
            (
                format!("ok,h{c}"),
                format!("host 2: contains '{c}'; {host}"),
            ),
            (format!("ok,h:2{c}"), format!("host 2, port: {port}")),
        ] {
            assert_eq!(refused(&value), format!("{at}: {why}"), "{value:?}");
        }
    }
    let backslash = "must not contain \"\\\", which a shell would read on the way";
    for (value, why) in [
        (
            r"domain\me@h".to_owned(),
            format!("host 1, user: {backslash}"),
        ),
        (
            r"me\@h".to_owned(),
            "host 1, user: must not end with \"\\\"".to_owned(),
        ),
        (
            "a:b:c".to_owned(),
            "host 1: has a \":\" and is no IPv6 address".to_owned(),
        ),
        (
            "[web1:22]".to_owned(),
            "host 1: has a \":\" and is no IPv6 address".to_owned(),
        ),
        (
            "h".repeat(256),
            "host 1: longer than 255 characters".to_owned(),
        ),
        (
            format!("{}@h", "u".repeat(65)),
            "host 1, user: longer than 64 characters".to_owned(),
        ),
    ] {
        assert_eq!(refused(&value), format!("{at}: {why}"), "{value:?}");
    }
    assert_eq!(
        refused(""),
        format!("{at}: must not be empty; leave it out instead")
    );
}

#[test]
fn only_a_file_is_read() {
    assert_eq!(check_kind(false, true), Ok(()));
    assert_eq!(check_kind(true, false), Err("is a directory, not a file"));
    assert_eq!(check_kind(false, false), Err("is not a file"));
}

/// The rules of the reader, with a file on disk.
#[test]
fn reading_a_file() {
    let folder = std::env::temp_dir().join(format!("t3k-saved-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("scratch folder");
    let path = folder.join(FILE_NAME);
    let settings = Settings::default();
    let read_as = |content: &[u8]| {
        std::fs::write(&path, content).expect("written");
        read(&path, &settings)
    };

    assert_eq!(read(&path, &settings), Ok(Contents::Missing));
    assert_eq!(
        read_as(EXAMPLE.as_bytes()),
        Ok(Contents::Loaded(load(EXAMPLE)))
    );
    for blank in ["", "// nothing yet\r\n", "\u{feff}/* */"] {
        assert!(
            matches!(read_as(blank.as_bytes()), Ok(Contents::Blank(_))),
            "{blank:?}"
        );
    }
    // As the settings file: blank space alone is reported.
    assert!(read_as(b"  \n").is_err());
    let said = |result: Result<Contents, Problem>| result.expect_err("refused").to_string();
    assert_eq!(
        said(read_as(b"{\"a\": \"\xff\"}")),
        "line 1, column 8: not valid UTF-8; save the file as UTF-8"
    );
    assert_eq!(
        said(read_as(&vec![b' '; 2 * MAX_FILE_BYTES])),
        "file: larger than 1 MiB"
    );
    assert_eq!(
        said(read(&folder, &settings)),
        "file: is a directory, not a file"
    );
    // The rest of the text is that of the system.
    let unreadable = if cfg!(windows) {
        folder.join("a|b")
    } else {
        path.join("below-a-file")
    };
    let text = said(read(&unreadable, &settings));
    assert!(text.starts_with("file: cannot be read: "), "{text}");
    // Windows does not tell what kind of thing a device is: it cannot be read.
    let (device, why) = if cfg!(windows) {
        ("NUL", "file: cannot be read: ")
    } else {
        ("/dev/null", "file: is not a file")
    };
    let text = said(read(Path::new(device), &settings));
    assert!(text.starts_with(why), "{text}");

    std::fs::remove_dir_all(&folder).expect("removed");
}
