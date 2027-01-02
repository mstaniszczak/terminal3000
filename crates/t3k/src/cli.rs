//! Command-line parsing, kept free of side effects so it can be unit tested.
//! There are `--version`, `--help`, `--no-restore`, the user commands of
//! [`control`] and
//! [`hooks`], and the developer commands `dev render`, `dev pane`, `dev grid`,
//! `dev workspace` and, hidden, `dev emit` (runs inside a pane), `dev args`,
//! `dev sleep` and `dev detach-test` (for tests of how the program is called),
//! and `dev far-end` (the far end of a send, for tests).

pub mod control;
pub mod hooks;
pub mod layout_files;
pub mod send;

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use t3k_core::model::{MAX_GRID_SIDE, MAX_PANES, MAX_PANES_PER_TAB};

use crate::branding::EXE_NAME;
use crate::dev::{FarEndArgs, parse_far_end};
use crate::frame::recovery::DeviceKind;

/// The variable by which a test has the program stand for the far end of a
/// session under another name, `ssh.exe` for one: it holds what follows
/// `dev far-end`, one argument on each line.
const FAR_END_VARIABLE: &str = "T3K_DEV_FAR_END";

/// The arguments to act on: those the program was started with, unless
/// [`FAR_END_VARIABLE`] makes it the far end. That is only for a copy of the
/// program under another name, and never for a developer command: the program
/// under its own name is itself whatever the variable says.
pub fn arguments(given: impl Iterator<Item = OsString>) -> Vec<OsString> {
    // A name that cannot be told is taken for the program's own.
    let renamed = std::env::current_exe().is_ok_and(|exe| is_renamed(&exe));
    let far_end = renamed
        .then(|| std::env::var(FAR_END_VARIABLE).ok())
        .flatten();
    replaced(given.collect(), far_end)
}

fn is_renamed(exe: &Path) -> bool {
    exe.file_stem()
        .is_some_and(|stem| !stem.eq_ignore_ascii_case(EXE_NAME))
}

fn replaced(given: Vec<OsString>, far_end: Option<String>) -> Vec<OsString> {
    let Some(far_end) = far_end.filter(|_| given.first().is_none_or(|first| first != "dev")) else {
        return given;
    };
    ["dev", "far-end"]
        .into_iter()
        .chain(far_end.lines())
        .map(OsString::from)
        .collect()
}

/// The idle measurement of `--run-ms` starts this long after the first frame.
pub const IDLE_SETTLE_MS: u32 = 2000;
/// How long `dev pane` runs if `--run-ms` does not say.
const PANE_RUN_MS: u32 = 5000;
/// Upper bound for every number on the command line; keeps the preallocated
/// sample buffers small.
const MAX_NUMBER: u32 = 1_000_000;

/// What changes between two frames of a load test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    Full,
    Row,
}

impl Load {
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Row => "row",
        }
    }
}

/// What `dev render` does with its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    Interactive,
    ExitAfterFirstFrame,
    RunMs(u32),
    Bench { frames: u32, load: Load },
    Paced { ms: u32, load: Load },
    SelfTest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderOptions {
    pub mode: RenderMode,
    pub device: DeviceKind,
    pub capture: Option<PathBuf>,
    /// 1 or 8.
    pub panes: u8,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            mode: RenderMode::Interactive,
            device: DeviceKind::Hardware,
            capture: None,
            panes: 1,
        }
    }
}

/// What `dev pane` runs and does with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneOptions {
    pub shell: PathBuf,
    pub args: Vec<String>,
    /// Typed once the shell is ready; `\r` of the command line is Enter.
    pub type_text: Option<String>,
    pub run_ms: u32,
    pub device: DeviceKind,
    /// Reports how long it took until the screen held this text.
    pub until: Option<String>,
    pub capture: Option<PathBuf>,
    /// Behaves like a modal loop of the system for this long after typing.
    pub modal_ms: Option<u32>,
    /// Resizes the window to this grid before typing.
    pub resize: Option<(u16, u16)>,
    /// A script of key and mouse input, run after `--type`; see `dev::script`.
    pub keys: Option<String>,
    /// What a paste takes, with `\r`, `\n`, `\t`, `\e` and `\\` escapes. The
    /// Windows clipboard is never used by `dev pane`.
    pub clipboard_text: Option<String>,
    /// Like `clipboard_text`, from a UTF-8 file, as it is.
    pub clipboard_file: Option<PathBuf>,
    /// Reports the bytes sent to the program.
    pub trace_input: bool,
}

/// How long `dev grid` runs a script if `--run-ms` does not say.
const GRID_RUN_MS: u32 = 15_000;
/// Columns and rows of each pane of a grid if `--cells` does not say.
const GRID_CELLS: (u32, u32) = (60, 30);
/// Longest `--seconds` of a load.
const MAX_SECONDS: u32 = 3600;
/// Most keys of a latency run.
const MAX_KEYS: u32 = 10_000;

/// What `dev grid` does with its panes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GridMode {
    /// The window takes the focus and stays until it is closed.
    Interactive,
    /// Like `dev pane`: run a script, watch, report.
    Script { run_ms: u32, keys: Option<String> },
    /// Nothing happens for this long.
    Idle { ms: u32 },
    /// Every pane runs `dev emit agent`.
    Load { seconds: u32 },
    /// Keys are typed into pane 1, which echoes them; with `flood` pane 0
    /// prints without end meanwhile.
    Latency { keys: u32, flood: bool },
    /// Every pane fills its scrollback.
    FillScrollback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridOptions {
    /// 1, 2, 4 or 8.
    pub panes: u8,
    /// The shell of the panes that do not run a generator; PowerShell if not
    /// given.
    pub shell: Option<PathBuf>,
    pub args: Vec<String>,
    pub device: DeviceKind,
    /// Columns and rows of each pane.
    pub cells: (u32, u32),
    pub mode: GridMode,
    pub capture: Option<PathBuf>,
}

/// How long `dev workspace` runs a script if `--run-ms` does not say.
const WORKSPACE_RUN_MS: u32 = 15_000;
/// Most tab switches of `--switch`.
const MAX_SWITCHES: u32 = 10_000;
/// Every tab of every window holds a pane, so neither can be more than this.
const MAX_OPEN: u32 = MAX_PANES as u32;
// The largest grid fits into a tab, so `--grid` needs no check of its own for
// the panes of a tab.
const _: () = assert!(MAX_GRID_SIDE as usize * MAX_GRID_SIDE as usize <= MAX_PANES_PER_TAB);

/// What `dev workspace` does with its windows. It never takes the focus.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceMode {
    /// Run a script, watch, report.
    Script { run_ms: u32, keys: Option<String> },
    /// Nothing happens for this long.
    Idle { ms: u32 },
    /// The panes of the hidden tabs print like agents; with `hidden_flood`
    /// one of them prints without end instead and the others do nothing.
    HiddenLoad { seconds: u32, hidden_flood: bool },
    /// Switches between the tabs this many times.
    Switch { times: u32 },
    /// Keys are typed into a pane that echoes them; with `hidden_flood` a
    /// pane of a hidden tab prints without end meanwhile.
    Latency { keys: u32, hidden_flood: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceOptions {
    /// Tabs of each window.
    pub tabs: u32,
    /// Columns and rows of panes in each tab.
    pub grid: (u8, u8),
    pub windows: u32,
    /// A settings file; without one the built-in defaults apply. The one in
    /// `%APPDATA%` is never read.
    pub settings: Option<PathBuf>,
    /// Keep the session in this file and open what it holds, as the start of
    /// the program does with its own, if `settings` ask for that. The one of
    /// the user is refused.
    pub session: Option<PathBuf>,
    /// A layout file that is opened at the start, beside the windows that the
    /// other options ask for.
    pub layout: Option<PathBuf>,
    /// The pipe to take requests on while the script runs; without one there
    /// is no server.
    pub pipe: Option<String>,
    /// The shell of the panes that do not run a generator; PowerShell if not
    /// given.
    pub shell: Option<PathBuf>,
    pub args: Vec<String>,
    pub device: DeviceKind,
    /// Columns and rows of cells of each pane.
    pub cells: (u32, u32),
    pub mode: WorkspaceMode,
    /// The script starts with the first turn of the loop, before the first
    /// frame, and does not wait for the shells.
    pub at_once: bool,
    pub capture: Option<PathBuf>,
    /// The files that the drag tokens of the script drag, as they are written.
    pub drop_files: Vec<PathBuf>,
    /// The program is started as a user or a command starts it, not with a
    /// grid; `pipe` is its name.
    pub instance: Option<InstanceStart>,
    /// The report goes to this file instead of standard output.
    pub report: Option<PathBuf>,
}

/// Which of the starts of the program `dev workspace --instance` takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceStart {
    /// The start without arguments.
    Bare,
    /// The start by a command.
    Started,
}

