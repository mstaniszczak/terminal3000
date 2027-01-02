//! The terminal windows with their tabs of live panes. One pane of a window has
//! the focus: the keyboard goes to it, and the window takes its title.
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
//! by identifier, [`panes`] makes and retires them, [`broadcast`] hands what is
//! typed into one pane of a tab to the others, [`windows`] is what belongs
//! to one window, [`serving`] says which of the windows everything is about at
//! the moment, [`chrome`] is the tab bar and the pane headers, [`commands`] is
//! what a command does to the model, [`actions`] is what the user asked for,
//! [`attention`] what the alerts of Claude Code say of the panes and how that
//! is shown,
//! [`closing`] decides what is asked before something that runs is closed and
//! [`asking`] carries that out,
//! [`dispatch`] what a key press is, [`window_commands`] what the window does
//! with its [`menus`] and [`preferences`], [`pointer`] is what the mouse means
//! on the bar, a header or a divider and [`gestures`] carries it out,
//! [`crossing`] says which window a header dragged out of its own is over,
//! [`requests`] is what another program asks for over the control pipe,
//! [`naming`] is a name of a tab or pane being typed and [`renaming`] carries
//! it out, [`finding`] is the search of one pane and [`searching`] carries it
//! out, [`layouts`] opens a layout and describes what is open as one,
//! [`session`] keeps what is open for the next start,
//! [`links`] is a link under the pointer and what Ctrl+click does with it,
//! [`drag`] is what files dragged over a pane mean and [`dropping`] carries that
//! out,
//! [`run`] is the loop, and [`inspect`] is what the developer commands read.

pub mod about;
mod actions;
mod alerts;
mod asking;
pub mod attention;
mod broadcast;
mod chrome;
pub mod clipboard;
mod closing;
mod commands;
mod config;
mod conpty;
mod copying;
mod crossing;
pub use config::path as settings_file;
pub use crossing::PointerOn;
pub mod control;
mod dispatch;
mod drag;
mod dropping;
mod edit;
pub mod event;
mod far_end;
mod finding;
mod focus;
mod gestures;
mod hidden;
mod inspect;
pub mod instance;
pub mod keyboard;
mod keymap;
mod launching;
mod layouts;
mod links;
mod menus;
mod naming;
mod opening;
mod panes;
mod pointer;
mod popups;
pub mod preferences;
mod renaming;
mod requests;
mod route;
mod run;
mod searching;
mod selection;
mod sending;
mod sends;
mod serving;
mod session;
mod shell_files;
mod shortcuts;
mod table;
pub mod title;
mod trace;
mod transfers;
mod wakes;
mod window_commands;
mod windows;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use t3k_core::ShellCommand;
use t3k_core::control::Reply;
use t3k_core::model::{PaneId, Rect, WindowId, Workspace};
use t3k_core::text_size::{DEFAULT_FONT_SIZE, TextSize};

use crate::frame::grid;
use crate::frame::pacing::Batch;
use crate::frame::recovery::{DeviceKind, Retry};
use crate::frame::terminal::packed;
use crate::log;
use crate::platform;
use crate::platform::about::AboutWindow;
use crate::platform::hub::Hub;
use crate::platform::icon::LoadingIcons;
use crate::platform::pipe::Accepted;
use crate::platform::pipe::OwnNames;
use crate::platform::types::ModalDraw;
use crate::platform::types::WindowOptions;
use crate::platform::window::{Class, Window};
use crate::render::shared::Engine;
use crate::render::{DeviceThread, FontKey, Fonts, RenderError};
use attention::Blink;
use clipboard::Clipboard;
use commands::{ChromeOptions, Geometry};
use dropping::Drops;
use inspect::Probe;
use instance::InstanceError;
use launching::Launches;
use links::Browser;
use opening::Opening;
use panes::{PaneHost, grid_size};
use preferences::{Editor, Preferences};
use requests::Serving;
use serving::Windows;
use table::PaneTable;
use transfers::Transfers;
use windows::AppWindow;

pub use actions::Executed;
pub use alerts::Record as EventRecord;
pub use dropping::DragView;
pub use inspect::{Counters, LaunchFacts, StartTimes, TabBarView, Watch};
pub use requests::Serve;
pub use run::{Tick, message_loop};
pub use searching::SearchView;
pub use sends::SendView;
pub use transfers::CopyView;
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
    /// Whether, and as what, it takes the requests of other programs.
    pub serve: Serve,
}

