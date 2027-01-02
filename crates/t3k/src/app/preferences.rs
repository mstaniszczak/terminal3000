//! The settings in force, the file they come from and the editor it is opened
//! in. Nothing here shows or logs anything: what a file has wrong comes back as
//! text.

use std::path::{Path, PathBuf};

use t3k_core::command;
use t3k_core::keys::Bindings;
use t3k_core::layout::ShellRef;
use t3k_core::settings::ResolveError;
use t3k_core::settings::{ConfirmClose, Settings};
use t3k_core::{Palette, ShellCommand};

use super::commands::ChromeOptions;
use super::config::{self, Installs, Loaded};
use super::keymap;
use crate::platform::shell;

/// Most requests an [`Editor::Recorded`] keeps.
const MAX_RECORDED: usize = 64;
const NO_FILE: &str = "this window was started without a settings file";

/// What opens the settings file.
#[derive(Debug, Clone)]
pub enum Editor {
    /// The editor of the user.
    System,
    /// Nothing is started; the files asked for are kept here.
    Recorded(Vec<PathBuf>),
}

/// Where the settings come from.
#[derive(Debug, Clone)]
enum Source {
    /// The defaults of the program; no file is read, written or opened.
    BuiltIn,
    /// The settings file; `None` if there is no place for one.
    File(Option<PathBuf>),
}

#[derive(Debug, Clone)]
pub struct Preferences {
    source: Source,
    editor: Editor,
    system_directory: PathBuf,
    installs: Installs,
    current: Settings,
    bindings: Bindings,
    /// What a new tab runs: that of the settings, unless one was forced.
    shell: ShellCommand,
    forced_shell: Option<ShellCommand>,
    scrollback: usize,
    /// The one line about the file as it was last read, if it had problems.
    summary: Option<String>,
    /// All its problems and warnings.
    log_lines: Vec<String>,
}

impl Preferences {
    fn new(
        source: Source,
        editor: Editor,
        system_directory: &Path,
        installs: Installs,
        settings: Settings,
        (mut summary, mut log_lines, rejected): (Option<String>, Vec<String>, bool),
    ) -> Self {
        let applied = config::apply(&settings, system_directory, &installs);
        let problem = applied.shell_problem.as_deref();
        config::report_shell(problem, rejected, &mut summary, &mut log_lines);
        Self {
            source,
            editor,
            system_directory: system_directory.to_owned(),
            installs,
            current: settings,
            bindings: applied.bindings,
            shell: applied.shell,
            forced_shell: None,
            scrollback: applied.scrollback,
            summary,
            log_lines,
        }
    }

    /// Where the programs of Windows are.
    pub(super) fn system_directory(&self) -> &Path {
        &self.system_directory
    }

    /// The defaults of the program, for a window without a settings file. Such
    /// a window is one of the developer commands, which closes without asking.
    pub fn built_in(editor: Editor, system_directory: &Path) -> Self {
        Self::new(
            Source::BuiltIn,
            editor,
            system_directory,
            Installs::default(),
            Settings {
                confirm_close: ConfirmClose::Never,
                ..Settings::default()
            },
            (None, Vec::new(), false),
        )
    }

    /// Reads the settings file at `path` as the program starts.
    pub fn load(path: Option<PathBuf>, editor: Editor, system_directory: &Path) -> Self {
        let installs = Installs::of_this_system();
        Self::load_with(path, editor, system_directory, installs)
    }

    /// [`Preferences::load`] on a machine with its programs in `installs`.
    fn load_with(
        path: Option<PathBuf>,
        editor: Editor,
        system_directory: &Path,
        installs: Installs,
    ) -> Self {
        let loaded = config::load_at_start(path.as_deref());
        let said = (loaded.summary(), loaded.log_lines(), loaded.rejected);
        Self::new(
            Source::File(path),
            editor,
            system_directory,
            installs,
            loaded.settings,
            said,
        )
    }

    /// Makes new tabs run `shell`, whatever the settings say.
    pub fn force_shell(&mut self, shell: ShellCommand) {
        self.shell = shell.clone();
        self.forced_shell = Some(shell);
    }

