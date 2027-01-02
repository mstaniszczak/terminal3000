//! What the application keeps of one pane, and how panes are made and retired.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::alerts::Token;
use t3k_core::directory::{self, Directory, DirectoryReport, Reported};
use t3k_core::integration::{self, Identity};
use t3k_core::model::PaneId;
use t3k_core::start::{Refusal, names_directory, place, place_linux};
use t3k_core::{Palette, Pane, PaneConfig, PaneSize, PaneState, ShellCommand, StartDirectory};

use super::attention::PaneAlert;
use super::control::{ClickRules, Control};
use super::far_end::Answered;
use super::finding::Finder;
use super::hidden::Waiting;
use super::preferences::Preferences;
use super::requests::{Folder, PaneLaunch};
use super::shell_files;
use super::table::{CLOSE_OVERDUE, ClosingPanes, PaneTable};
use super::trace::InputTrace;
use super::wakes::Wakes;
use crate::branding::APP_ID;
use crate::frame::geometry::CellMetrics;
use crate::frame::pacing::PaneSchedule;
use crate::frame::terminal::Screen;
use crate::frame::{PaneFrame, Rgb};
use crate::log;
use crate::platform::hub::Hub;
use crate::platform::{self, process};

/// Longest wait for all panes to close when the window goes.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// One pane and everything the window keeps for it.
pub(super) struct Slot {
    pub(super) pane: Pane,
    /// What it was started with; a split of this pane starts the same shell.
    pub(super) launch: PaneLaunch,
    /// Where its shell last said it is, if that is a directory that can be
    /// used.
    pub(super) directory: Option<Directory>,
    /// The secret its shell was told, which an event about the pane has to
    /// show. Never written anywhere else.
    pub(super) token: Option<Token>,
    /// The bytes sent to the program, if they are recorded.
    pub(super) trace: Option<InputTrace>,
    /// When bytes were last handed to the pane.
    pub(super) written: Option<Instant>,
    pub(super) control: Control,
    /// Whether its tab types into all its panes, as the model said at the last
    /// layout: looked at with every key.
    pub(super) broadcast: bool,
    pub(super) screen: Screen,
    pub(super) schedule: PaneSchedule,
    /// The terminal has changes that were not copied while nothing was drawn.
    pub(super) stale: bool,
    /// The size last asked of the pane, and the one to ask for with the next
    /// frame.
    pub(super) grid: PaneSize,
    pub(super) pending_grid: Option<PaneSize>,
    pub(super) state: PaneState,
    pub(super) title: Option<String>,
    /// A failure the pane survived; goes with the next key press.
    pub(super) error: Option<String>,
    /// Why the last command for this pane was refused; goes with the next key
    /// press or the next command that is done.
    pub(super) refusal: Option<String>,
    /// How the pane ended, if that cannot be written into its terminal.
    pub(super) end_line: Option<String>,
    /// How far the copy of dropped files into the folder of the shell is.
    pub(super) copying: Option<String>,
    /// What the user said of the shell at the far end, while the remote
    /// program it was said of stays in front.
    pub(super) far_end: Option<Answered>,
    pub(super) ended: bool,
    pub(super) last_output: Option<Instant>,
    /// Output arrived that the user has not seen: the pane was not shown.
    pub(super) unseen: bool,
    /// What the alerts of Claude Code say of it.
    pub(super) alert: PaneAlert,
    /// The colour its screen is tinted with.
    pub(super) tint: Option<Rgb>,
    /// Copies that changed something on the screen.
    pub(super) changes: u64,
    /// Its search bar, while one is open.
    pub(super) search: Option<Box<Finder>>,
    /// What was last looked for in it.
    pub(super) searched: String,
}

impl AsRef<PaneFrame> for Slot {
    fn as_ref(&self) -> &PaneFrame {
        self.screen.frame()
    }
}

impl AsMut<PaneFrame> for Slot {
    fn as_mut(&mut self) -> &mut PaneFrame {
        self.screen.frame_mut()
    }
}

impl Waiting for Slot {
    fn schedule(&self) -> &PaneSchedule {
        &self.schedule
    }

    fn schedule_mut(&mut self) -> &mut PaneSchedule {
        &mut self.schedule
    }

    fn stale(&self) -> bool {
        self.stale
    }

    fn mark_seen(&mut self, now: Instant) {
        // What it printed and was not copied yet is copied when it is shown.
        if self.pane.take_dirty() {
            self.stale = true;
            self.last_output = Some(now);
        }
        self.unseen = false;
    }
}

