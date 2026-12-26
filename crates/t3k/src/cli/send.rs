//! The client of the control commands: builds the request of an
//! [`Invocation`], sends it to the running instance and prints what came back.

use std::ffi::OsString;
use std::path::PathBuf;

use t3k_core::ShellCommand;
use t3k_core::control::{Action, FocusTarget, MAX_LINE_BYTES, Origin, Reply, Request};
use t3k_core::integration::{INSTANCE_VARIABLE, PANE_VARIABLE, PIPE_VARIABLE};
use t3k_core::layout::{PaneSpec, ShellRef, is_request_cwd};

use super::control::{
    self, EXIT_DONE, EXIT_NO_ANSWER, EXIT_NOT_RUNNING, EXIT_REFUSED, EXIT_USAGE, Invocation,
    PaneArgs, RunLine, Start,
};
use crate::branding::APP_NAME;
use crate::win32::pipe::{self, ClientError, Limits, client};

/// Carries `invocation` out in the running instance. Returns the exit code.
pub fn run(invocation: Invocation) -> u8 {
    let fail = |message: &str, code: u8| {
        control::print_failure(message);
        code
    };
    let verb = invocation.verb();
    let raises = raises(&invocation);
    let action = match action(invocation) {
        Ok(Some(action)) => action,
        Ok(None) => return fail(&format!("'{verb}' is not available yet"), EXIT_REFUSED),
        Err(error) => return fail(&error, EXIT_USAGE),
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
        Ok(reply) => answered(&reply),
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
        Invocation::Focus { .. } => true,
        _ => false,
    }
}

/// Prints the reply `line` and says what it means.
fn answered(line: &str) -> u8 {
    let reply = match Reply::parse(line) {
        Ok(reply) => reply,
        Err(error) => {
            control::print_failure(&error.to_string());
            return EXIT_NO_ANSWER;
        }
    };
    if let Err(error) = control::print_reply(line) {
        control::print_failure(&format!("the answer could not be written: {error}"));
        return EXIT_NO_ANSWER;
    }
    match reply.outcome {
        Ok(_) => EXIT_DONE,
        Err(failure) => {
            control::print_failure(&failure.message);
            EXIT_REFUSED
        }
    }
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

/// What the request asks for; `None` for a command that is not available.
fn action(invocation: Invocation) -> Result<Option<Action>, String> {
    Ok(Some(match invocation {
        Invocation::Open { .. } | Invocation::SaveLayout { .. } => return Ok(None),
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
    }))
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
    }
}
