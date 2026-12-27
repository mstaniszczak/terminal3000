//! Asking before something that still runs is closed: what a request to close
//! needs, what an event does to a waiting question, and whether the question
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
/// The last resort: as wide as the narrowest pane a split makes, 10 cells.
const BARE_KEYS: &str = "Enter/Esc?";

/// What is to be closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Pane(PaneId),
    Tab(TabId),
    Window,
}

impl Target {
    /// What `command`, run for `pane`, would close; `None` if it closes nothing.
    pub fn of(workspace: &Workspace, pane: PaneId, command: Command) -> Option<Self> {
        let (_, tab) = workspace.locate(pane)?;
        match command {
            Command::PaneClose => Some(Self::Pane(pane)),
            Command::TabClose => Some(Self::Tab(tab)),
            Command::WindowClose => Some(Self::Window),
            _ => None,
        }
    }

    /// The command that closes this, and the pane it is run for: a tab is
    /// closed through its own focused pane, whichever tab is shown, and `window`
    /// through the one that has its focus. `None` for what is gone.
    pub fn closed_by(self, workspace: &Workspace, window: WindowId) -> Option<(PaneId, Command)> {
        match self {
            Self::Pane(pane) => Some((pane, Command::PaneClose)),
            Self::Tab(tab) => Some((workspace.tab(tab)?.focus, Command::TabClose)),
            Self::Window => Some((
                commands::target(workspace, window, None)?,
                Command::WindowClose,
            )),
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
    /// The panes of the tab of what is closed, or of the whole window.
    panes: Vec<PaneId>,
    /// Those of what is closed whose program runs.
    running: Vec<PaneId>,
}

impl Scene {
    /// `None` if the target is gone.
    fn of(
        workspace: &Workspace,
        window: WindowId,
        target: Target,
        running: &dyn Fn(PaneId) -> bool,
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
        };
        let running = panes
            .iter()
            .copied()
            .filter(|&pane| match target {
                Target::Pane(closed) => pane == closed,
                Target::Tab(_) | Target::Window => true,
            })
            .filter(|&pane| running(pane))
            .collect();
        Some(Self {
            tabs: window.tabs.iter().map(|tab| tab.id).collect(),
            shown: (active.id, active.focus),
            panes,
            running,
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
fn cells(text: &str) -> usize {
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
    /// `running` says whether the program of a pane runs, `on_screen` whether a
    /// pane is shown, and `name` what a tab is called.
    pub fn new(
        policy: ConfirmClose,
        workspace: &Workspace,
        window: WindowId,
        target: Target,
        running: &dyn Fn(PaneId) -> bool,
        on_screen: &dyn Fn(PaneId) -> bool,
        name: &dyn Fn(TabId) -> String,
    ) -> Option<Self> {
        if policy == ConfirmClose::Never {
            return None;
        }
        let scene = Scene::of(workspace, window, target, running)?;
        let count = scene.running.len();
        if count == 0 {
            return None;
        }
        let focus = scene.shown.1;
        let (on, wordings) = match target {
            Target::Pane(pane) => {
                let (on, what, brief) = if on_screen(pane) {
                    (pane, "Close this pane?", "Close this pane?")
                } else {
                    (
                        focus,
                        "Close a pane that is not shown?",
                        "Close hidden pane?",
                    )
                };
                let full = format!("{what} Its program is still running.");
                (on, wordings(&full, None, brief))
            }
            Target::Tab(tab) => {
                let at = scene.tabs.iter().position(|&own| own == tab)?;
                let (which, brief) = if scene.tabs.len() == 1 {
                    ("the last tab".to_owned(), "Close last tab?".to_owned())
                } else {
                    (format!("tab {}", at + 1), format!("Close tab {}?", at + 1))
                };
                let name = short(&name(tab));
                let count = programs(count);
                let full = format!("Close {which} \"{name}\" and end {count}?");
                let unnamed = format!("Close {which} and end {count}?");
                (focus, wordings(&full, Some(&unnamed), &brief))
            }
            Target::Window => {
                let full = format!("Close the window and end {}?", programs(count));
                (focus, wordings(&full, None, "Close window?"))
            }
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
    pub fn stands(
        &self,
        workspace: &Workspace,
        window: WindowId,
        running: &dyn Fn(PaneId) -> bool,
    ) -> bool {
        Scene::of(workspace, window, self.target, running).as_ref() == Some(&self.scene)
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
                    let enter = event.vk == vk::RETURN && !mods.ctrl && !mods.alt && !mods.shift;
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
