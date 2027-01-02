//! The client of the control commands: builds the request of an
//! [`Invocation`], sends it to the running instance and prints what came back.
//! It reads the layout file of `open` and writes that of `save-layout`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use t3k_core::ShellCommand;
use t3k_core::control::{
    Action, Answer, ErrorCode, Failure, FocusTarget, MAX_LINE_BYTES, Origin, Reply, Request,
};
use t3k_core::integration::{INSTANCE_VARIABLE, PANE_VARIABLE, PIPE_VARIABLE};
use t3k_core::layout::{PaneSpec, ShellRef, is_request_cwd};

use super::control::{
    self, EXIT_DONE, EXIT_NO_ANSWER, EXIT_NOT_RUNNING, EXIT_REFUSED, EXIT_USAGE, Invocation,
    PaneArgs, RunLine, Start,
};
use super::layout_files;
use crate::app;
use crate::branding::APP_NAME;
use crate::cli;
use crate::platform::pipe::{self, OwnNames, client};
use crate::platform::spawn::{self, Started};
use crate::platform::types::{ClientError, Limits};

/// How long a command waits for the program it started. Waiting for the reply
/// of one that makes progress does not count.
const START_LIMIT: Duration = Duration::from_secs(10);
/// The pause between two attempts to ask it.
const RETRY: Duration = Duration::from_millis(10);
/// An attempt that lasts this long was heard by the program, and the time to
/// wait for it begins again; at most [`START_OVERS`] times.
const HEARD: Duration = Duration::from_secs(1);

/// The times a command is given.
#[derive(Clone, Copy)]
struct Patience {
    /// [`START_LIMIT`]
    start: Duration,
    /// [`HEARD`]
    heard: Duration,
}

const PATIENCE: Patience = Patience {
    start: START_LIMIT,
    heard: HEARD,
};
/// How often a command begins again with a program that was closing, and the
/// pause before it does, times the number of the attempt.
const START_OVERS: u32 = 3;
const CLOSING_PAUSE: Duration = Duration::from_millis(50);
/// How long a command waits for a program that refused it to end.
const ENDING: Duration = Duration::from_secs(3);
/// A hook for tests, which run release builds: it holds arguments of the
/// developer command `dev workspace`, one on each line, and makes a command
/// start that in place of the program. It counts only beside a pipe name of the
/// environment that is in use, and an elevated process ignores it: a process
/// that is not elevated could else choose what an elevated one runs, reads and
/// writes.
const DRIVER_VARIABLE: &str = "T3K_DEV_INSTANCE";

/// Where the layout that `save-layout` is answered with goes.
struct SaveTo {
    path: PathBuf,
    /// Write over a file that is there.
    force: bool,
    /// The file was named, not given by path: its folder is ours to create.
    make_folder: bool,
}

/// What is sent, and what is done with the answer.
struct Command {
    action: Action,
    save: Option<SaveTo>,
}

/// Carries `invocation` out in the running instance. Returns the exit code.
pub fn run(invocation: Invocation) -> u8 {
    let fail = |message: &str, code: u8| {
        control::print_failure(message);
        code
    };
    let raises = raises(&invocation);
    let settings = app::settings_file();
    let data_dir = settings.as_deref().and_then(Path::parent);
    let Command { action, save } = match command(invocation, data_dir) {
        Ok(command) => command,
        Err((error, code)) => return fail(&error, code),
    };
    let name = match pipe_name(std::env::var_os(PIPE_VARIABLE)) {
        Ok(name) => name,
        Err((error, code)) => return fail(&error, code),
    };
    let request = request_of(action);
    let line = request.to_line();
    // One byte is left for the mark of the hand-over, which a program that does
    // not know it counts.
    if line.len() >= MAX_LINE_BYTES {
        return fail("the command is too long", EXIT_USAGE);
    }
    let ask = |raises| client::request_raising(&name, &line, Limits::default(), raises);
    let launch = || start_program(&name);
    match carried(PATIENCE, &request.action, raises, ask, launch) {
        Ok((reply, started)) => {
            let code = answered(&reply, save.as_ref());
            // A program that was started for a command it refused ends; it is
            // gone when the command returns.
            if let Some(started) = started.filter(|_| code == EXIT_REFUSED) {
                started.runs_after(ENDING);
            }
            code
        }
        Err((error, code)) => fail(&error, code),
    }
}

