//! The settings file on disk, `%APPDATA%\<APP_ID>\settings.json`: finding it,
//! reading it, creating it, and what the application makes of it. What the
//! file can say is in [`t3k_core::settings`].
//!
//! Nothing here shows anything: the problems of a file come back as text, for
//! the caller to show and to log. A broken file never stops the program.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use t3k_core::keys::Bindings;
use t3k_core::settings::{self, MAX_FILE_BYTES, Problem, ResolveError, Settings};
use t3k_core::{MAX_SCROLLBACK, ShellCommand};

use crate::branding::APP_ID;
use crate::render;

const FILE_NAME: &str = "settings.json";
/// Longest part of a summary that describes the first problem, in characters.
const MAX_DETAIL: usize = 160;
/// How the parser ends the texts that cost the whole file; what is used instead
/// depends on when the file is read, so it is said here.
const PARSER_SUFFIX: &str = "; using the defaults";
/// How the parser ends the last entry of a list it cut off.
const UNLISTED_SUFFIX: &str = " more problems not listed";
const NO_DIRECTORY: &str =
    "%APPDATA% is not set to a full path, so there is no place for the settings file";
/// Numbers the temporary files of this process.
static NEXT_TEMPORARY: AtomicU32 = AtomicU32::new(0);
/// Names of temporary files tried before giving up.
const TEMPORARY_TRIES: u32 = 100;

/// The settings file below the value of `%APPDATA%`, if that is usable.
fn file_in(app_data: Option<OsString>) -> Option<PathBuf> {
    let base = PathBuf::from(app_data?);
    // A relative value would put the file into the current directory.
    base.is_absolute()
        .then(|| base.join(APP_ID).join(FILE_NAME))
}

/// Where the settings file is, if `%APPDATA%` is usable.
pub fn path() -> Option<PathBuf> {
    file_in(std::env::var_os("APPDATA"))
}

/// When the file is read, which decides what a file that is not taken leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    Start,
    Reload,
}

/// What reading the settings file gave.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The settings to use from now on.
    pub settings: Settings,
    /// What was not taken, and the warnings.
    pub problems: Vec<Problem>,
    /// The file as a whole was not taken: `settings` are the defaults at start
    /// and the previous ones after a reload.
    pub rejected: bool,
    origin: Origin,
}

/// Reads the settings file when the program starts. `path` is [`path`]. A
/// missing file is not a problem, and neither is an empty one or one that holds
/// only comments; one that is not taken gives the defaults.
pub fn load_at_start(path: Option<&Path>) -> Loaded {
    load(path, Origin::Start, None)
}

/// Reads the settings file again. A file that is not taken leaves `current` in
/// force; a missing file gives the defaults.
pub fn reload(path: Option<&Path>, current: &Settings) -> Loaded {
    load(path, Origin::Reload, Some(current))
}

fn load(path: Option<&Path>, origin: Origin, current: Option<&Settings>) -> Loaded {
    let unreadable = |text: String| {
        let problem = Problem {
            at: "file".to_owned(),
            text,
            warning: false,
            whole_file: true,
        };
        (Settings::default(), vec![problem])
    };
    let (mut settings, mut problems) = match path {
        None => unreadable(NO_DIRECTORY.to_owned()),
        Some(path) => match read_file(path) {
            // A reload reports a file that says nothing and keeps the
            // settings: it may be one that is being saved.
            Ok(Some(bytes)) if origin == Origin::Reload || !settings::says_nothing(&bytes) => {
                settings::load(&bytes)
            }
            // No file, or at start one that says nothing: nothing to report.
            Ok(_) => (Settings::default(), Vec::new()),
            Err(text) => unreadable(text),
        },
    };
    let rejected = problems.iter().any(|problem| problem.whole_file);
    for problem in problems.iter_mut().filter(|problem| problem.whole_file) {
        if let Some(text) = problem.text.strip_suffix(PARSER_SUFFIX) {
            problem.text = text.to_owned();
        }
    }
    if rejected && let Some(current) = current {
        settings = current.clone();
    } else {
        check_font(&mut settings, &mut problems);
    }
    Loaded {
        settings,
        problems,
        rejected,
        origin,
    }
}

/// A font that the panes cannot be drawn in is one more problem of the file,
/// and the built-in one is used in its place: the settings in force name only a
/// font that can be used.
fn check_font(settings: &mut Settings, problems: &mut Vec<Problem>) {
    let Some(name) = &settings.font_family else {
        return;
    };
    let Err(why) = render::check_family(name) else {
        return;
    };
    settings.font_family = None;
    // In front of the warnings, which come after all the others.
    let at = problems.iter().position(|problem| problem.warning);
    problems.insert(
        at.unwrap_or(problems.len()),
        Problem {
            at: "font_family".to_owned(),
            text: format!("{why}; using the default font"),
            warning: false,
            whole_file: false,
        },
    );
}