/// Makes and retires panes: what the process keeps of them beside the tables
/// of the windows. Their identifiers come from the model.
pub(super) struct PaneHost {
    pub(super) wakes: Wakes,
    closing: ClosingPanes,
    clicks: ClickRules,
    trace_input: bool,
    /// The limit of the history of the panes made from now on.
    pub(super) scrollback: usize,
    /// Whether the shells of the panes made from now on get the hook.
    pub(super) shell_integration: bool,
    /// Whether programs in the panes made from now on may turn on the keyboard
    /// protocol.
    pub(super) kitty_keyboard: bool,
    /// The colours of the panes.
    palette: Palette,
    /// Tells this run of the application from every other.
    instance: String,
    /// The pipe the application takes requests on, if it does.
    pub(super) pipe: Option<String>,
    /// The name of this computer, which a directory report may carry.
    local_host: String,
    /// `%LOCALAPPDATA%`, under which what a hook reads from a file is kept.
    local_app_data: Option<OsString>,
}

impl PaneHost {
    /// `hub` is told when a pane has something new.
    pub(super) fn new(hub: Rc<Hub>, clicks: ClickRules, trace_input: bool) -> Self {
        Self {
            wakes: Wakes::new(hub),
            closing: ClosingPanes::default(),
            clicks,
            trace_input,
            scrollback: 0,
            shell_integration: true,
            kitty_keyboard: false,
            palette: Palette::BUILT_IN,
            instance: instance_stamp(),
            pipe: None,
            // Without it only a report that names no computer is taken.
            local_host: platform::host_name().unwrap_or_default(),
            local_app_data: std::env::var_os("LOCALAPPDATA"),
        }
    }

    /// Tells this run of the application from every other.
    pub(super) fn instance(&self) -> &str {
        &self.instance
    }

    /// Takes what the settings say about the panes made from now on. The
    /// colours are also those of the panes there are, which are given them by
    /// [`App::apply_palette`](super::App::apply_palette).
    pub(super) fn apply_settings(&mut self, preferences: &Preferences) {
        self.scrollback = preferences.scrollback();
        self.shell_integration = preferences.shell_integration();
        self.kitty_keyboard = preferences.kitty_keyboard();
        self.palette = preferences.palette();
    }

    /// Keeps what `report` says about where the shell of `slot` is. A place
    /// that cannot be used ends what was known before.
    pub(super) fn keep_directory(&self, slot: &mut Slot, report: &DirectoryReport) {
        slot.directory = used_directory(report, &self.local_host);
    }

    /// What the new pane `id` is started with, and what is to be said in it if
    /// the hook of its shell could not be prepared.
    fn config(
        &self,
        id: PaneId,
        shell: &ShellCommand,
        grid: PaneSize,
        token: Option<&Token>,
    ) -> (PaneConfig, Option<String>) {
        let pane = id.to_string();
        let identity = Identity {
            pane: &pane,
            instance: &self.instance,
            pipe: self.pipe.as_deref(),
            token: token.map_or("", Token::as_str),
        };
        let (mut config, problem) = pane_config(
            shell,
            grid,
            self.scrollback,
            self.shell_integration,
            &identity,
            self.local_app_data.clone(),
        );
        config.kitty_keyboard = self.kitty_keyboard;
        config.palette = self.palette;
        (config, problem)
    }

    /// Makes the new pane `id` of `panes`, which does not show it yet, and
    /// starts its shell. A shell that cannot start is a pane that says so.
    pub(super) fn add(
        &mut self,
        panes: &mut PaneTable<Slot>,
        id: PaneId,
        shell: ShellCommand,
        grid: PaneSize,
    ) -> Result<(), String> {
        self.prepare(panes, id, shell, grid)?;
        if let Some(slot) = panes.get(id) {
            slot.pane.launch();
        }
        Ok(())
    }

    /// Like [`PaneHost::add`], but the shell is still to be launched. What is
    /// written to the pane before that waits for the shell.
    pub(super) fn prepare(
        &mut self,
        panes: &mut PaneTable<Slot>,
        id: PaneId,
        shell: ShellCommand,
        grid: PaneSize,
    ) -> Result<(), String> {
        self.prepare_launch(panes, id, PaneLaunch::shell(shell), grid)
    }

