//! One running program for each user and logon session.
//!
//! The name of the control pipe says which program that is: the one that makes
//! its first instance, before it has a window. A bare start that finds the name
//! taken asks that program for a window and ends; a command that finds nothing
//! under the name starts the program, whose first content is what the command
//! asked for.
//!
//! Every decision is a plain function over what was found.

use std::sync::{Arc, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use t3k_core::ShellCommand;
use t3k_core::control::{Action, ErrorCode, Failure, Reply, Request};
use t3k_core::layout::{Layout, PaneSpec, ShellRef, TabSpec, WindowSpec};
use t3k_core::model::Tint;
use t3k_core::settings::{ResolveError, Settings};

use super::layouts::launches;
use super::requests::{
    PaneLaunch, Refused, Serve, answer_closing, pane_launch, tab_of_one, visible,
};
use crate::branding::APP_NAME;
use crate::cli;
use crate::log;
use crate::win32::hub::{Hub, HubRequestWaker};
use crate::win32::pipe::{
    self, Accepted, ClientError, FixedReplies, Limits, Server, ServerError, ServerOptions, client,
};

/// How often a bare start begins again when the program it wanted to ask was
/// closing or gone.
const START_OVERS: u32 = 3;
/// The pause before it does, times the number of the attempt.
const PAUSE: Duration = Duration::from_millis(20);
/// The longest a bare start waits for the running program, all attempts
/// together, before it opens a window of its own. A little over the time after
/// which that program answers `busy` for a request its window loop did not
/// take, so that this answer, which says that nothing will be run, is what
/// usually comes.
const HAND_OVER: Duration = Duration::from_millis(10_500);
/// The longest wait of that for a free instance of the pipe. Many starters may
/// be in front.
const FREE_INSTANCE: Duration = Duration::from_secs(8);
/// How long a program that a command started waits for the request that says
/// what to open.
pub const FIRST_REQUEST: Duration = Duration::from_secs(5);
/// How long a program that ends without having started still takes requests
/// that are on their way, to tell them so.
pub(super) const LAST_REQUESTS: Duration = Duration::from_millis(100);

/// A name that is this program's: it is served from now on, before there is
/// anything to carry the requests out with. They wait until
/// [`Claim::attach`].
pub struct Claim {
    server: Server,
    name: String,
    /// Where the server reports to, once there is a window to hear it.
    waker: Arc<OnceLock<HubRequestWaker>>,
    /// And until then, a note that something waits.
    arrivals: mpsc::Receiver<()>,
}

impl Claim {
    /// Takes `name`, if nobody has it.
    pub fn new(name: &str) -> Result<Self, ServerError> {
        let replies = FixedReplies {
            too_large: t3k_core::control::TOO_LARGE_LINE.to_owned(),
            not_text: t3k_core::control::NOT_TEXT_LINE.to_owned(),
            busy: t3k_core::control::BUSY_LINE.to_owned(),
            internal: t3k_core::control::INTERNAL_LINE.to_owned(),
        };
        let waker: Arc<OnceLock<HubRequestWaker>> = Arc::default();
        let (arrived, arrivals) = mpsc::sync_channel(1);
        let hook = Arc::clone(&waker);
        let options = ServerOptions::new(name.to_owned(), replies);
        let server = Server::start(options, move || match hook.get() {
            Some(waker) => waker.post(),
            None => {
                // A full channel already says it.
                let _ = arrived.try_send(());
                false
            }
        })?;
        Ok(Self {
            server,
            name: name.to_owned(),
            waker,
            arrivals,
        })
    }

    /// Lets `hub` hear of the requests from now on. Those that wait already
    /// are found by the first turn of the loop.
    pub(super) fn attach(self, hub: &Hub) -> (Server, String) {
        // Set once: a claim is consumed here.
        let _ = self.waker.set(hub.request_waker());
        (self.server, self.name)
    }
}

/// What came of asking the program that has the name for a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    Opened,
    /// It is closing or gone, and nothing was done.
    NotThere,
    /// It is there and does not take the request: it says it is busy, or it
    /// does not answer in time.
    Unready,
    /// The connection was lost after the request went out.
    Dropped,
    /// Whoever has the name is not to be trusted, or cannot be reached: it was
    /// sent nothing.
    Stranger(String),
    /// It refused, or may or may not have acted on the request.
    Failed(String),
}