/// The content of the file, `None` if there is none.
fn read_file(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let failed = |error: io::Error| format!("cannot be read: {error}");
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        // Windows says "access denied" for a directory, which misleads.
        Err(_) if path.is_dir() => return Err("is a directory, not a file".to_owned()),
        Err(error) => return Err(failed(error)),
    };
    if !file.metadata().map_err(failed)?.is_file() {
        return Err("is not a file".to_owned());
    }
    read_bounded(file).map(Some).map_err(failed)
}

/// At most one byte more than the parser takes, however much there is, so that
/// a file that is too large is told apart without being held.
fn read_bounded(source: impl Read) -> io::Result<Vec<u8>> {
    let limit = u64::try_from(MAX_FILE_BYTES)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let mut bytes = Vec::new();
    source.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// At most `limit` characters of `text` on one line.
fn one_line(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut line: String = chars
        .by_ref()
        .take(limit)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if chars.next().is_some() {
        line.push_str("...");
    }
    line
}

impl Loaded {
    /// What is used in place of a file that was not taken.
    fn instead(&self) -> &'static str {
        match self.origin {
            Origin::Start => PARSER_SUFFIX,
            Origin::Reload => "; the previous settings stay",
        }
    }

    /// One line for the user: how many problems there are and the first one.
    /// `None` if there is nothing but warnings, which only go to the log.
    pub fn summary(&self) -> Option<String> {
        let unlisted =
            |problem: &&Problem| problem.at == "file" && problem.text.ends_with(UNLISTED_SUFFIX);
        let errors = || self.problems.iter().filter(|problem| !problem.warning);
        let first = errors().next()?;
        let count = errors().filter(|problem| !unlisted(problem)).count();
        let count = if errors().any(|problem| unlisted(&problem)) {
            format!("more than {count} problems, first")
        } else if count == 1 {
            "1 problem".to_owned()
        } else {
            format!("{count} problems, first")
        };
        // Only a problem of the whole file has no place to name; `file` may
        // also be a key in it.
        let detail = if first.whole_file && first.at == "file" {
            first.text.clone()
        } else {
            first.to_string()
        };
        let instead = if self.rejected { self.instead() } else { "" };
        Some(format!(
            "{FILE_NAME}: {count}: {}{instead}",
            one_line(&detail, MAX_DETAIL)
        ))
    }

    /// Every problem and warning, one line each, for the error log.
    pub fn log_lines(&self) -> Vec<String> {
        self.problems
            .iter()
            .map(|problem| {
                let warning = if problem.warning { "warning: " } else { "" };
                let instead = if problem.whole_file {
                    self.instead()
                } else {
                    ""
                };
                format!("{FILE_NAME}: {warning}{problem}{instead}")
            })
            .collect()
    }
}

/// What the application takes from the settings.
#[derive(Debug, Clone)]
pub struct Applied {
    /// What a new pane runs.
    pub shell: ShellCommand,
    pub bindings: Bindings,
    /// Lines of history of a new pane.
    pub scrollback: usize,
    /// Why the shell of the settings cannot be had; `shell` is the default.
    pub shell_problem: Option<String>,
}

/// The folders below which programs that Windows does not bring are installed.
#[derive(Debug, Clone, Default)]
pub struct Installs {
    /// `%ProgramFiles%`: for all users.
    pub program_files: Option<PathBuf>,
    /// `%LOCALAPPDATA%`: the app execution aliases of Store packages are below.
    pub local_app_data: Option<PathBuf>,
}

impl Installs {
    /// Those of this system, as far as the variables are full paths.
    pub fn of_this_system() -> Self {
        let folder = |name| {
            let path = PathBuf::from(std::env::var_os(name)?);
            path.is_absolute().then_some(path)
        };
        Self {
            program_files: folder("ProgramFiles"),
            local_app_data: folder("LOCALAPPDATA"),
        }
    }

    /// Where the installer of PowerShell 7 puts it.
    fn pwsh_folder(&self) -> Option<PathBuf> {
        let base = self.program_files.as_ref()?;
        Some(base.join(r"PowerShell\7"))
    }

    /// Where the Store package of PowerShell 7 has its alias. The folder of the
    /// package family: unlike the folder of the package itself it keeps its
    /// name over updates, and no other package takes the name in it.
    fn pwsh_alias_folder(&self) -> Option<PathBuf> {
        let base = self.local_app_data.as_ref()?;
        Some(base.join(r"Microsoft\WindowsApps\Microsoft.PowerShell_8wekyb3d8bbwe"))
    }
}

