//! Asking before something that still runs or copies files is closed: what a
//! request to close needs, what an event does to a waiting question, and whether the question
//! still stands. Only the model and plain values; [`super::asking`] acts on the
//! answers.

use t3k_core::command::Command;
use t3k_core::input::KeyEvent;
use t3k_core::model::{PaneId, TabId, WindowId, Workspace};
use t3k_core::settings::ConfirmClose;
use unicode_width::UnicodeWidthChar;

use super::commands;
use super::dispatch;
use super::event::{InputEvent, MouseKind};
use super::keyboard::{Keyboard, Typed, vk};
use super::keymap::{self, Route};
use super::title::is_direction_control;

/// Longest name of a tab in a question, in characters: the keys that answer
/// stand after it and must stay readable.
const MAX_NAME: usize = 24;
const ANSWERS: &str = "Enter = close, Esc = keep";
/// The wording for panes too narrow for [`ANSWERS`].
const KEYS: &str = "Close? Enter/Esc";
/// The answers, short, behind a wording that says what closing does.
const ENTER_ESC: &str = "Enter/Esc";
/// The last resort: as wide as the narrowest pane a split makes, 10 cells.
const BARE_KEYS: &str = "Enter/Esc?";

/// What is to be closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Pane(PaneId),
    Tab(TabId),
    Window,
    /// Every window there is.
    Program,
}

impl Target {
    /// What `command`, run for `pane`, would close; `None` if it closes nothing.
    pub fn of(workspace: &Workspace, pane: PaneId, command: Command) -> Option<Self> {
        let (_, tab) = workspace.locate(pane)?;
        match command {
            Command::PaneClose => Some(Self::Pane(pane)),
            Command::TabClose => Some(Self::Tab(tab)),
            Command::WindowClose => Some(Self::Window),
            Command::AppExit => Some(Self::Program),
            _ => None,
        }
    }

    /// The command that closes this, and the pane it is run for: a tab is
    /// closed through its own focused pane, whichever tab is shown, and `window`,
    /// or the program, through the one that has its focus. `None` for what is
    /// gone.
    pub fn closed_by(self, workspace: &Workspace, window: WindowId) -> Option<(PaneId, Command)> {
        match self {
            Self::Pane(pane) => Some((pane, Command::PaneClose)),
            Self::Tab(tab) => Some((workspace.tab(tab)?.focus, Command::TabClose)),
            Self::Window => Some((
                commands::target(workspace, window, None)?,
                Command::WindowClose,
            )),
            Self::Program => Some((commands::target(workspace, window, None)?, Command::AppExit)),
        }
    }
}

/// What a question was asked about, as it was then. A question stands as long
/// as this stays the same. Titles are left out: programs change them all the
/// time, and they decide nothing about what is closed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Scene {
    tabs: Vec<TabId>,
    /// The shown tab and its focused pane, where the question is.
    shown: (TabId, PaneId),
    /// The panes of the tab of what is closed, of the whole window, or of all
    /// windows.
    panes: Vec<PaneId>,
    /// Those of what is closed whose program runs.
    running: Vec<PaneId>,
    /// Those of what is closed that files are copied for, with the name of the
    /// folder.
    copying: Vec<(PaneId, String)>,
    /// The panes through which files are being sent.
    sending: Vec<PaneId>,
}

/// What of a pane would be ended by closing it.
pub struct Busy<'a> {
    /// Whether its program runs.
    pub running: &'a dyn Fn(PaneId) -> bool,
    /// The name of the folder files are being copied into for it, also while
    /// the copy waits to be told whether it may overwrite.
    pub copying: &'a dyn Fn(PaneId) -> Option<String>,
    /// Whether files are being sent through the pane.
    pub sending: &'a dyn Fn(PaneId) -> bool,
}

