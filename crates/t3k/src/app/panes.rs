//! What the application keeps of one pane, and how panes are made and retired.

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::directory::{self, Directory, DirectoryReport, Reported};
use t3k_core::integration::{self, Identity};
use t3k_core::model::PaneId;
use t3k_core::start::StartDirectory;
use t3k_core::{Pane, PaneConfig, PaneSize, PaneState, ShellCommand};

use super::control::{ClickRules, Control};
use super::hidden::Waiting;
use super::preferences::Preferences;
use super::requests::PaneLaunch;
use super::table::{CLOSE_OVERDUE, ClosingPanes, PaneTable};
use super::trace::InputTrace;
use super::wakes::Wakes;
use crate::branding::APP_ID;
use crate::frame::geometry::CellMetrics;
use crate::frame::pacing::PaneSchedule;
use crate::frame::terminal::Screen;
use crate::frame::{PaneFrame, Rgb};
use crate::log;
use crate::win32::hub::Hub;
use crate::win32::{self, process};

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
    /// The bytes sent to the program, if they are recorded.
    pub(super) trace: Option<InputTrace>,
    /// When bytes were last handed to the pane.
    pub(super) written: Option<Instant>,
    pub(super) control: Control,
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
    pub(super) ended: bool,
    pub(super) last_output: Option<Instant>,
    /// Output arrived that the user has not seen: the pane was not shown.
    pub(super) unseen: bool,
    /// The colour its screen is tinted with.
    pub(super) tint: Option<Rgb>,
    /// Copies that changed something on the screen.
    pub(super) changes: u64,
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
    /// Tells this run of the application from every other.
    instance: String,
    /// The pipe the application takes requests on, if it does.
    pub(super) pipe: Option<String>,
    /// The name of this computer, which a directory report may carry.
    local_host: String,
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
            instance: instance_stamp(),
            pipe: None,
            // Without it only a report that names no computer is taken.
            local_host: win32::host_name().unwrap_or_default(),
        }
    }

    /// Tells this run of the application from every other.
    pub(super) fn instance(&self) -> &str {
        &self.instance
    }

    /// Takes what the settings say about the panes made from now on.
    pub(super) fn apply_settings(&mut self, preferences: &Preferences) {
        self.scrollback = preferences.scrollback();
        self.shell_integration = preferences.shell_integration();
    }

    /// Keeps what `report` says about where the shell of `slot` is. A place
    /// that cannot be used ends what was known before.
    pub(super) fn keep_directory(&self, slot: &mut Slot, report: &DirectoryReport) {
        slot.directory = used_directory(report, &self.local_host);
    }

    /// What the new pane `id` is started with.
    fn config(&self, id: PaneId, shell: &ShellCommand, grid: PaneSize) -> PaneConfig {
        let pane = id.to_string();
        let identity = Identity {
            pane: &pane,
            instance: &self.instance,
            pipe: self.pipe.as_deref(),
        };
        pane_config(
            shell,
            grid,
            self.scrollback,
            self.shell_integration,
            &identity,
        )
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
        let mut config = self.config(id, &launch.shell, grid);
        config.start_directory = start_of(&launch);
        let mut slot = Slot {
            pane: Pane::prepare(config, self.wakes.notifier(id)),
            launch,
            directory: None,
            trace: self.trace_input.then(InputTrace::default),
            written: None,
            control: Control::new(self.clicks),
            screen: Screen::new(),
            schedule: PaneSchedule::woken(),
            stale: false,
            grid,
            pending_grid: None,
            state: PaneState::Starting,
            title: None,
            error: None,
            refusal: None,
            end_line: None,
            ended: false,
            last_output: None,
            unseen: false,
            tint: None,
            changes: 0,
        };
        // Tells this pane's frame from another of the same geometry that is
        // shown in its place, such as a pane of another tab.
        slot.screen.frame_mut().key = id.get();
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

/// The directory that `cwd` names for the start of a shell, or why there is
/// none yet.
pub(super) fn start_directory(cwd: &str) -> Result<Directory, &'static str> {
    if !Path::new(cwd).is_absolute() {
        return Err("a folder inside WSL cannot be used as the starting folder yet");
    }
    // What is not read as a directory a shell reports is still a path that a
    // process can be started in.
    Ok(Directory::from_text(cwd).unwrap_or_else(|| Directory::Windows(cwd.into())))
}

