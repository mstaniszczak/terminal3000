//! The session: what is open is written to a file beside the settings when the
//! program ends and, while it runs, a while after something happened; the next
//! start opens it again. What the file holds and when it is written is decided
//! in [`t3k_core::session`]; the file itself is read and written here.
//!
//! It is kept only while `restore_session` is on, only by the program that
//! serves the name and does not run as administrator, only in a run that was
//! started plainly, and only where [`App::keep_session`] was asked for. A run
//! that a command started, or that was told not to restore, never touches the
//! file.
//!
//! The file says which shell and which folder a pane had, and nothing it says
//! can run anything else: a line to run is dropped, and a program written out
//! is started only if the settings have that very command as a shell.
//!
//! A restore that gives a pane the default shell in place of what the file says
//! would lose that at the next write, so it first keeps a copy of the file.
//!
//! Threads: the writes while the program runs are made on a thread each, one at
//! a time, which ends with its write. The next write, and the end of the
//! program, wait for it. The last write, and the one as the logon session ends,
//! are made on the UI thread: nothing is left to hold up by then, and they have
//! to be done before the program is stopped.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use t3k_core::command::Command;
use t3k_core::directory::Directory;
use t3k_core::layout::{Layout, Node, Problem, ShellRef};
use t3k_core::model::{PaneFacts, PaneId};
use t3k_core::session::{self, Held, Later, Leaving, SessionEnd};
use t3k_core::settings::{ResolveError, Settings};
use t3k_core::{ShellCommand, StartDirectory};

use super::App;
use super::layouts::{Told, facts_as, launches, written_shell};
use super::panes::asked_for;
use super::requests::{Folder, PaneLaunch, pane_launch};
use crate::cli::layout_files::{self, Temporary};
use crate::log;
use crate::platform::files;
use crate::platform::hub::HubNotifier;

/// The file beside the settings file.
const FILE_NAME: &str = "session.json";
/// The names a file that is not taken is put out of the way under.
const REJECTED: &str = "session.rejected";
/// The names of the copies of a file from which a restore replaced a shell.
const BEFORE: &str = "session.before";
/// How many names each of the two has: the first, then `-2` to this number.
const KEPT_NAMES: u32 = 20;
/// How long after something happened the session is written while the program
/// runs.
const SAVE_AFTER: Duration = Duration::from_secs(30);
/// Longest part of a message that says what is wrong with the file.
const MAX_WHY: usize = 160;

/// The session file that goes with the settings file `settings`.
pub fn file_beside(settings: &Path) -> PathBuf {
    settings.with_file_name(FILE_NAME)
}

/// A session that was read.
pub(super) struct Reopened {
    pub(super) layout: Box<Layout>,
    /// One for each pane, window by window and tab by tab in reading order.
    pub(super) launches: Vec<PaneLaunch>,
    /// The panes, by their number in that order, that get the default shell
    /// in place of what the file says, and what is to be said over each.
    pub(super) replaced: Vec<(usize, String)>,
}

/// A file that is not taken.
pub(super) struct Rejected {
    pub(super) message: String,
    /// False if the file could not be put out of the way: then nothing may be
    /// written over it.
    pub(super) keep: bool,
}

/// What a start finds in the session file.
pub(super) enum Found {
    Nothing,
    Session(Reopened),
    Rejected(Rejected),
}

/// What is said over a pane whose shell the file said is not one of the
/// settings.
const REPLACED: &str = "the session names a program that your settings do not have as a shell; \
                        the default shell was started instead";
/// Longest part of a profile name in a message.
const MAX_PROFILE: usize = 40;

/// What is said over a pane whose profile, `name`, the settings do not have.
fn removed_profile(name: &str) -> String {
    // The name is what the file says.
    let mut chars = name.chars().filter(|&c| !t3k_core::disturbs(c));
    let mut short: String = chars.by_ref().take(MAX_PROFILE).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    format!(
        "the session names the profile \"{short}\", which your settings do not have; the default \
         shell was started instead"
    )
}

/// What is said of a file that a start does not open.
const NOT_RESTORED: &str = "the session was not restored";
/// What is said of a file that a run would replace and cannot read.
const UNREADABLE: &str = "the old session.json cannot be read";