/// Reads what the client got.
pub fn asked(result: Result<String, ClientError>) -> Asked {
    let error = match result {
        Ok(line) => match Reply::parse(&line) {
            Ok(reply) => {
                return match reply.outcome {
                    Ok(_) => Asked::Opened,
                    Err(Failure {
                        code: ErrorCode::Closing,
                        ..
                    }) => Asked::NotThere,
                    // It has withdrawn the request.
                    Err(Failure {
                        code: ErrorCode::Busy,
                        ..
                    }) => Asked::Unready,
                    Err(failure) => Asked::Failed(failure.message),
                };
            }
            Err(error) => return Asked::Failed(error.to_string()),
        },
        Err(error) => error,
    };
    match error {
        ClientError::NotRunning | ClientError::NotSent => Asked::NotThere,
        // A program that does not answer drops the request when it sees that
        // this start has left, unless it has taken it by then: one window too
        // many in that case, rather than none now.
        ClientError::Busy | ClientError::TimedOut => Asked::Unready,
        ClientError::Dropped => Asked::Dropped,
        ClientError::Untrusted(_) | ClientError::Other(_) => Asked::Stranger(error.to_string()),
        ClientError::Failed(_) => Asked::Failed(error.to_string()),
    }
}

/// The limits of an attempt to hand over, `spent` after the first began. `None`
/// once no time is left.
fn hand_over_limits(spent: Duration) -> Option<Limits> {
    let total = HAND_OVER
        .checked_sub(spent)
        .filter(|left| !left.is_zero())?;
    Some(Limits {
        connect: FREE_INSTANCE.min(total),
        total,
    })
}

/// What a bare start does.
#[derive(Debug, PartialEq, Eq)]
pub enum Decided<S> {
    /// This is the program: it serves the name.
    Serve(S),
    /// The running program opened a window.
    HandedOver,
    /// A program of its own beside whatever has the name: it serves another
    /// name, or none and says why.
    Alone(Option<S>, Option<String>),
    /// Nothing is started, and this is why.
    Failed(String),
}

/// Decides whether this process, number `process`, serves `name`, has the
/// program that does open a window, or stands alone. `claim` takes a name,
/// `ask` asks the program that has it, and `pause` waits before another try.
pub fn decide<S>(
    name: &str,
    process: u32,
    mut claim: impl FnMut(&str) -> Result<S, ServerError>,
    mut ask: impl FnMut(&str) -> Asked,
    mut pause: impl FnMut(u32),
) -> Decided<S> {
    let mut dropped = false;
    for attempt in 0..=START_OVERS {
        if attempt > 0 {
            pause(attempt);
        }
        match claim(name) {
            Ok(server) => return Decided::Serve(server),
            Err(ServerError::NameTaken) => {}
            Err(error) => return Decided::Alone(None, Some(error.to_string())),
        }
        // It lives on: it may have opened the window, so it is not asked again.
        if dropped {
            return Decided::Failed(ClientError::Dropped.to_string());
        }
        match ask(name) {
            Asked::Opened => return Decided::HandedOver,
            Asked::NotThere => {}
            Asked::Unready => break,
            // Gone with whatever it did, if the name can be had next time.
            Asked::Dropped => dropped = true,
            Asked::Stranger(why) => return Decided::Alone(None, Some(why)),
            Asked::Failed(why) => return Decided::Failed(why),
        }
    }
    if dropped {
        return Decided::Failed(ClientError::Dropped.to_string());
    }
    match claim(&format!("{name}.{process}")) {
        Ok(server) => Decided::Alone(Some(server), None),
        Err(error) => Decided::Alone(None, Some(error.to_string())),
    }
}

/// What follows a bare start.
pub enum Bare {
    /// The running program has the window; this process is done.
    HandedOver,
    /// Open the window here, serving as said.
    Run(Serve),
}

