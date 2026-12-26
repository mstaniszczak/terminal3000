//! The terminal window with its tabs of live panes. One pane has the focus: the
//! keyboard goes to it, and the window takes its title.
//!
//! What tabs and panes there are, where they are and which has the focus is in
//! the [`Workspace`] of `t3k-core`. A command changes the model first and the
//! application then does what the change asks for.
//!
//! Threads: this is the UI thread; it never blocks on a pane. The thread of each
//! pane of `t3k-core` posts one message with the identifier of its pane to the
//! hub when there is something new, and posts no other until that one is
//! acknowledged, which happens when a frame is about to be drawn. So the output
//! of a pane is copied at most once per frame, however fast it comes, and at
//! most once per refresh interval while it changes nothing visible. Every pane
//! has its own flag and gate
//! ([`PaneSchedule`](crate::frame::pacing::PaneSchedule)), and one frame copies
//! every pane that is due, so a noisy pane does not delay a quiet one. Panes
//! that are not shown are answered a few times a second, see [`hidden`].
//!
//! Panes are named by their [`PaneId`] everywhere; the developer commands name
//! them by their place in the reading order.
//!
//! The application is split by what each part does: [`table`] holds the panes
//! by identifier, [`panes`] makes and retires them, [`windows`] is what belongs
//! to one window, [`chrome`] is its tab bar and pane headers, [`commands`] is
//! what a command does to the model, [`actions`] is what the user asked for,
//! [`closing`] decides what is asked before something that runs is closed and
//! [`asking`] carries that out,
//! [`dispatch`] what a key press is, [`window_commands`] what the window does
//! with its [`menus`] and [`preferences`], [`pointer`] is what the mouse means
//! on the bar, a header or a divider and [`gestures`] carries it out,
//! [`naming`] is a name of a tab or pane being typed and [`renaming`] carries
//! it out,
//! [`run`] is the loop, and [`inspect`] is what the developer commands read.

mod actions;
mod asking;
mod chrome;
pub mod clipboard;
mod closing;
mod commands;
mod config;
pub mod control;
mod dispatch;
mod edit;
pub mod event;
mod focus;
mod gestures;
mod hidden;
mod inspect;
pub mod keyboard;
mod keymap;
mod menus;
mod naming;
mod panes;
mod pointer;
mod popups;
pub mod preferences;
mod renaming;
mod route;
mod run;
mod selection;
mod shortcuts;
mod table;
pub mod title;
mod trace;
mod wakes;
mod window_commands;
mod windows;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use t3k_core::ShellCommand;
use t3k_core::model::{PaneId, Rect, Workspace};

use crate::frame::grid;
use crate::frame::pacing::Batch;
use crate::frame::recovery::{DeviceKind, Retry};
use crate::log;
use crate::render::{DeviceThread, FontKey, Fonts, Renderer};
use crate::win32;
use crate::win32::hub::{Hub, ModalDraw};
use crate::win32::window::{Class, Window, WindowOptions};
use clipboard::Clipboard;
use commands::{ChromeOptions, Geometry};
use inspect::Probe;
use panes::{PaneHost, grid_size};
use preferences::{Editor, Preferences};
use table::PaneTable;
use windows::AppWindow;

pub use actions::Executed;
pub use inspect::{Counters, Watch};
pub use run::{Tick, message_loop};
pub use window_commands::{MenuLine, MenuRecord};

/// Size of the window when it opens with one pane, in cells.
pub const START_GRID: (u32, u32) = (120, 30);

/// What the window is started with.
pub struct Settings {
    /// One pane for each: 1, 2, 4 or 8.
    pub shells: Vec<ShellCommand>,
    /// Columns and rows of each pane when the window opens.
    pub cells: (u32, u32),
    pub device: DeviceKind,
    /// Whether the window takes the keyboard focus.
    pub activate: bool,
    pub clipboard: ClipboardChoice,
    /// Whether the bytes sent to the program are recorded.
    pub trace_input: bool,
    /// Shortcuts, chrome, history and the settings file behind them.
    pub preferences: Preferences,
}

/// Where copies go and pastes come from.
pub enum ClipboardChoice {
    System,
    /// Never the Windows clipboard; a paste takes this text.
    Private(Option<String>),
}

/// The shell of a pane nothing else was asked for: Windows PowerShell by its
/// full path.
pub fn default_shell(system_directory: &Path) -> ShellCommand {
    ShellCommand::new(
        system_directory.join(r"WindowsPowerShell\v1.0\powershell.exe"),
        ["-NoLogo"],
    )
}

/// How the panes of the window are placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrangement {
    /// The fixed grid of the developer commands `pane` and `grid`, which the
    /// measurements of one window of panes were made with.
    Grid,
    /// By the tree of the visible tab.
    Model,
}