/// The text of the file at `file` and its layout, `None` if there is none, or
/// why it cannot be taken.
fn read(file: &Path, settings: &Settings) -> Result<Option<(String, Layout)>, String> {
    match fs::metadata(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        // Anything else is for the reading to find.
        _ => {}
    }
    let text = layout_files::read(file).map_err(|why| {
        // The reason first: which file it is goes without saying.
        let named = format!("{}: ", file.display());
        why.strip_prefix(&named).map_or(why.clone(), str::to_owned)
    })?;
    let layout = session::read(text.as_bytes(), settings).map_err(|problems| said(&problems))?;
    Ok(Some((text, layout)))
}

/// Reads the session file at `file`. `own` says the shell of a pane that names
/// none, and `resolve` the command of a shell.
pub(super) fn load(
    file: &Path,
    settings: &Settings,
    own: &PaneLaunch,
    resolve: impl Fn(&ShellRef) -> Result<ShellCommand, ResolveError>,
) -> Found {
    let why = match read(file, settings) {
        Ok(None) => return Found::Nothing,
        Err(why) => why,
        Ok(Some((text, mut layout))) => {
            let mut replaced = only_known_shells(&mut layout, settings, own, &resolve);
            match launches(&layout, own, &resolve) {
                Err(failure) => said(&failure.problems),
                Ok(mut launches) => {
                    for launch in &mut launches {
                        // A command that is still written out is a shell of
                        // the settings.
                        launch.program = false;
                        launch.folder = restored_folder(std::mem::take(&mut launch.folder));
                    }
                    if !replaced.is_empty() {
                        keep_before(file, text.as_bytes(), &mut replaced);
                    }
                    return Found::Session(Reopened {
                        layout: Box::new(layout),
                        launches,
                        replaced,
                    });
                }
            }
        }
    };
    Found::Rejected(reject(file, &why, NOT_RESTORED))
}

/// Puts aside a file that was read and then could not be opened.
pub(super) fn not_opened(file: &Path, why: &str) -> Rejected {
    reject(file, why, NOT_RESTORED)
}

/// The folder of a restored pane: where its shell was, which is used if it is
/// still there. A folder that is asked for, as a layout does, stops the shell
/// if it is gone, and a session must not leave a window with nothing in it.
fn restored_folder(folder: Folder) -> Folder {
    let Folder::Asked(cwd) = folder else {
        return folder;
    };
    match asked_for(&cwd) {
        Some(StartDirectory::Required(directory)) => Folder::OfPane(directory),
        Some(StartDirectory::Linux(path)) => Folder::OfPaneInWsl(path),
        _ => Folder::Unsaid,
    }
}

/// The name the settings have for `shell`: that of one of their profiles, or of
/// a built-in one.
fn name_of(
    shell: &ShellCommand,
    settings: &Settings,
    resolve: impl Fn(&ShellRef) -> Result<ShellCommand, ResolveError>,
) -> Option<String> {
    // That of `shell` in the settings before others of the same command.
    let of_settings = match &settings.shell {
        Some(ShellRef::Profile(name)) => Some(name.clone()),
        _ => None,
    };
    let distribution = match shell.args.as_slice() {
        [option, name] if option == "-d" => Some(format!("wsl:{name}")),
        _ => None,
    };
    of_settings
        .into_iter()
        .chain(settings.profiles.keys().cloned())
        .chain(["powershell", "cmd", "wsl", "pwsh"].map(str::to_owned))
        .chain(distribution)
        .find(|name| {
            let named = ShellRef::Profile(name.clone());
            resolve(&named).is_ok_and(|command| command == *shell)
        })
}

/// Takes out of `layout` every written-out command that is not a shell of the
/// settings, and every profile that they do not have: its pane gets the default
/// shell, in its folder if that one can be started there. Returns the numbers,
/// in reading order, of the panes changed, and what is to be said of each.
fn only_known_shells(
    layout: &mut Layout,
    settings: &Settings,
    own: &PaneLaunch,
    resolve: &impl Fn(&ShellRef) -> Result<ShellCommand, ResolveError>,
) -> Vec<(usize, String)> {
    let known = |command: &ShellCommand| {
        *command == own.shell
            || matches!(&settings.shell, Some(ShellRef::Command(set)) if set == command)
            || name_of(command, settings, resolve).is_some()
    };
    let mut replaced = Vec::new();
    let mut number = 0;
    // The panes, the next one last.
    let windows = layout.windows.iter_mut();
    let mut nodes: Vec<&mut Node> = windows
        .flat_map(|window| &mut window.tabs)
        .map(|tab| &mut tab.root)
        .collect();
    nodes.reverse();
    while let Some(node) = nodes.pop() {
        match node {
            Node::Split { children, .. } => {
                nodes.extend(children.iter_mut().rev().map(|child| &mut child.node));
            }
            Node::Pane(pane) => {
                let why = match &pane.shell {
                    Some(ShellRef::Command(command)) if !known(command) => {
                        Some(REPLACED.to_owned())
                    }
                    Some(ShellRef::Profile(name)) if settings.check_profile(name).is_err() => {
                        Some(removed_profile(name))
                    }
                    _ => None,
                };
                if let Some(why) = why {
                    pane.shell = None;
                    if pane_launch(pane, own, resolve, None).is_err() {
                        pane.cwd = None;
                    }
                    replaced.push((number, why));
                }
                number += 1;
            }
        }
    }
    replaced
}

