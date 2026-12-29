//! `hooks install` and `hooks uninstall` of the built program, on files of its
//! own: every run names one with `--file`, so no settings of Claude Code are
//! read or written. The variables that would lead to them point into the build
//! folder all the same.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

const EXE: &str = env!("CARGO_BIN_EXE_t3k");

/// A folder of its own under the build output, removed with the value.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("hooks-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).expect("a folder for the test");
        Self(folder)
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&self.0)
            .expect("the folder")
            .map(|entry| {
                let name = entry.expect("an entry").file_name();
                name.to_string_lossy().into_owned()
            })
            .collect();
        names.sort();
        names
    }

    /// `hooks ARGUMENTS`, which name the file to work on: without `--file` the
    /// program would go to the settings of Claude Code.
    #[track_caller]
    fn run(&self, arguments: &[&OsStr]) -> Run {
        assert!(
            arguments.iter().any(|argument| *argument == "--file"),
            "a run without --file: {arguments:?}"
        );
        self.start(arguments)
    }

    /// The one exception to `--file`: a command line that the parser refuses,
    /// which ends before any file is looked for. Returns the message.
    #[track_caller]
    fn refused_by_the_parser(&self, arguments: &[&str]) -> String {
        let arguments: Vec<&OsStr> = arguments.iter().map(OsStr::new).collect();
        self.start(&arguments).failed(2)
    }

    /// Only for [`Scratch::run`] and [`Scratch::refused_by_the_parser`].
    fn start(&self, arguments: &[&OsStr]) -> Run {
        let output = Command::new(EXE)
            .arg("hooks")
            .args(arguments)
            .current_dir(&self.0)
            .env("USERPROFILE", &self.0)
            .env_remove("CLAUDE_CONFIG_DIR")
            .stdin(Stdio::null())
            .output()
            .expect("the program runs");
        Run::of(output)
    }

    /// `hooks ACTION --file PATH [--apply]`.
    fn hooks(&self, action: &str, file: &Path, apply: bool) -> Run {
        let mut arguments: Vec<&OsStr> = vec![action.as_ref(), "--file".as_ref(), file.as_ref()];
        if apply {
            arguments.push("--apply".as_ref());
        }
        self.run(&arguments)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Run {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Run {
    fn of(output: Output) -> Self {
        let text = |bytes| String::from_utf8(bytes).expect("UTF-8");
        Self {
            code: output.status.code(),
            out: text(output.stdout),
            err: text(output.stderr),
        }
    }

    #[track_caller]
    fn done(self) -> String {
        assert_eq!(self.code, Some(0), "{}{}", self.out, self.err);
        assert_eq!(self.err, "");
        self.out
    }

    /// Standard error of a run that ends with `code` and prints nothing else.
    #[track_caller]
    fn failed(self, code: i32) -> String {
        assert_eq!(self.code, Some(code), "{}{}", self.out, self.err);
        assert_eq!(self.out, "");
        self.err
    }

    /// The path of the backup that was reported.
    #[track_caller]
    fn backup(out: &str) -> &str {
        out.lines()
            .find_map(|line| line.strip_prefix("Backup of the file as it was: "))
            .unwrap_or_else(|| panic!("no backup in: {out}"))
    }
}

const BEFORE: &str = "\u{feff}{\r\n\t\"model\": \"zażółć \\u00e9\"\r\n}\r\n";

fn state(file: &Path) -> (Vec<u8>, SystemTime) {
    let bytes = fs::read(file).expect("the file");
    let changed = fs::metadata(file)
        .and_then(|found| found.modified())
        .expect("its time");
    (bytes, changed)
}

/// The command as it stands in a settings file.
fn command_in_json(command: &str) -> String {
    format!("\"command\": \"{}\"", command.replace('\\', r"\\"))
}

#[test]
fn a_preview_shows_the_change_and_writes_nothing() {
    let scratch = Scratch::new("preview");
    let file = scratch.0.join("settings.json");
    fs::write(&file, BEFORE).expect("a file");
    let was = state(&file);
    let out = scratch.hooks("install", &file, false).done();
    let header = format!("Changes to {}:\n@@ -1,3 +1,", file.display());
    assert!(out.starts_with(&header), "{out}");
    assert!(out.contains("\n-\t\"model\": \"zażółć \\u00e9\"\n+\t\"model\": \"zażółć \\u00e9\",\n+\t\"hooks\": {\n"), "{out}");
    assert!(
        out.contains(&format!("+\t\t\t\t\t\t{}", command_in_json(EXE))),
        "{out}"
    );
    assert!(
        out.ends_with(
            "Nothing was written. Run the command again with --apply to make these changes.\n"
        ),
        "{out}"
    );
    assert_eq!(state(&file), was);
    assert_eq!(scratch.names(), ["settings.json"]);
}

#[test]
fn install_and_uninstall_write_the_file_and_keep_backups() {
    let scratch = Scratch::new("apply");
    let file = scratch.0.join("settings.json");
    fs::write(&file, BEFORE).expect("a file");

    let out = scratch.hooks("install", &file, true).done();
    assert!(out.starts_with("Changes to "), "{out}");
    assert!(out.ends_with("\nDone.\n"), "{out}");
    let first = PathBuf::from(Run::backup(&out));
    let name = first.file_name().expect("a name").to_string_lossy();
    assert!(
        name.starts_with("settings.json.t3k-") && name.ends_with("Z.bak"),
        "{name}"
    );
    assert_eq!(fs::read(&first).expect("the backup"), BEFORE.as_bytes());
    let installed = fs::read_to_string(&file).expect("written");
    assert!(
        installed.starts_with("\u{feff}{\r\n\t\"model\""),
        "{installed}"
    );
    assert_eq!(
        installed.matches(&command_in_json(EXE)).count(),
        9,
        "{installed}"
    );
    assert_eq!(
        installed.matches('\n').count(),
        installed.matches("\r\n").count()
    );
    assert_eq!(scratch.names().len(), 2);

    // Again: nothing to do, and nothing is touched.
    let was = state(&file);
    let out = scratch.hooks("install", &file, true).done();
    assert_eq!(
        out,
        format!(
            "Nothing to change in {}: the hooks are there already.\n",
            file.display()
        )
    );
    assert_eq!(state(&file), was);
    assert_eq!(scratch.names().len(), 2);

    let out = scratch.hooks("uninstall", &file, true).done();
    let second = PathBuf::from(Run::backup(&out));
    assert_ne!(first, second);
    assert_eq!(fs::read_to_string(&second).expect("the backup"), installed);
    assert_eq!(fs::read_to_string(&file).expect("written"), BEFORE);
    assert_eq!(scratch.names().len(), 3);

    let out = scratch.hooks("uninstall", &file, true).done();
    assert_eq!(
        out,
        format!(
            "Nothing to change in {}: it holds no hooks of this program.\n",
            file.display()
        )
    );
    assert_eq!(scratch.names().len(), 3);
}

#[test]
fn uninstall_of_this_program_leaves_the_hooks_of_another_copy() {
    let scratch = Scratch::new("this");
    let file = scratch.0.join("settings.json");
    let uninstall = |apply: bool| {
        let mut arguments: Vec<&OsStr> = vec![
            "uninstall".as_ref(),
            "--this-program".as_ref(),
            "--file".as_ref(),
            file.as_ref(),
        ];
        if apply {
            arguments.push("--apply".as_ref());
        }
        scratch.run(&arguments)
    };
    let missing = format!("Nothing to change: {} does not exist.\n", file.display());
    assert_eq!(uninstall(true).done(), missing);
    assert!(scratch.names().is_empty());

    // Another copy: the same file name in another folder. It is never run.
    let another = r#"{
  "hooks": {
    "Stop": [
      {
        "hooks": [
          {
            "type": "command",
            "command": "C:\\another copy\\t3k.exe",
            "args": [
              "hook"
            ]
          }
        ]
      }
    ]
  }
}
"#;
    fs::write(&file, another).expect("a file");
    let was = state(&file);
    let nothing = format!(
        "Nothing to change in {}: it holds no hooks of this program.\n",
        file.display()
    );
    for apply in [false, true] {
        assert_eq!(uninstall(apply).done(), nothing);
    }
    assert_eq!(state(&file), was);
    assert_eq!(scratch.names(), ["settings.json"]);

    // Its own hooks beside one of the other copy.
    fs::remove_file(&file).expect("removed");
    scratch.hooks("install", &file, true).done();
    let own = fs::read_to_string(&file).expect("written");
    let other = r#"{"type": "command", "command": "C:\\another copy\\t3k.exe", "args": ["hook"]}"#;
    let both = own.replacen(
        "\"Stop\": [",
        &format!("\"Stop\": [\n      {{\"hooks\": [{other}]}},"),
        1,
    );
    assert_ne!(both, own);
    fs::write(&file, &both).expect("a file");

    let out = uninstall(false).done();
    assert!(out.starts_with("Changes to "), "{out}");
    assert_eq!(fs::read_to_string(&file).expect("read"), both);
    let out = uninstall(true).done();
    assert!(out.ends_with("\nDone.\n"), "{out}");
    let left = fs::read_to_string(&file).expect("written");
    // The one command that is left is that of the other copy.
    assert_eq!(left.matches("\"command\":").count(), 1, "{left}");
    assert_eq!(left.matches(other).count(), 1, "{left}");
    assert!(!left.contains("SessionEnd"), "{left}");
    assert_eq!(uninstall(true).done(), nothing);
}

#[test]
fn a_missing_file_is_created_by_install_only() {
    let scratch = Scratch::new("missing");
    let file = scratch.0.join("a folder").join("settings.json");
    for apply in [false, true] {
        let out = scratch.hooks("uninstall", &file, apply).done();
        assert_eq!(
            out,
            format!("Nothing to change: {} does not exist.\n", file.display())
        );
    }
    let out = scratch.hooks("install", &file, false).done();
    assert!(
        out.starts_with(&format!(
            "{} does not exist and would be created:\n@@ -0,0 +1,",
            file.display()
        )),
        "{out}"
    );
    assert!(scratch.names().is_empty());

    // A path as typed, from the current folder.
    let out = scratch
        .hooks("install", Path::new("a folder/settings.json"), true)
        .done();
    assert!(out.contains(" does not exist and is created:\n"), "{out}");
    assert!(!out.contains("Backup"), "{out}");
    let written = fs::read_to_string(&file).expect("written");
    assert!(
        written.starts_with("{\n  \"hooks\": {\n    \"UserPromptSubmit\""),
        "{written}"
    );
    assert!(written.ends_with("\n  }\n}\n"), "{written}");
    let inside: Vec<_> = fs::read_dir(scratch.0.join("a folder"))
        .expect("the folder")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(inside, ["settings.json"]);
}

#[test]
fn what_cannot_be_edited_is_refused_and_stays() {
    let scratch = Scratch::new("refused");
    let file = scratch.0.join("settings.json");
    fs::write(&file, "{\n  \"a\": 1,\n}\n").expect("a file");
    let was = state(&file);
    for (action, apply) in [("install", false), ("install", true), ("uninstall", true)] {
        let err = scratch.hooks(action, &file, apply).failed(1);
        assert_eq!(
            err,
            format!(
                "t3k: {}: line 3, column 1: trailing comma\n",
                file.display()
            )
        );
    }
    assert_eq!(state(&file), was);
    assert_eq!(scratch.names(), ["settings.json"]);

    let err = scratch.hooks("install", &scratch.0, true).failed(1);
    assert!(err.ends_with(": is a folder, not a file\n"), "{err}");

    // A file that may not be changed: no backup is left behind either.
    fs::write(&file, "{}").expect("a file");
    let mut permissions = fs::metadata(&file).expect("metadata").permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions.clone()).expect("read only");
    let run = scratch.hooks("install", &file, true);
    #[expect(
        clippy::permissions_set_readonly_false,
        reason = "on Windows this only clears the read-only attribute"
    )]
    permissions.set_readonly(false);
    fs::set_permissions(&file, permissions).expect("writable again");
    assert_eq!(run.code, Some(1), "{}{}", run.out, run.err);
    assert!(run.err.contains(": cannot be written: "), "{}", run.err);
    assert_eq!(fs::read_to_string(&file).expect("read"), "{}");
    assert_eq!(scratch.names(), ["settings.json"]);
}