impl Scene {
    /// `None` if the target is gone.
    fn of(
        workspace: &Workspace,
        window: WindowId,
        target: Target,
        busy: &Busy<'_>,
    ) -> Option<Self> {
        let window = workspace.window(window)?;
        let active = window.tabs.iter().find(|tab| tab.id == window.active)?;
        let panes: Vec<PaneId> = match target {
            Target::Pane(pane) => {
                let (_, tab) = workspace.locate(pane)?;
                workspace.tab(tab)?.tree.panes().collect()
            }
            Target::Tab(tab) => workspace.tab(tab)?.tree.panes().collect(),
            Target::Window => window.tabs.iter().flat_map(|t| t.tree.panes()).collect(),
            Target::Program => {
                let tabs = workspace.windows().iter().flat_map(|own| &own.tabs);
                tabs.flat_map(|tab| tab.tree.panes()).collect()
            }
        };
        let closed = |&pane: &PaneId| match target {
            Target::Pane(closed) => pane == closed,
            Target::Tab(_) | Target::Window | Target::Program => true,
        };
        let running = panes
            .iter()
            .copied()
            .filter(closed)
            .filter(|&pane| (busy.running)(pane))
            .collect();
        let copying = panes
            .iter()
            .copied()
            .filter(closed)
            .filter_map(|pane| Some((pane, (busy.copying)(pane)?)))
            .collect();
        let sending = panes
            .iter()
            .copied()
            .filter(closed)
            .filter(|&pane| (busy.sending)(pane))
            .collect();
        Some(Self {
            sending,
            tabs: window.tabs.iter().map(|tab| tab.id).collect(),
            shown: (active.id, active.focus),
            panes,
            running,
            copying,
        })
    }
}

/// `name` made fit for one line: it may come from a program.
fn short(name: &str) -> String {
    let mut chars = name
        .chars()
        .filter(|&ch| !ch.is_control() && !is_direction_control(ch));
    let mut short: String = chars.by_ref().take(MAX_NAME).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}

/// The cells `text` takes, counted as the grid of a pane does: a character is
/// 0, 1 or 2 cells.
pub(super) fn cells(text: &str) -> usize {
    text.chars().map(|ch| ch.width().unwrap_or(0).min(2)).sum()
}

/// The first of `wordings`, which go from the longest to the shortest, that
/// takes at most `width` cells; the last one if none does.
pub(super) fn fitting(wordings: &[String], width: usize) -> &str {
    wordings
        .iter()
        .find(|wording| cells(wording) <= width)
        .or(wordings.last())
        .map_or("", String::as_str)
}

/// The wordings of one question, longest first: what is closed with all that
/// is known of it, then without the name of a tab, then only what it is, then
/// only the keys.
fn wordings(full: &str, unnamed: Option<&str>, brief: &str) -> Vec<String> {
    let mut wordings: Vec<String> = [Some(full), unnamed, Some(brief), Some("Close?")]
        .into_iter()
        .flatten()
        .map(|what| format!("{what} {ANSWERS}"))
        .collect();
    wordings.extend([KEYS.to_owned(), BARE_KEYS.to_owned()]);
    wordings
}

fn programs(count: usize) -> String {
    let noun = if count == 1 { "program" } else { "programs" };
    format!("{count} {noun}")
}

/// The copies that closing would cancel, as the wordings of a question name
/// them.
struct Copies {
    /// With the name of the folder, where there is only one.
    named: String,
    unnamed: String,
    /// For the narrow panes: `copy` or `copies`.
    noun: &'static str,
}

impl Copies {
    /// `None` without any.
    fn of(copying: &[(PaneId, String)]) -> Option<Self> {
        let several = format!("{} copies", copying.len());
        match copying {
            [] => None,
            [(_, name)] => Some(Self {
                named: format!("a copy to {}", short(name)),
                unnamed: "a copy".to_owned(),
                noun: "copy",
            }),
            _ => Some(Self {
                named: several.clone(),
                unnamed: several,
                noun: "copies",
            }),
        }
    }
}

/// What stands between what is closed and the copy that is cancelled with it:
/// the programs that end too, if there are `count` of them.
fn between_end_and_copy(count: usize) -> String {
    match count {
        0 => " and".to_owned(),
        _ => format!(", end {} and", programs(count)),
    }
}