/// What `dev emit` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Emit {
    /// Numbered lines as fast as possible.
    Flood { bytes: u64 },
    /// Numbered lines after a pause, then staying around for a while.
    Lines {
        count: u32,
        delay_ms: u32,
        hold_ms: u32,
    },
    /// Output like that of a busy coding agent.
    Agent { seconds: u32 },
    /// Every byte of input back.
    Echo,
}

/// What the process was asked to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// No arguments, or `--no-restore`: start the terminal. `session` is
    /// whether this run has the session: opens the saved one and replaces it.
    Run { session: bool },
    /// `--instance`: the program that a command starts to carry it out.
    Instance,
    /// `--version` / `-V`.
    Version,
    /// `--help` / `-h`.
    Help,
    /// `dev render ...`: draw synthetic content and measure the renderer.
    DevRender(RenderOptions),
    /// `dev pane ...`: run one shell without taking the focus and report.
    DevPane(PaneOptions),
    /// `dev grid ...`: several shells in one window, and measurements of them.
    DevGrid(GridOptions),
    /// `dev workspace`: tabs and splits driven by the program.
    DevWorkspace(WorkspaceOptions),
    /// `dev emit ...`: write test output, inside a pane.
    DevEmit(Emit),
    /// `dev far-end ...`: be the far end of a send, inside a pane.
    DevFarEnd(FarEndArgs),
    /// `dev args ...`: print the arguments that arrived.
    DevArgs(Vec<OsString>),
    /// `dev sleep MS`: do nothing for a while.
    DevSleep { ms: u32 },
    /// `dev detach-test`: start a detached `dev sleep` and print its id.
    DevDetachTest,
    /// `open`, `split`, `focus` ...: a command for the running terminal.
    Control(control::Invocation),
    /// `hooks install` and `hooks uninstall`: the settings of Claude Code.
    Hooks(hooks::Options),
}

/// Why the arguments were rejected.
#[derive(Debug, PartialEq, Eq)]
pub enum ParseError {
    /// The first argument is not a known option.
    Unknown(OsString),
    /// An argument follows an option that takes none.
    Unexpected(OsString),
    /// The options of `dev render` do not make sense; says why.
    Invalid(String),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Arguments on Windows may hold unpaired surrogates, so they are
        // shown lossily instead of being converted with a panic.
        match self {
            Self::Unknown(arg) => write!(f, "unknown argument '{}'", arg.to_string_lossy()),
            Self::Unexpected(arg) => write!(f, "unexpected argument '{}'", arg.to_string_lossy()),
            Self::Invalid(why) => f.write_str(why),
        }
    }
}

/// Parses the arguments that follow the program name.
pub fn parse<I>(args: I) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    parse_with(args, &control::System)
}

/// Starts the terminal without a session, once: the saved one is neither
/// opened nor replaced.
pub const NO_RESTORE: &str = "--no-restore";

/// The argument a command starts the program with.
pub const INSTANCE: &str = "--instance";

/// [`parse`] with what the user commands ask of the machine.
fn parse_with<I>(args: I, lookup: &dyn control::Lookup) -> Result<Command, ParseError>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter();
    let Some(first) = args.next() else {
        return Ok(Command::Run { session: true });
    };
    let command = match first.to_str() {
        Some("--version" | "-V") => Command::Version,
        Some("--help" | "-h") => Command::Help,
        Some(NO_RESTORE) => Command::Run { session: false },
        Some(INSTANCE) => Command::Instance,
        Some("dev") => return parse_dev(args),
        Some("hooks") => return hooks::parse(args).map(Command::Hooks),
        word => {
            let Some(verb) = word.and_then(control::Verb::from_word) else {
                return Err(ParseError::Unknown(first));
            };
            return control::parse(verb, args, lookup).map(Command::Control);
        }
    };
    match args.next() {
        None => Ok(command),
        Some(extra) => Err(ParseError::Unexpected(extra)),
    }
}

fn invalid(why: impl Into<String>) -> ParseError {
    ParseError::Invalid(why.into())
}

/// What follows `dev`.
fn parse_dev(mut args: impl Iterator<Item = OsString>) -> Result<Command, ParseError> {
    match args.next() {
        None => Err(invalid(
            "'dev' needs a command: render, pane, grid or workspace",
        )),
        Some(command) if command == "render" => parse_render(args).map(Command::DevRender),
        Some(command) if command == "pane" => parse_pane(args).map(Command::DevPane),
        Some(command) if command == "grid" => parse_grid(args).map(Command::DevGrid),
        Some(command) if command == "workspace" => parse_workspace(args).map(Command::DevWorkspace),
        Some(command) if command == "emit" => parse_emit(args).map(Command::DevEmit),
        Some(command) if command == "far-end" => parse_far_end(args)
            .map(Command::DevFarEnd)
            .map_err(ParseError::Invalid),
        Some(command) if command == "args" => Ok(Command::DevArgs(args.collect())),
        Some(command) if command == "sleep" => {
            let ms = number("'dev sleep'", args.next())?;
            nothing_more(args, Command::DevSleep { ms })
        }
        Some(command) if command == "detach-test" => nothing_more(args, Command::DevDetachTest),
        Some(command) => Err(ParseError::Unknown(command)),
    }
}

fn nothing_more(
    mut args: impl Iterator<Item = OsString>,
    command: Command,
) -> Result<Command, ParseError> {
    match args.next() {
        None => Ok(command),
        Some(extra) => Err(ParseError::Unexpected(extra)),
    }
}

fn value(flag: &str, value: Option<OsString>) -> Result<String, ParseError> {
    value
        .ok_or_else(|| invalid(format!("{flag} needs a value")))?
        .into_string()
        .map_err(|value| {
            invalid(format!(
                "{flag}: not valid Unicode: '{}'",
                value.to_string_lossy()
            ))
        })
}

fn number(flag: &str, argument: Option<OsString>) -> Result<u32, ParseError> {
    let text = value(flag, argument)?;
    match text.parse::<u32>() {
        Ok(n) if (1..=MAX_NUMBER).contains(&n) => Ok(n),
        _ => Err(invalid(format!(
            "{flag}: expected 1..={MAX_NUMBER}, got '{text}'"
        ))),
    }
}

/// Remembers the options given so far and refuses a second one of a kind.
#[derive(Default)]
struct Seen(Vec<String>);

impl Seen {
    fn once(&mut self, flag: &str) -> Result<(), ParseError> {
        if self.0.iter().any(|seen| seen == flag) {
            return Err(invalid(format!("{flag} given more than once")));
        }
        self.0.push(flag.to_owned());
        Ok(())
    }
}

/// The path of an option, which need not be valid Unicode. An option in its
/// place is a forgotten path.
fn option_path(flag: &str, argument: Option<OsString>) -> Result<PathBuf, ParseError> {
    let path = argument.ok_or_else(|| invalid(format!("{flag} needs a path")))?;
    if path.to_string_lossy().starts_with("--") {
        return Err(invalid(format!(
            "{flag} needs a path, got '{}'",
            path.to_string_lossy()
        )));
    }
    Ok(PathBuf::from(path))
}

/// The path of `--capture`.
fn capture_path(argument: Option<OsString>) -> Result<PathBuf, ParseError> {
    option_path("--capture", argument)
}