impl Settings {
    /// The same settings for a second try at the start.
    fn again(&self) -> Self {
        Self {
            shells: self.shells.clone(),
            cells: self.cells,
            device: self.device,
            activate: self.activate,
            clipboard: self.clipboard.clone(),
            trace_input: self.trace_input,
            preferences: self.preferences.clone(),
            serve: self.serve.again(),
        }
    }
}

/// Where copies go and pastes come from.
#[derive(Clone)]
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
    /// The About window while it is open; the only one of the program. Declared
    /// before the windows: it goes before its owner.
    about: Option<AboutWindow>,
    /// The windows, read as the one being served; see [`App::in_window`].
    /// Declared before the engine: their swap chains go before the device.
    win: Windows<AppWindow>,
    /// Draws all of them.
    engine: Engine,
    host: PaneHost,
    /// The panes of the start whose shells are still to be launched.
    launches: Launches,
    /// Takes the requests of other programs, while it does.
    serving: Option<Serving>,
    /// What became of the events that hooks sent.
    events: alerts::Events,
    /// What is kept of drops of files beside the drags of the windows.
    drops: Drops,
    /// What the developer driver says is under its scripted pointer; `None`
    /// asks the system.
    pointer_on: Option<PointerOn>,
    /// What is open, kept for the next start; `None` where no session is kept:
    /// in the developer commands unless one is named to them, and in a program
    /// that stands beside another.
    session: Option<session::Keeper>,
    /// The copies of dropped files that run.
    transfers: Transfers,
    /// What windows, tabs and panes there are; the truth about them.
    workspace: Workspace,
    arrangement: Arrangement,
    /// The settings that decide what chrome the window has.
    chrome_options: ChromeOptions,
    /// The size of the text of all panes; the engine and the windows follow it
    /// in [`App::settle_text_size`].
    text_size: TextSize,
    prefs: Preferences,
    /// What a new tab runs.
    shell: ShellCommand,
    /// What further windows are made with: like the first one.
    class: Class,
    options: WindowOptions,
    /// See [`App::ignore_pointer`].
    pointer_ignored: bool,
    cells: (u32, u32),
    /// The application itself, for what the windows call.
    me: Weak<RefCell<App>>,
    /// The window that was used last, see [`App::in_front`].
    front: WindowId,
    /// Panes whose programs ended and that are to close by themselves.
    ended: Vec<PaneId>,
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
    /// What a clicked link is opened with.
    browser: Browser,
    /// The phase of the blinking tabs.
    blink: Blink,
    retry: Retry,
    glyph_failure_logged: bool,
    probe: Option<Probe>,
    /// The time each drawn frame took, if it is being measured.
    frame_times: Option<Vec<f64>>,
    pub counters: Counters,
    /// What `dev workspace` reports about the start.
    start_times: StartTimes,
}