/// Where the pane of `launch` starts. A directory that was asked for has to
/// be the one; the directory a command was typed in is used if it can be.
fn start_of(launch: &PaneLaunch) -> StartDirectory {
    let Some(Ok(directory)) = launch.cwd.as_deref().map(start_directory) else {
        return StartDirectory::Inherit;
    };
    if launch.cwd_typed_in {
        StartDirectory::Preferred(directory)
    } else {
        StartDirectory::Required(directory)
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
/// gets, and what it is told about the terminal.
fn pane_config(
    shell: &ShellCommand,
    size: PaneSize,
    scrollback: usize,
    shell_integration: bool,
    identity: &Identity<'_>,
) -> PaneConfig {
    let inherited =
        |name: &str| std::env::var_os(name).map(|value| value.to_string_lossy().into_owned());
    let launch = integration::launch(shell, shell_integration, identity, &inherited);
    let mut config = PaneConfig::new(launch.shell);
    config.size = size;
    config.scrollback = scrollback;
    config.env = vec![
        ("COLORTERM".to_owned(), "truecolor".to_owned()),
        ("TERM_PROGRAM".to_owned(), APP_ID.to_owned()),
    ];
    config.env.extend(launch.env);
    config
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

    #[test]
    fn a_folder_asked_for_is_required_and_the_one_typed_in_preferred() {
        let launch = |cwd: Option<&str>, cwd_typed_in| PaneLaunch {
            cwd: cwd.map(str::to_owned),
            cwd_typed_in,
            ..PaneLaunch::shell(ShellCommand::new(r"C:\a.exe", Vec::<String>::new()))
        };
        let work = Directory::Windows(r"C:\work\project-a".into());
        let home = Directory::Wsl {
            distro: "Ubuntu".to_owned(),
            path: "/home/user".to_owned(),
        };
        assert_eq!(start_of(&launch(None, false)), StartDirectory::Inherit);
        assert_eq!(
            start_of(&launch(Some(r"C:\work\project-a"), false)),
            StartDirectory::Required(work.clone())
        );
        assert_eq!(
            start_of(&launch(Some(r"C:\work\project-a"), true)),
            StartDirectory::Preferred(work)
        );
        // A folder of a distribution is known as one, so that a WSL shell is
        // told its path there.
        assert_eq!(
            start_of(&launch(Some(r"\\wsl.localhost\Ubuntu\home\user"), true)),
            StartDirectory::Preferred(home)
        );
        // A name that no shell reports is still the folder that was asked for.
        assert_eq!(
            start_of(&launch(Some(r"C:\work\a."), false)),
            StartDirectory::Required(Directory::Windows(r"C:\work\a.".into()))
        );
        // What cannot be started in yet is not passed on.
        for cwd in ["~", "/home/user", "work"] {
            assert_eq!(start_of(&launch(Some(cwd), false)), StartDirectory::Inherit);
        }
    }

    #[test]
    fn the_child_is_told_about_the_terminal() {
        let identity = Identity {
            pane: "p7",
            instance: "1-2",
            pipe: Some(r"\\.\pipe\project-a"),
        };
        let shell = ShellCommand::new(r"C:\a.exe", Vec::<String>::new());
        let config = pane_config(&shell, PaneSize::new(100, 40), 123, true, &identity);
        assert_eq!(config.shell, shell);
        assert_eq!(config.size, PaneSize::new(100, 40));
        assert_eq!(config.scrollback, 123);
        assert_eq!(
            config.env,
            [
                ("COLORTERM".to_owned(), "truecolor".to_owned()),
                ("TERM_PROGRAM".to_owned(), APP_ID.to_owned()),
                ("T3K_PANE".to_owned(), "p7".to_owned()),
                ("T3K_INSTANCE".to_owned(), "1-2".to_owned()),
                ("T3K_PIPE".to_owned(), r"\\.\pipe\project-a".to_owned())
            ]
        );
        assert!(!config.kitty_keyboard);
    }

    #[test]
    fn a_known_shell_is_started_with_the_hook_only_while_it_is_on() {
        let identity = Identity {
            pane: "p1",
            instance: "1-2",
            pipe: None,
        };
        let shell = ShellCommand::new(r"C:\x\powershell.exe", ["-NoLogo"]);
        let size = PaneSize::new(80, 24);
        let config = pane_config(&shell, size, 0, true, &identity);
        assert_eq!(config.shell.args[..3], ["-NoLogo", "-NoExit", "-Command"]);
        let config = pane_config(&shell, size, 0, false, &identity);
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
        PaneHost::new(hub, win32::input::click_rules(), false)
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

        write(r#"{"shell_integration": false, "scrollback": 7}"#);
        let system = std::path::Path::new(r"C:\Windows\System32");
        let editor = Editor::Recorded(Vec::new());
        let mut preferences = Preferences::load(Some(file.clone()), editor, system);
        let mut host = host();
        let id = PaneId::new(1).expect("not zero");
        let shell = ShellCommand::new(r"C:\x\powershell.exe", Vec::<String>::new());
        let size = PaneSize::new(80, 24);

        host.apply_settings(&preferences);
        let config = host.config(id, &shell, size);
        assert_eq!((config.shell, config.scrollback), (shell.clone(), 7));

        write(r#"{"shell_integration": true}"#);
        preferences.reload().expect("a file to read");
        host.apply_settings(&preferences);
        let config = host.config(id, &shell, size);
        assert_eq!(config.shell.args[..2], ["-NoExit", "-Command"]);
        let _ = std::fs::remove_dir_all(&scratch);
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
