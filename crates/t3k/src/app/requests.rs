//! The requests of the control channel: the server of the application and what
//! each request does to it.
//!
//! What a request means is decided by plain functions over the model; the
//! methods of [`App`] only make the windows and panes that follow from it. A
//! request is never treated as the user: it does not decide which window was
//! used last, and so not which pane may write to the clipboard, it takes the
//! focus only from a pane that has it, and a refusal goes back to the caller.
//!
//! Requests are taken only by the turn of the loop. While a menu is open or a
//! window is dragged there are no turns, so they wait in the queue of the
//! server, which withdraws one that waits too long and tells its caller.

use std::rc::Rc;

use t3k_core::control::{
    self, Action, Answer, BUSY_LINE, ErrorCode, Failure, FocusTarget, INTERNAL_LINE, NOT_TEXT_LINE,
    Reply, Request, TOO_LARGE_LINE,
};
use t3k_core::directory::Directory;
use t3k_core::layout::{self, Node, PaneSpec, ShellRef, TabSpec, WindowSpec};
use t3k_core::model::{Effects, ModelError, PaneId, Side, TabId, WindowId, Workspace};
use t3k_core::settings::ResolveError;
use t3k_core::start::keeps_distribution;
use t3k_core::{ShellCommand, StartDirectory};

use super::App;
use super::commands;
use super::naming::is_no_name;
use super::panes::{asked_for, can_start, start_of};
use super::serving::front;
use crate::log;
use crate::win32::hub::Hub;
use crate::win32::pipe::{self, FixedReplies, Server, ServerError, ServerOptions};

/// Under which name the application takes requests.
pub enum Serve {
    /// It takes none.
    Nobody,
    /// The name of the user, or one of this process if another instance has
    /// that.
    Default,
    /// This name or none.
    Named(String),
}

/// Who asks for a change of the windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    User,
    /// A request of the control channel.
    Client,
}

impl Source {
    /// The window used last after `raised` was brought to the front on behalf
    /// of this source. Only the user moves it; a window that does get the focus
    /// of the system reports that itself.
    pub(super) fn front_after(self, front: WindowId, raised: WindowId) -> WindowId {
        match self {
            Self::User => raised,
            Self::Client => front,
        }
    }
}

/// Where the shell of a new pane is to start, and on whose word. What becomes
/// of it, see [`start_of`](super::panes::start_of).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum Folder {
    /// Nobody says.
    #[default]
    Unsaid,
    /// Asked for with a request: there or nowhere.
    Asked(String),
    /// Where the command of a request was typed. A directory that the
    /// arguments of the shell name comes first.
    TypedIn(String),
    /// Where the pane is, or was started, that the user opened this one from.
    /// It comes before a directory that the arguments of the shell name.
    OfPane(Directory),
    /// The same for a folder written as inside WSL, which names no
    /// distribution.
    OfPaneInWsl(String),
}

/// What a new pane is started with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PaneLaunch {
    /// The shell, or the program that runs instead of one.
    pub(super) shell: ShellCommand,
    /// The profile the shell was asked for by.
    pub(super) profile: Option<String>,
    /// `shell` was given as a program with its arguments.
    pub(super) program: bool,
    pub(super) folder: Folder,
    /// The line typed into the shell first.
    pub(super) run: Option<String>,
}

impl PaneLaunch {
    pub(super) fn shell(shell: ShellCommand) -> Self {
        Self {
            shell,
            profile: None,
            program: false,
            folder: Folder::Unsaid,
            run: None,
        }
    }

    /// This launch for a pane that the user opens from the pane of `source`: in
    /// the folder `source` is in now, or else in the one it was told to start
    /// in.
    ///
    /// A folder of a distribution never changes which distribution a `wsl.exe`
    /// starts. It is followed only if the command is that of `source`, or names
    /// the distribution of the folder itself, or is not `wsl.exe` at all.
    pub(super) fn opened_from(self, source: &Self, current: Option<&Directory>) -> Self {
        let same_command = source.shell == self.shell;
        let follow = |directory: Directory| match &directory {
            Directory::Wsl { distro, .. }
                if !same_command && !keeps_distribution(&self.shell, distro) =>
            {
                Folder::Unsaid
            }
            _ => Folder::OfPane(directory),
        };
        let folder = match current {
            Some(directory) => follow(directory.clone()),
            None => match start_of(source) {
                StartDirectory::Preferred(directory) | StartDirectory::Required(directory) => {
                    follow(directory)
                }
                // It names no distribution: only the same command is sure to
                // start the same one.
                StartDirectory::Linux(path) | StartDirectory::PreferredLinux(path)
                    if same_command =>
                {
                    Folder::OfPaneInWsl(path)
                }
                StartDirectory::Linux(_)
                | StartDirectory::PreferredLinux(_)
                | StartDirectory::Inherit => Folder::Unsaid,
            },
        };
        Self { folder, ..self }
    }

    /// What a pane like the one of `source` is started with: its shell. A
    /// program that ran instead of a shell is not run again; `default` is
    /// started for it, as where the source is gone.
    pub(super) fn like(source: Option<&Self>, default: &ShellCommand) -> Self {
        match source.filter(|source| !source.program) {
            Some(source) => Self {
                profile: source.profile.clone(),
                ..Self::shell(source.shell.clone())
            },
            None => Self::shell(default.clone()),
        }
    }
}

/// What to start in a pane that is new in the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Launch {
    /// A pane that the user opens: with the shell of the pane `like`, or that
    /// of new tabs, in the folder of the pane `from`, see
    /// [`opened_launch`](super::panes::opened_launch).
    Opened {
        like: Option<PaneId>,
        from: Option<PaneId>,
    },
    Given(PaneLaunch),
}

/// A server and the name it serves.
pub(super) struct Serving {
    server: Server,
    pub(super) name: String,
}