/// What `settings` mean on this system, whose programs are in
/// `system_directory` and `installs`.
pub fn apply(settings: &Settings, system_directory: &Path, installs: &Installs) -> Applied {
    let resolved = settings.shell.as_ref().map(|shell| {
        settings.resolve(shell, |program| {
            find_shell(system_directory, installs, program)
        })
    });
    let (shell, shell_problem) = match resolved {
        Some(Ok(shell)) => (Some(shell), None),
        Some(Err(ResolveError::NotFound {
            program: program @ "pwsh.exe",
            ..
        })) => {
            let text = match installs.pwsh_folder() {
                Some(folder) => format!(
                    "{program} was not found in {} or as a Store app",
                    folder.display()
                ),
                None => format!("{program} was not found: %ProgramFiles% is not set"),
            };
            (None, Some(text))
        }
        Some(Err(error)) => (None, Some(error.to_string())),
        None => (None, None),
    };
    Applied {
        shell: shell.unwrap_or_else(|| super::default_shell(system_directory)),
        bindings: Bindings::new(&settings.shortcuts),
        scrollback: settings.scrollback.min(MAX_SCROLLBACK),
        shell_problem,
    }
}

/// The program of a built-in shell profile on this system.
pub(super) fn find_shell(
    system_directory: &Path,
    installs: &Installs,
    program: &str,
) -> Option<PathBuf> {
    match program {
        "powershell.exe" => Some(super::default_shell(system_directory).program),
        "cmd.exe" | "wsl.exe" => Some(system_directory.join(program)),
        // The installed one first, then that of the Store. `PATH` is not
        // searched.
        "pwsh.exe" => [installs.pwsh_folder(), installs.pwsh_alias_folder()]
            .into_iter()
            .flatten()
            .map(|folder| folder.join(program))
            .find(|path| path.is_file()),
        _ => None,
    }
}

/// Adds what [`apply`] could not have to what is shown and logged. It changes
/// what runs, so it is shown in place of the other problems of the file. Not so
/// when the file was `rejected`: then nothing changes, and that is what to say.
pub fn report_shell(
    problem: Option<&str>,
    rejected: bool,
    summary: &mut Option<String>,
    log: &mut Vec<String>,
) {
    let Some(problem) = problem else {
        return;
    };
    let line = |problem: &str| format!("{FILE_NAME}: shell: {problem}; using the default shell");
    if !rejected || summary.is_none() {
        *summary = Some(line(&one_line(problem, MAX_DETAIL)));
    }
    log.push(line(problem));
}

/// Makes sure there is a settings file to edit, and returns its path. A missing
/// one is created with the defaults; what is there is never written to, an
/// empty file included.
pub fn ensure_file(path: Option<&Path>) -> Result<PathBuf, String> {
    let path = path.ok_or_else(|| NO_DIRECTORY.to_owned())?;
    let failed = |error: io::Error| format!("creating {} failed: {error}", path.display());
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory).map_err(failed)?;
    }
    if !path.is_file() && !path.is_dir() {
        let content = settings::default_file();
        create_file(path, content.as_bytes(), |from, to| fs::hard_link(from, to))
            .map_err(failed)?;
    }
    if path.is_file() {
        Ok(path.to_owned())
    } else if path.is_dir() {
        Err(format!("{} is a directory, not a file", path.display()))
    } else {
        Err(format!("{} is not a file", path.display()))
    }
}

/// Makes `path` with `content` unless the name is taken, which is no error.
///
/// The content goes into a temporary file beside it first, and `link` gives
/// that file the name once it is complete, failing if the name is taken. So the
/// name never stands for a part of the content, also when the program is killed
/// on the way. A volume without hard links gets the file written in place.
fn create_file(
    path: &Path,
    content: &[u8],
    link: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let temporary = Temporary::write(path, content, &NEXT_TEMPORARY)?;
    match link(&temporary.0, path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => match write_new(path, content) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            written => written,
        },
    }
}

/// Writes `content` to a file that must not exist yet, and removes that file
/// again if the writing fails.
fn write_new(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let written = file.write_all(content).and_then(|()| file.sync_all());
    if written.is_err() {
        drop(file);
        // It is ours and incomplete. Nothing more is to be done if it stays.
        let _ = fs::remove_file(path);
    }
    written
}

/// A file that goes when the value does.
struct Temporary(PathBuf);