/// The wordings of the question about one pane. `shown` is whether it is the
/// one the question stands on.
fn pane_wordings(shown: bool, runs: bool, copying: &[(PaneId, String)]) -> Vec<String> {
    let (what, brief) = if shown {
        ("Close this pane?", "Close this pane?")
    } else {
        ("Close a pane that is not shown?", "Close hidden pane?")
    };
    let Some((_, name)) = copying.first() else {
        if !runs {
            return wordings(what, None, brief);
        }
        let full = format!("{what} Its program is still running.");
        return wordings(&full, None, brief);
    };
    let name = short(name);
    let brief = if shown {
        "Close and cancel the copy?"
    } else {
        "Close hidden, cancel copy?"
    };
    let (full, unnamed) = match (shown, runs) {
        (true, false) => (
            format!("A copy to {name} is running. Close and cancel it?"),
            "A copy is running. Close and cancel it?".to_owned(),
        ),
        (false, false) => (
            format!("{what} A copy to {name} is running there and would be cancelled."),
            "Close a pane that is not shown and cancel its copy?".to_owned(),
        ),
        (_, true) => (
            format!("{what} Its program is still running and a copy to {name} would be cancelled."),
            if shown {
                "Close this pane and cancel its copy?".to_owned()
            } else {
                "Close a pane that is not shown and cancel its copy?".to_owned()
            },
        ),
    };
    wordings(&full, Some(&unnamed), brief)
}

/// The wordings of the question about closing what files are being sent
/// through, whatever else ends with it.
fn sending_wordings(
    scene: &Scene,
    target: Target,
    on_screen: &dyn Fn(PaneId) -> bool,
) -> Option<Vec<String>> {
    let count = scene.running.len();
    // `closing` is what the shortest wordings close, ahead of the send.
    let (what, closing) = match target {
        Target::Pane(pane) => {
            let (what, closing) = if on_screen(pane) {
                ("Close this pane", "Close")
            } else {
                ("Close a pane that is not shown", "Close hidden")
            };
            let running = if count > 0 {
                " Its program is still running."
            } else {
                ""
            };
            (format!("{what}?{running}"), closing)
        }
        Target::Tab(tab) => {
            let at = scene.tabs.iter().position(|&own| own == tab)?;
            (
                format!("Close tab {}{}?", at + 1, and_end(count)),
                "Close tab",
            )
        }
        Target::Window => (format!("Close the window{}?", and_end(count)), "Close"),
        Target::Program => (format!("Exit{}?", and_end(count)), "Exit"),
    };
    let copies = if scene.copying.is_empty() {
        ""
    } else {
        " Copies would be cancelled too."
    };
    // Down to the narrowest panes that can say it, what closing does to the
    // send and to the programs is named.
    let brief = match count {
        0 if closing == "Close" => "Close and cancel the send?".to_owned(),
        0 => format!("{closing}, cancel send?"),
        1 => format!("{closing}, end program, cancel send?"),
        _ => format!("{closing}, end programs, cancel send?"),
    };
    let shortest = match count {
        0 => "Close, stop send?",
        _ => "Close and end all?",
    };
    Some(vec![
        format!("{what} Files are being sent and would be cancelled.{copies} {ANSWERS}"),
        format!("{what} Files are being sent. {ANSWERS}"),
        format!("{brief} {ANSWERS}"),
        format!("{brief} {ENTER_ESC}"),
        format!("{shortest} {ENTER_ESC}"),
        KEYS.to_owned(),
        BARE_KEYS.to_owned(),
    ])
}

/// What a question about a tab or the window says of the programs that end.
fn and_end(count: usize) -> String {
    match count {
        0 => String::new(),
        _ => format!(" and end {}", programs(count)),
    }
}

/// A question that waits for the user.
#[derive(Debug)]
pub struct Question {
    target: Target,
    scene: Scene,
    /// The pane it is shown on.
    on: PaneId,
    /// Longest first; the pane shows the first that fits it.
    wordings: Vec<String>,
    /// A frame with the question has been presented: only then can Enter be an
    /// answer to it.
    shown: bool,
}