    /// Unbinds every command that is not the pane's own, so that its chords go
    /// to the program: for the fixed grid, which has no tabs and takes no new
    /// panes.
    pub fn only_pane_shortcuts(&mut self) {
        let unbound: Vec<_> = command::table()
            .iter()
            .filter(|&&(command, _)| keymap::pane_action(command).is_none())
            .map(|&(command, _)| (command, Vec::new()))
            .collect();
        self.bindings = Bindings::new(&unbound);
    }

    /// Reads the file again. A file that is not taken leaves the settings in
    /// force, and says why in [`Preferences::summary`].
    pub fn reload(&mut self) -> Result<(), String> {
        let Source::File(path) = &self.source else {
            return Err(NO_FILE.to_owned());
        };
        let loaded: Loaded = config::reload(path.as_deref(), &self.current);
        self.summary = loaded.summary();
        self.log_lines = loaded.log_lines();
        let applied = config::apply(&loaded.settings, &self.system_directory, &self.installs);
        let problem = applied.shell_problem.as_deref();
        config::report_shell(
            problem,
            loaded.rejected,
            &mut self.summary,
            &mut self.log_lines,
        );
        self.current = loaded.settings;
        self.bindings = applied.bindings;
        self.shell = self.forced_shell.clone().unwrap_or(applied.shell);
        self.scrollback = applied.scrollback;
        Ok(())
    }

    /// Opens the settings file in the editor, after creating it with the
    /// defaults if there is none. `on_failure` is told, from another thread,
    /// that no editor could be started.
    pub fn open(&mut self, on_failure: impl FnOnce(String) + Send + 'static) -> Result<(), String> {
        let Source::File(path) = &self.source else {
            return Err(NO_FILE.to_owned());
        };
        let file = config::ensure_file(path.as_deref())?;
        match &mut self.editor {
            Editor::System => shell::open_in_editor(&file, on_failure),
            Editor::Recorded(requests) => {
                if requests.len() < MAX_RECORDED {
                    requests.push(file);
                }
                Ok(())
            }
        }
    }

    /// The command of a shell that is asked for by name or given as it is.
    pub fn resolve_shell(&self, shell: &ShellRef) -> Result<ShellCommand, ResolveError> {
        self.current.resolve(shell, |program| {
            config::find_shell(&self.system_directory, &self.installs, program)
        })
    }

    pub fn settings(&self) -> &Settings {
        &self.current
    }

    pub fn bindings(&self) -> &Bindings {
        &self.bindings
    }

    pub fn shell(&self) -> &ShellCommand {
        &self.shell
    }

    /// Lines of history of a new pane.
    pub fn scrollback(&self) -> usize {
        self.scrollback
    }

    pub fn chrome_options(&self) -> ChromeOptions {
        ChromeOptions {
            tab_bar: self.current.tab_bar,
            pane_header: self.current.pane_header,
        }
    }

    /// Whether a new pane's shell gets the hook that reports where it is.
    pub fn shell_integration(&self) -> bool {
        self.current.shell_integration
    }

    /// Whether programs in a new pane may turn on the keyboard protocol.
    pub fn kitty_keyboard(&self) -> bool {
        self.current.kitty_keyboard
    }

    pub fn menu_bar(&self) -> bool {
        self.current.menu_bar
    }

    /// The size of the text of the panes, in points.
    pub fn font_size(&self) -> u32 {
        self.current.font_size
    }

    /// The family of the font of the panes, one that they can be drawn in;
    /// `None` for the built-in one.
    pub fn font_family(&self) -> Option<&str> {
        self.current.font_family.as_deref()
    }

    /// The colours of the panes.
    pub fn palette(&self) -> Palette {
        self.current.colors
    }

    pub fn summary(&self) -> Option<&str> {
        self.summary.as_deref()
    }

    pub fn log_lines(&self) -> &[String] {
        &self.log_lines
    }