fn device(argument: Option<OsString>) -> Result<DeviceKind, ParseError> {
    match value("--device", argument)?.as_str() {
        "hardware" => Ok(DeviceKind::Hardware),
        "warp" => Ok(DeviceKind::Warp),
        other => Err(invalid(format!("--device: unknown value '{other}'"))),
    }
}

/// `COLSxROWS`.
fn grid(flag: &str, argument: Option<OsString>) -> Result<(u16, u16), ParseError> {
    let text = value(flag, argument)?;
    let part = |part: &str| part.parse::<u16>().ok().filter(|n| (1..=1000).contains(n));
    text.split_once('x')
        .and_then(|(cols, rows)| Some((part(cols)?, part(rows)?)))
        .ok_or_else(|| invalid(format!("{flag}: expected COLSxROWS, got '{text}'")))
}

/// A number up to `max`, for the options that have a limit of their own.
fn bounded(flag: &str, argument: Option<OsString>, max: u32) -> Result<u32, ParseError> {
    let text = value(flag, argument)?;
    match text.parse::<u32>() {
        Ok(n) if (1..=max).contains(&n) => Ok(n),
        _ => Err(invalid(format!("{flag}: expected 1..={max}, got '{text}'"))),
    }
}

fn parse_grid(mut args: impl Iterator<Item = OsString>) -> Result<GridOptions, ParseError> {
    let mut seen = Seen::default();
    let mut panes = None;
    let mut shell = None;
    let mut arguments = Vec::new();
    let mut kind = DeviceKind::Hardware;
    let mut cells = None;
    let mut capture = None;
    let mut run_ms = None;
    // A script, or a number with `--latency`: told apart at the end.
    let mut keys = None;
    let mut idle = None;
    let mut load = false;
    let mut seconds = None;
    let mut latency = false;
    let mut flood = false;
    let mut fill = false;
    while let Some(argument) = args.next() {
        let Some(flag) = argument.to_str() else {
            return Err(ParseError::Unknown(argument));
        };
        // The one option that may be repeated.
        if flag != "--arg" {
            seen.once(flag)?;
        }
        match flag {
            "--panes" => {
                panes = Some(match value(flag, args.next())?.as_str() {
                    "1" => 1,
                    "2" => 2,
                    "4" => 4,
                    "8" => 8,
                    other => {
                        return Err(invalid(format!(
                            "--panes: expected 1, 2, 4 or 8, got '{other}'"
                        )));
                    }
                });
            }
            "--shell" => {
                let path = args.next().ok_or_else(|| invalid("--shell needs a path"))?;
                shell = Some(PathBuf::from(path));
            }
            "--arg" => arguments.push(value(flag, args.next())?),
            "--device" => kind = device(args.next())?,
            "--cells" => {
                let (cols, rows) = grid(flag, args.next())?;
                cells = Some((u32::from(cols), u32::from(rows)));
            }
            "--capture" => capture = Some(capture_path(args.next())?),
            "--run-ms" => run_ms = Some(number(flag, args.next())?),
            "--keys" => keys = Some(value(flag, args.next())?),
            "--idle-ms" => idle = Some(number(flag, args.next())?),
            "--load" => match value(flag, args.next())?.as_str() {
                "agent" => load = true,
                other => return Err(invalid(format!("--load: unknown value '{other}'"))),
            },
            "--seconds" => seconds = Some(bounded(flag, args.next(), MAX_SECONDS)?),
            "--latency" => latency = true,
            "--flood" => flood = true,
            "--fill-scrollback" => fill = true,
            _ => return Err(ParseError::Unknown(argument)),
        }
    }
    let panes: u8 = panes.ok_or_else(|| invalid("'dev grid' needs --panes"))?;
    let measurements = [idle.is_some(), load, latency, fill];
    if measurements.into_iter().filter(|&given| given).count() > 1 {
        return Err(invalid(
            "--idle-ms, --load, --latency and --fill-scrollback exclude each other",
        ));
    }
    if seconds.is_some() && !load {
        return Err(invalid("--seconds only applies to --load"));
    }
    if flood && !latency {
        return Err(invalid("--flood only applies to --latency"));
    }
    let measuring = measurements.contains(&true);
    if measuring && run_ms.is_some() {
        return Err(invalid("--run-ms does not apply to a measurement"));
    }
    if measuring && !latency && keys.is_some() {
        return Err(invalid("--keys does not apply to this measurement"));
    }
    if shell.is_none() && !arguments.is_empty() {
        return Err(invalid("--arg needs --shell"));
    }
    if shell.is_some() && (load || fill) {
        return Err(invalid(
            "--shell does not apply: every pane runs a generator",
        ));
    }
    let mode = if let Some(ms) = idle {
        GridMode::Idle { ms }
    } else if load {
        GridMode::Load {
            seconds: seconds.ok_or_else(|| invalid("--load needs --seconds"))?,
        }
    } else if latency {
        if panes < 2 {
            return Err(invalid("--latency needs at least 2 panes"));
        }
        let keys = keys.ok_or_else(|| invalid("--latency needs --keys"))?;
        GridMode::Latency {
            keys: bounded("--keys", Some(keys.into()), MAX_KEYS)?,
            flood,
        }
    } else if fill {
        GridMode::FillScrollback
    } else if run_ms.is_some() || keys.is_some() || capture.is_some() {
        GridMode::Script {
            run_ms: run_ms.unwrap_or(GRID_RUN_MS),
            keys,
        }
    } else {
        GridMode::Interactive
    };
    let alone = if panes == 1 { (120, 30) } else { GRID_CELLS };
    Ok(GridOptions {
        panes,
        shell,
        args: arguments,
        device: kind,
        cells: cells.unwrap_or(alone),
        mode,
        capture,
    })
}

