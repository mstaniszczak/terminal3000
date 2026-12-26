//! The client of the control commands: builds the request of an
//! [`Invocation`], sends it to the running instance and prints what came back.
//! It reads the layout file of `open` and writes that of `save-layout`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use t3k_core::ShellCommand;
use t3k_core::control::{
    Action, Answer, Failure, FocusTarget, MAX_LINE_BYTES, Origin, Reply, Request,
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
use crate::win32::pipe::{self, ClientError, Limits, client};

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
    let text = |name: &str| std::env::var(name).ok().filter(|text| !text.is_empty());
    let request = Request {
        id: format!("c{}", std::process::id()),
        from: text(PANE_VARIABLE)
            .zip(text(INSTANCE_VARIABLE))
            .map(|(pane, instance)| Origin { pane, instance }),
        cwd: typed_in(std::env::current_dir().ok()),
        action,
    };
    let line = request.to_line();
    if line.len() > MAX_LINE_BYTES {
        return fail("the command is too long", EXIT_USAGE);
    }
    // Sent once only: a request that may have been acted on is never repeated.
    match client::request_raising(&name, &line, Limits::default(), raises) {
        Ok(reply) => answered(&reply, save.as_ref()),
        Err(ClientError::NotRunning) => {
            fail(&format!("{APP_NAME} is not running"), EXIT_NOT_RUNNING)
        }
        Err(error) => fail(&error.to_string(), EXIT_NO_ANSWER),
    }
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
/// user.
fn pipe_name(variable: Option<OsString>) -> Result<String, (String, u8)> {
    match variable.filter(|value| !value.is_empty()) {
        Some(value) => {
            let bad = |why: String| (format!("{PIPE_VARIABLE}: {why}"), EXIT_USAGE);
            let name = value
                .into_string()
                .map_err(|_| bad("not valid Unicode".to_owned()))?;
            pipe::check_name(&name).map_err(bad)?;
            Ok(name)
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
                text: layout_files::read(&path).map_err(refused)?,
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
    use t3k_core::control::ErrorCode;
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
}