/// The first of `problems` and how many more there are.
fn said(problems: &[Problem]) -> String {
    let Some(first) = problems.first() else {
        return "it cannot be opened".to_owned();
    };
    match problems.len() - 1 {
        0 => first.to_string(),
        more => format!("{first} (and {more} more)"),
    }
}

/// Puts a file that is not taken out of the way, so that the next write does
/// not take its place. `what` is what is said of it.
fn reject(file: &Path, why: &str, what: &str) -> Rejected {
    log::record(&format!("{}: {what}: {why}", file.display()));
    let why = shortened(why);
    match put_aside(file, REJECTED, "rejected files") {
        Ok(kept) => {
            let kept = name_in_folder(&kept);
            Rejected {
                message: format!("{what}; the file is kept as {kept}: {why}"),
                keep: true,
            }
        }
        Err(error) => {
            log::record(&format!(
                "{}: could not be renamed: {error}",
                file.display()
            ));
            Rejected {
                message: format!(
                    "{what}; the session will not be saved, as {FILE_NAME} cannot be renamed \
                     ({error}): {why}"
                ),
                keep: false,
            }
        }
    }
}

/// `why` as far as a message has room for it.
fn shortened(why: &str) -> String {
    why.chars()
        .take(MAX_WHY)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn name_in_folder(file: &Path) -> std::borrow::Cow<'_, str> {
    file.file_name().unwrap_or_default().to_string_lossy()
}

/// Keeps `bytes`, as they were read from the session file at `file`, in a file
/// beside it that is not written again, and says before each of the messages in
/// `replaced` what became of that: a pane shows one line, cut at its width.
fn keep_before(file: &Path, bytes: &[u8], replaced: &mut [(usize, String)]) {
    let copied = Temporary::write(file, bytes)
        .and_then(|copy| put_aside(copy.path(), BEFORE, "earlier copies"));
    let became = match copied {
        Ok(kept) => format!("a copy is kept as {}", name_in_folder(&kept)),
        Err(error) => {
            log::record(&format!(
                "{}: no copy could be kept: {error}",
                file.display()
            ));
            let why = shortened(&error.to_string());
            format!("no copy of the session could be kept ({why})")
        }
    };
    for (_, message) in replaced {
        *message = format!("{became}: {message}");
    }
}