/// The request for `action` as this process makes it.
fn request_of(action: Action) -> Request {
    let text = |name: &str| std::env::var(name).ok().filter(|text| !text.is_empty());
    Request {
        id: format!("c{}", std::process::id()),
        from: text(PANE_VARIABLE)
            .zip(text(INSTANCE_VARIABLE))
            .map(|(pane, instance)| Origin { pane, instance }),
        cwd: typed_in(std::env::current_dir().ok()),
        action,
    }
}

/// What a bare start sends to the running program: the line of `new-window`
/// without options.
pub fn new_window_line() -> String {
    let pane = Box::new(PaneSpec {
        name: None,
        color: None,
        jump: None,
        focus: true,
        shell: None,
        cwd: None,
        run: None,
    });
    request_of(Action::NewWindow { pane }).to_line()
}

/// Whether `action` starts the program if it is not running.
fn may_start(action: &Action) -> bool {
    matches!(
        action,
        Action::NewWindow { .. } | Action::NewTab { window: None, .. } | Action::Open { .. }
    )
}

/// Whether a program started for `action` comes to the front.
fn starts_in_front(action: &Action) -> bool {
    match action {
        Action::NewWindow { pane } | Action::NewTab { pane, .. } => pane.focus,
        _ => true,
    }
}

/// What a command does after an attempt to have itself carried out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// The result stands.
    Done,
    /// Start the program.
    Launch,
    /// Ask the program again in a moment.
    Wait,
    /// The program that was there is closing or has ended: begin again.
    StartOver,
}

/// `started` says whether the program that was started for the command still
/// runs, if one was. A request that may have been acted on is never repeated.
fn next_step(result: &Result<String, ClientError>, may_start: bool, started: Option<bool>) -> Step {
    match result {
        _ if !may_start => Step::Done,
        Ok(line) => match Reply::parse(line).map(|reply| reply.outcome) {
            Ok(Err(Failure {
                code: ErrorCode::Closing,
                ..
            })) => Step::StartOver,
            _ => Step::Done,
        },
        Err(ClientError::NotRunning) => match started {
            None => Step::Launch,
            Some(true) => Step::Wait,
            Some(false) => Step::StartOver,
        },
        Err(ClientError::NotSent | ClientError::Busy) => Step::Wait,
        Err(_) => Step::Done,
    }
}

/// A program that was started for a command.
trait Program {
    /// Waits `wait` at most for it to end. Returns whether it still runs.
    fn runs_after(&self, wait: Duration) -> bool;
}

impl Program for Started {
    fn runs_after(&self, wait: Duration) -> bool {
        Started::runs_after(self, wait)
    }
}

/// Has a request answered by the running program, which is started for it if
/// the command may do that. `ask` sends the request, allowing the other side to
/// take the foreground if it is told to; `launch` starts the program. Returns
/// the reply and the program that was started.
fn carried<P: Program>(
    patience: Patience,
    action: &Action,
    raises: bool,
    mut ask: impl FnMut(bool) -> Result<String, ClientError>,
    mut launch: impl FnMut() -> Result<P, String>,
) -> Result<(String, Option<P>), (String, u8)> {
    let starts = may_start(action);
    let mut started: Option<P> = None;
    let mut start_overs = 0;
    let mut extensions = 0;
    let mut deadline = Instant::now() + patience.start;
    loop {
        // Looked at before the attempt: a program that ended after it has
        // still answered.
        let alive = started
            .as_ref()
            .map(|started| started.runs_after(Duration::ZERO));
        // A program that was just started comes to the front also for a
        // command that raises nothing in a running one.
        let raises = raises || started.is_some() && starts_in_front(action);
        let asked_at = Instant::now();
        let result = ask(raises);
        // Lost after a long wait in its queue: the program was there.
        if asked_at.elapsed() >= patience.heard
            && matches!(result, Err(ClientError::NotSent))
            && extensions < START_OVERS
        {
            extensions += 1;
            deadline = Instant::now() + patience.start;
        }
        match next_step(&result, starts, alive) {
            Step::Done => {}
            Step::Launch => {
                let program = launch().map_err(|error| {
                    let error = format!("{APP_NAME} could not be started: {error}");
                    (error, EXIT_NO_ANSWER)
                })?;
                started = Some(program);
                deadline = Instant::now() + patience.start;
                continue;
            }
            Step::Wait if Instant::now() >= deadline => {}
            Step::Wait => {
                match &started {
                    Some(started) => {
                        started.runs_after(RETRY);
                    }
                    None => std::thread::sleep(RETRY),
                }
                continue;
            }
            Step::StartOver if start_overs < START_OVERS => {
                start_overs += 1;
                started = None;
                // Time to give the name up.
                std::thread::sleep(CLOSING_PAUSE * start_overs);
                // The wait that ended so is not held against the next program.
                deadline = Instant::now() + patience.start;
                continue;
            }
            Step::StartOver => {}
        }
        return match result {
            Ok(reply) => Ok((reply, started)),
            Err(ClientError::NotRunning) if started.is_some() => Err((
                format!("{APP_NAME} was started and did not answer"),
                EXIT_NO_ANSWER,
            )),
            Err(ClientError::NotRunning) => {
                Err((format!("{APP_NAME} is not running"), EXIT_NOT_RUNNING))
            }
            Err(error) => Err((error.to_string(), EXIT_NO_ANSWER)),
        };
    }
}