impl Temporary {
    /// Writes `content` to a new file beside `target`, under a name that
    /// nothing has: one left over from a killed run is passed over.
    fn write(target: &Path, content: &[u8], next: &AtomicU32) -> io::Result<Self> {
        let mut tries = 0;
        loop {
            let number = next.fetch_add(1, Ordering::Relaxed);
            let name = format!("{FILE_NAME}.{}-{number}.tmp", std::process::id());
            let path = target.with_file_name(name);
            match write_new(&path, content) {
                Ok(()) => return Ok(Self(path)),
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists && tries < TEMPORARY_TRIES =>
                {
                    tries += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for Temporary {
    fn drop(&mut self) {
        // A file that stays does no harm: its name is not read.
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use t3k_core::command::Command;
    use t3k_core::keys::Chord;
    use t3k_core::settings::ShellRef;

    use super::*;

    #[test]
    fn a_shell_named_by_its_profile_is_applied() {
        let system = Path::new(r"C:\Windows\System32");
        let named = |name: &str| Settings {
            shell: Some(ShellRef::Profile(name.to_owned())),
            ..Settings::default()
        };
        let applied = apply(&named("cmd"), system, &Installs::default());
        assert_eq!(applied.shell.program, system.join("cmd.exe"));
        assert_eq!(applied.shell_problem, None);
        let applied = apply(&named("powershell"), system, &Installs::default());
        assert_eq!(applied.shell, super::super::default_shell(system));
        let applied = apply(&named("wsl:Ubuntu"), system, &Installs::default());
        assert_eq!(applied.shell.program, system.join("wsl.exe"));
        assert_eq!(applied.shell.args, ["-d", "Ubuntu"]);
    }

    #[test]
    fn a_shell_that_cannot_be_had_is_told_and_replaced() {
        // Settings as read cannot hold an unknown name; the outcome is that of
        // a program that is not there.
        let system = Path::new(r"C:\Windows\System32");
        let settings = Settings {
            shell: Some(ShellRef::Profile("gone".to_owned())),
            ..Settings::default()
        };
        let applied = apply(&settings, system, &Installs::default());
        assert_eq!(applied.shell, super::super::default_shell(system));
        let (mut summary, mut log) = (None, Vec::new());
        report_shell(
            applied.shell_problem.as_deref(),
            false,
            &mut summary,
            &mut log,
        );
        assert_eq!(log.len(), 1);
        assert!(log[0].starts_with("settings.json: shell: unknown shell profile \"gone\""));
        assert!(log[0].ends_with("; using the default shell"), "{}", log[0]);
        assert!(summary.is_some_and(|line| line.starts_with("settings.json: shell:")));
        // It takes the place of another problem, but not of a rejected file.
        let mut summary = Some("first".to_owned());
        report_shell(Some("x"), true, &mut summary, &mut log);
        assert_eq!(summary.as_deref(), Some("first"));
        report_shell(Some("x"), false, &mut summary, &mut log);
        assert_eq!(
            summary.as_deref(),
            Some("settings.json: shell: x; using the default shell")
        );
        assert_eq!(log.len(), 3);
        // A long text is cut in the line that is shown, not the end of it.
        report_shell(
            Some(&"y".repeat(MAX_DETAIL * 2)),
            false,
            &mut summary,
            &mut log,
        );
        assert!(summary.is_some_and(|line| line.ends_with("...; using the default shell")));
    }

    #[test]
    fn pwsh_is_looked_for_in_its_install_folder_and_among_the_store_apps() {
        let system = Path::new(r"C:\Windows\System32");
        let scratch = Scratch::new("pwsh");
        let settings = Settings {
            shell: Some(ShellRef::Profile("pwsh".to_owned())),
            ..Settings::default()
        };
        let installs = Installs {
            program_files: Some(scratch.0.join("programs")),
            local_app_data: Some(scratch.0.join("local")),
        };
        let folder = scratch.0.join(r"programs\PowerShell\7");
        let applied = apply(&settings, system, &installs);
        assert_eq!(applied.shell, super::super::default_shell(system));
        assert_eq!(
            applied.shell_problem,
            Some(format!(
                "pwsh.exe was not found in {} or as a Store app",
                folder.display()
            ))
        );
        assert_eq!(
            apply(&settings, system, &Installs::default())
                .shell_problem
                .as_deref(),
            Some("pwsh.exe was not found: %ProgramFiles% is not set")
        );
        // The Store package alone.
        let alias = scratch
            .0
            .join(r"local\Microsoft\WindowsApps\Microsoft.PowerShell_8wekyb3d8bbwe");
        fs::create_dir_all(&alias).expect("the folder");
        fs::write(alias.join("pwsh.exe"), b"").expect("a file");
        let applied = apply(&settings, system, &installs);
        assert_eq!(applied.shell.program, alias.join("pwsh.exe"));
        assert_eq!(applied.shell_problem, None);
        // Beside what the installer put there, that one is taken.
        fs::create_dir_all(&folder).expect("the folder");
        fs::write(folder.join("pwsh.exe"), b"").expect("a file");
        let applied = apply(&settings, system, &installs);
        assert_eq!(applied.shell.program, folder.join("pwsh.exe"));
        assert_eq!(applied.shell_problem, None);
    }

    /// A directory of one test, removed when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let directory =
                std::env::temp_dir().join(format!("t3k-config-test-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&directory);
            fs::create_dir_all(&directory).expect("a scratch directory");
            Self(directory)
        }

        fn file(&self, content: &[u8]) -> PathBuf {
            let path = self.0.join(FILE_NAME);
            fs::write(&path, content).expect("write");
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Settings that differ from the defaults, to see which are in force.
    fn changed() -> Settings {
        Settings {
            scrollback: 123,
            menu_bar: false,
            ..Settings::default()
        }
    }

    /// `test` names the scratch directory: tests run side by side.
    fn summary_of(test: &str, content: &[u8]) -> Option<String> {
        let scratch = Scratch::new(test);
        load_at_start(Some(&scratch.file(content))).summary()
    }

    /// The names in a directory, sorted.
    fn names(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(directory)
            .expect("a directory")
            .map(|entry| entry.expect("an entry").file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_file_lives_under_app_data() {
        let path = file_in(Some(OsString::from(r"C:\base"))).expect("absolute");
        assert_eq!(path, Path::new(r"C:\base").join(APP_ID).join(FILE_NAME));
        assert_eq!(file_in(None), None);
        assert_eq!(file_in(Some(OsString::from("base"))), None);
        assert_eq!(file_in(Some(OsString::new())), None);
    }

    #[test]
    fn a_missing_file_is_no_problem() {
        let scratch = Scratch::new("missing");
        let path = scratch.0.join("no-such-directory").join(FILE_NAME);
        for loaded in [
            load_at_start(Some(&path)),
            // A removed file means the defaults again.
            reload(Some(&path), &changed()),
        ] {
            assert_eq!(loaded.settings, Settings::default());
            assert!(loaded.problems.is_empty());
            assert!(!loaded.rejected);
            assert_eq!(loaded.summary(), None);
            assert!(loaded.log_lines().is_empty());
        }
        assert!(!path.exists(), "reading must not create the file");
    }

    #[test]
    fn a_bad_value_costs_only_itself() {
        let scratch = Scratch::new("value");
        let path = scratch.file(br#"{"scrollback": 70, "menu_bar": 3}"#);
        for loaded in [load_at_start(Some(&path)), reload(Some(&path), &changed())] {
            assert_eq!(loaded.settings.scrollback, 70);
            assert!(loaded.settings.menu_bar);
            assert!(!loaded.rejected);
            assert_eq!(
                loaded.summary().as_deref(),
                Some("settings.json: 1 problem: menu_bar: expected true or false; using true")
            );
        }
    }

    #[test]
    fn a_font_that_cannot_be_used_is_a_problem_of_the_file() {
        let scratch = Scratch::new("font");
        let path = scratch.file(br#"{"font_family": "Courier New"}"#);
        let loaded = load_at_start(Some(&path));
        assert_eq!(loaded.settings.font_family.as_deref(), Some("Courier New"));
        assert_eq!(loaded.summary(), None);

        for (name, why) in [
            ("No Such Font", "is not installed"),
            ("Arial", "is not a monospaced font"),
        ] {
            let path = scratch.file(format!(r#"{{"font_family": "{name}"}}"#).as_bytes());
            for loaded in [load_at_start(Some(&path)), reload(Some(&path), &changed())] {
                assert_eq!(loaded.settings.font_family, None);
                assert!(!loaded.rejected);
                let line = format!("font_family: \"{name}\" {why}; using the default font");
                assert_eq!(
                    loaded.summary(),
                    Some(format!("settings.json: 1 problem: {line}"))
                );
                assert_eq!(loaded.log_lines(), [format!("settings.json: {line}")]);
            }
        }
        // It is listed with the problems, in front of the warnings.
        let path = scratch.file(
            br#"{"font_family": "Arial", "menu_bar": 3, "shortcuts": {"tab.new": ["Ctrl+C"]}}"#,
        );
        let lines = load_at_start(Some(&path)).log_lines();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(
            lines[1].starts_with("settings.json: font_family:"),
            "{lines:?}"
        );
        assert!(lines[2].starts_with("settings.json: warning:"), "{lines:?}");
    }

    #[test]
    fn a_broken_file_gives_defaults_at_start_and_keeps_the_settings_on_reload() {
        let scratch = Scratch::new("broken");
        let path = scratch.file(b"{\n  \"scrollback\": }");
        let started = load_at_start(Some(&path));
        assert!(started.rejected);
        assert_eq!(started.settings, Settings::default());
        let summary = started.summary().expect("a problem");
        assert!(
            summary.starts_with("settings.json: 1 problem: line 2, column "),
            "{summary}"
        );
        assert!(summary.ends_with("; using the defaults"), "{summary}");

        let current = changed();
        let again = reload(Some(&path), &current);
        assert!(again.rejected);
        assert_eq!(again.settings, current);
        let summary = again.summary().expect("a problem");
        assert!(
            summary.ends_with("; the previous settings stay"),
            "{summary}"
        );
        assert!(again.log_lines()[0].ends_with("; the previous settings stay"));
    }

    /// The parser says "using the defaults" itself, which is wrong on reload.
    #[test]
    fn a_reload_never_claims_the_defaults() {
        let scratch = Scratch::new("reload-text");
        let newer: &[u8] = br#"{"version": 2}"#;
        let large = vec![b' '; MAX_FILE_BYTES + 1];
        for content in [newer, &large] {
            let (_, parsed) = settings::load(content);
            assert!(parsed[0].text.ends_with(PARSER_SUFFIX), "{}", parsed[0]);
            let path = scratch.file(content);
            let again = reload(Some(&path), &changed());
            for line in again.log_lines().into_iter().chain(again.summary()) {
                assert!(!line.contains("using the defaults"), "{line}");
                assert!(line.ends_with("; the previous settings stay"), "{line}");
            }
            let started = load_at_start(Some(&path)).summary().expect("a problem");
            assert_eq!(
                started.matches("using the defaults").count(),
                1,
                "{started}"
            );
        }
    }

    #[test]
    fn a_directory_in_place_of_the_file_is_one_problem() {
        let scratch = Scratch::new("directory");
        let path = scratch.0.join(FILE_NAME);
        fs::create_dir(&path).expect("a directory");
        let loaded = load_at_start(Some(&path));
        assert!(loaded.rejected);
        assert_eq!(
            loaded.summary().as_deref(),
            Some("settings.json: 1 problem: is a directory, not a file; using the defaults")
        );
        assert_eq!(reload(Some(&path), &changed()).settings, changed());
    }

    #[test]
    fn a_file_that_may_not_be_read_is_one_problem() {
        let scratch = Scratch::new("locked");
        let path = scratch.file(b"{}");
        // Nobody else may open it while this handle lives.
        let holder = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .expect("open");
        let loaded = load_at_start(Some(&path));
        drop(holder);
        assert!(loaded.rejected);
        assert_eq!(loaded.problems.len(), 1);
        assert!(
            loaded.problems[0].text.starts_with("cannot be read: "),
            "{}",
            loaded.problems[0]
        );
    }

    #[test]
    fn no_app_data_is_said() {
        let loaded = load_at_start(None);
        assert!(loaded.rejected);
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.summary().expect("a problem").contains("%APPDATA%"));
        assert_eq!(ensure_file(None), Err(NO_DIRECTORY.to_owned()));
    }

    #[test]
    fn no_more_than_one_byte_over_the_limit_is_read() {
        // An endless source, as a device or a file that keeps growing.
        let read = read_bounded(io::repeat(b' ')).expect("read");
        assert_eq!(read.len(), MAX_FILE_BYTES + 1);

        let scratch = Scratch::new("huge");
        let path = scratch.file(&vec![b' '; 3 * MAX_FILE_BYTES]);
        let bytes = read_file(&path).expect("read").expect("a file");
        assert_eq!(bytes.len(), MAX_FILE_BYTES + 1);
        assert_eq!(
            load_at_start(Some(&path)).summary().as_deref(),
            Some("settings.json: 1 problem: larger than 1 MiB; using the defaults")
        );
    }

    #[test]
    fn a_failing_read_is_an_error() {
        struct Failing;
        impl Read for Failing {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("the disk is gone"))
            }
        }
        let error = read_bounded(Failing).expect_err("fails");
        assert_eq!(error.to_string(), "the disk is gone");
    }

    #[test]
    fn warnings_are_not_counted_and_alone_say_nothing() {
        let warned = br#"{"shortcuts": {"pane.zoom": ["Ctrl+E"]}}"#;
        assert_eq!(summary_of("warned", warned), None);
        let scratch = Scratch::new("warnings");
        let lines = load_at_start(Some(&scratch.file(warned))).log_lines();
        assert_eq!(lines.len(), 1);
        assert!(
            lines[0].starts_with("settings.json: warning: shortcuts.\"pane.zoom\"[0]: 'Ctrl+E'"),
            "{lines:?}"
        );

        let both = br#"{"colour": 1, "menu_bar": 1, "shortcuts": {"pane.zoom": ["Ctrl+E"]}}"#;
        let summary = summary_of("mixed", both).expect("problems");
        assert!(
            summary.starts_with("settings.json: 2 problems, first: colour: unknown key"),
            "{summary}"
        );
        let scratch = Scratch::new("both");
        let lines = load_at_start(Some(&scratch.file(both))).log_lines();
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.contains(": warning: "))
                .count(),
            1
        );
    }

    #[test]
    fn a_cut_off_list_is_not_counted_as_exact() {
        let keys: Vec<String> = (0..150).map(|n| format!("\"k{n}\": 0")).collect();
        let content = format!("{{{}}}", keys.join(", "));
        let summary = summary_of("cut-off", content.as_bytes()).expect("problems");
        assert!(
            summary.starts_with("settings.json: more than 100 problems, first: "),
            "{summary}"
        );
    }

    #[test]
    fn a_summary_is_one_bounded_line() {
        let mut loaded = load_at_start(None);
        loaded.problems[0].text = format!("bad\r\n\u{1b}{}", "ż".repeat(10_000));
        let summary = loaded.summary().expect("a problem");
        assert!(!summary.chars().any(char::is_control), "{summary:?}");
        assert!(summary.ends_with("...; using the defaults"), "{summary}");
        assert!(summary.chars().count() < MAX_DETAIL + 80, "{summary}");
    }

    #[test]
    fn the_settings_become_what_the_application_uses() {
        let system = Path::new(r"C:\Windows\System32");
        let plain = apply(&Settings::default(), system, &Installs::default());
        assert_eq!(plain.shell, super::super::default_shell(system));
        assert_eq!(plain.scrollback, Settings::default().scrollback);
        let close = Chord::parse("Ctrl+Shift+W").expect("a chord");
        assert_eq!(plain.bindings.chords(Command::PaneClose), [close]);

        let other = ShellCommand::new(r"C:\tools\sh.exe", ["-l"]);
        let chord = Chord::parse("Ctrl+Shift+J").expect("a chord");
        let applied = apply(
            &Settings {
                shell: Some(ShellRef::Command(other.clone())),
                scrollback: usize::MAX,
                shortcuts: vec![(Command::PaneClose, vec![chord])],
                ..Settings::default()
            },
            system,
            &Installs::default(),
        );
        assert_eq!(applied.shell, other);
        assert_eq!(applied.scrollback, MAX_SCROLLBACK);
        assert_eq!(applied.bindings.chords(Command::PaneClose), [chord]);
    }

    #[test]
    fn a_new_file_holds_the_defaults_and_loads_cleanly() {
        let scratch = Scratch::new("create");
        let path = scratch.0.join("new").join(FILE_NAME);
        assert_eq!(ensure_file(Some(&path)), Ok(path.clone()));
        assert_eq!(
            fs::read_to_string(&path).expect("read"),
            settings::default_file()
        );
        let loaded = load_at_start(Some(&path));
        assert!(loaded.problems.is_empty(), "{:?}", loaded.problems);
    }

    /// A key that is called like the marker of "no place" keeps its name in
    /// the message.
    #[test]
    fn a_key_called_file_is_named() {
        assert_eq!(
            summary_of("file-key", br#"{"file": 1}"#).as_deref(),
            Some("settings.json: 1 problem: file: unknown key, ignored")
        );
        assert_eq!(
            summary_of("not-an-object", b"[]").as_deref(),
            Some("settings.json: 1 problem: expected an object: { .. }; using the defaults")
        );
    }

    #[test]
    fn an_empty_file_is_no_file_at_start_only() {
        let scratch = Scratch::new("empty");
        let path = scratch.file(b"");
        let started = load_at_start(Some(&path));
        assert_eq!(started.settings, Settings::default());
        assert!(started.problems.is_empty(), "{:?}", started.problems);
        assert!(!started.rejected);
        // It may be a file that is being saved.
        let again = reload(Some(&path), &changed());
        assert!(again.rejected);
        assert_eq!(again.settings, changed());
        assert!(again.summary().is_some());
    }

    #[test]
    fn a_file_of_only_comments_is_taken_as_an_empty_one() {
        let scratch = Scratch::new("comments");
        let path = scratch.file(b"// nothing yet\n/* \"scrollback\": 1 */\n");
        let started = load_at_start(Some(&path));
        assert_eq!(started.settings, Settings::default());
        assert!(started.problems.is_empty(), "{:?}", started.problems);
        let again = reload(Some(&path), &changed());
        assert!(again.rejected);
        assert_eq!(again.settings, changed());
    }

    #[test]
    fn a_key_commented_out_goes_back_to_its_default_on_reload() {
        let scratch = Scratch::new("commented-out");
        let path = scratch.file(b"{\n  // \"scrollback\": 123,\n  \"menu_bar\": false,\n}\n");
        let again = reload(Some(&path), &changed());
        assert!(again.problems.is_empty(), "{:?}", again.problems);
        assert_eq!(again.settings.scrollback, Settings::default().scrollback);
        assert!(!again.settings.menu_bar);
    }

    #[test]
    fn a_file_that_exists_is_never_written() {
        let scratch = Scratch::new("keep");
        for content in [&b""[..], b"{ broken", b"{\"scrollback\": 1}"] {
            let path = scratch.file(content);
            assert_eq!(ensure_file(Some(&path)), Ok(path.clone()));
            assert_eq!(fs::read(&path).expect("read"), content);
            // Also when it appears between the look and the creation, with and
            // without hard links.
            create_file(&path, b"new", |from, to| fs::hard_link(from, to)).expect("linked");
            create_file(&path, b"new", |_, _| Err(io::ErrorKind::Unsupported.into()))
                .expect("written");
            assert_eq!(fs::read(&path).expect("read"), content);
            assert_eq!(names(&scratch.0), [FILE_NAME]);
        }
    }

    #[test]
    fn a_volume_without_hard_links_gets_the_file_in_place() {
        let scratch = Scratch::new("no-links");
        let path = scratch.0.join(FILE_NAME);
        create_file(&path, b"content", |_, _| {
            Err(io::ErrorKind::Unsupported.into())
        })
        .expect("written");
        assert_eq!(fs::read(&path).expect("read"), b"content");
        assert_eq!(names(&scratch.0), [FILE_NAME]);
    }

    #[test]
    fn the_name_appears_only_with_the_whole_content() {
        let scratch = Scratch::new("whole");
        let path = scratch.0.join(FILE_NAME);
        create_file(&path, b"content", |from, to| {
            assert!(!to.exists());
            assert_eq!(fs::read(from).expect("read"), b"content");
            fs::hard_link(from, to)
        })
        .expect("created");
        assert_eq!(fs::read(&path).expect("read"), b"content");
        assert_eq!(names(&scratch.0), [FILE_NAME]);
    }

    #[test]
    fn what_a_killed_run_left_does_no_harm() {
        let scratch = Scratch::new("leftover");
        let path = scratch.0.join(FILE_NAME);
        let leftover = |number: u32| {
            scratch
                .0
                .join(format!("{FILE_NAME}.{}-{number}.tmp", std::process::id()))
        };
        for number in 0..3 {
            fs::write(leftover(number), b"half").expect("write");
        }
        // The names that are taken are passed over and their files kept.
        let next = AtomicU32::new(0);
        let temporary = Temporary::write(&path, b"content", &next).expect("a fourth name");
        assert_eq!(temporary.0, leftover(3));
        drop(temporary);
        assert!(!leftover(3).exists());
        assert_eq!(ensure_file(Some(&path)), Ok(path.clone()));
        assert_eq!(
            fs::read_to_string(&path).expect("read"),
            settings::default_file()
        );
        assert!(load_at_start(Some(&path)).problems.is_empty());
        for number in 0..3 {
            assert_eq!(fs::read(leftover(number)).expect("kept"), b"half");
        }
        assert_eq!(names(&scratch.0).len(), 4);
    }

    #[test]
    fn creating_at_the_same_time_leaves_one_whole_file() {
        let scratch = Scratch::new("race");
        for round in 0..20 {
            let path = scratch.0.join(format!("{round}")).join(FILE_NAME);
            std::thread::scope(|scope| {
                for _ in 0..4 {
                    scope.spawn(|| {
                        assert_eq!(ensure_file(Some(&path)), Ok(path.clone()));
                        // Whoever is told that it is there finds all of it.
                        assert_eq!(
                            fs::read_to_string(&path).expect("read"),
                            settings::default_file()
                        );
                    });
                }
            });
            assert_eq!(names(path.parent().expect("a directory")), [FILE_NAME]);
        }
    }

    #[test]
    fn a_file_that_cannot_be_made_is_an_error() {
        let scratch = Scratch::new("cannot");
        let path = scratch.0.join(FILE_NAME);
        fs::create_dir(&path).expect("a directory");
        let error = ensure_file(Some(&path)).expect_err("a directory");
        assert!(error.ends_with("is a directory, not a file"), "{error}");
        // A file where the directory should be.
        let blocker = scratch.0.join("blocker");
        fs::write(&blocker, b"").expect("write");
        let error = ensure_file(Some(&blocker.join(FILE_NAME))).expect_err("no directory");
        assert!(error.starts_with("creating "), "{error}");
    }
}