/// Starts to serve as `serve` says; `hub` hears of the requests. `None` for
/// [`Serve::Nobody`].
pub(super) fn start_server(serve: Serve, hub: &Rc<Hub>) -> Result<Option<Serving>, String> {
    let (name, may_fall_back) = match serve {
        Serve::Nobody => return Ok(None),
        Serve::Default => (pipe::default_name()?, true),
        Serve::Named(name) => (name, false),
    };
    let start = |name: &str| {
        let fixed = FixedReplies {
            too_large: TOO_LARGE_LINE.to_owned(),
            not_text: NOT_TEXT_LINE.to_owned(),
            busy: BUSY_LINE.to_owned(),
            internal: INTERNAL_LINE.to_owned(),
        };
        let waker = hub.request_waker();
        Server::start(ServerOptions::new(name.to_owned(), fixed), move || {
            waker.post()
        })
    };
    let (server, name) =
        start_under(name, may_fall_back, std::process::id(), start).map_err(|e| e.to_string())?;
    Ok(Some(Serving { server, name }))
}

/// Serves `name` through `start`. If another has it and `may_fall_back`, the
/// name of this `process` is served instead, so that two never share one.
fn start_under<S>(
    name: String,
    may_fall_back: bool,
    process: u32,
    start: impl Fn(&str) -> Result<S, ServerError>,
) -> Result<(S, String), ServerError> {
    match start(&name) {
        Ok(server) => Ok((server, name)),
        Err(ServerError::NameTaken) if may_fall_back => {
            let own = format!("{name}.{process}");
            Ok((start(&own)?, own))
        }
        Err(error) => Err(error),
    }
}

/// Carries out and answers one request, but only once `accept` says that its
/// caller still waits: a withdrawn one must change nothing. Returns whether it
/// was carried out.
fn serve_one<A>(
    line: &str,
    accept: impl FnOnce() -> Option<A>,
    carry_out: impl FnOnce(&str) -> Reply,
    answer: impl FnOnce(A, String),
) -> bool {
    let Some(accepted) = accept() else {
        return false;
    };
    answer(accepted, carry_out(line).to_line());
    true
}

/// The window that `new-window` brings to the front: none if the request leaves
/// the focus where it is.
fn raised_by_new_window(spec: &PaneSpec, window: WindowId) -> Option<WindowId> {
    spec.focus.then_some(window)
}

/// Why a request is not carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Refused(pub(super) ErrorCode, pub(super) String);

impl From<Refused> for Failure {
    fn from(Refused(code, message): Refused) -> Self {
        Self {
            code,
            message,
            problems: Vec::new(),
        }
    }
}

impl From<ModelError> for Refused {
    fn from(error: ModelError) -> Self {
        Self(ErrorCode::from(error), error.to_string())
    }
}

/// What the choice of the pane or window of a request depends on.
struct Scene<'a> {
    workspace: &'a Workspace,
    /// The stamp of this instance.
    instance: &'a str,
    /// The window that was used last.
    front: Option<WindowId>,
    /// A name is being typed there: its keys go to no pane.
    typing: bool,
}

impl Scene<'_> {
    /// The pane the request comes from, if it is one of this instance that is
    /// still there.
    fn caller(&self, from: Option<&control::Origin>) -> Option<PaneId> {
        from.filter(|from| from.instance == self.instance)
            .and_then(|from| from.pane.parse().ok())
            .filter(|&pane| self.workspace.locate(pane).is_some())
    }

    /// The pane the keys of the user go to.
    fn keyboard(&self) -> Option<PaneId> {
        let tab = commands::active_tab(self.workspace, self.front?)?;
        (!self.typing).then_some(tab.focus)
    }

    fn split_target(
        &self,
        named: Option<PaneId>,
        from: Option<&control::Origin>,
    ) -> Result<PaneId, Refused> {
        if let Some(pane) = named {
            return match self.workspace.locate(pane) {
                Some(_) => Ok(pane),
                None => Err(Refused(
                    ErrorCode::NoSuchPane,
                    format!("there is no pane {pane}"),
                )),
            };
        }
        self.caller(from)
            .or_else(|| Some(commands::active_tab(self.workspace, self.front?)?.focus))
            .ok_or_else(|| Refused(ErrorCode::NoSuchPane, "there is no pane".to_owned()))
    }

    fn tab_window(
        &self,
        named: Option<WindowId>,
        from: Option<&control::Origin>,
    ) -> Result<WindowId, Refused> {
        if let Some(window) = named {
            return match self.workspace.window(window) {
                Some(_) => Ok(window),
                None => Err(Refused(
                    ErrorCode::NoSuchWindow,
                    format!("there is no window {window}"),
                )),
            };
        }
        let callers = self.caller(from).and_then(|pane| {
            let (window, _) = self.workspace.locate(pane)?;
            Some(window)
        });
        callers
            .or(self.front)
            .ok_or_else(|| Refused(ErrorCode::NoSuchWindow, "there is no window".to_owned()))
    }

    /// Whether a split of `target` gives the new pane the focus: only if the
    /// user's keys go to `target`, and `wanted`.
    fn split_takes_focus(&self, target: PaneId, wanted: bool) -> bool {
        wanted && self.keyboard() == Some(target)
    }

    /// Whether a new tab of `window` becomes the shown one: the same rule for
    /// the pane the request comes from, and yes for a caller that is unknown.
    fn tab_takes_focus(
        &self,
        window: WindowId,
        from: Option<&control::Origin>,
        wanted: bool,
    ) -> bool {
        let typed_there = self.typing && self.front == Some(window);
        wanted
            && !typed_there
            && self
                .caller(from)
                .is_none_or(|pane| self.keyboard() == Some(pane))
    }
}