    /// [`PaneHost::prepare`] with all that `launch` says.
    pub(super) fn prepare_launch(
        &mut self,
        panes: &mut PaneTable<Slot>,
        id: PaneId,
        launch: PaneLaunch,
        grid: PaneSize,
    ) -> Result<(), String> {
        let token = platform::random::token();
        if token.is_none() {
            log::record("no random token: the hooks of a new pane stay silent");
        }
        let (mut config, problem) = self.config(id, &launch.shell, grid, token.as_ref());
        config.start_directory = start_of(&launch);
        let mut slot = Slot {
            pane: Pane::prepare(config, self.wakes.notifier(id)),
            launch,
            directory: None,
            token,
            trace: self.trace_input.then(InputTrace::default),
            written: None,
            control: Control::new(self.clicks),
            broadcast: false,
            screen: Screen::new(),
            search: None,
            searched: String::new(),
            schedule: PaneSchedule::woken(),
            stale: false,
            grid,
            pending_grid: None,
            state: PaneState::Starting,
            title: None,
            error: problem,
            refusal: None,
            end_line: None,
            copying: None,
            far_end: None,
            ended: false,
            last_output: None,
            unseen: false,
            alert: PaneAlert::default(),
            tint: None,
            changes: 0,
        };
        slot.screen.set_palette(&self.palette);
        // Tells this pane's frame from another of the same geometry that is
        // shown in its place, such as a pane of another tab.
        slot.screen.frame_mut().key = id.get();
        // Said from the first frame on: nothing else paints the message of a
        // pane that is only being made.
        slot.screen.set_overlay(slot.error.as_deref());
        if let Err(slot) = panes.insert(id, slot) {
            self.closing.add(slot.pane, Instant::now());
            return Err(format!("pane {id} exists already"));
        }
        Ok(())
    }

    /// Takes a pane out of `panes` and tells it to close, without waiting.
    /// Returns whether there was one.
    pub(super) fn remove(&mut self, panes: &mut PaneTable<Slot>, id: PaneId) -> bool {
        let Some(slot) = panes.remove(id) else {
            return false;
        };
        self.retire(slot);
        true
    }

    /// Tells a pane that is in no table any more to close, without waiting.
    pub(super) fn retire(&mut self, slot: Slot) {
        self.closing.add(slot.pane, Instant::now());
    }

    /// Lets go of the removed panes that have closed, when it is time to look.
    pub(super) fn reap(&mut self, now: Instant) {
        let overdue = self.closing.reap(now);
        if overdue > 0 {
            // Each pane is counted here once; it is still looked at.
            log::record(&format!(
                "{overdue} closed pane(s) have not ended after {} s and are still held",
                CLOSE_OVERDUE.as_secs()
            ));
        }
    }

    /// When [`PaneHost::reap`] is next wanted; `None` while nothing is closing.
    pub(super) fn reap_deadline(&self) -> Option<Instant> {
        self.closing.deadline()
    }

    /// Removed panes that have not been seen to have closed.
    pub(super) fn closing(&self) -> usize {
        self.closing.len()
    }

    /// Removes every pane of `panes` and waits for all that are closing.
    /// Returns whether all their terminals were closed in time.
    pub(super) fn close(&mut self, panes: &mut PaneTable<Slot>) -> bool {
        while let Some(id) = panes.all().first().map(|slot| slot.id()) {
            if !self.remove(panes, id) {
                break;
            }
        }
        self.wait_closed()
    }

    /// Waits for the panes that were removed, with one limit for all.
    pub(super) fn wait_closed(&self) -> bool {
        self.closing.wait_all(CLOSE_WAIT)
    }
}

/// The start that asking for `cwd` stands for: a full Windows path, or `~` or
/// a path from `/` for a folder written as inside WSL. `None` for anything
/// else.
pub(super) fn asked_for(cwd: &str) -> Option<StartDirectory> {
    if Path::new(cwd).is_absolute() {
        // What is not read as a directory a shell reports is still a path that
        // a process can be started in.
        let directory = Directory::from_text(cwd).unwrap_or_else(|| Directory::Windows(cwd.into()));
        Some(StartDirectory::Required(directory))
    } else {
        (cwd == "~" || cwd.starts_with('/')).then(|| StartDirectory::Linux(cwd.to_owned()))
    }
}

/// Why `shell` cannot be told to start as `start` says. Only the text of the
/// folder and the command are looked at, never the disk.
pub(super) fn can_start(shell: &ShellCommand, start: &StartDirectory) -> Result<(), Refusal> {
    match start {
        StartDirectory::Inherit => Ok(()),
        StartDirectory::Preferred(directory) | StartDirectory::Required(directory) => {
            place(shell, directory).map(drop)
        }
        StartDirectory::Linux(folder) | StartDirectory::PreferredLinux(folder) => {
            place_linux(shell, folder).map(drop)
        }
    }
}