impl App {
    /// Hides the window and ends the panes. Returns whether all their terminals
    /// were closed in time, which ends the processes attached to them.
    pub fn close(&mut self) -> bool {
        self.about = None;
        for window in self.win.iter() {
            window.window.hide();
        }
        // With the windows out of sight: this writes a file. Before the name is
        // given up, so that a program started meanwhile does not read what is
        // about to be replaced.
        self.close_session();
        // While all is still there: what waits is answered first.
        self.stop_serving();
        // While the panes are there to be named in what is logged.
        self.close_transfers();
        // Every pane is asked to close before any is waited for: each closes on
        // its own thread.
        self.in_each_window(|app| {
            while let Some(id) = app.win.panes.all().first().map(|slot| slot.id()) {
                if !app.remove_pane(id) {
                    break;
                }
            }
        });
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

    /// What went wrong inside a window procedure since the last call; the hub
    /// keeps it for all its windows.
    fn take_failure(&self) -> Option<String> {
        self.hub.take_failure()
    }
}

/// Creates the window with the fixed grid of the developer commands `pane` and
/// `grid`: one pane for each shell of `settings`.
pub fn start(settings: Settings) -> Result<Rc<RefCell<App>>, String> {
    let count = settings.shells.len();
    let shape = grid::shape(count)
        .and_then(|(columns, rows)| Some((u8::try_from(columns).ok()?, u8::try_from(rows).ok()?)));
    let Some(shape) = shape else {
        return Err(format!("there is no grid for {count} panes"));
    };
    let Some(shell) = settings.shells.first().cloned() else {
        return Err("there is no pane to show".to_owned());
    };
    open(settings, Arrangement::Grid, 1, (1, shape), shell, None)
}

/// Creates `windows` windows with `tabs` tabs each, every tab a grid of
/// `columns` x `rows` panes placed by the model. `settings.shells` says what
/// each pane runs, window by window and tab by tab in reading order; `shell` is
/// what a new tab runs.
pub fn start_tabs(
    settings: Settings,
    windows: usize,
    tabs: usize,
    grid: (u8, u8),
    shell: ShellCommand,
) -> Result<Rc<RefCell<App>>, String> {
    open(
        settings,
        Arrangement::Model,
        windows,
        (tabs, grid),
        shell,
        None,
    )
}

/// What a start found in the session file.
#[derive(Debug, Default)]
pub struct SessionFound {
    pub restored: bool,
    /// Why the file was not opened.
    pub problem: Option<String>,
}

/// [`start_tabs`] for a start that keeps its session in `file`: the windows of
/// the file are opened in place of those asked for, if there are any and the
/// settings ask for that, and from then on the session is kept there. Only a
/// plain start has one: not one that a command asked for, or that was told not
/// to restore.
pub fn start_with_session(
    settings: Settings,
    windows: usize,
    tabs: usize,
    grid: (u8, u8),
    shell: ShellCommand,
    file: PathBuf,
) -> Result<(Rc<RefCell<App>>, SessionFound), String> {
    let preferences = &settings.preferences;
    let reads = preferences.settings().restore_session;
    let found = if reads {
        let own = requests::PaneLaunch::shell(shell.clone());
        session::load(&file, preferences.settings(), &own, |shell| {
            preferences.resolve_shell(shell)
        })
    } else {
        session::Found::Nothing
    };
    let mut said = SessionFound::default();
    let mut keep = true;
    let app = match found {
        session::Found::Session(read) => {
            let content = instance::Content {
                id: String::new(),
                layout: *read.layout,
                launches: read.launches,
                activate: settings.activate,
                whole: true,
            };
            let usual = settings.again();
            let one = (1, (1, 1));
            let reopen = Some((content, read.replaced));
            let opened = open(settings, Arrangement::Model, 1, one, shell.clone(), reopen);
            match opened {
                Ok(app) => {
                    said.restored = true;
                    app
                }
                Err(why) => {
                    // The file is put aside only if the usual start works: if
                    // not, the session was not what stopped it.
                    let app = start_tabs(usual, windows, tabs, grid, shell)?;
                    let rejected = session::not_opened(&file, &why);
                    keep = rejected.keep;
                    said.problem = Some(rejected.message);
                    app
                }
            }
        }
        session::Found::Nothing => start_tabs(settings, windows, tabs, grid, shell)?,
        session::Found::Rejected(rejected) => {
            keep = rejected.keep;
            said.problem = Some(rejected.message);
            start_tabs(settings, windows, tabs, grid, shell)?
        }
    };
    with_app(&app, |app| {
        if keep {
            app.keep_session(file, reads);
        }
        if let Some(problem) = &said.problem {
            app.in_front(|app| app.show_error(app.win.focus, problem.clone()));
        }
    })?;
    Ok((app, said))
}

fn open(
    mut settings: Settings,
    arrangement: Arrangement,
    windows: usize,
    grid: (usize, (u8, u8)),
    shell: ShellCommand,
    // The session of the last run, which takes the place of the grid as what a
    // command asks for does, with the panes whose shell was replaced.
    restored: Option<(instance::Content, Vec<(usize, String)>)>,
) -> Result<Rc<RefCell<App>>, String> {
    let (serve, first) = std::mem::replace(&mut settings.serve, Serve::Nobody).split();
    let (start, caller, replaced) = match (first, restored) {
        (Some(first), _) => (Some(first.content), Some(first.caller), Vec::new()),
        (None, Some((content, replaced))) => (Some(content), None, replaced),
        (None, None) => (None, None, Vec::new()),
    };
    // Held here until the application is there: if it cannot be opened, the
    // caller is told why while the pipe is still served.
    let mut held = Held {
        serve,
        serving: None,
        caller,
        replaced,
    };
    let id = start.as_ref().map(|start| start.id.clone());
    let app = assemble(
        settings,
        arrangement,
        windows,
        grid,
        shell,
        start,
        &mut held,
    );
    instance::refused_on_failure(app, id.as_deref().unwrap_or(""), held.caller.take())
}

/// What the opening of the application takes from and leaves to its caller.
struct Held {
    serve: Serve,
    /// The server, from when it reports to a window until the application has
    /// it.
    serving: Option<Serving>,
    /// Who started the program with a command and has not been answered.
    caller: Option<Accepted>,
    /// The panes of a restored session, by their number in reading order, that
    /// got the default shell in place of what the file said, and what is to be
    /// said over each.
    replaced: Vec<(usize, String)>,
}

fn assemble(
    settings: Settings,
    arrangement: Arrangement,
    windows: usize,
    (tabs, shape): (usize, (u8, u8)),
    shell: ShellCommand,
    // What a command started the program with, or the session of the last run,
    // takes the place of the grid.
    start: Option<instance::Content>,
    held: &mut Held,
) -> Result<Rc<RefCell<App>>, String> {
    let restoring = start.is_some() && held.caller.is_none();
    let mut workspace = Workspace::new();
    let planned = match &start {
        Some(start) => Some(
            workspace
                .open_layout(&start.layout)
                .map_err(|e| e.to_string())?,
        ),
        None => None,
    };
    let (window_id, ids) = match &planned {
        Some(opening) => {
            let first = opening
                .windows
                .first()
                .ok_or("there is no window to show")?;
            (first.window, Vec::new())
        }
        None => commands::open(&mut workspace, tabs, shape).map_err(|e| e.to_string())?,
    };
    let mut shells = if start.is_some() {
        Vec::new()
    } else {
        settings.shells
    };
    let expected = ids.len() * windows.max(1);
    if expected != shells.len() {
        return Err(format!(
            "{} shells were given for {expected} panes",
            shells.len()
        ));
    }
    // Those of the other windows, which are opened after this one.
    let others = shells.split_off(ids.len());
    // The device needs no window, so both are made at once. Neither do the
    // icons.
    let device_thread = DeviceThread::spawn(settings.device)?;
    let icons = LoadingIcons::start();
    let class = Class::register()?;
    let options = WindowOptions {
        activate: settings.activate,
        oversize: false,
    };
    let hub = Rc::new(Hub::create()?);
    let window = Rc::new(Window::create_in(&class, options, &hub)?);
    let mut start_times = StartTimes {
        window: platform::ticks_now(),
        ..StartTimes::default()
    };
    let dpi = window.dpi()?;
    let mut preferences = settings.preferences;
    if arrangement == Arrangement::Grid {
        preferences.only_pane_shortcuts();
    }
    let text_size = TextSize::new(preferences.font_size());
    let key = FontKey {
        points: text_size.points() as f32,
        ..FontKey::new(dpi)
    };
    let fonts = Fonts::with_family(key, preferences.font_family())
        .map_err(|e| format!("setting up DirectWrite failed: {e}"))?;
    // Before the window is shown: its first paint is that of a pane.
    window.set_background(packed(preferences.palette().background));
    let chrome_options = preferences.chrome_options();
    // Before the size is set, which has to leave room for it.
    if arrangement == Arrangement::Model && preferences.menu_bar() {
        window.set_menu_bar(Some(menus::bar(preferences.bindings())?))?;
    }
    let mut opening = Opening {
        tabs,
        shape,
        cells: settings.cells,
        named: false,
    };
    // With larger or other text the usual columns and rows may not fit on the
    // screen.
    let other = text_size.points() > DEFAULT_FONT_SIZE || preferences.font_family().is_some();
    let cut = arrangement == Arrangement::Model && other;
    if cut {
        let room = window.client_room(preferences.menu_bar())?;
        opening = opening.within(room, fonts.cell, dpi, arrangement, chrome_options);
    }
    let extents = match &start {
        Some(start) => Some(layouts::extents(
            &start.layout,
            &window,
            (fonts.cell, dpi),
            chrome_options,
            settings.cells,
            preferences.menu_bar(),
        )?),
        None => None,
    };
    let (width, height) = match extents.as_ref().and_then(|extents| extents.first()) {
        Some(extent) => extent.normal(),
        None => opening.size(fonts.cell, dpi, arrangement, chrome_options),
    };
    window.set_client_size(width, height)?;
    // A session may be of a larger screen than there is now.
    if cut || restoring {
        // Where the system puts it, a window of all the room would reach past
        // the screen.
        window.keep_on_screen()?;
    }
    let size = window.client_size()?;
    let geometry = match arrangement {
        Arrangement::Grid => Geometry::new(size, fonts.cell),
        Arrangement::Model => Geometry::with_chrome(size, fonts.cell, dpi, chrome_options),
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

    let focus = match ids.first() {
        Some(&first) => first,
        None => commands::active_tab(&workspace, window_id)
            .map(|tab| tab.focus)
            .ok_or("there is no pane to show")?,
    };
    // The shell of the focused pane starts while the device is still being
    // made. The others would hold up the first frame.
    let clicks = platform::input::click_rules();
    let mut host = PaneHost::new(Rc::clone(&hub), clicks, settings.trace_input);
    host.apply_settings(&preferences);
    // Before the first pane, which is told the name. The application runs
    // without it if it cannot be served.
    let serve = std::mem::replace(&mut held.serve, Serve::Nobody);
    let not_served = match requests::start_server(serve, &hub) {
        Ok(serving) => {
            held.serving = serving;
            None
        }
        Err(error) => Some(error),
    };
    host.pipe = held.serving.as_ref().map(|serving| serving.name.clone());
    let mut panes = PaneTable::default();
    let mut launches = Launches::default();
    for ((&id, shell), rect) in ids.iter().zip(shells).zip(rects) {
        let pixels = rect.map_or((0, 0), |rect| (rect.width, rect.height));
        let grid = grid_size(fonts.cell, pixels);
        let made = if id == focus {
            host.add(&mut panes, id, shell, grid)
        } else {
            launches.add(id);
            host.prepare(&mut panes, id, shell, grid)
        };
        if let Err(error) = made {
            host.close(&mut panes);
            return Err(error);
        }
    }
    if arrangement == Arrangement::Grid {
        panes.show(&ids);
    }
    // Before any window is on the screen.
    icons.give_to(&window);
    // The windows of a command are shown once their content is known to fit.
    if start.is_none() {
        window.show();
    }

    let renderer = device_thread.join().and_then(|device| {
        start_times.device = Some(device.finished);
        if let Some(reason) = &device.fallback {
            crate::warn(&format!("using the WARP device instead: {reason}"));
        }
        let drawn = |e: RenderError| e.to_string();
        let mut engine = Engine::new(device, fonts, false).map_err(drawn)?;
        let surface = engine.open(window.hwnd(), size, dpi).map_err(drawn)?;
        start_times.surface = Some(platform::ticks_now());
        Ok((engine, surface))
    });
    let (engine, surface) = match renderer {
        Ok(made) => made,
        Err(error) => {
            // No shell must outlive the failed start.
            host.close(&mut panes);
            return Err(error);
        }
    };

    let clipboard = match settings.clipboard {
        ClipboardChoice::System => Clipboard::System(hub.clipboard()),
        ClipboardChoice::Private(text) => Clipboard::Private { text, copied: None },
    };
    let mut app = App {
        about: None,
        win: Windows::new(AppWindow::new(
            surface,
            Rc::clone(&window),
            window_id,
            panes,
            focus,
        )),
        engine,
        host,
        launches,
        serving: held.serving.take(),
        events: alerts::Events::default(),
        drops: Drops::default(),
        pointer_ignored: false,
        pointer_on: None,
        session: None,
        transfers: Transfers::default(),
        workspace,
        arrangement,
        chrome_options,
        text_size,
        prefs: preferences,
        shell,
        class,
        options,
        cells: settings.cells,
        me: Weak::new(),
        front: window_id,
        ended: Vec::new(),
        quit_with_last_window: true,
        order: Vec::new(),
        left: Vec::new(),
        hidden: Batch::default(),
        due: Vec::new(),
        hub: Rc::clone(&hub),
        clipboard,
        browser: Browser::Recorded(Vec::new()),
        retry: Retry::default(),
        blink: Blink::default(),
        glyph_failure_logged: false,
        probe: None,
        frame_times: None,
        counters: Counters::default(),
        start_times,
    };
    app.set_chrome_options(chrome_options);
    let app = Rc::new(RefCell::new(app));
    with_app(&app, |own| own.me = Rc::downgrade(&app))?;
    window.set_menu_state(opening::menu_state(Rc::downgrade(&app), window_id));
    window.set_drop_handler(opening::drop_handler(Rc::downgrade(&app), window_id));
    let mut told = layouts::Told::default();
    if restoring && let (Some(start), Some(opening), Some(extents)) = (&start, &planned, &extents) {
        let replaced = &held.replaced;
        let shown = with_app(&app, |app| {
            app.show_restored(opening, extents, &start.launches, start.activate, replaced)
        })?;
        match shown {
            Ok(said) => told = said,
            Err(error) => {
                // No shell must outlive the failed start.
                with_app(&app, App::close)?;
                return Err(error);
            }
        }
    }
    if let (Some(start), Some(opening), Some(extents), Some(caller)) =
        (&start, &planned, &extents, held.caller.take())
    {
        let shown = with_app(&app, |app| {
            let shown = app.show_start(opening, extents, &start.launches, start.activate);
            let outcome = shown.map(|()| layouts::started(opening, start.whole));
            let failed = outcome
                .as_ref()
                .err()
                .map(|failure| failure.message.clone());
            let id = start.id.clone();
            instance::tell(caller, &Reply { id, outcome });
            app.counters.requests += 1;
            failed
        })?;
        if let Some(error) = shown {
            // As where no start came of the first request.
            std::thread::sleep(instance::LAST_REQUESTS);
            // No shell must outlive the failed start.
            with_app(&app, App::close)?;
            return Err(error);
        }
    }
    with_app(&app, App::report_settings)?;
    if let Some(error) = not_served {
        let text = format!("control commands do not work: {error}");
        with_app(&app, |app| {
            app.in_front(|app| app.show_error(app.win.focus, text))
        })?;
    }
    with_app(&app, App::report_conpty)?;
    // After what is said of the settings, so that this is what is read.
    with_app(&app, |app| app.tell_restored(told))?;
    let weak = Rc::downgrade(&app);
    hub.set_end_handler(Box::new(move |said| {
        // Busy only if the handler itself caused the message.
        if let Some(app) = weak.upgrade()
            && let Ok(mut app) = app.try_borrow_mut()
        {
            app.end_of_session(said);
        }
    }));
    let weak = Rc::downgrade(&app);
    hub.set_modal_handler(Box::new(move || {
        let Some(app) = weak.upgrade() else {
            return ModalDraw::Idle;
        };
        let drawn = app.try_borrow_mut().map(|mut app| app.modal_step());
        drawn.unwrap_or(ModalDraw::Busy)
    }));
    // Without a grid there are no others, and no chunk size.
    for shells in others.chunks(ids.len().max(1)) {
        let opened = with_app(&app, |app| app.open_another(tabs, shape, shells))?;
        if let Err(error) = opened {
            // No shell must outlive the failed start.
            with_app(&app, App::close)?;
            return Err(error);
        }
    }
    Ok(app)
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
/// runs until it is closed. With `session`, and if those settings ask for it,
/// the session of the last run takes its place and this one is saved.
pub fn run(session: bool) -> Result<(), String> {
    // Before there is a window: whether another program gets one instead.
    let name = instance::own_name();
    let serve = match instance::bare_start(name.clone(), true)? {
        instance::Bare::HandedOver => return Ok(()),
        instance::Bare::Run(serve) => serve,
    };
    // A program beside another one leaves the session to it.
    let holds = name.is_ok_and(|name| instance::holds(&serve, &name));
    let system = platform::system_directory()?;
    let preferences = Preferences::load(config::path(), Editor::System, &system);
    finish(open_one(preferences, serve, holds, session)?)
}

/// Runs the program that a command started: it shows nothing before it has
/// been told what to open.
pub fn run_instance() -> Result<(), InstanceError> {
    let system = platform::system_directory().map_err(InstanceError::Start)?;
    let preferences = Preferences::load(config::path(), Editor::System, &system);
    let name = instance::own_name().map_err(InstanceError::Start)?;
    let begin = instance::await_start(
        &name,
        preferences.settings(),
        preferences.shell(),
        |shell| preferences.resolve_shell(shell),
        instance::FIRST_REQUEST,
    )
    .map_err(InstanceError::Start)?;
    match begin {
        instance::Begin::Start(serve) => {
            // What the command asks for is opened, and nothing of the last run,
            // whose session stays as it is.
            let opened = open_one(preferences, serve, true, false);
            instance::opened_then_run(opened, finish)
        }
        instance::Begin::Yielded | instance::Begin::Ended(_) => Ok(()),
    }
}

/// Why a copy of the program keeps no session, if it keeps none: `holds` is
/// whether it is the one program of its name, and `elevated` whether it runs as
/// administrator. An elevated one has a name of its own, so that it holds it
/// beside one that is not: both would restore and replace the same file, the
/// tabs of the one coming back with the rights of the other.
fn no_session(holds: bool, elevated: bool) -> Option<&'static str> {
    if elevated {
        Some("this copy of the program runs as administrator")
    } else if !holds {
        Some("this copy of the program runs beside another one")
    } else {
        None
    }
}

/// Opens the application of the user. `holds` is whether it is the one program
/// of its name, which alone keeps the session, and `plain` whether it was
/// started to have one.
fn open_one(
    preferences: Preferences,
    serve: Serve,
    holds: bool,
    plain: bool,
) -> Result<Rc<RefCell<App>>, String> {
    let shell = preferences.shell().clone();
    // If it cannot be told whether this process is elevated, it counts as such.
    let elevated = OwnNames::current().map_or(true, |own| own.elevated);
    let settings = Settings {
        shells: vec![shell.clone()],
        cells: START_GRID,
        device: DeviceKind::Hardware,
        activate: true,
        clipboard: ClipboardChoice::System,
        trace_input: false,
        preferences,
        serve,
    };
    let file = config::path().map(|settings| session::file_beside(&settings));
    let without = no_session(holds, elevated);
    let (app, _) = open_start(settings, shell, file, plain, without)?;
    // Here and nowhere else: whatever else makes an application, the developer
    // commands and the tests, keeps the addresses instead of opening them.
    with_app(&app, |app| app.browser = Browser::System)?;
    Ok(app)
}

/// Opens one tab of one pane of `shell`. A `plain` start has the session in
/// `file`, unless `without` says why this copy of the program keeps none. Any
/// other start never reads, writes or removes it.
fn open_start(
    settings: Settings,
    shell: ShellCommand,
    file: Option<PathBuf>,
    plain: bool,
    without: Option<&str>,
) -> Result<(Rc<RefCell<App>>, SessionFound), String> {
    let wanted = plain && settings.preferences.settings().restore_session;
    if let Some(file) = file.filter(|_| plain && without.is_none()) {
        return start_with_session(settings, 1, 1, (1, 1), shell, file);
    }
    let app = start_tabs(settings, 1, 1, (1, 1), shell)?;
    if wanted && let Some(why) = without {
        let told = format!("the session is neither restored nor saved: {why}");
        with_app(&app, |app| {
            app.in_front(|app| app.show_if_quiet(app.win.focus, told))
        })?;
    }
    Ok((app, SessionFound::default()))
}

/// Opens the window with the fixed grid and runs until it is closed.
pub fn run_until_closed(settings: Settings) -> Result<(), String> {
    finish(start(settings)?)
}

fn finish(app: Rc<RefCell<App>>) -> Result<(), String> {
    let result = message_loop(&app, |_| Ok(Tick::Continue(None)));
    let closed = with_app(&app, App::close);
    if closed != Ok(true) {
        log::record("not every pane closed in time");
    }
    // Nothing else is left to say it in.
    if let Ok(Some(error)) = with_app(&app, App::take_session_failure) {
        platform::window::error_box(&error);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: an elevated copy, which has a name of its own, restored and
    /// replaced the session of the one that is not.
    #[test]
    fn only_the_one_copy_that_is_not_elevated_keeps_a_session() {
        assert_eq!(no_session(true, false), None);
        for (holds, elevated) in [(true, true), (false, true)] {
            let why = no_session(holds, elevated).expect("no session");
            assert!(why.ends_with("administrator"), "{why}");
        }
        let beside = no_session(false, false).expect("no session");
        assert!(beside.ends_with("beside another one"), "{beside}");
    }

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