/// The bare start under the pipe `name`. With `raises` the running program may
/// bring its new window to the front.
pub fn bare_start(name: Result<String, String>, raises: bool) -> Result<Bare, String> {
    let name = match name {
        Ok(name) => name,
        Err(error) => return Ok(Bare::Run(Serve::Failed(error))),
    };
    let started = Instant::now();
    // Made only if there is somebody to send it to.
    let mut line = None;
    let decided = decide(
        &name,
        std::process::id(),
        Claim::new,
        |name| {
            let Some(limits) = hand_over_limits(started.elapsed()) else {
                return Asked::Unready;
            };
            let line = line.get_or_insert_with(cli::send::new_window_line);
            asked(client::request_raising(name, line, limits, raises))
        },
        |attempt| thread::sleep(PAUSE * attempt),
    );
    Ok(match decided {
        Decided::Serve(claim) | Decided::Alone(Some(claim), _) => {
            Bare::Run(Serve::Claimed(claim, None))
        }
        Decided::Alone(None, why) => Bare::Run(why.map_or(Serve::Nobody, Serve::Failed)),
        Decided::HandedOver => Bare::HandedOver,
        Decided::Failed(error) => return Err(error),
    })
}

/// What a program that a command started is to open first.
#[derive(Debug)]
pub struct Content {
    /// Of the request, for its reply.
    pub(super) id: String,
    pub(super) layout: Layout,
    /// One for each pane, window by window and tab by tab in reading order.
    pub(super) launches: Vec<PaneLaunch>,
    /// Whether the windows come to the front.
    pub(super) activate: bool,
    /// The request was `open`, which is answered with all that was opened.
    pub(super) whole: bool,
}

/// [`Content`] with the caller that waits to hear of it.
pub struct First {
    pub(super) content: Content,
    pub(super) caller: Accepted,
}

/// What the first request means to a program that has no window yet.
#[derive(Debug)]
pub enum FirstRequest {
    Start(Box<Content>),
    /// It asked to start the program and cannot be carried out: the program
    /// ends.
    Refused(Reply),
    /// It needs something that is open: another may still start the program.
    NotYet(Reply),
}

/// Reads the first request. `shell` is what a pane runs that asks for none.
pub fn first_request(
    line: &str,
    settings: &Settings,
    shell: &ShellCommand,
    resolve: impl Fn(&ShellRef) -> Result<ShellCommand, ResolveError>,
) -> FirstRequest {
    let Request {
        id, cwd, action, ..
    } = match Request::parse(line, settings) {
        Ok(request) => request,
        Err(reply) => return FirstRequest::Refused(reply),
    };
    let own = PaneLaunch::shell(shell.clone());
    let nothing = |code, what: &str| {
        FirstRequest::NotYet(Reply::failure(
            id.clone(),
            code,
            format!("there is no {what}"),
        ))
    };
    // One window of one pane, as `new-window` and `new-tab` ask for.
    let one = |pane: &PaneSpec, name: Option<String>, color: Option<Tint>| {
        let launch = pane_launch(pane, &own, &resolve, cwd.as_deref()).map_err(
            |Refused(code, message)| {
                FirstRequest::Refused(Reply::failure(id.clone(), code, message))
            },
        )?;
        let tab: TabSpec = tab_of_one(pane, name, color);
        let window = WindowSpec {
            size: None,
            maximized: false,
            active_tab: 0,
            tabs: vec![tab],
        };
        Ok(Box::new(Content {
            id: id.clone(),
            layout: Layout {
                windows: vec![window],
            },
            launches: vec![launch],
            activate: pane.focus,
            whole: false,
        }))
    };
    let start = |content: Result<Box<Content>, FirstRequest>| match content {
        Ok(content) => FirstRequest::Start(content),
        Err(refused) => refused,
    };
    match action {
        Action::NewWindow { pane } => start(one(&pane, None, None)),
        Action::NewTab {
            window: None,
            tab_name,
            tab_color,
            pane,
        } => start(one(&pane, visible(tab_name.as_ref()), tab_color)),
        Action::Open {
            layout: Some(layout),
            ..
        } => match launches(&layout, &own, &resolve) {
            Ok(launches) => FirstRequest::Start(Box::new(Content {
                id,
                layout: *layout,
                launches,
                activate: true,
                whole: true,
            })),
            Err(failure) => FirstRequest::Refused(Reply {
                id,
                outcome: Err(failure),
            }),
        },
        Action::NewTab {
            window: Some(window),
            ..
        } => nothing(ErrorCode::NoSuchWindow, &format!("window {window}")),
        Action::Split { .. } | Action::Focus(_) => nothing(ErrorCode::NoSuchPane, "pane"),
        Action::SaveLayout { .. } | Action::Open { .. } => {
            nothing(ErrorCode::NoSuchWindow, "window")
        }
    }
}