fn parse_workspace(
    mut args: impl Iterator<Item = OsString>,
) -> Result<WorkspaceOptions, ParseError> {
    let mut pipe = None;
    let mut seen = Seen::default();
    let (mut tabs, mut windows, mut layout) = (None, None, None);
    let mut layout_file = None;
    let (mut settings, mut shell, mut capture) = (None, None, None);
    let mut session = None;
    let mut arguments = Vec::new();
    let mut kind = DeviceKind::Hardware;
    let mut cells = None;
    let mut run_ms = None;
    // A script, or a number with `--latency`: told apart at the end.
    let mut keys = None;
    let mut idle = None;
    let mut at_once = false;
    let mut hidden_load = false;
    let mut seconds = None;
    let mut switch = None;
    let mut latency = false;
    let mut hidden_flood = false;
    let mut drop_files = Vec::new();
    let (mut instance, mut report) = (None, None);
    while let Some(argument) = args.next() {
        let Some(flag) = argument.to_str() else {
            return Err(ParseError::Unknown(argument));
        };
        // The options that may be repeated.
        if !matches!(flag, "--arg" | "--drop-file") {
            seen.once(flag)?;
        }
        match flag {
            "--drop-file" => drop_files.push(option_path(flag, args.next())?),
            "--tabs" => tabs = Some(bounded(flag, args.next(), MAX_OPEN)?),
            "--windows" => windows = Some(bounded(flag, args.next(), MAX_OPEN)?),
            "--grid" => layout = Some(tab_grid(flag, args.next())?),
            "--settings" => settings = Some(option_path(flag, args.next())?),
            "--session" => session = Some(option_path(flag, args.next())?),
            "--layout" => layout_file = Some(option_path(flag, args.next())?),
            "--pipe" => pipe = Some(value(flag, args.next())?),
            "--shell" => shell = Some(option_path("--shell", args.next())?),
            "--arg" => arguments.push(value(flag, args.next())?),
            "--device" => kind = device(args.next())?,
            "--cells" => {
                let (cols, rows) = grid(flag, args.next())?;
                cells = Some((u32::from(cols), u32::from(rows)));
            }
            "--capture" => capture = Some(capture_path(args.next())?),
            "--run-ms" => run_ms = Some(number(flag, args.next())?),
            "--keys" => keys = Some(value(flag, args.next())?),
            "--at-once" => at_once = true,
            "--idle-ms" => idle = Some(number(flag, args.next())?),
            "--hidden-load" => hidden_load = true,
            "--seconds" => seconds = Some(bounded(flag, args.next(), MAX_SECONDS)?),
            "--switch" => switch = Some(bounded(flag, args.next(), MAX_SWITCHES)?),
            "--latency" => latency = true,
            "--hidden-flood" => hidden_flood = true,
            "--report" => report = Some(option_path(flag, args.next())?),
            "--instance" => {
                instance = Some(match value(flag, args.next())?.as_str() {
                    "bare" => InstanceStart::Bare,
                    "started" => InstanceStart::Started,
                    _ => return Err(invalid("--instance is 'bare' or 'started'")),
                });
            }
            _ => return Err(ParseError::Unknown(argument)),
        }
    }
    // It opens what a start of the program opens, under a name of its own.
    let grid_given = tabs.is_some() || windows.is_some() || layout.is_some();
    if instance.is_some() && (pipe.is_none() || grid_given || layout_file.is_some()) {
        return Err(invalid(
            "--instance needs --pipe and takes no --tabs, --windows, --grid or --layout",
        ));
    }
    // Whether a session is kept is what a settings file says.
    if session.is_some() && settings.is_none() {
        return Err(invalid("--session needs --settings"));
    }
    let tabs = tabs.unwrap_or(1);
    let windows = windows.unwrap_or(1);
    let (columns, rows) = layout.unwrap_or((1, 1));
    // No factor is above 256, so the product fits.
    let panes = u64::from(windows) * u64::from(tabs) * u64::from(columns) * u64::from(rows);
    if panes > u64::from(MAX_OPEN) {
        return Err(invalid(format!(
            "--windows, --tabs and --grid ask for {panes} panes; at most {MAX_PANES}"
        )));
    }
    let measurements = [idle.is_some(), hidden_load, switch.is_some(), latency];
    if measurements.into_iter().filter(|&given| given).count() > 1 {
        return Err(invalid(
            "--idle-ms, --hidden-load, --switch and --latency exclude each other",
        ));
    }
    if at_once && measurements.contains(&true) {
        return Err(invalid("--at-once does not apply to a measurement"));
    }
    if seconds.is_some() && !hidden_load {
        return Err(invalid("--seconds only applies to --hidden-load"));
    }
    if hidden_flood && !latency && !hidden_load {
        return Err(invalid(
            "--hidden-flood only applies to --latency and --hidden-load",
        ));
    }
    let measuring = measurements.contains(&true);
    if measuring && run_ms.is_some() {
        return Err(invalid("--run-ms does not apply to a measurement"));
    }
    if measuring && !latency && keys.is_some() {
        return Err(invalid("--keys does not apply to this measurement"));
    }
    if shell.is_none() && !arguments.is_empty() {
        return Err(invalid("--arg needs --shell"));
    }
    // What needs a tab that is not shown, or one to switch to.
    let needs_tabs = [
        (hidden_load, "--hidden-load"),
        (switch.is_some(), "--switch"),
        (hidden_flood, "--hidden-flood"),
    ];
    if tabs < 2
        && let Some((_, flag)) = needs_tabs.iter().find(|(given, _)| *given)
    {
        return Err(invalid(format!("{flag} needs --tabs 2 or more")));
    }
    let mode = if let Some(ms) = idle {
        WorkspaceMode::Idle { ms }
    } else if hidden_load {
        WorkspaceMode::HiddenLoad {
            seconds: seconds.ok_or_else(|| invalid("--hidden-load needs --seconds"))?,
            hidden_flood,
        }
    } else if let Some(times) = switch {
        WorkspaceMode::Switch { times }
    } else if latency {
        let keys = keys.ok_or_else(|| invalid("--latency needs --keys"))?;
        WorkspaceMode::Latency {
            keys: bounded("--keys", Some(keys.into()), MAX_KEYS)?,
            hidden_flood,
        }
    } else {
        WorkspaceMode::Script {
            run_ms: run_ms.unwrap_or(WORKSPACE_RUN_MS),
            keys,
        }
    };
    let alone = if (columns, rows) == (1, 1) {
        (120, 30)
    } else {
        GRID_CELLS
    };
    Ok(WorkspaceOptions {
        tabs,
        grid: (columns, rows),
        windows,
        settings,
        session,
        layout: layout_file,
        pipe,
        shell,
        args: arguments,
        device: kind,
        cells: cells.unwrap_or(alone),
        mode,
        at_once,
        capture,
        drop_files,
        instance,
        report,
    })
}

/// `COLSxROWS` of the panes of a tab.
fn tab_grid(flag: &str, argument: Option<OsString>) -> Result<(u8, u8), ParseError> {
    let (columns, rows) = grid(flag, argument)?;
    let side = |side: u16| u8::try_from(side).ok().filter(|&n| n <= MAX_GRID_SIDE);
    side(columns).zip(side(rows)).ok_or_else(|| {
        invalid(format!(
            "{flag}: at most {MAX_GRID_SIDE}x{MAX_GRID_SIDE}, got '{columns}x{rows}'"
        ))
    })
}

fn parse_emit(mut args: impl Iterator<Item = OsString>) -> Result<Emit, ParseError> {
    let pattern = args
        .next()
        .ok_or_else(|| invalid("'dev emit' needs a pattern: flood, lines, agent or echo"))?;
    let mut seen = Seen::default();
    let (mut bytes, mut count, mut seconds) = (None, None, None);
    let (mut delay_ms, mut hold_ms) = (None, None);
    while let Some(argument) = args.next() {
        let Some(flag) = argument.to_str() else {
            return Err(ParseError::Unknown(argument));
        };
        seen.once(flag)?;
        match flag {
            "--bytes" => {
                let text = value(flag, args.next())?;
                bytes = Some(
                    text.parse::<u64>()
                        .ok()
                        .filter(|&n| n > 0)
                        .ok_or_else(|| invalid(format!("--bytes: not a size: '{text}'")))?,
                );
            }
            "--count" => count = Some(number(flag, args.next())?),
            "--delay-ms" => delay_ms = Some(number(flag, args.next())?),
            "--hold-ms" => hold_ms = Some(number(flag, args.next())?),
            "--seconds" => seconds = Some(bounded(flag, args.next(), MAX_SECONDS)?),
            _ => return Err(ParseError::Unknown(argument)),
        }
    }
    let emit = match pattern.to_str() {
        Some("flood") => Emit::Flood {
            bytes: bytes.ok_or_else(|| invalid("'dev emit flood' needs --bytes"))?,
        },
        Some("lines") => Emit::Lines {
            count: count.ok_or_else(|| invalid("'dev emit lines' needs --count"))?,
            delay_ms: delay_ms.unwrap_or(0),
            hold_ms: hold_ms.unwrap_or(0),
        },
        Some("agent") => Emit::Agent {
            seconds: seconds.ok_or_else(|| invalid("'dev emit agent' needs --seconds"))?,
        },
        Some("echo") => Emit::Echo,
        _ => return Err(ParseError::Unknown(pattern)),
    };
    // Every option belongs to one pattern.
    let allowed: &[&str] = match emit {
        Emit::Flood { .. } => &["--bytes"],
        Emit::Lines { .. } => &["--count", "--delay-ms", "--hold-ms"],
        Emit::Agent { .. } => &["--seconds"],
        Emit::Echo => &[],
    };
    match seen.0.iter().find(|flag| !allowed.contains(&flag.as_str())) {
        Some(flag) => Err(invalid(format!("{flag} does not apply to this pattern"))),
        None => Ok(emit),
    }
}