/// Renames `file` to the first of the names of `stem` beside it that nothing
/// has. `taken` says what has them when all are.
fn put_aside(file: &Path, stem: &str, taken: &str) -> io::Result<PathBuf> {
    // Not a folder that someone put there.
    if !fs::metadata(file)?.is_file() {
        return Err(io::Error::other("it is not a file"));
    }
    let mut number = 1;
    loop {
        let name = match number {
            1 => format!("{stem}.json"),
            _ => format!("{stem}-{number}.json"),
        };
        let kept = file.with_file_name(name);
        match files::rename(file, &kept, false) {
            Ok(()) => return Ok(kept),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if number == KEPT_NAMES {
                    return Err(io::Error::other(format!(
                        "{KEPT_NAMES} {taken} are there already"
                    )));
                }
                number += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Writes `text` in one step: what is there stays if this fails.
fn write(file: &Path, text: &str) -> Result<(), String> {
    layout_files::write(file, text, true, true)
        .map_err(|error| format!("the session was not saved: {error}"))
}

fn remove(file: &Path) -> Result<(), String> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(format!(
            "{}: the session could not be removed: {error}",
            file.display()
        )),
        _ => Ok(()),
    }
}

/// What the file is left with when the last window has closed.
enum Last {
    Keep(Result<Option<String>, String>),
    Forget,
}

/// The session as the running program keeps it.
pub(super) struct Keeper {
    file: PathBuf,
    held: Held,
    later: Later,
    /// Said by the command that closes the last window, or all, before it
    /// does.
    last: Option<Last>,
    /// What was last given to be written.
    written: Option<String>,
    writer: Option<JoinHandle<bool>>,
    /// The last write while the program ran failed, which was said.
    failing: bool,
    /// Why the file does not hold what it should after the end.
    failure: Option<String>,
    /// This run has read the file, or looked whether it can be read.
    checked: bool,
    /// The file is not to be written: it cannot be read or put aside.
    off: bool,
    /// What the file cannot say, as it was last logged.
    warned: Vec<String>,
    /// Whether the name was still served when the end wrote the session.
    #[cfg(test)]
    written_while_served: Option<bool>,
}

impl Keeper {
    fn new(file: PathBuf, read: bool) -> Self {
        Self {
            file,
            held: Held::default(),
            later: Later::default(),
            last: None,
            written: None,
            writer: None,
            failing: false,
            failure: None,
            checked: read,
            off: false,
            warned: Vec::new(),
            #[cfg(test)]
            written_while_served: None,
        }
    }

    /// Whether `warnings` are others than the last ones, which they replace.
    fn news(&mut self, warnings: Vec<String>) -> Option<&[String]> {
        if warnings == self.warned {
            return None;
        }
        self.warned = warnings;
        Some(&self.warned)
    }

    /// Waits for the write that runs, if one does.
    fn join(&mut self) {
        let Some(writer) = self.writer.take() else {
            return;
        };
        // A panic is in the panic log; the file is as before the write.
        self.failing = !writer.join().unwrap_or(false);
        if self.failing {
            self.written = None;
        } else {
            // The file holds what was given, whatever failed before.
            self.failure = None;
        }
    }

    /// Writes `text` on a thread of its own; `tell` hears of a failure.
    fn write_aside(&mut self, text: String, tell: Option<HubNotifier>) {
        let file = self.file.clone();
        self.written = Some(text.clone());
        let writer = thread::Builder::new()
            .name("session".to_owned())
            .spawn(move || match write(&file, &text) {
                Ok(()) => true,
                Err(error) => {
                    // Nobody to tell: it was said when the writes began to
                    // fail, and is not logged again and again.
                    if let Some(tell) = tell {
                        tell.tell(error);
                    }
                    false
                }
            });
        match writer {
            Ok(writer) => self.writer = Some(writer),
            Err(error) => {
                log::record(&format!("the session was not saved: no thread: {error}"));
                self.written = None;
            }
        }
    }

    /// Writes `text` here and now.
    fn write_now(&mut self, text: &str) {
        self.join();
        match write(&self.file, text) {
            Ok(()) => {
                self.written = Some(text.to_owned());
                self.failing = false;
                self.failure = None;
            }
            Err(error) => {
                log::record(&error);
                self.written = None;
                self.failure = Some(error);
            }
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.join();
    }
}

/// The shell of a pane as a session names it where a layout would name none:
/// the pane gets the same one whatever the default shell then is. A name if the
/// settings have one for it, else the command written out; `None` for a program
/// on a network share, which a file cannot name.
fn named_shell(
    shell: &ShellCommand,
    settings: &Settings,
    resolve: impl Fn(&ShellRef) -> Result<ShellCommand, ResolveError>,
) -> Option<ShellRef> {
    let named = name_of(shell, settings, resolve).map(ShellRef::Profile);
    named.or_else(|| {
        let path = shell.program.as_os_str().as_encoded_bytes();
        let share = matches!(path, [b'\\' | b'/', b'\\' | b'/', ..]);
        (!share).then(|| ShellRef::Command(shell.clone()))
    })
}

/// What the session says of an open pane: its shell and its folder, never a
/// line to run. A program that ran instead of a shell is not run again:
/// `default` is named for it. Also what cannot be said.
fn pane_facts(
    launch: &PaneLaunch,
    current: Option<&Directory>,
    default: &ShellCommand,
    settings: &Settings,
    resolve: impl Fn(&ShellRef) -> Result<ShellCommand, ResolveError>,
) -> (PaneFacts, Option<String>) {
    let instead;
    let launch = if launch.program {
        instead = PaneLaunch {
            folder: launch.folder.clone(),
            ..PaneLaunch::shell(default.clone())
        };
        &instead
    } else {
        launch
    };
    let shell = match written_shell(launch, default, settings) {
        // The profile it was opened with, whatever that is by now.
        Some(profile @ ShellRef::Profile(_)) => Some(profile),
        _ => named_shell(&launch.shell, settings, resolve),
    };
    let (mut facts, warning) = facts_as(launch, current, shell, settings);
    facts.run = None;
    (facts, warning)
}

impl App {
    /// Keeps the session in `file` from now on, while the settings ask for it.
    /// `read` is whether this run has read the file already.
    pub(super) fn keep_session(&mut self, file: PathBuf, read: bool) {
        self.session = Some(Keeper::new(file, read));
    }

    /// The keeper, while the settings ask for the session to be kept.
    fn keeper(&mut self) -> Option<&mut Keeper> {
        let wanted = self.prefs.settings().restore_session;
        self.session.as_mut().filter(|keeper| wanted && !keeper.off)
    }

    /// Before this run first writes or removes a file that it has not read:
    /// puts aside one that cannot be read, which would be lost. Returns what is
    /// to be said of it.
    pub(super) fn check_session(&mut self) -> Option<String> {
        let settings = self.prefs.settings();
        let keeper = self.session.as_mut()?;
        if !settings.restore_session || keeper.checked {
            return None;
        }
        keeper.checked = true;
        let why = read(&keeper.file, settings).err()?;
        let rejected = reject(&keeper.file, &why, UNREADABLE);
        keeper.off = !rejected.keep;
        Some(rejected.message)
    }

    /// Says over the panes of a restored session what did not come back as it
    /// was.
    pub(super) fn tell_restored(&mut self, told: Told) {
        for (pane, why) in told.replaced {
            if let Some(window) = self.window_of(pane) {
                self.in_window(window, |app| app.show_error(pane, why));
            }
        }
        if let Some(lost) = told.lost {
            self.in_front(|app| app.show_error(app.win.focus, lost));
        }
    }

    /// [`App::check_session`], with what it says shown over a pane.
    pub(super) fn check_session_aloud(&mut self) {
        if let Some(message) = self.check_session() {
            self.in_front(|app| app.show_error(app.win.focus, message));
        }
    }

    /// Something happened that may have changed what is open.
    pub(super) fn stir_session(&mut self) {
        if let Some(keeper) = self.keeper() {
            keeper.later.stir();
        }
    }

    /// The user is at work: whatever was said of the end of the logon session,
    /// it did not end.
    pub(super) fn keep_session_on(&mut self) {
        if let Some(keeper) = &mut self.session {
            keeper.held.release();
        }
    }

    /// Writes the session if it is time to, and says when to be asked again.
    pub(super) fn session_tick(&mut self, now: Instant) -> Option<Instant> {
        if self.keeper()?.later.take_due(now, SAVE_AFTER) {
            self.save_session_aside();
        }
        let keeper = self.keeper()?;
        // The write may have asked to be made later: this sets the time for it.
        // Nothing is due at once, so nothing is taken.
        let _ = keeper.later.take_due(now, SAVE_AFTER);
        keeper.later.deadline()
    }

    /// Writes what is open on a thread, unless that is in the file already.
    fn save_session_aside(&mut self) {
        let Some(keeper) = self.keeper() else {
            return;
        };
        if keeper.held.is_held() {
            return;
        }
        if keeper
            .writer
            .as_ref()
            .is_some_and(|writer| !writer.is_finished())
        {
            // At the next time.
            keeper.later.stir();
            return;
        }
        keeper.join();
        let failing = keeper.failing;
        self.check_session_aloud();
        let text = self.snapshot();
        let notifier = (!failing).then(|| self.hub.notifier());
        match text {
            Ok(Some(text)) => {
                if let Some(keeper) = self.keeper()
                    && keeper.written.as_ref() != Some(&text)
                {
                    keeper.write_aside(text, notifier);
                }
            }
            // Nothing is open: the end of the program says what is left.
            // While it fails, it has been said.
            Ok(None) => {}
            Err(_) if failing => {}
            Err(error) => {
                if let Some(keeper) = self.keeper() {
                    keeper.failing = true;
                }
                self.in_front(|app| app.show_error(app.win.focus, error));
            }
        }
    }

    /// The text of the session file for what is open, `None` if nothing is,
    /// and what it cannot say.
    fn describe_session(&self) -> Result<Option<(String, Vec<String>)>, String> {
        if self.workspace.windows().is_empty() {
            return Ok(None);
        }
        let settings = self.prefs.settings();
        let of_pane = |launch: &PaneLaunch, directory: Option<&Directory>| {
            let resolve = |shell: &ShellRef| self.prefs.resolve_shell(shell);
            pane_facts(launch, directory, &self.shell, settings, resolve)
        };
        let (layout, warnings) = self
            .describe_open(None, of_pane, |own| self.window_as_is(own))
            .map_err(|failure| format!("the session was not saved: {}", failure.message))?;
        session::write(&layout, settings)
            .map(|text| Some((text, warnings)))
            .map_err(|error| format!("the session was not saved: {error}"))
    }

    /// The text of the session file for what is open; `None` if nothing is.
    pub fn session_text(&self) -> Result<Option<String>, String> {
        Ok(self.describe_session()?.map(|(text, _)| text))
    }

    /// [`App::session_text`] to be written: what the file cannot say is logged
    /// when that changes.
    fn snapshot(&mut self) -> Result<Option<String>, String> {
        let Some((text, warnings)) = self.describe_session()? else {
            return Ok(None);
        };
        let news = self
            .session
            .as_mut()
            .and_then(|keeper| keeper.news(warnings));
        for warning in news.unwrap_or_default() {
            log::record(&format!("session: {warning}"));
        }
        Ok(Some(text))
    }

    /// To be called before `command` is run for `pane`: if it closes the last
    /// window, what the session is left with is settled while all is there.
    pub(super) fn before_closing(&mut self, pane: PaneId, command: Command) {
        if self.keeper().is_none() {
            return;
        }
        let Some(leaving) = session::leaving(&self.workspace, pane, command) else {
            return;
        };
        let last = match leaving {
            Leaving::Keep => Last::Keep(self.snapshot()),
            Leaving::Forget => Last::Forget,
        };
        if let Some(keeper) = self.keeper() {
            keeper.last = Some(last);
        }
    }

    /// To be called before every window is closed to end the program: what
    /// the session is left with is all of them, as they are now.
    pub(super) fn before_exit(&mut self) {
        if self.keeper().is_none() {
            return;
        }
        let last = Last::Keep(self.snapshot());
        if let Some(keeper) = self.keeper() {
            keeper.last = Some(last);
        }
    }

    /// Takes in what Windows says about the end of the logon session, and
    /// writes the session at once: the program may be stopped right after.
    pub(super) fn end_of_session(&mut self, said: SessionEnd) {
        // Once no window is left, what was settled as it closed stands.
        if self.workspace.windows().is_empty() {
            return;
        }
        let Some(keeper) = &mut self.session else {
            return;
        };
        if !keeper.held.hear(said) || self.keeper().is_none() {
            return;
        }
        self.check_session_aloud();
        let text = self.snapshot();
        if let Some(keeper) = self.keeper() {
            match text {
                Ok(Some(text)) => keeper.write_now(&text),
                Ok(None) => {}
                Err(error) => log::record(&error),
            }
        }
    }

    /// Leaves the file as the program that ends should leave it. After an end
    /// with windows open, a failed loop for one, it stays as it was written
    /// last. To be called while the name is still served, so that a program
    /// started meanwhile does not read what is about to be replaced.
    pub(super) fn close_session(&mut self) {
        #[cfg(test)]
        {
            let served = self.serving.is_some();
            if let Some(keeper) = &mut self.session {
                keeper.written_while_served = Some(served);
            }
        }
        if let Some(keeper) = &mut self.session {
            keeper.join();
        }
        if !self.workspace.windows().is_empty() {
            return;
        }
        let ends = self
            .keeper()
            .is_some_and(|keeper| !keeper.held.is_held() && keeper.last.is_some());
        if !ends {
            return;
        }
        let said = self.check_session();
        let Some(keeper) = &mut self.session else {
            return;
        };
        if keeper.off {
            // There is no pane left to say it over.
            keeper.failure = said;
            return;
        }
        // What an earlier write left to be said is about a file that is about
        // to be replaced.
        keeper.failure = None;
        let failed = match keeper.last.take() {
            Some(Last::Keep(Ok(Some(text)))) => {
                keeper.write_now(&text);
                None
            }
            Some(Last::Keep(Ok(None))) | None => None,
            Some(Last::Keep(Err(error))) => Some(error),
            Some(Last::Forget) => remove(&keeper.file).err(),
        };
        if let Some(failed) = failed {
            log::record(&failed);
            keeper.failure = Some(failed);
        }
        // Nor is there a pane for what was just found out about the old file.
        keeper.failure = keeper.failure.take().or(said);
    }

    /// Why the session was not left as it should be at the end, once.
    pub(super) fn take_session_failure(&mut self) -> Option<String> {
        self.session.as_mut()?.failure.take()
    }
}

#[cfg(test)]
mod tests;