/// Answers a caller, and notes a reply that did not get through.
pub(super) fn tell(caller: Accepted, reply: &Reply) {
    if let Err(error) = caller.reply(reply.to_line()) {
        log::record(&format!("a request was not answered: {error}"));
    }
}

/// Passes `result`, that of opening the program, on, and tells the caller that
/// still waits why nothing was opened. The pipe must still be served.
pub(super) fn refused_on_failure<T>(
    result: Result<T, String>,
    id: &str,
    caller: Option<Accepted>,
) -> Result<T, String> {
    if let (Err(reason), Some(caller)) = (&result, caller) {
        let message = format!("{APP_NAME} could not open: {reason}");
        tell(caller, &Reply::failure(id, ErrorCode::Internal, message));
    }
    result
}

/// Why the program that a command started ended with an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceError {
    /// Before it was open: the command says what happened.
    Start(String),
    /// Of the running application, which is the user's by then: nothing but
    /// the program itself can say it.
    Running(String),
}

/// Opens the application with `open` and runs it with `run`, telling apart
/// which of the two failed.
pub fn opened_then_run<T>(
    open: Result<T, String>,
    run: impl FnOnce(T) -> Result<(), String>,
) -> Result<(), InstanceError> {
    run(open.map_err(InstanceError::Start)?).map_err(InstanceError::Running)
}

/// What a program that a command started does next.
pub enum Begin {
    /// Another program has the name; the command asks that one.
    Yielded,
    /// The request was refused, or none came in time.
    Ended(&'static str),
    /// Open this.
    Start(Serve),
}

/// Takes `name` for a program that a command started, and waits `patience` for
/// the request that says what to open. Nothing is shown until then.
pub fn await_start(
    name: &str,
    settings: &Settings,
    shell: &ShellCommand,
    resolve: impl Fn(&ShellRef) -> Result<ShellCommand, ResolveError>,
    patience: Duration,
) -> Result<Begin, String> {
    match Claim::new(name) {
        Ok(claim) => wait_for_start(claim, settings, shell, resolve, patience),
        Err(ServerError::NameTaken) => Ok(Begin::Yielded),
        Err(error) => Err(error.to_string()),
    }
}

/// [`await_start`] once the name is taken.
fn wait_for_start(
    claim: Claim,
    settings: &Settings,
    shell: &ShellCommand,
    resolve: impl Fn(&ShellRef) -> Result<ShellCommand, ResolveError>,
    patience: Duration,
) -> Result<Begin, String> {
    let deadline = Instant::now() + patience;
    loop {
        while let Some((line, responder)) = claim.server.take() {
            // A caller that no longer waits gets nothing done.
            let Some(caller) = responder.accept() else {
                continue;
            };
            match first_request(&line, settings, shell, &resolve) {
                FirstRequest::Start(content) => {
                    let first = First {
                        content: *content,
                        caller,
                    };
                    return Ok(Begin::Start(Serve::Claimed(claim, Some(Box::new(first)))));
                }
                FirstRequest::Refused(reply) => {
                    tell(caller, &reply);
                    // Commands that came at the same time start the program
                    // again, rather than losing their connection here.
                    thread::sleep(LAST_REQUESTS);
                    answer_closing(&claim.server, settings);
                    // Dropping the claim lets the replies through first.
                    return Ok(Begin::Ended("refused"));
                }
                FirstRequest::NotYet(reply) => tell(caller, &reply),
            }
        }
        if let Some(failure) = claim.server.take_failure() {
            return Err(failure);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || claim.arrivals.recv_timeout(left).is_err() {
            // Whoever started the program is gone: a window that nobody waits
            // for is not opened.
            answer_closing(&claim.server, settings);
            return Ok(Begin::Ended("unused"));
        }
    }
}

/// The pipe of this program: the one of the environment, else that of the
/// user.
pub fn own_name() -> Result<String, String> {
    cli::send::pipe_name(std::env::var_os(t3k_core::integration::PIPE_VARIABLE))
        .map_err(|(error, _)| error)
}

/// How long it takes to claim a name that nobody else uses, as the first
/// program does before it has a window; for the developer report.
pub fn claim_time() -> Result<Duration, String> {
    let name = pipe::default_name()? + &format!(".probe.{}", std::process::id());
    let started = Instant::now();
    let claim = Claim::new(&name).map_err(|e| e.to_string())?;
    let taken = started.elapsed();
    drop(claim);
    Ok(taken)
}

#[cfg(test)]
mod tests;