/// The arguments of the developer driver if it is started for the pipe `name`
/// instead of the program, see [`DRIVER_VARIABLE`], whose value is `lines`.
/// `variable` is the pipe name of the environment.
fn driver_arguments(
    lines: Option<String>,
    elevated: bool,
    variable: Option<OsString>,
    name: &str,
) -> Option<Vec<String>> {
    let in_use = variable.is_some_and(|value| value == name);
    let lines = lines.filter(|_| !elevated && in_use)?;
    let fixed = ["dev", "workspace", "--instance", "started", "--pipe", name];
    Some(
        fixed
            .into_iter()
            .chain(lines.lines())
            .map(str::to_owned)
            .collect(),
    )
}

/// Starts the program that is to carry a command out. It is told nothing on
/// its command line: it waits for the request.
fn start_program(name: &str) -> Result<Started, String> {
    let program = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
    // If it cannot be told whether this process is elevated, it counts as such.
    let elevated = OwnNames::current().map_or(true, |own| own.elevated);
    let arguments = driver_arguments(
        std::env::var(DRIVER_VARIABLE).ok(),
        elevated,
        std::env::var_os(PIPE_VARIABLE),
        name,
    )
    .unwrap_or_else(|| vec![cli::INSTANCE.to_owned()]);
    // Not the folder of the caller, which a program that stays would hold.
    let folder = std::env::var_os("USERPROFILE").map(PathBuf::from);
    spawn::detached(&program, &arguments, folder.as_deref())
}

/// Whether the command brings a window to the front.
fn raises(invocation: &Invocation) -> bool {
    match invocation {
        Invocation::NewWindow { pane } => !pane.no_focus,
        Invocation::Focus { .. } | Invocation::Open { .. } => true,
        _ => false,
    }
}

/// Prints the reply `line` and says what it means. A layout that was asked for
/// goes to its file first, and its file is printed in its place.
fn answered(line: &str, save: Option<&SaveTo>) -> u8 {
    let reply = match Reply::parse(line) {
        Ok(reply) => reply,
        Err(error) => {
            control::print_failure(&error.to_string());
            return EXIT_NO_ANSWER;
        }
    };
    let saved_as;
    let mut printed = line;
    if let (Some(to), Ok(answer)) = (save, &reply.outcome) {
        let Answer::Saved { layout, .. } = answer else {
            control::print_failure("the answer holds no layout");
            return EXIT_NO_ANSWER;
        };
        if let Err(error) = layout_files::write(&to.path, layout, to.force, to.make_folder) {
            control::print_failure(&error);
            return EXIT_REFUSED;
        }
        saved_as = reply.saved_line(&to.path.to_string_lossy());
        printed = &saved_as;
    }
    if let Err(error) = control::print_reply(printed) {
        control::print_failure(&format!("the answer could not be written: {error}"));
        return EXIT_NO_ANSWER;
    }
    match &reply.outcome {
        Ok(Answer::Opened { warnings, .. } | Answer::Saved { warnings, .. }) => {
            for warning in warnings {
                control::print_failure(&format!("warning: {}", one_line(warning)));
            }
            EXIT_DONE
        }
        Ok(Answer::Pane { .. }) => EXIT_DONE,
        Err(failure) => {
            for line in failure_lines(failure) {
                control::print_failure(&line);
            }
            EXIT_REFUSED
        }
    }
}