pub struct App {
    // Declared first: the swap chain must go before its window.
    win: AppWindow,
    host: PaneHost,
    /// What windows, tabs and panes there are; the truth about them.
    workspace: Workspace,
    arrangement: Arrangement,
    /// The settings that decide what chrome the window has.
    chrome_options: ChromeOptions,
    prefs: Preferences,
    /// What a new tab runs.
    shell: ShellCommand,
    /// Whether the loop ends when the model has no window left.
    quit_with_last_window: bool,
    /// Scratch space of the layout: the shown panes, and those that left.
    order: Vec<PaneId>,
    left: Vec<PaneId>,
    /// When the woken panes that are not shown are looked at next, and those
    /// being looked at.
    hidden: Batch,
    due: Vec<PaneId>,
    /// Receives the wakes of the panes and drives frames in modal loops.
    hub: Rc<Hub>,
    clipboard: Clipboard,
    retry: Retry,
    glyph_failure_logged: bool,
    probe: Option<Probe>,
    /// The time each drawn frame took, if it is being measured.
    frame_times: Option<Vec<f64>>,
    pub counters: Counters,
}

impl App {
    /// Hides the window and ends the panes. Returns whether all their terminals
    /// were closed in time, which ends the processes attached to them.
    pub fn close(&mut self) -> bool {
        self.win.window.hide();
        // Every pane is asked to close before any is waited for: each closes on
        // its own thread.
        while let Some(id) = self.win.panes.all().first().map(|slot| slot.id()) {
            if !self.remove_pane(id) {
                break;
            }
        }
        self.host.wait_closed()
    }

    /// Whether the model has closed the window.
    pub fn is_closed(&self) -> bool {
        self.win.closed
    }

    /// Lets the loop go on without a window, for the developer command which
    /// ends the run itself.
    pub fn keep_running(&mut self) {
        self.quit_with_last_window = false;
    }

    /// What went wrong inside a window procedure since the last call.
    fn take_failure(&self) -> Option<String> {
        self.hub
            .take_failure()
            .or_else(|| self.win.window.events().take_failure())
    }
}

/// Creates the window with the fixed grid of the developer commands `pane` and
/// `grid`: one pane for each shell of `settings`.
pub fn start(settings: Settings) -> Result<(Rc<RefCell<App>>, Rc<Window>), String> {
    let count = settings.shells.len();
    let shape = grid::shape(count)
        .and_then(|(columns, rows)| Some((u8::try_from(columns).ok()?, u8::try_from(rows).ok()?)));
    let Some(shape) = shape else {
        return Err(format!("there is no grid for {count} panes"));
    };
    let Some(shell) = settings.shells.first().cloned() else {
        return Err("there is no pane to show".to_owned());
    };
    open(settings, Arrangement::Grid, 1, shape, shell)
}

/// Creates the window with `tabs` tabs, each a grid of `columns` x `rows`
/// panes placed by the model. `settings.shells` says what each pane runs, tab
/// by tab in reading order; `shell` is what a new tab runs.
pub fn start_tabs(
    settings: Settings,
    tabs: usize,
    grid: (u8, u8),
    shell: ShellCommand,
) -> Result<(Rc<RefCell<App>>, Rc<Window>), String> {
    open(settings, Arrangement::Model, tabs, grid, shell)
}