/// Where the pane of `launch` is told to start, the first of these that says:
///
/// - a folder asked for with a request, which has to be the one;
/// - the folder of the pane the user opened it from, before a directory that
///   the arguments of the shell name;
/// - for a request without a folder, the directory that the arguments of the
///   shell name, which needs nothing to be told here;
/// - the folder the command of the request was typed in.
///
/// Only a folder asked for can stop the shell from starting. Any other that the
/// shell cannot be told is left out without a word, so that the shell starts
/// where it otherwise would; one that turns out to be gone at the start is
/// reported by the pane.
pub(super) fn start_of(launch: &PaneLaunch) -> StartDirectory {
    let if_possible = |start: StartDirectory| match can_start(&launch.shell, &start) {
        Ok(()) => start,
        Err(_) => StartDirectory::Inherit,
    };
    match &launch.folder {
        Folder::Unsaid => StartDirectory::Inherit,
        Folder::Asked(cwd) => asked_for(cwd).unwrap_or_default(),
        Folder::TypedIn(cwd) => match asked_for(cwd) {
            Some(StartDirectory::Required(directory)) if !names_directory(&launch.shell) => {
                if_possible(StartDirectory::Preferred(directory))
            }
            _ => StartDirectory::Inherit,
        },
        Folder::OfPane(directory) => if_possible(StartDirectory::Preferred(directory.clone())),
        Folder::OfPaneInWsl(path) => if_possible(StartDirectory::PreferredLinux(path.clone())),
    }
}

/// What a pane that the user opens is started with: the shell of the pane
/// `like`, see [`PaneLaunch::like`], or `default`, in the folder of the pane
/// `from`, see [`PaneLaunch::opened_from`]. `slot` finds a pane by its
/// identifier.
pub(super) fn opened_launch<'a>(
    like: Option<PaneId>,
    from: Option<PaneId>,
    slot: impl Fn(PaneId) -> Option<&'a Slot>,
    default: &ShellCommand,
) -> PaneLaunch {
    let like = like.and_then(&slot).map(|slot| &slot.launch);
    let launch = PaneLaunch::like(like, default);
    match from.and_then(&slot) {
        Some(from) => launch.opened_from(&from.launch, from.directory.as_ref()),
        None => launch,
    }
}

/// The terminal modes of a pane; none for one that is not there.
pub(super) fn mode_of(panes: &PaneTable<Slot>, id: PaneId) -> TermMode {
    panes
        .get(id)
        .map_or_else(TermMode::empty, |slot| slot.pane.mode())
}

/// Reads a directory report; `None` for a place that cannot be used.
fn used_directory(report: &DirectoryReport, local_host: &str) -> Option<Directory> {
    match directory::parse(report, local_host) {
        Reported::Known(directory) => Some(directory),
        Reported::Elsewhere => None,
    }
}

/// The process id and, in hex, the time the process was created: no other
/// process ever has both.
fn instance_stamp() -> String {
    let created = process::times().map(|times| times.created);
    let created = created.unwrap_or_else(|error| {
        log::record(&format!(
            "the start time of the process is unknown: {error}"
        ));
        0
    });
    format!("{}-{created:x}", std::process::id())
}

/// What the pane of `shell` is started with: the shell with the hook that it
/// gets, and what it is told about the terminal. A failure to prepare the hook
/// is logged, and returned for a shell that is surely the one it is for.
fn pane_config(
    shell: &ShellCommand,
    size: PaneSize,
    scrollback: usize,
    shell_integration: bool,
    identity: &Identity<'_>,
    local_app_data: Option<OsString>,
) -> (PaneConfig, Option<String>) {
    let inherited =
        |name: &str| std::env::var_os(name).map(|value| value.to_string_lossy().into_owned());
    let problem = RefCell::new(None);
    let zsh_folder = || {
        shell_files::zsh_folder(local_app_data.clone())
            .map_err(|error| {
                log::record(&error);
                problem.replace(Some(error));
            })
            .ok()
    };
    let launch = integration::launch(shell, shell_integration, identity, &inherited, &zsh_folder);
    let mut config = PaneConfig::new(launch.shell);
    config.size = size;
    config.scrollback = scrollback;
    config.env = vec![
        ("COLORTERM".to_owned(), "truecolor".to_owned()),
        ("TERM_PROGRAM".to_owned(), APP_ID.to_owned()),
    ];
    config.env.extend(launch.env);
    let problem = problem.take().filter(|_| integration::names_zsh(shell));
    (config, problem)
}