/// What a person is told of a refusal: its message, then each problem that the
/// message does not say already.
fn failure_lines(failure: &Failure) -> Vec<String> {
    let problems = failure
        .problems
        .iter()
        .map(|problem| format!("{}: {}", problem.at, problem.text))
        .filter(|problem| !failure.message.contains(problem.as_str()));
    std::iter::once(failure.message.clone())
        .chain(problems)
        .map(|line| one_line(&line))
        .collect()
}

/// `text` without what would break its line or act on the terminal that shows
/// it: it can quote a layout file.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// The pipe to ask on: the one of the pane this runs in, else that of the
/// user. See [`OwnNames::uses`] for when that of the pane is left out.
pub fn pipe_name(variable: Option<OsString>) -> Result<String, (String, u8)> {
    match variable.filter(|value| !value.is_empty()) {
        Some(value) => {
            let bad = |why: String| (format!("{PIPE_VARIABLE}: {why}"), EXIT_USAGE);
            let name = value
                .into_string()
                .map_err(|_| bad("not valid Unicode".to_owned()))?;
            pipe::check_name(&name).map_err(bad)?;
            let own = OwnNames::current().map_err(|error| (error, EXIT_NO_ANSWER))?;
            Ok(if own.uses(&name, client::is_served) {
                name
            } else {
                own.default_name().to_owned()
            })
        }
        None => pipe::default_name().map_err(|error| (error, EXIT_NO_ANSWER)),
    }
}

/// What `invocation` sends and expects. `data_dir` is the folder that layouts
/// given by name are kept under. An error comes with its exit code.
fn command(invocation: Invocation, data_dir: Option<&Path>) -> Result<Command, (String, u8)> {
    let refused = |error: String| (error, EXIT_REFUSED);
    let mut save = None;
    let action = match invocation {
        Invocation::Open { layout } => {
            let path = layout_files::file_of(&layout, data_dir).map_err(refused)?;
            Action::Open {
                text: layout_files::read_hand_written(&path).map_err(refused)?,
                layout: None,
                title: layout_files::title_of(&path),
            }
        }
        Invocation::SaveLayout {
            layout,
            window,
            force,
        } => {
            let path = layout_files::file_of(&layout, data_dir).map_err(refused)?;
            // Looked at again when it is written; a file that is in the way is
            // said before anything is asked.
            layout_files::check_writable(&path, force).map_err(refused)?;
            save = Some(SaveTo {
                path,
                force,
                make_folder: matches!(layout, control::LayoutRef::Name(_)),
            });
            Action::SaveLayout { window }
        }
        other => action(other).map_err(|error| (error, EXIT_USAGE))?,
    };
    Ok(Command { action, save })
}

/// What the request of a command that has no file asks for.
fn action(invocation: Invocation) -> Result<Action, String> {
    Ok(match invocation {
        Invocation::Open { .. } | Invocation::SaveLayout { .. } => {
            return Err("this command reads or writes a file".to_owned());
        }
        Invocation::NewWindow { pane: args } => Action::NewWindow { pane: pane(args)? },
        Invocation::NewTab {
            window,
            tab_name,
            tab_color,
            pane: args,
        } => Action::NewTab {
            window,
            tab_name,
            tab_color,
            pane: pane(args)?,
        },
        Invocation::Split {
            target,
            side,
            size,
            pane: args,
        } => Action::Split {
            target,
            side,
            size: size.unwrap_or(t3k_core::control::DEFAULT_SHARE),
            pane: pane(args)?,
        },
        Invocation::Focus { target } => Action::Focus(match target {
            control::FocusTarget::Pane(pane) => FocusTarget::Pane(pane),
            control::FocusTarget::Tab(tab) => FocusTarget::Tab(tab),
            control::FocusTarget::Window(window) => FocusTarget::Window(window),
            control::FocusTarget::Jump(slot) => FocusTarget::Jump(slot),
        }),
    })
}