    /// What a recording editor was asked to open.
    pub fn editor_requests(&self) -> &[PathBuf] {
        match &self.editor {
            Editor::System => &[],
            Editor::Recorded(requests) => requests,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use t3k_core::command::Command;
    use t3k_core::settings::{PaneHeader, TabBar};

    use super::*;

    const SYSTEM: &str = r"C:\Windows\System32";
    const CHANGED: &[u8] = br#"{
        "shell": { "program": "C:\\a\\shell.exe", "args": ["-x"] },
        "scrollback": 123,
        "tab_bar": "auto",
        "pane_header": "never",
        "menu_bar": false,
        "shortcuts": { "tab.new": ["Ctrl+Shift+J"] }
    }"#;

    /// A directory of one test, removed when the test ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let directory = std::env::temp_dir().join(format!(
                "t3k-preferences-test-{}-{name}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&directory);
            fs::create_dir_all(&directory).expect("a scratch directory");
            Self(directory)
        }

        fn file(&self) -> PathBuf {
            self.0.join("settings.json")
        }

        fn write(&self, content: &[u8]) {
            fs::write(self.file(), content).expect("write");
        }

        fn load(&self) -> Preferences {
            Preferences::load(
                Some(self.file()),
                Editor::Recorded(Vec::new()),
                Path::new(SYSTEM),
            )
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn new_tab_keys(preferences: &Preferences) -> String {
        let chords = preferences.bindings().chords(Command::TabNew);
        chords.iter().map(ToString::to_string).collect()
    }

    fn assert_changed(preferences: &Preferences) {
        assert_eq!(preferences.shell().program, Path::new(r"C:\a\shell.exe"));
        assert_eq!(preferences.shell().args, ["-x"]);
        assert_eq!(preferences.scrollback(), 123);
        assert_eq!(
            preferences.chrome_options(),
            ChromeOptions {
                tab_bar: TabBar::Auto,
                pane_header: PaneHeader::Never,
            }
        );
        assert!(!preferences.menu_bar());
        assert_eq!(new_tab_keys(preferences), "Ctrl+Shift+J");
    }

    fn assert_defaults(preferences: &Preferences) {
        assert_eq!(
            preferences.shell(),
            &super::super::default_shell(Path::new(SYSTEM))
        );
        assert_eq!(preferences.scrollback(), Settings::default().scrollback);
        assert_eq!(preferences.chrome_options(), ChromeOptions::default());
        assert!(preferences.menu_bar());
        assert_eq!(new_tab_keys(preferences), "Ctrl+Shift+T");
    }

    /// A window without a settings file is one of the developer commands, whose
    /// scripts and measurements close live panes.
    #[test]
    fn built_in_preferences_close_without_asking() {
        let preferences = Preferences::built_in(Editor::Recorded(Vec::new()), Path::new(r"C:\s"));
        assert_eq!(preferences.settings().confirm_close, ConfirmClose::Never);
        assert_eq!(Settings::default().confirm_close, ConfirmClose::Alive);
    }

    #[test]
    fn a_window_without_a_file_reads_and_opens_none() {
        let mut preferences =
            Preferences::built_in(Editor::Recorded(Vec::new()), Path::new(SYSTEM));
        assert_defaults(&preferences);
        assert_eq!(preferences.reload(), Err(NO_FILE.to_owned()));
        assert_eq!(preferences.open(|_| {}), Err(NO_FILE.to_owned()));
        assert!(preferences.editor_requests().is_empty());
    }

    #[test]
    fn the_fixed_grid_keeps_only_the_shortcuts_of_a_pane() {
        let mut preferences =
            Preferences::built_in(Editor::Recorded(Vec::new()), Path::new(SYSTEM));
        preferences.only_pane_shortcuts();
        let bound: Vec<&str> = command::table()
            .iter()
            .filter(|&&(command, _)| !preferences.bindings().chords(command).is_empty())
            .map(|(_, info)| info.id)
            .collect();
        assert_eq!(
            bound,
            [
                "copy",
                "paste",
                "scroll.page-up",
                "scroll.page-down",
                "scroll.top",
                "scroll.bottom",
            ]
        );
    }

    #[test]
    fn the_file_is_applied_at_start() {
        let scratch = Scratch::new("applied");
        scratch.write(CHANGED);
        let preferences = scratch.load();
        assert_changed(&preferences);
        assert_eq!(preferences.summary(), None);
        assert!(preferences.log_lines().is_empty());
    }

    #[test]
    fn a_broken_file_at_start_gives_the_defaults_and_says_so() {
        let scratch = Scratch::new("broken");
        scratch.write(b"{ \"scrollback\": ");
        let preferences = scratch.load();
        assert_defaults(&preferences);
        let summary = preferences.summary().expect("said");
        assert!(summary.starts_with("settings.json: 1 problem"), "{summary}");
        assert_eq!(preferences.log_lines().len(), 1);
    }

    #[test]
    fn a_reload_takes_an_edit_and_keeps_it_over_a_broken_one() {
        let scratch = Scratch::new("reload");
        let mut preferences = scratch.load();
        assert_defaults(&preferences);

        scratch.write(CHANGED);
        preferences.reload().expect("read");
        assert_changed(&preferences);
        assert_eq!(preferences.summary(), None);

        scratch.write(b"not json");
        preferences.reload().expect("read");
        assert_changed(&preferences);
        let summary = preferences.summary().expect("said");
        assert!(summary.ends_with("the previous settings stay"), "{summary}");

        scratch.write(b"{}");
        preferences.reload().expect("read");
        assert_defaults(&preferences);
        assert_eq!(preferences.summary(), None);
        assert!(preferences.log_lines().is_empty());
    }

    #[test]
    fn a_shell_that_is_not_there_is_what_the_user_is_told() {
        let scratch = Scratch::new("no-pwsh");
        let load = || {
            Preferences::load_with(
                Some(scratch.file()),
                Editor::Recorded(Vec::new()),
                Path::new(SYSTEM),
                // Nothing is installed there.
                Installs {
                    program_files: Some(scratch.0.clone()),
                    local_app_data: Some(scratch.0.clone()),
                },
            )
        };
        let told = |preferences: &Preferences| {
            let summary = preferences.summary().expect("said");
            assert!(
                summary.starts_with("settings.json: shell: pwsh.exe was not found in "),
                "{summary}"
            );
            assert!(summary.ends_with("; using the default shell"), "{summary}");
            // The other problem and this one.
            assert_eq!(preferences.log_lines().len(), 2);
            assert_eq!(
                preferences.shell(),
                &super::super::default_shell(Path::new(SYSTEM))
            );
        };
        scratch.write(br#"{"shell": "pwsh", "colour": 1}"#);
        let mut preferences = load();
        told(&preferences);
        preferences.reload().expect("read");
        told(&preferences);
        // A file that is not taken changes nothing, and that is said.
        scratch.write(b"not json");
        preferences.reload().expect("read");
        let summary = preferences.summary().expect("said");
        assert!(summary.ends_with("the previous settings stay"), "{summary}");
        assert_eq!(preferences.log_lines().len(), 2);
    }

    #[test]
    fn a_forced_shell_stays_over_a_reload() {
        let scratch = Scratch::new("forced");
        let mut preferences = scratch.load();
        let forced = ShellCommand::new(r"C:\forced.exe", Vec::<String>::new());
        preferences.force_shell(forced.clone());
        assert_eq!(preferences.shell(), &forced);
        scratch.write(CHANGED);
        preferences.reload().expect("read");
        assert_eq!(preferences.shell(), &forced);
        assert_eq!(preferences.scrollback(), 123);
    }

    #[test]
    fn opening_creates_a_missing_file_and_records_it() {
        let scratch = Scratch::new("open");
        let mut preferences = scratch.load();
        assert!(!scratch.file().exists());
        preferences.open(|_| {}).expect("opened");
        assert!(scratch.file().is_file());
        assert_eq!(preferences.editor_requests(), [scratch.file()]);
        // The created file is the defaults.
        preferences.reload().expect("read");
        assert_defaults(&preferences);
        assert_eq!(preferences.summary(), None);
    }

    #[test]
    fn a_file_that_cannot_be_created_is_an_error() {
        let scratch = Scratch::new("no-file");
        fs::create_dir_all(scratch.file()).expect("a directory in its place");
        let mut preferences = scratch.load();
        let error = preferences.open(|_| {}).expect_err("refused");
        assert!(error.contains("directory"), "{error}");
        assert!(preferences.editor_requests().is_empty());
    }
}