/// What the pane of `spec` is started with. `own` says the shell of a pane
/// that asks for none, `typed_in` the directory the command was typed in.
pub(super) fn pane_launch(
    spec: &PaneSpec,
    own: &PaneLaunch,
    resolve: impl Fn(&ShellRef) -> Result<ShellCommand, ResolveError>,
    typed_in: Option<&str>,
) -> Result<PaneLaunch, Refused> {
    let shell = match &spec.shell {
        None => own.shell.clone(),
        Some(shell) => {
            resolve(shell).map_err(|e| Refused(ErrorCode::UnknownShell, e.to_string()))?
        }
    };
    let folder = match &spec.cwd {
        // What the shell cannot be told is refused before anything is opened.
        Some(cwd) => {
            let refused = |why: String| Refused(ErrorCode::BadRequest, why);
            let invalid = |why: &str| refused(format!("the directory {cwd}: {why}"));
            layout::check_cwd(cwd, &shell).map_err(|why| invalid(&why))?;
            let asked = asked_for(cwd).ok_or_else(|| invalid("not a full path"))?;
            can_start(&shell, &asked).map_err(|why| refused(why.message(cwd)))?;
            Folder::Asked(cwd.clone())
        }
        None => typed_in
            .filter(|cwd| layout::check_cwd(cwd, &shell).is_ok())
            .map_or(Folder::Unsaid, |cwd| Folder::TypedIn(cwd.to_owned())),
    };
    Ok(PaneLaunch {
        shell,
        profile: match &spec.shell {
            None => own.profile.clone(),
            Some(ShellRef::Profile(name)) => Some(name.clone()),
            Some(ShellRef::Command(_)) => None,
        },
        program: matches!(spec.shell, Some(ShellRef::Command(_))),
        folder,
        run: spec.run.clone(),
    })
}

/// `name` if something of it can be seen.
fn visible(name: Option<&String>) -> Option<String> {
    name.filter(|name| !is_no_name(name)).cloned()
}

/// A tab of the one pane of `spec`, as the model opens it.
fn tab_of_one(
    spec: &PaneSpec,
    name: Option<String>,
    color: Option<t3k_core::model::Tint>,
) -> TabSpec {
    let pane = PaneSpec {
        name: visible(spec.name.as_ref()),
        ..spec.clone()
    };
    TabSpec {
        name,
        color,
        root: Node::Pane(Box::new(pane)),
    }
}

/// Splits `target` in the model and gives the new pane what `spec` says of it.
/// Without `focus` what the user sees stays, a zoom included.
fn split_pane(
    workspace: &mut Workspace,
    target: PaneId,
    (side, size): (Side, u8),
    spec: &PaneSpec,
    focus: bool,
) -> Result<(Effects, PaneId), Refused> {
    let zoomed = workspace
        .locate(target)
        .and_then(|(_, tab)| workspace.tab(tab))
        .and_then(|tab| tab.zoomed);
    let new = workspace.new_pane_id()?;
    let effects = workspace.split_with(target, side, new, size, focus)?;
    if let Some(zoomed) = zoomed
        && !focus
    {
        workspace.toggle_zoom(zoomed)?;
    }
    workspace.set_pane_name(new, visible(spec.name.as_ref()))?;
    workspace.set_pane_color(new, spec.color)?;
    // A slot that is taken stays where it is, as when a layout is opened.
    if let Some(slot) = spec.jump
        && workspace.by_jump(slot).is_none()
    {
        workspace.set_jump(new, Some(slot))?;
    }
    Ok((effects, new))
}

/// Shows what `target` names in the model. Returns the window to raise and the
/// pane that has the focus there.
fn focus_on(
    workspace: &mut Workspace,
    target: FocusTarget,
) -> Result<(Effects, WindowId, TabId, PaneId), Refused> {
    let missing = |code, what: String| Refused(code, format!("there is no {what}"));
    let (effects, window) = match target {
        FocusTarget::Pane(pane) => {
            let (window, _) = workspace
                .locate(pane)
                .ok_or_else(|| missing(ErrorCode::NoSuchPane, format!("pane {pane}")))?;
            (workspace.focus(pane)?, window)
        }
        FocusTarget::Jump(slot) => {
            let pane = workspace.by_jump(slot).ok_or_else(|| {
                missing(ErrorCode::NoSuchPane, format!("pane in jump slot {slot}"))
            })?;
            let (window, _) = workspace.locate(pane).ok_or(ModelError::NoSuchPane)?;
            (workspace.focus(pane)?, window)
        }
        FocusTarget::Tab(tab) => {
            let window = workspace
                .windows()
                .iter()
                .find(|window| window.tabs.iter().any(|own| own.id == tab))
                .map(|window| window.id)
                .ok_or_else(|| missing(ErrorCode::NoSuchTab, format!("tab {tab}")))?;
            (workspace.activate(tab)?, window)
        }
        FocusTarget::Window(window) => {
            if workspace.window(window).is_none() {
                return Err(missing(ErrorCode::NoSuchWindow, format!("window {window}")));
            }
            (Effects::default(), window)
        }
    };
    let tab = commands::active_tab(workspace, window).ok_or(ModelError::NoSuchTab)?;
    Ok((effects, window, tab.id, tab.focus))
}