fn parse_pane(mut args: impl Iterator<Item = OsString>) -> Result<PaneOptions, ParseError> {
    let mut shell = None;
    let mut options = PaneOptions {
        shell: PathBuf::new(),
        args: Vec::new(),
        type_text: None,
        run_ms: PANE_RUN_MS,
        device: DeviceKind::Hardware,
        until: None,
        capture: None,
        modal_ms: None,
        resize: None,
        keys: None,
        clipboard_text: None,
        clipboard_file: None,
        trace_input: false,
    };
    let mut seen = Seen::default();
    while let Some(argument) = args.next() {
        let Some(flag) = argument.to_str() else {
            return Err(ParseError::Unknown(argument));
        };
        // The one option that may be repeated.
        if flag != "--arg" {
            seen.once(flag)?;
        }
        match flag {
            "--shell" => {
                let path = args.next().ok_or_else(|| invalid("--shell needs a path"))?;
                shell = Some(PathBuf::from(path));
            }
            "--arg" => options.args.push(value(flag, args.next())?),
            "--type" => {
                options.type_text = Some(value(flag, args.next())?.replace("\\r", "\r"));
            }
            "--until" => options.until = Some(value(flag, args.next())?),
            "--run-ms" => options.run_ms = number(flag, args.next())?,
            "--device" => options.device = device(args.next())?,
            "--capture" => options.capture = Some(capture_path(args.next())?),
            "--modal-ms" => options.modal_ms = Some(number(flag, args.next())?),
            "--resize" => options.resize = Some(grid(flag, args.next())?),
            "--keys" => options.keys = Some(value(flag, args.next())?),
            "--clipboard-text" => options.clipboard_text = Some(value(flag, args.next())?),
            "--clipboard-file" => {
                let path = args
                    .next()
                    .ok_or_else(|| invalid("--clipboard-file needs a path"))?;
                options.clipboard_file = Some(PathBuf::from(path));
            }
            "--trace-input" => options.trace_input = true,
            _ => return Err(ParseError::Unknown(argument)),
        }
    }
    options.shell = shell.ok_or_else(|| invalid("'dev pane' needs --shell"))?;
    if options.clipboard_text.is_some() && options.clipboard_file.is_some() {
        return Err(invalid(
            "--clipboard-text and --clipboard-file exclude each other",
        ));
    }
    Ok(options)
}