impl Question {
    /// The question to ask before `target` is closed; `None` closes it at once.
    /// `busy` says what each pane would lose, `on_screen` whether a pane is
    /// shown, and `name` what a tab is called.
    pub fn new(
        policy: ConfirmClose,
        workspace: &Workspace,
        window: WindowId,
        target: Target,
        busy: &Busy<'_>,
        on_screen: &dyn Fn(PaneId) -> bool,
        name: &dyn Fn(TabId) -> String,
    ) -> Option<Self> {
        if policy == ConfirmClose::Never {
            return None;
        }
        let scene = Scene::of(workspace, window, target, busy)?;
        if scene.running.is_empty() && scene.copying.is_empty() && scene.sending.is_empty() {
            return None;
        }
        Self::about(scene, target, on_screen, name)
    }

    /// The question about `target` once more, after what an earlier one named
    /// has changed. It was asked, so it stays until the user answers it, with
    /// nothing left to lose too: an Enter on its way to it must not reach a
    /// program. `None` only if the target is gone.
    pub fn again(
        workspace: &Workspace,
        window: WindowId,
        target: Target,
        busy: &Busy<'_>,
        on_screen: &dyn Fn(PaneId) -> bool,
        name: &dyn Fn(TabId) -> String,
    ) -> Option<Self> {
        let scene = Scene::of(workspace, window, target, busy)?;
        Self::about(scene, target, on_screen, name)
    }

    fn about(
        scene: Scene,
        target: Target,
        on_screen: &dyn Fn(PaneId) -> bool,
        name: &dyn Fn(TabId) -> String,
    ) -> Option<Self> {
        let count = scene.running.len();
        let copies = Copies::of(&scene.copying);
        let focus = scene.shown.1;
        let (on, wordings) = match target {
            Target::Pane(pane) => {
                let shown = on_screen(pane);
                let on = if shown { pane } else { focus };
                (on, pane_wordings(shown, count > 0, &scene.copying))
            }
            Target::Tab(tab) => {
                let at = scene.tabs.iter().position(|&own| own == tab)?;
                let (which, brief) = if scene.tabs.len() == 1 {
                    ("the last tab".to_owned(), "Close last tab?".to_owned())
                } else {
                    (format!("tab {}", at + 1), format!("Close tab {}?", at + 1))
                };
                let name = short(&name(tab));
                let closing = format!("Close {which}");
                let titled = format!("{closing} \"{name}\"");
                let words = match &copies {
                    None if count == 0 => {
                        let full = format!("{titled}?");
                        let unnamed = format!("{closing}?");
                        wordings(&full, Some(&unnamed), &brief)
                    }
                    None => {
                        let count = programs(count);
                        let full = format!("{titled} and end {count}?");
                        let unnamed = format!("{closing} and end {count}?");
                        wordings(&full, Some(&unnamed), &brief)
                    }
                    Some(copies) => {
                        let between = between_end_and_copy(count);
                        let full = format!("{titled}{between} cancel {}?", copies.named);
                        let unnamed = format!("{closing}{between} cancel {}?", copies.unnamed);
                        let brief =
                            format!("{}, cancel {}?", brief.trim_end_matches('?'), copies.noun);
                        wordings(&full, Some(&unnamed), &brief)
                    }
                };
                (focus, words)
            }
            Target::Window => {
                let words = match &copies {
                    None if count == 0 => wordings("Close the window?", None, "Close window?"),
                    None => {
                        let full = format!("Close the window and end {}?", programs(count));
                        wordings(&full, None, "Close window?")
                    }
                    Some(copies) => {
                        let between = between_end_and_copy(count);
                        let what = |copy: &str| format!("Close the window{between} cancel {copy}?");
                        let brief = format!("Close window, cancel {}?", copies.noun);
                        wordings(&what(&copies.named), Some(&what(&copies.unnamed)), &brief)
                    }
                };
                (focus, words)
            }
            Target::Program => {
                let words = match &copies {
                    None => {
                        let full = format!("Exit{}?", and_end(count));
                        wordings(&full, None, "Exit?")
                    }
                    Some(copies) => {
                        let between = between_end_and_copy(count);
                        let what = |copy: &str| format!("Exit{between} cancel {copy}?");
                        let brief = format!("Exit, cancel {}?", copies.noun);
                        wordings(&what(&copies.named), Some(&what(&copies.unnamed)), &brief)
                    }
                };
                (focus, words)
            }
        };
        let wordings = if scene.sending.is_empty() {
            wordings
        } else {
            sending_wordings(&scene, target, on_screen)?
        };
        Some(Self {
            target,
            scene,
            on,
            wordings,
            shown: false,
        })
    }