impl App {
    fn scene(&self) -> Scene<'_> {
        let open = self.win.iter().filter(|window| !window.closed);
        let front = front(open.map(|window| window.id), self.front)
            .filter(|&window| self.workspace.window(window).is_some());
        let mut windows = self.win.iter();
        let typing = windows.any(|window| Some(window.id) == front && window.naming.is_some());
        Scene {
            workspace: &self.workspace,
            instance: self.host.instance(),
            front,
            typing,
        }
    }

    /// Carries out the requests that wait and answers them.
    pub(super) fn take_requests(&mut self) {
        while let Some((line, responder)) = self
            .serving
            .as_ref()
            .and_then(|serving| serving.server.take())
        {
            let served = serve_one(
                &line,
                || responder.accept(),
                |line| self.answer(line),
                |accepted, reply| {
                    if let Err(error) = accepted.reply(reply) {
                        log::record(&format!("a request was not answered: {error}"));
                    }
                },
            );
            self.counters.requests += u64::from(served);
        }
        let failure = self
            .serving
            .as_ref()
            .and_then(|serving| serving.server.take_failure());
        if let Some(failure) = failure {
            let text = format!("control commands stopped working: {failure}");
            self.in_front(|app| app.show_error(app.win.focus, text));
        }
    }

    /// Answers what waits with `closing` and gives the name up.
    pub(super) fn stop_serving(&mut self) {
        let Some(mut serving) = self.serving.take() else {
            return;
        };
        while let Some((line, responder)) = serving.server.take() {
            serve_one(
                &line,
                || responder.accept(),
                |line| {
                    let id = match Request::parse(line, self.prefs.settings()) {
                        Ok(request) => request.id,
                        Err(reply) => reply.id,
                    };
                    Reply::failure(id, ErrorCode::Closing, "the program is closing")
                },
                |accepted, reply| {
                    if let Err(error) = accepted.reply(reply) {
                        log::record(&format!("a request was not answered: {error}"));
                    }
                },
            );
        }
        serving.server.stop();
    }

    fn answer(&mut self, line: &str) -> Reply {
        let request = match Request::parse(line, self.prefs.settings()) {
            Ok(request) => request,
            Err(reply) => return reply,
        };
        let id = request.id.clone();
        let outcome = match request.action {
            // Their refusals say where in the layout they are.
            Action::Open {
                layout: Some(layout),
                ..
            } => self.open_layout(&layout),
            Action::SaveLayout { window } => self.save_layout(window),
            _ => self.carry_out(request).map_err(Failure::from),
        };
        Reply { id, outcome }
    }

    fn carry_out(&mut self, request: Request) -> Result<Answer, Refused> {
        let Request {
            from, cwd, action, ..
        } = request;
        let (from, cwd) = (from.as_ref(), cwd.as_deref());
        match action {
            Action::Split {
                target,
                side,
                size,
                pane,
            } => self.split_for_client(target, (side, size), &pane, from, cwd),
            Action::NewTab {
                window,
                tab_name,
                tab_color,
                pane,
            } => {
                let scene = self.scene();
                let window = scene.tab_window(window, from)?;
                let activate = scene.tab_takes_focus(window, from, pane.focus);
                let own = PaneLaunch::shell(self.shell.clone());
                let launch = self.launch_for(&pane, &own, cwd)?;
                let spec = tab_of_one(&pane, visible(tab_name.as_ref()), tab_color);
                let opened = self.workspace.open_tab_with(window, &spec, activate)?;
                let first = opened.windows.first().and_then(|window| {
                    let tab = window.tabs.first()?;
                    Some((tab.tab, tab.panes.first()?.0))
                });
                let (tab, new) = first.ok_or(ModelError::NoSuchPane)?;
                for warning in &opened.warnings {
                    log::record(&warning.to_string());
                }
                let effects = opened.effects;
                self.start_for_client(effects, Some((new, launch)), None)?;
                Ok(Answer::Pane {
                    window,
                    tab,
                    pane: new,
                })
            }
            Action::NewWindow { pane } => {
                let own = PaneLaunch::shell(self.shell.clone());
                let launch = self.launch_for(&pane, &own, cwd)?;
                let spec = WindowSpec {
                    size: None,
                    maximized: false,
                    active_tab: 0,
                    tabs: vec![tab_of_one(&pane, None, None)],
                };
                // Made first, so that a failure leaves the model as it is.
                let named = visible(pane.name.as_ref()).is_some();
                let made = self
                    .make_window(1, (1, 1), named)
                    .map_err(|why| Refused(ErrorCode::Internal, why))?;
                let opened = self.workspace.open_window_with(&spec)?;
                let first = opened.windows.first().and_then(|window| {
                    let tab = window.tabs.first()?;
                    Some((window.window, tab.tab, tab.panes.first()?.0))
                });
                let (window, tab, new) = first.ok_or(ModelError::NoSuchPane)?;
                for warning in &opened.warnings {
                    log::record(&warning.to_string());
                }
                let effects = opened.effects;
                self.add_window(made, pane.focus);
                let raise = raised_by_new_window(&pane, window);
                self.start_for_client(effects, Some((new, launch)), raise)?;
                Ok(Answer::Pane {
                    window,
                    tab,
                    pane: new,
                })
            }
            // A name being typed is settled as by a click elsewhere: it ends
            // if what is shown now no longer holds it.
            Action::Focus(target) => {
                let (effects, window, tab, pane) = focus_on(&mut self.workspace, target)?;
                self.start_for_client(effects, None, Some(window))?;
                Ok(Answer::Pane { window, tab, pane })
            }
            // Answered in `answer`; a request that was read has its layout.
            Action::Open { .. } | Action::SaveLayout { .. } => Err(Refused(
                ErrorCode::Internal,
                "the layout of the request was not read".to_owned(),
            )),
        }
    }

    fn split_for_client(
        &mut self,
        target: Option<PaneId>,
        (side, size): (Side, u8),
        spec: &PaneSpec,
        from: Option<&control::Origin>,
        cwd: Option<&str>,
    ) -> Result<Answer, Refused> {
        let scene = self.scene();
        let target = scene.split_target(target, from)?;
        let focus = scene.split_takes_focus(target, spec.focus);
        let source = self.slot(target).map(|slot| slot.launch.clone());
        let like = PaneLaunch::like(source.as_ref(), &self.shell);
        let launch = self.launch_for(spec, &like, cwd)?;
        let (window, tab) = self
            .workspace
            .locate(target)
            .ok_or(ModelError::NoSuchPane)?;
        let geometry = self
            .in_window(window, |app| app.geometry())
            .ok_or(ModelError::NoSuchWindow)?;
        let named = visible(spec.name.as_ref()).is_some();
        if !commands::split_fits(&self.workspace, target, (side, size), named, &geometry) {
            return Err(Refused(
                ErrorCode::NoRoom,
                "the pane is too small to split like that".to_owned(),
            ));
        }
        let (effects, new) = split_pane(&mut self.workspace, target, (side, size), spec, focus)?;
        self.start_for_client(effects, Some((new, launch)), None)?;
        Ok(Answer::Pane {
            window,
            tab,
            pane: new,
        })
    }

    fn launch_for(
        &self,
        spec: &PaneSpec,
        own: &PaneLaunch,
        cwd: Option<&str>,
    ) -> Result<PaneLaunch, Refused> {
        pane_launch(spec, own, |shell| self.prefs.resolve_shell(shell), cwd)
    }

    fn start_for_client(
        &mut self,
        effects: Effects,
        new: Option<(PaneId, PaneLaunch)>,
        raise: Option<WindowId>,
    ) -> Result<(), Refused> {
        let new = new
            .into_iter()
            .map(|(pane, launch)| (pane, Launch::Given(launch)))
            .collect();
        self.apply_launches(effects, new, raise, Source::Client)
            .map_err(|why| Refused(ErrorCode::Internal, why))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use t3k_core::settings::Settings;
    use t3k_core::start;

    use super::*;
    use crate::frame::geometry::{CellMetrics, FontUnits, em_pixels};

    const INSTANCE: &str = "1-2";

    fn pane(number: u32) -> PaneId {
        PaneId::new(number).expect("not zero")
    }

    fn from(pane: PaneId, instance: &str) -> control::Origin {
        control::Origin {
            pane: pane.to_string(),
            instance: instance.to_owned(),
        }
    }

    /// Two windows of one tab with two panes; the first pane of each has the
    /// focus of its tab.
    fn two_windows() -> (Workspace, [WindowId; 2], [PaneId; 4]) {
        let mut workspace = Workspace::new();
        let (first, a) = commands::open(&mut workspace, 1, (2, 1)).expect("a window");
        let (second, b) = commands::open(&mut workspace, 1, (2, 1)).expect("a window");
        (workspace, [first, second], [a[0], a[1], b[0], b[1]])
    }

    fn scene(workspace: &Workspace, front: WindowId) -> Scene<'_> {
        Scene {
            workspace,
            instance: INSTANCE,
            front: Some(front),
            typing: false,
        }
    }

    fn spec() -> PaneSpec {
        PaneSpec {
            name: None,
            color: None,
            jump: None,
            focus: true,
            shell: None,
            cwd: None,
            run: None,
        }
    }

    fn shell(program: &str) -> ShellCommand {
        ShellCommand::new(program, Vec::<String>::new())
    }

    fn plain(program: &str) -> PaneLaunch {
        PaneLaunch::shell(shell(program))
    }

    fn built_in(shell: &ShellRef) -> Result<ShellCommand, ResolveError> {
        Settings::default().resolve(shell, |program| {
            Some(PathBuf::from(r"C:\Windows\System32").join(program))
        })
    }

    #[test]
    fn a_split_is_of_the_named_pane_the_callers_or_the_focused_one() {
        let (workspace, [_, second], [a, b, c, _]) = two_windows();
        let scene = scene(&workspace, second);
        let target = |named, from: Option<control::Origin>| {
            scene
                .split_target(named, from.as_ref())
                .map_err(|refused| refused.0)
        };
        assert_eq!(target(Some(b), Some(from(a, INSTANCE))), Ok(b));
        assert_eq!(target(None, Some(from(b, INSTANCE))), Ok(b));
        // Another instance, a pane that is gone and no caller at all.
        assert_eq!(target(None, Some(from(b, "3-4"))), Ok(c));
        assert_eq!(target(None, Some(from(pane(99), INSTANCE))), Ok(c));
        assert_eq!(target(None, None), Ok(c));
        assert_eq!(target(Some(pane(99)), None), Err(ErrorCode::NoSuchPane));
    }

    #[test]
    fn a_tab_opens_in_the_named_window_the_callers_or_the_used_one() {
        let (workspace, [first, second], [a, ..]) = two_windows();
        let scene = scene(&workspace, second);
        let caller = from(a, INSTANCE);
        assert_eq!(scene.tab_window(Some(second), Some(&caller)), Ok(second));
        assert_eq!(scene.tab_window(None, Some(&caller)), Ok(first));
        assert_eq!(scene.tab_window(None, None), Ok(second));
        let unknown = WindowId::new(99).expect("not zero");
        let refused = scene.tab_window(Some(unknown), None).map_err(|r| r.0);
        assert_eq!(refused, Err(ErrorCode::NoSuchWindow));
    }

    #[test]
    fn the_focus_moves_only_from_the_pane_that_has_it_and_only_if_wanted() {
        let (workspace, [first, second], [a, b, c, _]) = two_windows();
        let mut scene = scene(&workspace, first);
        assert!(scene.split_takes_focus(a, true));
        assert!(!scene.split_takes_focus(a, false));
        assert!(!scene.split_takes_focus(b, true));
        assert!(!scene.split_takes_focus(b, false));
        // Focused in its tab, but in a window the user is not at.
        assert!(!scene.split_takes_focus(c, true));

        let has = from(a, INSTANCE);
        let has_not = from(b, INSTANCE);
        assert!(scene.tab_takes_focus(first, Some(&has), true));
        assert!(!scene.tab_takes_focus(first, Some(&has), false));
        assert!(!scene.tab_takes_focus(first, Some(&has_not), true));
        assert!(scene.tab_takes_focus(first, None, true));
        assert!(!scene.tab_takes_focus(first, None, false));

        scene.typing = true;
        assert!(!scene.split_takes_focus(a, true));
        assert!(!scene.tab_takes_focus(first, None, true));
        assert!(scene.tab_takes_focus(second, None, true));
    }

    #[test]
    fn a_request_does_not_move_the_window_used_last() {
        let [one, two] = [1, 2].map(|n| WindowId::new(n).expect("not zero"));
        assert_eq!(Source::Client.front_after(one, two), one);
        assert_eq!(Source::User.front_after(one, two), two);
    }

    #[test]
    fn a_split_without_focus_keeps_the_focus_and_the_zoom() {
        let (mut workspace, _, [a, b, ..]) = two_windows();
        workspace.toggle_zoom(a).expect("zoom");
        let mut spec = spec();
        spec.name = Some("tests".to_owned());
        spec.jump = Some(3);
        let (_, new) = split_pane(&mut workspace, b, (Side::Down, 30), &spec, false).expect("room");
        let (_, tab) = workspace.locate(new).expect("the new pane");
        let tab = workspace.tab(tab).expect("its tab");
        assert_eq!((tab.focus, tab.zoomed), (a, Some(a)));
        let entry = workspace.pane(new).expect("the new pane");
        assert_eq!(entry.name.as_deref(), Some("tests"));
        assert_eq!(entry.jump, Some(3));

        let (_, next) =
            split_pane(&mut workspace, a, (Side::Right, 50), &spec, true).expect("room");
        let (_, tab) = workspace.locate(next).expect("the new pane");
        assert_eq!(workspace.tab(tab).map(|tab| tab.focus), Some(next));
        // The slot stays where it was.
        assert_eq!(workspace.by_jump(3), Some(new));
    }

    #[test]
    fn a_name_of_which_nothing_can_be_seen_is_none() {
        let name = |text: &str| visible(Some(&text.to_owned()));
        assert_eq!(name("tests").as_deref(), Some("tests"));
        assert_eq!(name("\u{200D}"), None);
        assert_eq!(name("\u{301}"), None);
    }

    #[test]
    fn a_shell_that_is_not_known_is_refused() {
        let mut spec = spec();
        spec.shell = Some(ShellRef::Profile("project-a".to_owned()));
        let refused = pane_launch(&spec, &plain("a.exe"), built_in, None).map_err(|r| r.0);
        assert_eq!(refused, Err(ErrorCode::UnknownShell));
        spec.shell = Some(ShellRef::Profile("cmd".to_owned()));
        let launch = pane_launch(&spec, &plain("a.exe"), built_in, None).expect("cmd");
        assert_eq!(launch.profile.as_deref(), Some("cmd"));
        assert!(!launch.program);
    }

    #[test]
    fn a_directory_the_shell_cannot_start_in_is_refused_only_when_asked_for() {
        let share = r"\\wsl.localhost\Ubuntu\home";
        let cmd = shell(r"C:\Windows\System32\cmd.exe");
        let powershell = shell(r"C:\x\powershell.exe");
        let cwd = |spec: &PaneSpec, own, typed_in| {
            pane_launch(
                spec,
                &PaneLaunch::shell(ShellCommand::clone(own)),
                built_in,
                typed_in,
            )
            .map(|launch| launch.folder)
            .map_err(|refused| refused.0)
        };
        let typed = |folder: &str| Ok(Folder::TypedIn(folder.to_owned()));
        let asked = |folder: &str| Ok(Folder::Asked(folder.to_owned()));
        let mut spec = spec();
        // The form of the folder is one the shell has no use for.
        assert_eq!(cwd(&spec, &cmd, Some(share)), Ok(Folder::Unsaid));
        assert_eq!(cwd(&spec, &powershell, Some(share)), typed(share));
        spec.cwd = Some(share.to_owned());
        assert_eq!(cwd(&spec, &cmd, None), Err(ErrorCode::BadRequest));
        spec.cwd = Some(r"C:\work".to_owned());
        assert_eq!(cwd(&spec, &cmd, Some(share)), asked(r"C:\work"));

        // A shell of another distribution cannot start in the folder: asked
        // for, that is refused before anything is opened.
        let wsl =
            |args: &[&str]| ShellCommand::new(r"C:\Windows\System32\wsl.exe", args.iter().copied());
        let (other, bare) = (wsl(&["-d", "Debian"]), wsl(&[]));
        spec.cwd = Some(share.to_owned());
        assert_eq!(cwd(&spec, &other, None), Err(ErrorCode::BadRequest));
        spec.cwd = None;
        let start = |spec: &PaneSpec, own: &ShellCommand, typed_in| {
            let own = PaneLaunch::shell(own.clone());
            start_of(&pane_launch(spec, &own, built_in, typed_in).expect("a launch"))
        };
        assert_eq!(start(&spec, &other, Some(share)), StartDirectory::Inherit);
        assert!(matches!(
            start(&spec, &bare, Some(share)),
            StartDirectory::Preferred(Directory::Wsl { .. })
        ));
        // A shell that names its own directory starts there, unless another
        // one is asked for.
        let home = wsl(&["--cd", "~"]);
        assert_eq!(
            start(&spec, &home, Some(r"C:\work")),
            StartDirectory::Inherit
        );
        spec.cwd = Some(r"C:\work".to_owned());
        assert_eq!(cwd(&spec, &home, None), asked(r"C:\work"));
    }

    #[test]
    fn a_pane_opened_from_another_starts_where_that_one_is() {
        let windows = |path: &str| Directory::Windows(path.into());
        let at = |shell: &str, folder: Folder| PaneLaunch {
            folder,
            ..plain(shell)
        };
        let wsl = r"C:\Windows\System32\wsl.exe";
        let cmd = r"C:\Windows\System32\cmd.exe";
        let carried = |source: &PaneLaunch, current: Option<&Directory>, new: &str| {
            plain(new).opened_from(source, current).folder
        };
        let of = |path: &str| Folder::OfPane(windows(path));
        let asked = at("a.exe", Folder::Asked(r"C:\asked".to_owned()));

        // Where the pane is now comes first.
        let now = windows(r"C:\now");
        assert_eq!(carried(&asked, Some(&now), "a.exe"), of(r"C:\now"));
        // Without that, where it was told to start, by whatever word.
        assert_eq!(carried(&asked, None, "b.exe"), of(r"C:\asked"));
        let typed = at("a.exe", Folder::TypedIn(r"C:\typed".to_owned()));
        assert_eq!(carried(&typed, None, "a.exe"), of(r"C:\typed"));
        let again = at("a.exe", of(r"C:\first"));
        assert_eq!(carried(&again, None, "a.exe"), of(r"C:\first"));
        // It was not told the folder its command was typed in.
        let own = PaneLaunch {
            shell: ShellCommand::new(wsl, ["--cd", "~"]),
            ..typed.clone()
        };
        assert_eq!(carried(&own, None, "a.exe"), Folder::Unsaid);
        assert_eq!(carried(&plain("a.exe"), None, "a.exe"), Folder::Unsaid);

        // Written as inside WSL: for the same command only, and on from there.
        let home = at(wsl, Folder::Asked("~".to_owned()));
        let in_wsl = Folder::OfPaneInWsl("~".to_owned());
        assert_eq!(carried(&home, None, wsl), in_wsl);
        assert_eq!(carried(&at(wsl, in_wsl.clone()), None, wsl), in_wsl);
        assert_eq!(carried(&home, None, cmd), Folder::Unsaid);
        let other = PaneLaunch::shell(ShellCommand::new(wsl, ["-d", "Debian"]));
        assert_eq!(other.opened_from(&home, None).folder, Folder::Unsaid);

        // Nothing else of the launch changes.
        let launch = PaneLaunch {
            profile: Some("cmd".to_owned()),
            ..plain(cmd)
        };
        assert_eq!(
            launch.clone().opened_from(&asked, Some(&now)),
            PaneLaunch {
                folder: of(r"C:\now"),
                ..launch
            }
        );
    }

    #[test]
    fn showing_what_is_named_selects_its_tab_and_pane() {
        let (mut workspace, [first, second], [a, b, c, _]) = two_windows();
        let shown = |workspace: &mut Workspace, target| {
            focus_on(workspace, target)
                .map(|(_, window, _, pane)| (window, pane))
                .map_err(|refused| refused.0)
        };
        let ws = &mut workspace;
        assert_eq!(shown(ws, FocusTarget::Pane(b)), Ok((first, b)));
        assert_eq!(shown(ws, FocusTarget::Window(second)), Ok((second, c)));
        ws.set_jump(a, Some(2)).expect("a slot");
        assert_eq!(shown(ws, FocusTarget::Jump(2)), Ok((first, a)));
        assert_eq!(shown(ws, FocusTarget::Jump(5)), Err(ErrorCode::NoSuchPane));
        assert_eq!(
            shown(ws, FocusTarget::Pane(pane(99))),
            Err(ErrorCode::NoSuchPane)
        );
    }

    #[test]
    fn a_share_that_leaves_a_pane_too_small_has_no_room() {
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
        let (workspace, _, [a, ..]) = two_windows();
        let geometry = commands::Geometry::new((1085, 548), cell);
        let fits =
            |size| commands::split_fits(&workspace, a, (Side::Right, size), false, &geometry);
        // Half of the window is 60 columns: 1 percent of it is below ten.
        assert!(fits(50));
        assert!(fits(30));
        assert!(!fits(1));
        assert!(!fits(99));
    }

    #[test]
    fn a_pane_like_another_takes_its_shell_but_not_its_program() {
        let default = shell("default.exe");
        let source = PaneLaunch {
            profile: Some("cmd".to_owned()),
            folder: Folder::Asked(r"C:\work".to_owned()),
            run: Some("echo".to_owned()),
            ..plain("own.exe")
        };
        let like = PaneLaunch::like(Some(&source), &default);
        assert_eq!(
            like,
            PaneLaunch {
                profile: Some("cmd".to_owned()),
                ..plain("own.exe")
            }
        );
        // A split that asks for no shell keeps the profile.
        let split = pane_launch(&spec(), &like, built_in, None).expect("a launch");
        assert_eq!(split.profile.as_deref(), Some("cmd"));

        let program = PaneLaunch {
            program: true,
            ..source
        };
        assert_eq!(
            PaneLaunch::like(Some(&program), &default),
            plain("default.exe")
        );
        assert_eq!(PaneLaunch::like(None, &default), plain("default.exe"));
    }

    #[test]
    fn a_followed_folder_of_a_distribution_does_not_change_the_distribution() {
        let wsl =
            |args: &[&str]| ShellCommand::new(r"C:\Windows\System32\wsl.exe", args.iter().copied());
        let powershell = shell(r"C:\x\powershell.exe");
        let inside = |distro: &str| Directory::Wsl {
            distro: distro.to_owned(),
            path: "/home/user".to_owned(),
        };
        // A new shell `new` opened from a pane of `source` that is in a folder
        // of `distro`, or was started in it.
        let followed = |new: &ShellCommand, source: &ShellCommand, distro: &str| {
            let share = format!(r"\\wsl.localhost\{distro}\home\user");
            let launch = PaneLaunch::shell(new.clone());
            let now = launch
                .clone()
                .opened_from(&PaneLaunch::shell(source.clone()), Some(&inside(distro)));
            let started = PaneLaunch {
                folder: Folder::Asked(share),
                ..PaneLaunch::shell(source.clone())
            };
            let then = launch.opened_from(&started, None);
            assert_eq!(now.folder, then.folder, "{new:?} {source:?} {distro}");
            start_of(&now)
        };
        let there = |distro| StartDirectory::Preferred(inside(distro));
        let bare = wsl(&[]);
        let debian = wsl(&["-d", "Debian"]);
        let ubuntu = wsl(&["-d", "Ubuntu"]);

        // A bare default would become the distribution of the source.
        assert_eq!(followed(&bare, &debian, "Debian"), StartDirectory::Inherit);
        // The same command: it is told the distribution, as by a split.
        assert_eq!(followed(&bare, &bare, "Ubuntu"), there("Ubuntu"));
        assert_eq!(followed(&debian, &debian, "Debian"), there("Debian"));
        // The command names the distribution of the folder itself, or another.
        assert_eq!(followed(&ubuntu, &bare, "Ubuntu"), there("Ubuntu"));
        assert_eq!(
            followed(&ubuntu, &debian, "Debian"),
            StartDirectory::Inherit
        );
        // Another command of a `wsl.exe` that names none.
        let home = wsl(&["--cd", "~"]);
        assert_eq!(followed(&bare, &home, "Ubuntu"), StartDirectory::Inherit);

        // Any other shell starts in the folder through the network path.
        let start = followed(&powershell, &debian, "Debian");
        assert_eq!(start, there("Debian"));
        let placed = start::place(&powershell, &inside("Debian")).expect("placed");
        assert_eq!(
            placed.process_directory,
            Some(PathBuf::from(r"\\wsl.localhost\Debian\home\user"))
        );

        // A folder on a drive names no distribution.
        let drive = Directory::Windows(r"C:\work".into());
        let opened =
            PaneLaunch::shell(bare.clone()).opened_from(&PaneLaunch::shell(debian), Some(&drive));
        assert_eq!(opened.folder, Folder::OfPane(drive));
    }

    #[test]
    fn a_folder_written_as_inside_wsl_is_for_wsl_only() {
        let wsl = plain(r"C:\Windows\System32\wsl.exe");
        for folder in ["~", "/home/user/project-a"] {
            let mut spec = spec();
            spec.cwd = Some(folder.to_owned());
            let launch = pane_launch(&spec, &wsl, built_in, None).expect("a launch");
            assert_eq!(start_of(&launch), StartDirectory::Linux(folder.to_owned()));
            for (program, message) in [
                (r"C:\Windows\System32\cmd.exe", "WSL shell"),
                (r"C:\x\powershell.exe", "WSL shell"),
                // Read as `wsl` by the rules of a layout, but not the program.
                (r"C:\x\wsl.com", "is not wsl.exe"),
            ] {
                let Refused(code, why) = pane_launch(&spec, &plain(program), built_in, None)
                    .expect_err("cannot be applied");
                assert_eq!(code, ErrorCode::BadRequest, "{program}");
                assert!(why.contains(message), "{program}: {why}");
            }
            // As the folder of the caller it is not one.
            spec.cwd = None;
            let launch = pane_launch(&spec, &wsl, built_in, Some(folder)).expect("a launch");
            assert_eq!(start_of(&launch), StartDirectory::Inherit);
        }
        let mut spec = spec();
        spec.cwd = Some("~/project-a".to_owned());
        let Refused(code, why) = pane_launch(&spec, &wsl, built_in, None).expect_err("refused");
        assert_eq!(code, ErrorCode::BadRequest);
        assert!(why.contains("\"~\" alone"), "{why}");
    }

    #[test]
    fn a_withdrawn_request_changes_nothing() {
        let (mut workspace, [first, _], _) = two_windows();
        let tabs = |workspace: &Workspace| workspace.window(first).map(|w| w.tabs.len());
        let mut answered = Vec::new();
        for waits in [false, true] {
            let served = serve_one(
                "",
                || waits.then_some(()),
                |_| {
                    let new = workspace.new_pane_id().expect("an identifier");
                    workspace.open_tab(first, new, false).expect("a tab");
                    Reply::failure("c1", ErrorCode::Internal, "done")
                },
                |(), reply| answered.push(reply),
            );
            assert_eq!(served, waits);
            assert_eq!(tabs(&workspace), Some(1 + usize::from(waits)));
            assert_eq!(answered.len(), usize::from(waits));
        }
    }

    #[test]
    fn a_name_that_is_taken_gets_the_process_added_only_for_the_default() {
        let taken = |used: &'static [&str]| {
            move |name: &str| {
                if used.contains(&name) {
                    Err(ServerError::NameTaken)
                } else {
                    Ok(())
                }
            }
        };
        let name = |result: Result<((), String), ServerError>| result.map(|(_, name)| name);
        let start = |fall_back, used| name(start_under("t".to_owned(), fall_back, 7, taken(used)));
        assert_eq!(start(true, &[]), Ok("t".to_owned()));
        assert_eq!(start(true, &["t"]), Ok("t.7".to_owned()));
        assert_eq!(start(false, &["t"]), Err(ServerError::NameTaken));
        assert_eq!(start(true, &["t", "t.7"]), Err(ServerError::NameTaken));
        let broken = |_: &str| Err::<(), _>(ServerError::Other("x".to_owned()));
        assert_eq!(
            name(start_under("t".to_owned(), true, 7, broken)),
            Err(ServerError::Other("x".to_owned()))
        );
    }

    #[test]
    fn a_new_window_without_focus_is_not_raised() {
        let window = WindowId::new(2).expect("not zero");
        let mut spec = spec();
        assert_eq!(raised_by_new_window(&spec, window), Some(window));
        spec.focus = false;
        assert_eq!(raised_by_new_window(&spec, window), None);
    }
}