fn open(
    settings: Settings,
    arrangement: Arrangement,
    tabs: usize,
    shape: (u8, u8),
    shell: ShellCommand,
) -> Result<(Rc<RefCell<App>>, Rc<Window>), String> {
    let mut workspace = Workspace::new();
    let (window_id, ids) =
        commands::open(&mut workspace, tabs, shape).map_err(|e| e.to_string())?;
    if ids.len() != settings.shells.len() {
        return Err(format!(
            "{} shells were given for {} panes",
            settings.shells.len(),
            ids.len()
        ));
    }
    // The device needs no window, so both are made at once.
    let device_thread = DeviceThread::spawn(settings.device)?;
    let class = Class::register()?;
    let options = WindowOptions {
        activate: settings.activate,
        oversize: false,
    };
    let hub = Rc::new(Hub::create()?);
    let window = Rc::new(Window::create_in(&class, options, &hub, window_id)?);
    let dpi = window.dpi()?;
    let fonts =
        Fonts::new(FontKey::new(dpi)).map_err(|e| format!("setting up DirectWrite failed: {e}"))?;
    let across_and_down = (u32::from(shape.0), u32::from(shape.1));
    let mut preferences = settings.preferences;
    if arrangement == Arrangement::Grid {
        preferences.only_pane_shortcuts();
    }
    let chrome_options = preferences.chrome_options();
    // Before the size is set, which has to leave room for it.
    if arrangement == Arrangement::Model && preferences.menu_bar() {
        window.set_menu_bar(Some(menus::bar(preferences.bindings())?))?;
    }
    let (width, height) = match arrangement {
        Arrangement::Grid => grid::window_size(fonts.cell, across_and_down, settings.cells),
        Arrangement::Model => commands::client_size(
            fonts.cell,
            across_and_down,
            settings.cells,
            tabs.max(1),
            chrome_options,
        ),
    };
    window.set_client_size(width, height)?;
    let size = window.client_size()?;
    let geometry = match arrangement {
        Arrangement::Grid => Geometry::new(size, fonts.cell),
        Arrangement::Model => Geometry::with_chrome(size, fonts.cell, chrome_options),
    };
    // Where each pane will be, so that its program starts with its size.
    let rects: Vec<Option<Rect>> = match arrangement {
        Arrangement::Grid => {
            let mut rects = Vec::with_capacity(ids.len());
            grid::pane_rects(size, ids.len(), &mut rects);
            rects.into_iter().map(Some).collect()
        }
        Arrangement::Model => ids
            .iter()
            .map(|&id| commands::body_of(&workspace, id, &geometry))
            .collect(),
    };

    // The shells start while the device is still being made.
    let clicks = win32::input::click_rules();
    let mut host = PaneHost::new(Rc::clone(&hub), clicks, settings.trace_input);
    host.scrollback = preferences.scrollback();
    let mut panes = PaneTable::default();
    for ((&id, shell), rect) in ids.iter().zip(settings.shells).zip(rects) {
        let pixels = rect.map_or((0, 0), |rect| (rect.width, rect.height));
        if let Err(error) = host.add(&mut panes, id, shell, grid_size(fonts.cell, pixels)) {
            host.close(&mut panes);
            return Err(error);
        }
    }
    if arrangement == Arrangement::Grid {
        panes.show(&ids);
    }
    let Some(&focus) = ids.first() else {
        return Err("there is no pane to show".to_owned());
    };
    window.show();

    let renderer = device_thread.join().and_then(|device| {
        if let Some(reason) = &device.fallback {
            crate::warn(&format!("using the WARP device instead: {reason}"));
        }
        Renderer::new(device, window.hwnd(), size, fonts, false).map_err(|e| e.to_string())
    });
    let renderer = match renderer {
        Ok((renderer, _)) => renderer,
        Err(error) => {
            // No shell must outlive the failed start.
            host.close(&mut panes);
            return Err(error);
        }
    };

    let clipboard = match settings.clipboard {
        ClipboardChoice::System => Clipboard::System(window.clipboard()),
        ClipboardChoice::Private(text) => Clipboard::Private { text, copied: None },
    };
    let mut app = App {
        win: AppWindow::new(renderer, Rc::clone(&window), window_id, panes, focus),
        host,
        workspace,
        arrangement,
        chrome_options,
        prefs: preferences,
        shell,
        quit_with_last_window: true,
        order: Vec::new(),
        left: Vec::new(),
        hidden: Batch::default(),
        due: Vec::new(),
        hub: Rc::clone(&hub),
        clipboard,
        retry: Retry::default(),
        glyph_failure_logged: false,
        probe: None,
        frame_times: None,
        counters: Counters::default(),
    };
    app.set_chrome_options(chrome_options);
    app.report_settings();

    let app = Rc::new(RefCell::new(app));
    let weak = Rc::downgrade(&app);
    // Called from the window procedure, as a menu opens.
    window.set_menu_state(Box::new(move |command| {
        let app = weak.upgrade()?;
        let app = app.try_borrow().ok()?;
        Some(app.menu_state(command))
    }));
    let weak = Rc::downgrade(&app);
    hub.set_modal_handler(Box::new(move || {
        let Some(app) = weak.upgrade() else {
            return ModalDraw::Idle;
        };
        match app.try_borrow_mut().map(|mut app| app.modal_step()) {
            Ok(true) => ModalDraw::Again,
            Ok(false) => ModalDraw::Idle,
            Err(_) => ModalDraw::Busy,
        }
    }));
    Ok((app, window))
}

/// Runs `action` on the app. The borrow ends with the call, so that messages
/// can be dispatched afterwards.
pub fn with_app<T>(app: &RefCell<App>, action: impl FnOnce(&mut App) -> T) -> Result<T, String> {
    let mut app = app
        .try_borrow_mut()
        .map_err(|_| "the application state is busy".to_owned())?;
    Ok(action(&mut app))
}

/// Opens the window with one tab of one pane, as the settings file says, and
/// runs until it is closed.
pub fn run() -> Result<(), String> {
    let system = win32::system_directory()?;
    let preferences = Preferences::load(config::path(), Editor::System, &system);
    let shell = preferences.shell().clone();
    let settings = Settings {
        shells: vec![shell.clone()],
        cells: START_GRID,
        device: DeviceKind::Hardware,
        activate: true,
        clipboard: ClipboardChoice::System,
        trace_input: false,
        preferences,
    };
    let (app, window) = start_tabs(settings, 1, (1, 1), shell)?;
    finish(app, window)
}

/// Opens the window with the fixed grid and runs until it is closed.
pub fn run_until_closed(settings: Settings) -> Result<(), String> {
    let (app, window) = start(settings)?;
    finish(app, window)
}

fn finish(app: Rc<RefCell<App>>, window: Rc<Window>) -> Result<(), String> {
    let result = message_loop(&app, &window, |_| Ok(Tick::Continue(None)));
    let closed = with_app(&app, App::close);
    if closed != Ok(true) {
        log::record("not every pane closed in time");
    }
    // The swap chain goes before its window.
    drop(app);
    drop(window);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_shell_is_powershell_by_its_full_path() {
        let shell = default_shell(Path::new(r"C:\Windows\System32"));
        assert_eq!(
            shell.program,
            Path::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe")
        );
        assert_eq!(shell.args, ["-NoLogo"]);
    }
}