    pub fn target(&self) -> Target {
        self.target
    }

    pub fn on(&self) -> PaneId {
        self.on
    }

    /// The question as a pane `width` cells wide shows it.
    pub fn text(&self, width: usize) -> &str {
        fitting(&self.wordings, width)
    }

    /// Whether what would be closed is still what the question named.
    pub fn stands(&self, workspace: &Workspace, window: WindowId, busy: &Busy<'_>) -> bool {
        Scene::of(workspace, window, self.target, busy).as_ref() == Some(&self.scene)
    }
}

/// What an event does while a question waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// Nothing to the question; the event goes its way.
    Pass,
    /// The event is used up and the question stays.
    Wait,
    /// The event is used up: what was asked about stays open.
    Keep,
    /// What was asked about stays open, and the event goes its way.
    KeepAndPass,
    /// The event is used up: close it.
    Close,
    /// A shortcut of the application, to be run that many times. Running a
    /// command settles the question.
    Run(Command, u16),
}

impl Taken {
    /// Whether the event goes on to where it would go without a question.
    pub fn passes(self) -> bool {
        matches!(self, Self::Pass | Self::KeepAndPass)
    }
}

/// The question of one window and what goes with it.
#[derive(Debug, Default)]
pub struct Closing {
    question: Option<Question>,
    keyboard: Keyboard,
}

impl Closing {
    pub fn question(&self) -> Option<&Question> {
        self.question.as_ref()
    }

    pub fn ask(&mut self, question: Question) {
        self.keyboard = Keyboard::default();
        self.question = Some(question);
    }

    /// Takes the question away.
    pub fn take(&mut self) -> Option<Question> {
        self.question.take()
    }

    /// The question, if it is shown on `pane`, which is `width` cells wide.
    pub fn text_on(&self, pane: PaneId, width: usize) -> Option<&str> {
        self.question()
            .filter(|question| question.on == pane)
            .map(|question| question.text(width))
    }

    /// A frame has reached the screen.
    pub fn presented(&mut self) {
        if let Some(question) = &mut self.question {
            question.shown = true;
        }
    }

    /// What `event` does. `route` asks the shortcuts about a key press.
    pub fn input(&mut self, event: &InputEvent, route: impl FnOnce(&KeyEvent) -> Route) -> Taken {
        let Some(question) = &self.question else {
            return Taken::Pass;
        };
        match event {
            InputEvent::Key(stroke) => match self.keyboard.key(stroke) {
                // A modifier or a digit of an Alt code says nothing yet.
                None => Taken::Pass,
                Some(Typed::Text(_)) => Taken::Keep,
                Some(Typed::Key { event, count }) => {
                    let mods = event.mods;
                    let enter = event.vk == vk::RETURN
                        && !(mods.ctrl || mods.alt || mods.shift || mods.win);
                    // A key held since before the question says nothing, and
                    // neither does an Enter typed before it could be seen.
                    if event.repeat || enter && !question.shown {
                        return Taken::Wait;
                    }
                    match route(&event) {
                        Route::Run(command) if keymap::pane_action(command).is_none() => {
                            Taken::Run(command, dispatch::times(command, count))
                        }
                        _ if enter => Taken::Close,
                        _ => Taken::Keep,
                    }
                }
            },
            InputEvent::Text { unit, repeat } => match self.keyboard.text(*unit, *repeat) {
                // Half of a character.
                None => Taken::Wait,
                Some(_) => Taken::Keep,
            },
            InputEvent::Mouse(mouse) if matches!(mouse.kind, MouseKind::Down(_)) => {
                Taken::KeepAndPass
            }
            InputEvent::FocusLost => Taken::KeepAndPass,
            InputEvent::KeyUp(_)
            | InputEvent::Mouse(_)
            | InputEvent::PointerLeft
            | InputEvent::CaptureLost => Taken::Pass,
        }
    }
}

#[cfg(test)]
mod tests;