#[test]
fn hooks_that_are_switched_off_get_a_warning() {
    let scratch = Scratch::new("off");
    let file = scratch.0.join("settings.json");
    fs::write(&file, r#"{"disableAllHooks":true}"#).expect("a file");
    for apply in [false, true, true] {
        let run = scratch.hooks("install", &file, apply);
        assert_eq!(run.code, Some(0), "{}", run.err);
        assert_eq!(
            run.err,
            "t3k: warning: hooks are switched off in this file (\"disableAllHooks\" is true)\n"
        );
    }
}

/// The entries of the access list of `file`, as `icacls` prints them.
fn access(file: &Path) -> Vec<String> {
    let listed = icacls(&[file.as_ref()]);
    let shown = file.display().to_string();
    listed
        .lines()
        .take_while(|line| !line.trim().is_empty())
        .map(|line| line.replace(&shown, "").trim().to_owned())
        .collect()
}

fn icacls(arguments: &[&OsStr]) -> String {
    let root = std::env::var_os("SystemRoot").expect("a Windows directory");
    let output = Command::new(Path::new(&root).join(r"System32\icacls.exe"))
        .args(arguments)
        .output()
        .expect("icacls runs");
    assert!(output.status.success(), "{arguments:?}: {output:?}");
    // In the code page of the console; only compared with itself.
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Regression: a rename gave the file the access rights of its folder, and took
/// its attributes and streams.
#[test]
fn a_file_keeps_its_access_rights_attributes_and_streams_and_so_does_the_backup() {
    const HIDDEN: u32 = 0x2;
    let scratch = Scratch::new("security");
    let file = scratch.0.join("settings.json");
    let stream = |file: &Path| PathBuf::from(format!("{}:extra", file.display()));
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .attributes(HIDDEN)
        .open(&file)
        .and_then(|mut made| made.write_all(b"{}"))
        .expect("a hidden file");
    fs::write(stream(&file), "kept beside").expect("a stream");
    let inherited = access(&file);
    // Nothing from the folder, and everything for the owner of the file.
    icacls(&[
        file.as_ref(),
        "/inheritance:r".as_ref(),
        "/grant:r".as_ref(),
        "*S-1-3-4:(F)".as_ref(),
    ]);
    let own = access(&file);
    assert_ne!(own, inherited);
    assert_eq!(own.len(), 1, "{own:?}");

    let out = scratch.hooks("install", &file, true).done();
    let backup = PathBuf::from(Run::backup(&out));
    for path in [&file, &backup] {
        assert_eq!(access(path), own, "{}", path.display());
        let attributes = fs::metadata(path).expect("metadata").file_attributes();
        assert_eq!(attributes & HIDDEN, HIDDEN, "{}", path.display());
        assert_eq!(
            fs::read_to_string(stream(path)).expect("the stream"),
            "kept beside"
        );
    }
    assert_eq!(fs::read_to_string(&backup).expect("the backup"), "{}");
    assert!(
        fs::read_to_string(&file)
            .expect("written")
            .contains("\"SessionEnd\"")
    );
}

#[test]
fn a_preview_of_a_long_line_shows_only_what_is_around_the_change() {
    let scratch = Scratch::new("long");
    let file = scratch.0.join("settings.json");
    let text = format!(
        r#"{{"env":{{"TOKEN":"not-to-be-shown"}},"pad":"{}"}}"#,
        "ż".repeat(1000)
    );
    fs::write(&file, &text).expect("a file");
    let out = scratch.hooks("install", &file, false).done();
    assert!(!out.contains("not-to-be-shown"), "{out}");
    let changed: Vec<&str> = out
        .lines()
        .filter(|line| line.starts_with(['-', '+']))
        .collect();
    assert_eq!(changed.len(), 2, "{out}");
    for line in changed {
        assert!(line[1..].starts_with("... żż"), "{line}");
        assert!(line.chars().count() <= 210, "{line}");
    }
}

#[test]
fn a_command_line_that_is_not_understood_ends_with_the_usage_code() {
    let scratch = Scratch::new("usage");
    for arguments in [
        &[][..],
        &["install", "--file"],
        &["install", "--yes"],
        &["install", "--this-program"],
        &["install", "--wsl", "x", "--file", "relative.json"],
        &["install", "--wsl", "x", "--file", "/tmp/a.json\n"],
    ] {
        let err = scratch.refused_by_the_parser(arguments);
        assert!(err.ends_with(". Try 't3k --help'.\n"), "{err}");
    }
    assert!(scratch.names().is_empty());
}

/// The first WSL distribution that is not one of Docker.
fn distribution() -> Option<String> {
    let listed = Command::new("wsl.exe").args(["-l", "-q"]).output().ok()?;
    if !listed.status.success() {
        return None;
    }
    let units: Vec<u16> = listed
        .stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
        .lines()
        .map(str::trim)
        .find(|name| !name.is_empty() && !name.starts_with("docker-"))
        .map(str::to_owned)
}

/// Runs `program` in the distribution.
fn run_in(distro: &str, program: &[&str]) -> Output {
    Command::new("wsl.exe")
        .args(["-d", distro, "--cd", "/tmp", "--exec"])
        .args(program)
        .stdin(Stdio::null())
        .output()
        .expect("wsl.exe runs")
}

/// A folder under `/tmp` of a distribution, removed when the test ends.
struct Linux {
    distro: String,
    folder: String,
}

impl Linux {
    fn new() -> Option<Self> {
        let distro = distribution()?;
        // `mktemp` fails rather than take a folder that is there, and only a
        // folder that it made is ever removed.
        let made = run_in(&distro, &["mktemp", "-d", "/tmp/t3k-hooks-test-XXXXXXXXXX"]);
        let folder = String::from_utf8(made.stdout).ok()?.trim_end().to_owned();
        (made.status.success() && folder.starts_with("/tmp/t3k-hooks-test-"))
            .then(|| Self { distro, folder })
    }

    fn output(&self, program: &[&str]) -> Output {
        run_in(&self.distro, program)
    }

    /// Runs a script of `sh` in the folder and returns what it printed.
    #[track_caller]
    fn sh(&self, script: &str) -> String {
        let script = format!("cd '{}' && {script}", self.folder);
        let output = self.output(&["sh", "-c", &script]);
        assert!(output.status.success(), "{script}: {output:?}");
        String::from_utf8(output.stdout).expect("UTF-8")
    }
}

impl Drop for Linux {
    fn drop(&mut self) {
        // Only what was made here.
        let removed = self.output(&["rm", "-rf", "--", &self.folder]);
        if !removed.status.success() {
            eprintln!("left behind: {}: {removed:?}", self.folder);
        }
    }
}

#[test]
fn a_file_in_a_distribution_keeps_its_owner_mode_and_link() {
    let Some(linux) = Linux::new() else {
        eprintln!("SKIPPED: no WSL distribution that starts");
        return;
    };
    let scratch = Scratch::new("wsl");
    let hooks = |action: &str, file: &str, apply: bool| {
        let file = format!("{}/{file}", linux.folder);
        let mut arguments = vec![action, "--wsl", &linux.distro, "--file", &file];
        if apply {
            arguments.push("--apply");
        }
        let arguments: Vec<&OsStr> = arguments.iter().map(OsStr::new).collect();
        scratch.run(&arguments)
    };
    let shown = |file: &str| {
        format!(
            "{}/{file} in the WSL distribution {}",
            linux.folder, linux.distro
        )
    };
    let user = linux.sh("id -un");

    // A new file, with its folder. The name is one a shell would take apart.
    let name = "new folder/a 'b' \"c\" $d; ż.json";
    let read_name = r#"'new folder/a '\''b'\'' "c" $d; ż.json'"#;
    let out = hooks("uninstall", name, true).done();
    assert_eq!(
        out,
        format!("Nothing to change: {} does not exist.\n", shown(name))
    );
    let out = hooks("install", name, false).done();
    assert!(
        out.starts_with(&format!(
            "{} does not exist and would be created:\n",
            shown(name)
        )),
        "{out}"
    );
    assert_eq!(linux.sh("ls -A"), "");
    let out = hooks("install", name, true).done();
    assert!(
        out.ends_with("\nDone.\n") && !out.contains("Backup"),
        "{out}"
    );
    assert_eq!(linux.sh("ls -A 'new folder' | wc -l").trim(), "1");
    assert_eq!(
        linux.sh(&format!("stat -c '%U %a' {read_name}")),
        format!("{} 644\n", user.trim())
    );
    // The command is this program under the path Linux has for it, and it runs.
    let written = linux.sh(&format!("cat {read_name}"));
    let command = written
        .lines()
        .find_map(|line| line.trim().strip_prefix("\"command\": \""))
        .and_then(|rest| rest.strip_suffix("\","))
        .expect("a command");
    assert!(
        command.starts_with('/') && command.ends_with("/t3k.exe"),
        "{command}"
    );
    let ran = linux.output(&[command, "--version"]);
    assert!(ran.status.success(), "{ran:?}");

    // A file that is there keeps its mode, and so does its backup.
    linux.sh("printf '{\"a\": 1}\\n' > s.json && chmod 600 s.json");
    let times = || linux.sh("stat -c '%y %i' s.json");
    let was = times();
    hooks("install", "s.json", false).done();
    assert_eq!(times(), was);
    let out = hooks("install", "s.json", true).done();
    let backup = Run::backup(&out);
    assert!(
        backup.starts_with(&format!("{}/s.json.t3k-", linux.folder)) && backup.ends_with("Z.bak"),
        "{backup}"
    );
    let modes = linux.sh(&format!("stat -c '%U %a' s.json '{backup}'"));
    let each = format!("{} 600\n", user.trim());
    assert_eq!(modes, each.repeat(2));
    assert_eq!(linux.sh(&format!("cat '{backup}'")), "{\"a\": 1}\n");
    let was = times();
    let out = hooks("install", "s.json", true).done();
    assert!(out.ends_with("the hooks are there already.\n"), "{out}");
    assert_eq!(times(), was);
    hooks("uninstall", "s.json", true).done();
    assert_eq!(linux.sh("cat s.json"), "{\"a\": 1}\n");

    // A link stays a link; the file it leads to is changed.
    linux.sh("mkdir real && printf '{}' > real/r.json && chmod 640 real/r.json && ln -s real/r.json link.json");
    let out = hooks("install", "link.json", true).done();
    assert!(Run::backup(&out).starts_with(&format!("{}/link.json.t3k-", linux.folder)));
    assert_eq!(linux.sh("readlink link.json"), "real/r.json\n");
    assert_eq!(linux.sh("stat -c %a real/r.json"), "640\n");
    assert!(linux.sh("cat real/r.json").contains("\"SessionEnd\""));
    assert_eq!(linux.sh("ls -A real"), "r.json\n");

    // What cannot be done changes nothing and leaves nothing.
    linux.sh("printf '{}' > fixed.json && chmod 400 fixed.json && printf '{,' > bad.json && mkdir dir.json");
    let listed = linux.sh("ls -A");
    let run = hooks("install", "fixed.json", true);
    assert_eq!(run.code, Some(1), "{}{}", run.out, run.err);
    assert!(run.err.contains("is read-only"), "{}", run.err);
    let err = hooks("install", "bad.json", true).failed(1);
    assert_eq!(
        err,
        format!(
            "t3k: {}: line 1, column 2: key must be a string\n",
            shown("bad.json")
        )
    );
    let err = hooks("install", "dir.json", true).failed(1);
    assert!(err.ends_with(": it is not a file\n"), "{err}");
    assert_eq!(linux.sh("ls -A"), listed);
    assert_eq!(linux.sh("cat fixed.json"), "{}");

    let absent = [
        "install",
        "--wsl",
        "t3k-no-such-distribution",
        "--file",
        "/tmp/x.json",
    ];
    let absent: Vec<&OsStr> = absent.iter().map(OsStr::new).collect();
    let err = scratch.run(&absent).failed(1);
    assert!(
        err.contains("the WSL distribution t3k-no-such-distribution: "),
        "{err}"
    );
}