fn parse_render(mut args: impl Iterator<Item = OsString>) -> Result<RenderOptions, ParseError> {
    let mut options = RenderOptions::default();
    let mut seen = Seen::default();
    let mut mode = None;
    let mut load = None;
    while let Some(argument) = args.next() {
        let Some(flag) = argument.to_str() else {
            return Err(ParseError::Unknown(argument));
        };
        seen.once(flag)?;
        let chosen = match flag {
            "--device" => {
                options.device = device(args.next())?;
                None
            }
            "--panes" => {
                options.panes = match value(flag, args.next())?.as_str() {
                    "1" => 1,
                    "8" => 8,
                    other => {
                        return Err(invalid(format!("--panes: expected 1 or 8, got '{other}'")));
                    }
                };
                None
            }
            "--mode" => {
                load = Some(match value(flag, args.next())?.as_str() {
                    "full" => Load::Full,
                    "row" => Load::Row,
                    other => return Err(invalid(format!("--mode: unknown value '{other}'"))),
                });
                None
            }
            "--capture" => {
                options.capture = Some(capture_path(args.next())?);
                None
            }
            "--exit-after-first-frame" => Some(RenderMode::ExitAfterFirstFrame),
            "--self-test" => Some(RenderMode::SelfTest),
            "--run-ms" => Some(RenderMode::RunMs(number(flag, args.next())?)),
            "--bench" => Some(RenderMode::Bench {
                frames: number(flag, args.next())?,
                load: Load::Full,
            }),
            "--bench-row" => Some(RenderMode::Bench {
                frames: number(flag, args.next())?,
                load: Load::Row,
            }),
            "--paced-ms" => Some(RenderMode::Paced {
                ms: number(flag, args.next())?,
                load: Load::Full,
            }),
            _ => return Err(ParseError::Unknown(argument)),
        };
        if let Some(chosen) = chosen
            && mode.replace(chosen).is_some()
        {
            return Err(invalid("more than one mode given"));
        }
    }
    options.mode = mode.unwrap_or(RenderMode::Interactive);
    if let Some(load) = load {
        let RenderMode::Paced { ms, .. } = options.mode else {
            return Err(invalid("--mode only applies to --paced-ms"));
        };
        options.mode = RenderMode::Paced { ms, load };
    }
    if let RenderMode::RunMs(ms) = options.mode
        && ms <= IDLE_SETTLE_MS
    {
        return Err(invalid(format!(
            "--run-ms must be longer than {IDLE_SETTLE_MS} ms"
        )));
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStringExt;

    use super::*;

    fn parse_strs(args: &[&str]) -> Result<Command, ParseError> {
        parse(args.iter().map(OsString::from))
    }

    /// An argument that is not valid Unicode: a lone high surrogate.
    fn not_unicode() -> OsString {
        OsString::from_wide(&[0xD800])
    }

    #[test]
    fn a_command_starts_the_program_with_one_argument() {
        assert_eq!(parse_strs(&[INSTANCE]), Ok(Command::Instance));
        assert!(parse_strs(&[INSTANCE, "x"]).is_err());
    }

    #[test]
    fn a_start_of_the_program_is_driven_under_a_name_and_without_a_grid() {
        let parsed = |args: &[&str]| parse_strs(&[&["dev", "workspace"], args].concat());
        assert!(parsed(&["--instance", "bare", "--pipe", "x"]).is_ok());
        for bad in [
            &["--instance", "bare"][..],
            &["--instance", "other", "--pipe", "x"],
            &["--instance", "bare", "--pipe", "x", "--tabs", "2"],
        ] {
            assert!(parsed(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn no_arguments_runs_the_terminal() {
        assert_eq!(parse_strs(&[]), Ok(Command::Run { session: true }));
    }

    /// Only a start that asks for nothing else has the session.
    #[test]
    fn only_a_plain_start_may_restore_the_session() {
        let run = |session| Ok(Command::Run { session });
        assert_eq!(parse_strs(&[]), run(true));
        assert_eq!(parse_strs(&[NO_RESTORE]), run(false));
        for args in [
            &["new-window"][..],
            &["new-tab"],
            &["open", "--layout", "work"],
        ] {
            let asked = parse_strs(args);
            assert!(
                matches!(asked, Ok(ref c) if !matches!(c, Command::Run { .. })),
                "{args:?}"
            );
        }
        assert!(parse_strs(&[NO_RESTORE, "new-tab"]).is_err());
        assert!(parse_strs(&["new-tab", NO_RESTORE]).is_err());
    }

    #[test]
    fn a_developer_session_needs_a_settings_file() {
        let without = ["dev", "workspace", "--session", r"C:\s\session.json"];
        assert_eq!(
            parse_strs(&without),
            Err(invalid("--session needs --settings"))
        );
        let named = [&without[..], &["--settings", r"C:\s\settings.json"]].concat();
        assert!(matches!(parse_strs(&named), Ok(Command::DevWorkspace(_))));
    }

    #[test]
    fn version_long_and_short() {
        assert_eq!(parse_strs(&["--version"]), Ok(Command::Version));
        assert_eq!(parse_strs(&["-V"]), Ok(Command::Version));
    }

    #[test]
    fn help_long_and_short() {
        assert_eq!(parse_strs(&["--help"]), Ok(Command::Help));
        assert_eq!(parse_strs(&["-h"]), Ok(Command::Help));
    }

    #[test]
    fn options_are_case_sensitive() {
        assert_eq!(
            parse_strs(&["-v"]),
            Err(ParseError::Unknown(OsString::from("-v")))
        );
    }

    #[test]
    fn unknown_argument_is_rejected() {
        assert_eq!(
            parse_strs(&["bogus"]),
            Err(ParseError::Unknown(OsString::from("bogus")))
        );
    }

    #[test]
    fn extra_argument_is_rejected() {
        assert_eq!(
            parse_strs(&["--version", "extra"]),
            Err(ParseError::Unexpected(OsString::from("extra")))
        );
        assert_eq!(
            parse_strs(&["--help", "--version"]),
            Err(ParseError::Unexpected(OsString::from("--version")))
        );
    }

    #[test]
    fn non_unicode_argument_is_rejected_without_panic() {
        assert_eq!(
            parse([not_unicode()]),
            Err(ParseError::Unknown(not_unicode()))
        );
        assert_eq!(
            parse([OsString::from("--version"), not_unicode()]),
            Err(ParseError::Unexpected(not_unicode()))
        );
    }

    fn render(args: &[&str]) -> Result<RenderOptions, ParseError> {
        let mut all = vec!["dev", "render"];
        all.extend_from_slice(args);
        match parse_strs(&all)? {
            Command::DevRender(options) => Ok(options),
            other => panic!("not a render command: {other:?}"),
        }
    }

    #[test]
    fn dev_render_has_defaults() {
        assert_eq!(render(&[]), Ok(RenderOptions::default()));
    }

    #[test]
    fn dev_render_parses_its_options() {
        let options = render(&[
            "--device",
            "warp",
            "--panes",
            "8",
            "--capture",
            "a.png",
            "--bench-row",
            "500",
        ])
        .expect("valid");
        assert_eq!(options.device, DeviceKind::Warp);
        assert_eq!(options.panes, 8);
        assert_eq!(options.capture, Some(PathBuf::from("a.png")));
        assert_eq!(
            options.mode,
            RenderMode::Bench {
                frames: 500,
                load: Load::Row
            }
        );
        for (args, mode) in [
            (
                &["--exit-after-first-frame"][..],
                RenderMode::ExitAfterFirstFrame,
            ),
            (&["--self-test"], RenderMode::SelfTest),
            (&["--run-ms", "30000"], RenderMode::RunMs(30_000)),
            (
                &["--bench", "7"],
                RenderMode::Bench {
                    frames: 7,
                    load: Load::Full,
                },
            ),
        ] {
            assert_eq!(render(args).expect("valid").mode, mode, "{args:?}");
        }
    }

    #[test]
    fn the_load_may_come_before_or_after_the_paced_mode() {
        for args in [
            ["--paced-ms", "10000", "--mode", "row"],
            ["--mode", "row", "--paced-ms", "10000"],
        ] {
            assert_eq!(
                render(&args).expect("valid").mode,
                RenderMode::Paced {
                    ms: 10_000,
                    load: Load::Row
                }
            );
        }
    }

    #[test]
    fn dev_render_rejects_bad_input() {
        for args in [
            &["--nope"][..],
            &["--bench"],
            &["--bench", "0"],
            &["--bench", "x"],
            &["--bench", "1000001"],
            &["--device"],
            &["--device", "gpu"],
            &["--panes", "2"],
            &["--mode", "row"],
            &["--mode", "half", "--paced-ms", "1"],
            &["--capture"],
            &["--bench", "1", "--run-ms", "5000"],
            &["--self-test", "--self-test"],
            &["--run-ms", "2000"],
        ] {
            assert!(render(args).is_err(), "{args:?}");
        }
    }

    /// Regression: the later of two options silently won, and an option was
    /// taken as the path of `--capture`.
    #[test]
    fn dev_render_rejects_repeated_options_and_an_option_as_a_path() {
        for args in [
            &["--device", "warp", "--device", "hardware"][..],
            &["--panes", "1", "--panes", "8"],
            &["--capture", "a.png", "--capture", "b.png"],
            &["--mode", "row", "--mode", "full", "--paced-ms", "1"],
            &["--bench", "1", "--bench", "2"],
            &["--capture", "--bench", "5"],
            &["--capture", "--self-test"],
        ] {
            assert!(render(args).is_err(), "{args:?}");
        }
    }

    fn pane(args: &[&str]) -> Result<PaneOptions, ParseError> {
        let mut all = vec!["dev", "pane"];
        all.extend_from_slice(args);
        match parse_strs(&all)? {
            Command::DevPane(options) => Ok(options),
            other => panic!("not a pane command: {other:?}"),
        }
    }

    #[test]
    fn dev_pane_parses_its_options() {
        let options = pane(&["--shell", r"C:\a b\sh.exe"]).expect("valid");
        assert_eq!(options.shell, PathBuf::from(r"C:\a b\sh.exe"));
        assert_eq!(
            (options.run_ms, options.device),
            (5000, DeviceKind::Hardware)
        );
        assert!(options.args.is_empty() && options.type_text.is_none());

        let options = pane(&[
            "--arg",
            "/d",
            "--shell",
            "cmd",
            "--arg",
            "--version",
            "--type",
            r"echo a\r",
            "--until",
            "a",
            "--run-ms",
            "100",
            "--device",
            "warp",
            "--modal-ms",
            "200",
            "--resize",
            "100x40",
            "--capture",
            "a.png",
        ])
        .expect("valid");
        assert_eq!(options.args, ["/d", "--version"]);
        assert_eq!(options.type_text.as_deref(), Some("echo a\r"));
        assert_eq!(options.until.as_deref(), Some("a"));
        assert_eq!((options.run_ms, options.device), (100, DeviceKind::Warp));
        assert_eq!(options.modal_ms, Some(200));
        assert_eq!(options.resize, Some((100, 40)));
        assert_eq!(options.capture, Some(PathBuf::from("a.png")));
    }

    #[test]
    fn dev_pane_parses_the_input_options() {
        let options = pane(&[
            "--shell",
            "cmd",
            "--keys",
            "a Enter",
            "--clipboard-text",
            "x",
            "--trace-input",
        ])
        .expect("valid");
        assert_eq!(options.keys.as_deref(), Some("a Enter"));
        assert_eq!(options.clipboard_text.as_deref(), Some("x"));
        assert!(options.trace_input && options.clipboard_file.is_none());
        let options = pane(&["--shell", "cmd", "--clipboard-file", "a.txt"]).expect("valid");
        assert_eq!(options.clipboard_file, Some(PathBuf::from("a.txt")));
    }

    #[test]
    fn dev_pane_rejects_bad_input() {
        for args in [
            &[][..],
            &["--shell"],
            &["--shell", "a", "--shell", "b"],
            &["--shell", "a", "--type", "x", "--type", "y"],
            &["--shell", "a", "--run-ms", "0"],
            &["--shell", "a", "--resize", "10"],
            &["--shell", "a", "--resize", "0x5"],
            &["--shell", "a", "--capture", "--type"],
            &["--shell", "a", "--arg"],
            &["--shell", "a", "--nope"],
            &["--shell", "a", "--keys"],
            &["--shell", "a", "--trace-input", "--trace-input"],
            &[
                "--shell",
                "a",
                "--clipboard-text",
                "x",
                "--clipboard-file",
                "y",
            ],
        ] {
            assert!(pane(args).is_err(), "{args:?}");
        }
    }

    fn grid_command(args: &[&str]) -> Result<GridOptions, ParseError> {
        let mut all = vec!["dev", "grid"];
        all.extend_from_slice(args);
        match parse_strs(&all)? {
            Command::DevGrid(options) => Ok(options),
            other => panic!("not a grid command: {other:?}"),
        }
    }

    #[test]
    fn dev_grid_is_interactive_only_without_a_measurement() {
        let options = grid_command(&["--panes", "8"]).expect("valid");
        assert_eq!(options.mode, GridMode::Interactive);
        assert_eq!(
            (options.panes, options.cells, options.device),
            (8, GRID_CELLS, DeviceKind::Hardware)
        );
        assert_eq!(
            grid_command(&["--panes", "1"]).expect("valid").cells,
            (120, 30)
        );
        // Every one of these keeps the window from taking the focus.
        for (args, mode) in [
            (&["--idle-ms", "30000"][..], GridMode::Idle { ms: 30_000 }),
            (
                &["--load", "agent", "--seconds", "30"],
                GridMode::Load { seconds: 30 },
            ),
            (
                &["--latency", "--keys", "200"],
                GridMode::Latency {
                    keys: 200,
                    flood: false,
                },
            ),
            (
                &["--flood", "--keys", "5", "--latency"],
                GridMode::Latency {
                    keys: 5,
                    flood: true,
                },
            ),
            (&["--fill-scrollback"], GridMode::FillScrollback),
            (
                &["--run-ms", "100"],
                GridMode::Script {
                    run_ms: 100,
                    keys: None,
                },
            ),
            (
                &["--keys", "a Enter"],
                GridMode::Script {
                    run_ms: GRID_RUN_MS,
                    keys: Some("a Enter".to_owned()),
                },
            ),
            (
                &["--capture", "a.png"],
                GridMode::Script {
                    run_ms: GRID_RUN_MS,
                    keys: None,
                },
            ),
        ] {
            let mut all = vec!["--panes", "2"];
            all.extend_from_slice(args);
            assert_eq!(grid_command(&all).expect("valid").mode, mode, "{args:?}");
        }
        let options = grid_command(&[
            "--panes", "4", "--shell", "cmd", "--arg", "/d", "--cells", "80x25", "--device", "warp",
        ])
        .expect("valid");
        assert_eq!(options.shell, Some(PathBuf::from("cmd")));
        assert_eq!(options.args, ["/d"]);
        assert_eq!(options.cells, (80, 25));
        assert_eq!(options.device, DeviceKind::Warp);
    }

    #[test]
    fn dev_grid_rejects_bad_input() {
        for args in [
            &[][..],
            &["--panes"],
            &["--panes", "3"],
            &["--panes", "16"],
            &["--panes", "8", "--arg", "x"],
            &["--panes", "8", "--cells", "1x"],
            &["--panes", "8", "--idle-ms", "1", "--fill-scrollback"],
            &["--panes", "8", "--load", "cat", "--seconds", "1"],
            &["--panes", "8", "--load", "agent"],
            &["--panes", "8", "--load", "agent", "--seconds", "3601"],
            &["--panes", "8", "--seconds", "1"],
            &["--panes", "8", "--flood"],
            &["--panes", "8", "--latency"],
            &["--panes", "8", "--latency", "--keys", "a Enter"],
            &["--panes", "8", "--latency", "--keys", "10001"],
            &["--panes", "1", "--latency", "--keys", "5"],
            &["--panes", "8", "--idle-ms", "1", "--run-ms", "1"],
            &["--panes", "8", "--idle-ms", "1", "--keys", "a"],
            &["--panes", "8", "--fill-scrollback", "--shell", "cmd"],
            &["--panes", "8", "--panes", "8"],
            &["--panes", "8", "--nope"],
        ] {
            assert!(grid_command(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn a_workspace_shell_is_not_another_option() {
        // The option after `--shell` must not be taken for the path, which
        // would also drop the mode it asked for.
        assert!(workspace(&["--tabs", "2", "--shell", "--hidden-load"]).is_err());
        assert!(workspace(&["--shell"]).is_err());
    }

    fn workspace(args: &[&str]) -> Result<WorkspaceOptions, ParseError> {
        let mut all = vec!["dev", "workspace"];
        all.extend_from_slice(args);
        match parse_strs(&all)? {
            Command::DevWorkspace(options) => Ok(options),
            other => panic!("not a workspace command: {other:?}"),
        }
    }

    /// The message of the error `args` give.
    fn refused(args: &[&str]) -> String {
        workspace(args).expect_err(&args.join(" ")).to_string()
    }

    #[test]
    fn dev_workspace_has_defaults() {
        assert_eq!(
            workspace(&[]),
            Ok(WorkspaceOptions {
                tabs: 1,
                grid: (1, 1),
                windows: 1,
                pipe: None,
                settings: None,
                session: None,
                layout: None,
                shell: None,
                args: Vec::new(),
                device: DeviceKind::Hardware,
                cells: (120, 30),
                mode: WorkspaceMode::Script {
                    run_ms: WORKSPACE_RUN_MS,
                    keys: None
                },
                at_once: false,
                capture: None,
                drop_files: Vec::new(),
                instance: None,
                report: None,
            })
        );
    }

    #[test]
    fn the_dragged_files_of_a_script_are_taken_as_written() {
        let options = workspace(&["--drop-file", r"C:\work\a b", "--drop-file", "relative.txt"])
            .expect("valid");
        assert_eq!(
            options.drop_files,
            [r"C:\work\a b", "relative.txt"].map(PathBuf::from)
        );
        assert!(workspace(&["--drop-file"]).is_err());
        assert!(workspace(&["--drop-file", "--keys"]).is_err());
    }

    #[test]
    fn a_workspace_script_can_begin_at_once() {
        let options = workspace(&["--at-once", "--run-ms", "1"]).expect("valid");
        assert!(options.at_once);
        assert_eq!(
            refused(&["--at-once", "--idle-ms", "1"]),
            "--at-once does not apply to a measurement"
        );
    }

    #[test]
    fn dev_workspace_parses_its_options() {
        let options = workspace(&[
            "--tabs",
            "4",
            "--grid",
            "3x2",
            "--windows",
            "2",
            "--settings",
            "s.json",
            "--shell",
            "cmd",
            "--arg",
            "/d",
            "--arg",
            "--version",
            "--device",
            "warp",
            "--capture",
            "a.png",
            "--run-ms",
            "100",
            "--keys",
            "tabnew snap",
        ])
        .expect("valid");
        assert_eq!(
            (options.tabs, options.grid, options.windows),
            (4, (3, 2), 2)
        );
        assert_eq!(options.settings, Some(PathBuf::from("s.json")));
        assert_eq!(options.shell, Some(PathBuf::from("cmd")));
        assert_eq!(options.args, ["/d", "--version"]);
        assert_eq!(options.device, DeviceKind::Warp);
        assert_eq!(options.cells, GRID_CELLS);
        assert_eq!(options.capture, Some(PathBuf::from("a.png")));
        assert_eq!(
            options.mode,
            WorkspaceMode::Script {
                run_ms: 100,
                keys: Some("tabnew snap".to_owned())
            }
        );
        assert_eq!(
            workspace(&["--cells", "80x25"]).expect("valid").cells,
            (80, 25)
        );
    }

    #[test]
    fn dev_workspace_parses_its_measurements() {
        for (args, mode) in [
            (
                &["--idle-ms", "30000"][..],
                WorkspaceMode::Idle { ms: 30_000 },
            ),
            (
                &["--tabs", "2", "--hidden-load", "--seconds", "30"],
                WorkspaceMode::HiddenLoad {
                    seconds: 30,
                    hidden_flood: false,
                },
            ),
            (
                &["--seconds", "3600", "--hidden-load", "--tabs", "2"],
                WorkspaceMode::HiddenLoad {
                    seconds: 3600,
                    hidden_flood: false,
                },
            ),
            (
                &["--switch", "50", "--tabs", "2"],
                WorkspaceMode::Switch { times: 50 },
            ),
            (
                &[
                    "--tabs",
                    "2",
                    "--hidden-load",
                    "--seconds",
                    "9",
                    "--hidden-flood",
                ],
                WorkspaceMode::HiddenLoad {
                    seconds: 9,
                    hidden_flood: true,
                },
            ),
            (
                &["--latency", "--keys", "200"],
                WorkspaceMode::Latency {
                    keys: 200,
                    hidden_flood: false,
                },
            ),
            (
                &[
                    "--hidden-flood",
                    "--keys",
                    "10000",
                    "--latency",
                    "--tabs",
                    "2",
                ],
                WorkspaceMode::Latency {
                    keys: 10_000,
                    hidden_flood: true,
                },
            ),
        ] {
            assert_eq!(workspace(args).expect("valid").mode, mode, "{args:?}");
        }
        // Every measurement may leave a picture.
        let options = workspace(&["--idle-ms", "1", "--capture", "a.png"]).expect("valid");
        assert_eq!(options.capture, Some(PathBuf::from("a.png")));
    }

    #[test]
    fn dev_workspace_takes_up_to_its_limits() {
        for args in [
            &["--tabs", "256"][..],
            &["--windows", "256"],
            &["--grid", "8x8"],
            &["--grid", "8x1", "--tabs", "32"],
            &["--grid", "8x8", "--tabs", "2", "--windows", "2"],
            &["--grid", "1x8", "--tabs", "4", "--windows", "8"],
        ] {
            assert!(workspace(args).is_ok(), "{args:?}");
        }
        for (args, why) in [
            (&["--tabs", "0"][..], "--tabs: expected 1..=256, got '0'"),
            (&["--tabs", "257"], "--tabs: expected 1..=256, got '257'"),
            (&["--windows", "0"], "--windows: expected 1..=256, got '0'"),
            (&["--grid", "0x1"], "--grid: expected COLSxROWS, got '0x1'"),
            (&["--grid", "1x0"], "--grid: expected COLSxROWS, got '1x0'"),
            (&["--grid", "4"], "--grid: expected COLSxROWS, got '4'"),
            (&["--grid", "9x1"], "--grid: at most 8x8, got '9x1'"),
            (&["--grid", "1x9"], "--grid: at most 8x8, got '1x9'"),
            (&["--grid", "300x1"], "--grid: at most 8x8, got '300x1'"),
            (
                &["--grid", "8x8", "--tabs", "5"],
                "--windows, --tabs and --grid ask for 320 panes; at most 256",
            ),
            (
                &["--tabs", "129", "--windows", "2"],
                "--windows, --tabs and --grid ask for 258 panes; at most 256",
            ),
            (
                &["--grid", "8x8", "--tabs", "256", "--windows", "256"],
                "--windows, --tabs and --grid ask for 4194304 panes; at most 256",
            ),
        ] {
            assert_eq!(refused(args), why, "{args:?}");
        }
    }

    #[test]
    fn dev_workspace_refuses_modes_that_do_not_fit() {
        let exclude = "--idle-ms, --hidden-load, --switch and --latency exclude each other";
        for (args, why) in [
            (&["--idle-ms", "1", "--switch", "1"][..], exclude),
            (&["--idle-ms", "1", "--latency"], exclude),
            (&["--hidden-load", "--switch", "1"], exclude),
            (&["--hidden-load", "--latency"], exclude),
            (&["--switch", "1", "--latency"], exclude),
            (&["--hidden-load", "--idle-ms", "1"], exclude),
            (
                &["--tabs", "2", "--hidden-load"],
                "--hidden-load needs --seconds",
            ),
            (
                &["--seconds", "1"],
                "--seconds only applies to --hidden-load",
            ),
            (
                &["--switch", "1", "--seconds", "1"],
                "--seconds only applies to --hidden-load",
            ),
            (
                &["--hidden-flood"],
                "--hidden-flood only applies to --latency and --hidden-load",
            ),
            (&["--latency"], "--latency needs --keys"),
            (
                &["--latency", "--keys", "a Enter"],
                "--keys: expected 1..=10000, got 'a Enter'",
            ),
            (
                &["--latency", "--keys", "10001"],
                "--keys: expected 1..=10000, got '10001'",
            ),
            (
                &["--idle-ms", "1", "--run-ms", "1"],
                "--run-ms does not apply to a measurement",
            ),
            (
                &["--idle-ms", "1", "--keys", "snap"],
                "--keys does not apply to this measurement",
            ),
            (
                &["--switch", "1", "--keys", "snap"],
                "--keys does not apply to this measurement",
            ),
            (
                &["--hidden-load", "--seconds", "1"],
                "--hidden-load needs --tabs 2 or more",
            ),
            (&["--switch", "1"], "--switch needs --tabs 2 or more"),
            (
                &["--latency", "--keys", "1", "--hidden-flood"],
                "--hidden-flood needs --tabs 2 or more",
            ),
            (&["--switch", "0"], "--switch: expected 1..=10000, got '0'"),
            (
                &["--hidden-load", "--seconds", "3601"],
                "--seconds: expected 1..=3600, got '3601'",
            ),
        ] {
            assert_eq!(refused(args), why, "{args:?}");
        }
    }

    #[test]
    fn dev_workspace_rejects_bad_input() {
        for args in [
            &["--tabs"][..],
            &["--tabs", "x"],
            &["--windows"],
            &["--grid"],
            &["--settings"],
            &["--settings", "--keys"],
            &["--shell"],
            &["--arg", "x"],
            &["--shell", "cmd", "--arg"],
            &["--device"],
            &["--device", "gpu"],
            &["--cells", "1x"],
            &["--capture"],
            &["--capture", "--idle-ms"],
            &["--run-ms", "0"],
            &["--keys"],
            &["--idle-ms"],
            &["--idle-ms", "0"],
            &["--switch"],
            &["--seconds", "0"],
            &["--tabs", "1", "--tabs", "2"],
            &["--idle-ms", "1", "--idle-ms", "1"],
            &["--latency", "--latency", "--keys", "1"],
            &["--panes", "1"],
            &["--nope"],
            &["extra"],
        ] {
            assert!(workspace(args).is_err(), "{args:?}");
        }
        assert_eq!(
            refused(&["--settings", "--keys"]),
            "--settings needs a path, got '--keys'"
        );
        let odd = ["dev", "workspace"].map(OsString::from);
        let odd = odd.into_iter().chain([not_unicode()]);
        assert_eq!(parse(odd), Err(ParseError::Unknown(not_unicode())));
    }

    fn emit(args: &[&str]) -> Result<Emit, ParseError> {
        let mut all = vec!["dev", "emit"];
        all.extend_from_slice(args);
        match parse_strs(&all)? {
            Command::DevEmit(emit) => Ok(emit),
            other => panic!("not an emit command: {other:?}"),
        }
    }

    #[test]
    fn dev_emit_parses_its_patterns() {
        assert_eq!(
            emit(&["flood", "--bytes", "100000000000"]),
            Ok(Emit::Flood {
                bytes: 100_000_000_000
            })
        );
        assert_eq!(
            emit(&["lines", "--count", "10"]),
            Ok(Emit::Lines {
                count: 10,
                delay_ms: 0,
                hold_ms: 0
            })
        );
        assert_eq!(
            emit(&["agent", "--seconds", "5"]),
            Ok(Emit::Agent { seconds: 5 })
        );
        assert_eq!(emit(&["echo"]), Ok(Emit::Echo));
        for args in [
            &[][..],
            &["cat"],
            &["flood"],
            &["flood", "--bytes", "0"],
            &["lines", "--bytes", "1"],
            &["echo", "--count", "1"],
            &["agent", "--seconds", "5", "--count", "1"],
        ] {
            assert!(emit(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn dev_needs_a_known_command() {
        assert!(matches!(parse_strs(&["dev"]), Err(ParseError::Invalid(_))));
        assert_eq!(
            parse_strs(&["dev", "bogus"]),
            Err(ParseError::Unknown(OsString::from("bogus")))
        );
        let odd = [
            OsString::from("dev"),
            OsString::from("render"),
            not_unicode(),
        ];
        assert_eq!(parse(odd), Err(ParseError::Unknown(not_unicode())));
        let value = ["dev", "render", "--bench"].map(OsString::from);
        let value = value.into_iter().chain([not_unicode()]);
        assert!(matches!(parse(value), Err(ParseError::Invalid(_))));
    }

    #[test]
    fn errors_are_displayed_lossily() {
        assert_eq!(
            ParseError::Unknown(OsString::from("bogus")).to_string(),
            "unknown argument 'bogus'"
        );
        assert_eq!(
            ParseError::Unexpected(not_unicode()).to_string(),
            "unexpected argument '\u{FFFD}'"
        );
    }
}

#[cfg(test)]
mod far_end_switch {
    use super::*;

    fn given(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn only_a_copy_under_another_name_can_be_the_far_end() {
        for (exe, renamed) in [
            (format!(r"C:\a\{EXE_NAME}.exe"), false),
            (format!(r"C:\a\{}.EXE", EXE_NAME.to_uppercase()), false),
            (r"C:\a\ssh.exe".to_owned(), true),
        ] {
            assert_eq!(is_renamed(Path::new(&exe)), renamed, "{exe}");
        }
    }

    #[test]
    fn the_variable_makes_the_far_end_of_all_but_developer_commands() {
        let far = Some("--folder\nC:\\a b".to_owned());
        assert_eq!(
            replaced(given(&["web1"]), far.clone()),
            given(&["dev", "far-end", "--folder", r"C:\a b"])
        );
        let driver = given(&["dev", "workspace"]);
        assert_eq!(replaced(driver.clone(), far), driver);
        assert_eq!(replaced(given(&["web1"]), None), given(&["web1"]));
    }
}