fn pane(args: PaneArgs) -> Result<Box<PaneSpec>, String> {
    let PaneArgs {
        cwd,
        shell,
        name,
        color,
        jump,
        no_focus,
        start,
    } = args;
    let mut shell = shell.map(ShellRef::Profile);
    let mut run = None;
    match start {
        Start::Shell => {}
        Start::Run(RunLine::Text(line)) => run = Some(line),
        Start::Run(RunLine::Stdin) => {
            run = Some(control::read_run_line(std::io::stdin().lock())?);
        }
        Start::Program { program, args } => {
            shell = Some(ShellRef::Command(ShellCommand { program, args }));
        }
    }
    Ok(Box::new(PaneSpec {
        name,
        color,
        jump,
        focus: !no_focus,
        shell,
        cwd,
        run,
    }))
}

/// The directory the command was typed in, for the request to carry. It is
/// only where a new pane starts by default, so one that a request cannot name
/// is left out instead of having the whole command refused.
fn typed_in(current: Option<PathBuf>) -> Option<String> {
    current?
        .into_os_string()
        .into_string()
        .ok()
        .filter(|directory| is_request_cwd(directory))
}

#[cfg(test)]
mod tests {
    use t3k_core::layout::Problem;

    use super::*;

    #[test]
    fn a_folder_a_request_cannot_name_is_left_out() {
        let typed = |directory: &str| typed_in(Some(PathBuf::from(directory)));
        for kept in [
            r"D:\work\project-a",
            r"C:\",
            r"\\wsl.localhost\Ubuntu\home\user",
        ] {
            assert_eq!(typed(kept).as_deref(), Some(kept), "{kept}");
        }
        for left_out in [
            r"\\server\share\project-a",
            r"\\?\D:\work",
            "D:\\work\\a\u{7}b",
        ] {
            assert_eq!(typed(left_out), None, "{left_out}");
        }
        assert_eq!(typed_in(None), None);
    }

    #[test]
    fn a_pipe_name_of_the_environment_is_checked() {
        let name = r"\\.\pipe\project-a";
        assert_eq!(pipe_name(Some(name.into())).as_deref(), Ok(name));
        for bad in ["project-a", r"\\other\pipe\x", r"\\.\pipe\a\b"] {
            let refused = pipe_name(Some(bad.into())).map_err(|(_, code)| code);
            assert_eq!(refused, Err(EXIT_USAGE), "{bad}");
        }
        // Empty is as good as unset.
        let unset = pipe_name(Some(OsString::new()));
        assert_eq!(unset, pipe_name(None));
    }

    #[test]
    fn only_what_brings_a_window_up_may_take_the_foreground() {
        let window = |no_focus| Invocation::NewWindow {
            pane: PaneArgs {
                no_focus,
                ..PaneArgs::default()
            },
        };
        assert!(raises(&window(false)));
        assert!(!raises(&window(true)));
        let focus = Invocation::Focus {
            target: control::FocusTarget::Jump(1),
        };
        assert!(raises(&focus));
        let open = Invocation::Open {
            layout: control::LayoutRef::Name("project-a".into()),
        };
        assert!(raises(&open));
        let save = Invocation::SaveLayout {
            layout: control::LayoutRef::Name("project-a".into()),
            window: None,
            force: false,
        };
        assert!(!raises(&save));
    }

    #[test]
    fn only_some_commands_start_the_program() {
        let of = |invocation| action(invocation).expect("an action");
        let window = of(Invocation::NewWindow {
            pane: PaneArgs::default(),
        });
        assert!(may_start(&window) && starts_in_front(&window));
        let tab = |window| {
            of(Invocation::NewTab {
                window,
                tab_name: None,
                tab_color: None,
                pane: PaneArgs::default(),
            })
        };
        assert!(may_start(&tab(None)));
        // A window that is named belongs to a program that runs.
        assert!(!may_start(&tab(t3k_core::model::WindowId::new(1))));
        let split = of(Invocation::Split {
            target: None,
            side: t3k_core::model::Side::Right,
            size: None,
            pane: PaneArgs::default(),
        });
        let focus = of(Invocation::Focus {
            target: control::FocusTarget::Jump(1),
        });
        let save = Action::SaveLayout { window: None };
        assert!(!may_start(&split) && !may_start(&focus) && !may_start(&save));
    }