/// The grid that fits into a client area of `size` pixels.
pub(super) fn grid_size(cell: CellMetrics, size: (u32, u32)) -> PaneSize {
    let (columns, rows) = cell.grid(size.0, size.1);
    let pixels = |value: u32| u16::try_from(value).unwrap_or(u16::MAX);
    PaneSize {
        columns,
        rows,
        cell_width: pixels(cell.width),
        cell_height: pixels(cell.height),
    }
    .clamped()
}

/// The line that tells how a pane ended.
pub(super) fn end_notice(state: &PaneState) -> Option<String> {
    match state {
        PaneState::Exited(Some(code)) => Some(format!("[process exited with code {code}]")),
        PaneState::Exited(None) => Some("[process ended]".to_owned()),
        PaneState::Dead(reason) => Some(format!("[the pane failed: {reason}]")),
        PaneState::Starting | PaneState::Running => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::preferences::Editor;
    use crate::frame::geometry::{FontUnits, em_pixels};

    /// Each rule of `start_of`, for each kind of shell.
    #[test]
    fn a_launch_says_where_its_shell_starts() {
        const CMD: &str = r"C:\Windows\System32\cmd.exe";
        const WSL: &str = r"C:\Windows\System32\wsl.exe";
        const PWSH: &str = r"C:\x\pwsh.exe";
        const OTHER: &str = r"C:\x\powershell.exe";
        let start = |program: &str, args: &[&str], folder: Folder| {
            start_of(&PaneLaunch {
                folder,
                ..PaneLaunch::shell(ShellCommand::new(program, args.iter().copied()))
            })
        };
        let windows = |path: &str| Directory::Windows(path.into());
        let inside = |distro: &str| Directory::Wsl {
            distro: distro.to_owned(),
            path: "/home/user".to_owned(),
        };
        let asked = |cwd: &str| Folder::Asked(cwd.to_owned());
        let typed = |cwd: &str| Folder::TypedIn(cwd.to_owned());
        let work = r"C:\work\project-a";
        let share = r"\\wsl.localhost\Ubuntu\home\user";
        let required = |directory| StartDirectory::Required(directory);
        let preferred = |directory| StartDirectory::Preferred(directory);
        let linux = |path: &str| StartDirectory::Linux(path.to_owned());
        // Shells whose arguments name a directory themselves.
        let own: [(&str, &[&str]); 3] = [
            (WSL, &["--cd", "~"]),
            (WSL, &["~"]),
            (PWSH, &["-wd", r"C:\old"]),
        ];
        let plain: [(&str, &[&str]); 4] = [(OTHER, &[]), (CMD, &[]), (WSL, &[]), (PWSH, &[])];

        for (program, args) in plain.into_iter().chain(own) {
            // Nobody says: the arguments of the shell or the default do.
            assert_eq!(
                start(program, args, Folder::Unsaid),
                StartDirectory::Inherit
            );
            // Asked for: that folder or none, whatever the arguments name.
            assert_eq!(
                start(program, args, asked(work)),
                required(windows(work)),
                "{program} {args:?}"
            );
            // The folder of another pane comes before what the arguments name.
            assert_eq!(
                start(program, args, Folder::OfPane(windows(work))),
                preferred(windows(work)),
                "{program} {args:?}"
            );
        }
        // Where a command was typed: used unless the arguments name their own.
        for (program, args) in plain {
            assert_eq!(start(program, args, typed(work)), preferred(windows(work)));
        }
        for (program, args) in own {
            let left = start(program, args, typed(work));
            assert_eq!(left, StartDirectory::Inherit, "{program} {args:?}");
        }

        // A folder of a distribution is known as one, so that a WSL shell is
        // told its path there.
        assert_eq!(start(WSL, &[], typed(share)), preferred(inside("Ubuntu")));
        assert_eq!(start(WSL, &[], asked(share)), required(inside("Ubuntu")));
        // A name that no shell reports is still the folder that was asked for.
        assert_eq!(
            start(OTHER, &[], asked(r"C:\work\a.")),
            required(windows(r"C:\work\a."))
        );

        // Written as inside WSL: asked for, or taken along from a pane.
        for folder in ["~", "/home/user"] {
            assert_eq!(start(WSL, &["--cd", "/x"], asked(folder)), linux(folder));
            let carried = Folder::OfPaneInWsl(folder.to_owned());
            // A folder that is only followed cannot stop the start.
            let followed = StartDirectory::PreferredLinux(folder.to_owned());
            assert_eq!(start(WSL, &[], carried), followed);
            // A command is not typed in such a folder.
            assert_eq!(start(WSL, &[], typed(folder)), StartDirectory::Inherit);
        }
        assert_eq!(start(WSL, &[], asked("work")), StartDirectory::Inherit);

        // What a shell can never be told is left out, unless it was asked for,
        // which the request has refused before.
        for (program, args, folder) in [
            (CMD, &[][..], Folder::OfPane(inside("Ubuntu"))),
            (CMD, &[], typed(share)),
            (WSL, &["-d", "Debian"], Folder::OfPane(inside("Ubuntu"))),
            (WSL, &["--system"], Folder::OfPane(inside("Ubuntu"))),
            (CMD, &[], Folder::OfPaneInWsl("~".to_owned())),
            (OTHER, &[], Folder::OfPaneInWsl("/tmp".to_owned())),
        ] {
            let left = start(program, args, folder.clone());
            assert_eq!(left, StartDirectory::Inherit, "{program} {folder:?}");
        }
    }

    /// The panes are never launched: there is no thread and no process.
    #[test]
    fn a_pane_that_is_opened_takes_its_shell_and_its_folder_from_the_panes_named() {
        let mut host = host();
        let mut panes = PaneTable::default();
        let [a, b, gone] = [1, 2, 9].map(|number| PaneId::new(number).expect("not zero"));
        let shell = |program: &str| ShellCommand::new(program, Vec::<String>::new());
        let started_in = |program: &str, folder: &str| PaneLaunch {
            folder: Folder::Asked(folder.to_owned()),
            ..PaneLaunch::shell(shell(program))
        };
        for (id, launch) in [
            (a, started_in(r"C:\x\a.exe", r"C:\started-a")),
            (b, started_in(r"C:\x\b.exe", r"C:\started-b")),
        ] {
            let size = PaneSize::new(80, 24);
            host.prepare_launch(&mut panes, id, launch, size)
                .expect("a new pane");
            let report = DirectoryReport::Path(br"C:\now".to_vec());
            let slot = panes.get_mut(id).expect("the pane");
            host.keep_directory(slot, &report);
        }
        // Only `b` has reported a folder that is told apart.
        let slot = panes.get_mut(a).expect("the pane");
        host.keep_directory(slot, &DirectoryReport::Path(br"C:\other".to_vec()));

        let default = shell(r"C:\x\default.exe");
        let opened = |panes: &PaneTable<Slot>, like, from| {
            let launch = opened_launch(like, from, |id| panes.get(id), &default);
            (launch.shell, launch.folder)
        };
        let of = |path: &str| Folder::OfPane(Directory::Windows(path.into()));

        // The shell of `like`, the folder that `from` is in now.
        assert_eq!(
            opened(&panes, Some(a), Some(b)),
            (shell(r"C:\x\a.exe"), of(r"C:\now"))
        );
        // No `like`: the default shell.
        assert_eq!(
            opened(&panes, None, Some(b)),
            (default.clone(), of(r"C:\now"))
        );
        // `from` is gone, or there is none: no folder.
        for from in [Some(gone), None] {
            assert_eq!(
                opened(&panes, None, from),
                (default.clone(), Folder::Unsaid)
            );
        }
        assert_eq!(opened(&panes, Some(gone), None).0, default);
        // `from` has no current folder: the one it was started with.
        let slot = panes.get_mut(b).expect("the pane");
        host.keep_directory(slot, &DirectoryReport::Path(Vec::new()));
        assert_eq!(
            opened(&panes, Some(a), Some(b)),
            (shell(r"C:\x\a.exe"), of(r"C:\started-b"))
        );
        host.close(&mut panes);
    }

    #[test]
    fn the_child_is_told_about_the_terminal() {
        let identity = Identity {
            pane: "p7",
            instance: "1-2",
            pipe: Some(r"\\.\pipe\project-a"),
            token: "c3d4",
        };
        let shell = ShellCommand::new(r"C:\a.exe", Vec::<String>::new());
        let (config, _) = pane_config(&shell, PaneSize::new(100, 40), 123, true, &identity, None);
        assert_eq!(config.shell, shell);
        assert_eq!(config.size, PaneSize::new(100, 40));
        assert_eq!(config.scrollback, 123);
        assert_eq!(
            config.env[..6],
            [
                ("COLORTERM".to_owned(), "truecolor".to_owned()),
                ("TERM_PROGRAM".to_owned(), APP_ID.to_owned()),
                ("T3K_PANE".to_owned(), "p7".to_owned()),
                ("T3K_INSTANCE".to_owned(), "1-2".to_owned()),
                ("T3K_TOKEN".to_owned(), "c3d4".to_owned()),
                ("T3K_PIPE".to_owned(), r"\\.\pipe\project-a".to_owned())
            ]
        );
        // The last names them for a WSL that is started in the pane, after
        // whatever the list of this process holds.
        let [(name, list)] = &config.env[6..] else {
            panic!("{:?}", config.env);
        };
        assert_eq!(name, "WSLENV");
        let own = "T3K_PANE:T3K_INSTANCE:T3K_TOKEN:T3K_PIPE";
        assert!(list == own || list.ends_with(&format!(":{own}")), "{list}");
    }

    #[test]
    fn a_known_shell_is_started_with_the_hook_only_while_it_is_on() {
        let identity = Identity {
            pane: "p1",
            instance: "1-2",
            pipe: None,
            token: "",
        };
        let shell = ShellCommand::new(r"C:\x\powershell.exe", ["-NoLogo"]);
        let size = PaneSize::new(80, 24);
        let (config, _) = pane_config(&shell, size, 0, true, &identity, None);
        assert_eq!(config.shell.args[..3], ["-NoLogo", "-NoExit", "-Command"]);
        let (config, _) = pane_config(&shell, size, 0, false, &identity, None);
        assert_eq!(config.shell, shell);
    }

    #[test]
    fn only_a_directory_that_can_be_used_is_kept() {
        let url = |url: &str| DirectoryReport::Url(url.as_bytes().to_vec());
        let used = |report| used_directory(&report, "this-pc").map(|d| d.display());
        let here = used(url("file://THIS-PC/C:/work/project-a"));
        assert_eq!(here.as_deref(), Some(r"C:\work\project-a"));
        assert_eq!(used(url("file://other-pc/home/me")), None);
        let path = DirectoryReport::Path(br"\\server\share".to_vec());
        assert_eq!(used(path), None);
    }

    fn host() -> PaneHost {
        let hub = Rc::new(Hub::create().expect("hub"));
        PaneHost::new(hub, platform::input::click_rules(), false)
    }

    /// The pane is never launched: there is no thread and no process.
    #[test]
    fn a_place_that_cannot_be_used_ends_the_known_directory() {
        let mut host = host();
        let mut panes = PaneTable::default();
        let id = PaneId::new(1).expect("not zero");
        let shell = ShellCommand::new(r"C:\x\cmd.exe", Vec::<String>::new());
        host.prepare(&mut panes, id, shell, PaneSize::new(80, 24))
            .expect("a new pane");
        let slot = panes.get_mut(id).expect("the pane");
        assert_eq!(slot.directory, None);
        for elsewhere in [
            DirectoryReport::Path(Vec::new()),
            DirectoryReport::Url(Vec::new()),
            DirectoryReport::Url(b"file://other-pc/home/me".to_vec()),
        ] {
            host.keep_directory(slot, &DirectoryReport::Path(br"C:\work".to_vec()));
            assert_eq!(
                slot.directory.as_ref().map(Directory::display).as_deref(),
                Some(r"C:\work")
            );
            host.keep_directory(slot, &elsewhere);
            assert_eq!(slot.directory, None, "{elsewhere:?}");
        }
        host.close(&mut panes);
    }

    #[test]
    fn changed_settings_reach_the_next_pane() {
        // Next to the test program, which is under the target directory.
        let program = std::env::current_exe().expect("the test program");
        let scratch = program.with_file_name(format!("t3k-panes-{}", std::process::id()));
        std::fs::create_dir_all(&scratch).expect("a scratch directory");
        let file = scratch.join("settings.json");
        let write = |content: &str| std::fs::write(&file, content).expect("write");

        write(r#"{"shell_integration": false, "scrollback": 7, "kitty_keyboard": true}"#);
        let system = std::path::Path::new(r"C:\Windows\System32");
        let editor = Editor::Recorded(Vec::new());
        let mut preferences = Preferences::load(Some(file.clone()), editor, system);
        let mut host = host();
        // Off also before the settings have been taken.
        assert!(!host.kitty_keyboard);
        let id = PaneId::new(1).expect("not zero");
        let shell = ShellCommand::new(r"C:\x\powershell.exe", Vec::<String>::new());
        let size = PaneSize::new(80, 24);

        host.apply_settings(&preferences);
        let (config, _) = host.config(id, &shell, size, None);
        assert_eq!((config.shell, config.scrollback), (shell.clone(), 7));
        assert!(config.kitty_keyboard);

        write(r#"{"shell_integration": true}"#);
        preferences.reload().expect("a file to read");
        host.apply_settings(&preferences);
        let (config, _) = host.config(id, &shell, size, None);
        assert_eq!(config.shell.args[..2], ["-NoExit", "-Command"]);
        // Off unless the settings say otherwise.
        assert!(!config.kitty_keyboard);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// The pane is never launched: there is no thread and no process.
    #[test]
    fn a_new_pane_shows_that_its_hook_could_not_be_prepared() {
        let mut host = host();
        host.local_app_data = None;
        let mut panes = PaneTable::default();
        let size = PaneSize::new(80, 24);
        for (number, args, said) in [(1, ["-e", "zsh"], true), (2, ["-e", "bash"], false)] {
            let id = PaneId::new(number).expect("not zero");
            let shell = ShellCommand::new(r"C:\Windows\System32\wsl.exe", args);
            host.prepare(&mut panes, id, shell, size)
                .expect("a new pane");
            let slot = panes.get_mut(id).expect("the pane");
            assert_eq!(slot.screen.overlay(), slot.error.as_deref());
            let shown = slot.screen.overlay();
            assert_eq!(shown.is_some(), said, "{args:?}: {shown:?}");
            assert!(shown.is_none_or(|text| text.contains("zsh")), "{shown:?}");
        }
        host.close(&mut panes);
    }

    #[test]
    fn a_hook_that_cannot_be_prepared_is_said_in_a_pane_of_zsh_only() {
        let identity = Identity {
            pane: "p1",
            instance: "1-a",
            pipe: None,
            token: "",
        };
        let started = |args: &[&str], enabled| {
            let shell = ShellCommand::new(r"C:\Windows\System32\wsl.exe", args.iter().copied());
            // No folder to write to, so nothing is written.
            let (config, problem) =
                pane_config(&shell, PaneSize::new(80, 24), 7, enabled, &identity, None);
            assert_eq!(config.shell, shell);
            assert!(!config.env.iter().any(|(name, _)| name == "ZDOTDIR"));
            problem
        };
        let problem = started(&["-e", "zsh"], true).expect("a problem");
        assert!(problem.contains("zsh"), "{problem}");
        assert_eq!(started(&["-e", "zsh"], false), None);
        assert_eq!(started(&[], true), None);
        assert_eq!(started(&["-e", "top"], true), None);
    }

    #[test]
    fn the_instance_stamp_names_this_process() {
        let stamp = instance_stamp();
        let (pid, created) = stamp.split_once('-').expect("two parts");
        assert_eq!(pid, std::process::id().to_string());
        assert!(u64::from_str_radix(created, 16).is_ok_and(|ticks| ticks > 0));
        assert_eq!(stamp, instance_stamp());
    }

    #[test]
    fn the_grid_follows_the_client_area() {
        let units = FontUnits {
            units_per_em: 2048,
            advance: 1200,
            ascent: 1900,
            descent: 480,
            line_gap: 0,
            underline_position: -200,
            underline_thickness: 100,
            strikeout_position: 600,
            strikeout_thickness: 100,
        };
        let cell = CellMetrics::new(units, em_pixels(11.0, 96), 96);
        let grid = grid_size(cell, (1085, 548));
        assert_eq!((grid.columns, grid.rows), (120, 30));
        assert_eq!((grid.cell_width, grid.cell_height), (9, 18));
        // The smallest grid a ConPTY takes.
        let grid = grid_size(cell, (1, 1));
        assert_eq!((grid.columns, grid.rows), (2, 1));
    }

    #[test]
    fn end_states_have_a_line() {
        assert_eq!(end_notice(&PaneState::Running), None);
        assert_eq!(end_notice(&PaneState::Starting), None);
        assert_eq!(
            end_notice(&PaneState::Exited(Some(0))).as_deref(),
            Some("[process exited with code 0]")
        );
        assert_eq!(
            end_notice(&PaneState::Exited(None)).as_deref(),
            Some("[process ended]")
        );
        assert_eq!(
            end_notice(&PaneState::Dead("no shell".to_owned())).as_deref(),
            Some("[the pane failed: no shell]")
        );
    }
}