    #[test]
    fn a_command_starts_the_program_and_waits_for_it() {
        let gone = Err(ClientError::NotRunning);
        assert_eq!(next_step(&gone, false, None), Step::Done);
        assert_eq!(next_step(&gone, true, None), Step::Launch);
        assert_eq!(next_step(&gone, true, Some(true)), Step::Wait);
        assert_eq!(next_step(&gone, true, Some(false)), Step::StartOver);
        let closing = Ok(Reply::failure("c1", ErrorCode::Closing, "x").to_line());
        assert_eq!(next_step(&closing, true, None), Step::StartOver);
        assert_eq!(next_step(&closing, false, None), Step::Done);
        // What may have been acted on is not sent again.
        for lost in [ClientError::Dropped, ClientError::TimedOut] {
            assert_eq!(next_step(&Err(lost), true, Some(true)), Step::Done);
        }
        // A program that stopped answering is given up, not asked again.
        let silent = Err(ClientError::Silent);
        assert_eq!(next_step(&silent, true, Some(true)), Step::Done);
    }

    #[test]
    fn a_variable_of_the_environment_chooses_nothing_for_an_elevated_process() {
        let pipe = r"\\.\pipe\project-a";
        let lines = || Some("--run-ms\n1".to_owned());
        let of = |lines, elevated, variable: &str| {
            driver_arguments(lines, elevated, Some(variable.into()), pipe)
        };
        let started = of(lines(), false, pipe).expect("the driver");
        assert_eq!(started[..3], ["dev", "workspace", "--instance"]);
        assert_eq!(started[started.len() - 2..], ["--run-ms", "1"]);
        assert_eq!(of(lines(), true, pipe), None);
        assert_eq!(of(None, false, pipe), None);
        // Only beside a name of the environment that is in use.
        assert_eq!(of(lines(), false, r"\\.\pipe\project-b"), None);
        assert_eq!(driver_arguments(lines(), false, None, pipe), None);
    }

    /// A started program that has ended or not.
    struct Fake(bool);

    impl Program for Fake {
        fn runs_after(&self, _: Duration) -> bool {
            self.0
        }
    }

    /// Carries `action` out against `answers`, the last of which stands for
    /// all further attempts. Returns how often it asked to raise, and the
    /// result.
    fn carried_out(
        action: &Action,
        raises: bool,
        answers: &[Result<String, ClientError>],
    ) -> (Vec<bool>, Result<String, (String, u8)>) {
        let mut asked = Vec::new();
        let result = carried(
            PATIENCE,
            action,
            raises,
            |raises| {
                let next = answers.get(asked.len()).or(answers.last());
                asked.push(raises);
                next.expect("an answer").clone()
            },
            || Ok(Fake(true)),
        );
        (asked, result.map(|(reply, _)| reply))
    }

    fn new_window(no_focus: bool) -> Action {
        let pane = PaneArgs {
            no_focus,
            ..PaneArgs::default()
        };
        action(Invocation::NewWindow { pane }).expect("an action")
    }

    #[test]
    fn a_command_begins_again_only_so_often_with_a_closing_program() {
        let closing = Reply::failure("c1", ErrorCode::Closing, "x").to_line();
        let (asked, result) = carried_out(&new_window(false), false, &[Ok(closing.clone())]);
        assert_eq!(asked.len(), 1 + START_OVERS as usize);
        assert_eq!(result, Ok(closing));
    }

    #[test]
    fn the_foreground_is_given_to_who_is_to_take_it() {
        let answer = || Ok("reply".to_owned());
        // A running program: as the command says.
        for raises in [true, false] {
            let (asked, _) = carried_out(&new_window(!raises), raises, &[answer()]);
            assert_eq!(asked, [raises]);
        }
        // A program that is started for a new tab comes to the front, though
        // a new tab raises nothing in a running one.
        let tab = action(Invocation::NewTab {
            window: None,
            tab_name: None,
            tab_color: None,
            pane: PaneArgs::default(),
        });
        let gone = Err(ClientError::NotRunning);
        let (asked, result) = carried_out(&tab.expect("an action"), false, &[gone, answer()]);
        assert_eq!(asked, [false, true]);
        assert_eq!(result.as_deref(), Ok("reply"));
        let gone = Err(ClientError::NotRunning);
        let (asked, _) = carried_out(&new_window(true), false, &[gone, answer()]);
        assert_eq!(asked, [false, false]);
    }

    #[test]
    fn a_layout_that_cannot_be_read_is_not_sent() {
        let open = |layout| command(Invocation::Open { layout }, None);
        let missing = control::LayoutRef::File(PathBuf::from(r"D:\no\such\folder\a.json"));
        let code = |result: Result<Command, (String, u8)>| result.map(|_| ()).map_err(|e| e.1);
        assert_eq!(code(open(missing)), Err(EXIT_REFUSED));
        let named = control::LayoutRef::Name("project-a".into());
        assert_eq!(code(open(named)), Err(EXIT_REFUSED));
    }

    #[test]
    fn a_folder_is_made_for_a_named_layout_and_never_for_a_path() {
        let makes_folder = |layout| {
            let invocation = Invocation::SaveLayout {
                layout,
                window: None,
                force: false,
            };
            let made = command(invocation, Some(Path::new(r"D:\no\such\data")));
            made.expect("a command").save.map(|save| save.make_folder)
        };
        let named = control::LayoutRef::Name("project-a".into());
        assert_eq!(makes_folder(named), Some(true));
        let path = control::LayoutRef::File(PathBuf::from(r"D:\no\such\folder\a.json"));
        assert_eq!(makes_folder(path), Some(false));
    }

    #[test]
    fn a_quoted_character_does_not_reach_the_terminal() {
        assert_eq!(one_line("a\u{1b}[2J\r\nb ż"), "a [2J  b ż");
    }

    #[test]
    fn a_problem_is_said_once() {
        let problem = |at: &str| Problem {
            at: at.to_owned(),
            text: "bad\u{7}".to_owned(),
        };
        let failure = Failure {
            code: ErrorCode::BadLayout,
            message: "the layout is not valid: a: bad\u{7}".to_owned(),
            problems: vec![problem("a"), problem("b")],
        };
        assert_eq!(
            failure_lines(&failure),
            ["the layout is not valid: a: bad ", "b: bad "]
        );
    }

    /// A new window asked for of a program that answers with `answers` in turn,
    /// the first of them after `wait`. The time for the program is one second.
    fn after_a_wait(
        wait: Duration,
        heard: Duration,
        answers: [Result<String, ClientError>; 3],
    ) -> Result<String, String> {
        let patience = Patience {
            start: Duration::from_secs(1),
            heard,
        };
        let action = Request::parse(&new_window_line(), &t3k_core::settings::Settings::default())
            .expect("a request")
            .action;
        let mut answers = answers.into_iter();
        let mut wait = Some(wait);
        let ask = |_| {
            std::thread::sleep(wait.take().unwrap_or_default());
            answers.next().expect("no more attempts")
        };
        let launch = || Err::<Fake, _>("nothing is to start".to_owned());
        carried(patience, &action, false, ask, launch)
            .map(|(reply, _)| reply)
            .map_err(|(error, _)| error)
    }

    /// Regression: after a long wait that ended in `closing`, the next program
    /// was given up at its first refusal to take the command.
    #[test]
    fn a_wait_that_ends_in_closing_does_not_use_up_the_time_to_ask_again() {
        let closing = Reply::failure("c1", ErrorCode::Closing, "x").to_line();
        let answers = [
            Ok(closing),
            Err(ClientError::NotSent),
            Ok("done".to_owned()),
        ];
        let long = Duration::from_millis(1200);
        let result = after_a_wait(long, Duration::from_secs(3600), answers);
        assert_eq!(result, Ok("done".to_owned()));
    }

    #[test]
    fn a_connection_lost_after_a_long_wait_begins_the_time_again() {
        let answers = [
            Err(ClientError::NotSent),
            Err(ClientError::Busy),
            Ok("done".to_owned()),
        ];
        let long = Duration::from_millis(1200);
        let result = after_a_wait(long, Duration::from_millis(200), answers);
        assert_eq!(result, Ok("done".to_owned()));
    }
}
