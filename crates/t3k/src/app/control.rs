//! What the keyboard and the mouse do to a pane: bytes for the program,
//! shortcuts, pastes, the selection, mouse reports and scrolling. Nothing here
//! calls Windows; the pane and the clipboard are reached through [`Host`].
//!
//! In a tab that types into all its panes a controller still looks after one
//! pane: it hands what its program was given back as [`Shared`], and the
//! application gives that to the controllers of the other panes, see
//! [`Control::receive`].

use std::path::PathBuf;
use std::sync::mpsc::SyncSender;
use std::time::{Duration, Instant};

use t3k_core::InputError;
use t3k_core::alacritty_terminal::Term;
use t3k_core::alacritty_terminal::event::EventListener;
use t3k_core::alacritty_terminal::grid::{Dimensions, Scroll};
use t3k_core::alacritty_terminal::index::{Column, Line, Point, Side};
use t3k_core::alacritty_terminal::selection::{Selection, SelectionType};
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::command::Command;
use t3k_core::foreground::Session;
use t3k_core::input::{
    KeyEvent, Mods, MouseAction, MouseButton, MouseEvent, encode_key, encode_mouse, encode_release,
    encode_text, is_modifier_key, paste_needs_confirmation, prepare_paste,
};
use t3k_core::model::PaneId;

use super::closing::fitting;
use super::copying::HELD_PASTE;
use super::dispatch;
use super::event::{InputEvent, KeyStroke, MouseInput, MouseKind};
use super::far_end::{FarShell, QUESTION};
use super::keyboard::{Keyboard, Typed, key_event, vk};
use super::keymap::{self, Route};
use super::selection::copy_text;
use super::sending::{NOT_PASTED, PASTE_ENDS_SEND};
use super::shortcuts::Action;
use crate::frame::PixelRect;
use crate::frame::geometry::{CellHit, CellMetrics, cell_at};

/// How often the view scrolls while a selection is dragged out of the pane.
const SCROLL_TICK: Duration = Duration::from_millis(50);
/// Most lines of one such step.
const MAX_SCROLL_STEP: u32 = 5;
/// `WHEEL_DELTA`: one notch of a wheel.
const NOTCH: i32 = 120;

/// Most keys whose release a program still has to be told about; a keyboard
/// reports far fewer as held at once.
const MAX_HELD_KEYS: usize = 32;

/// What tells one physical key from another. The virtual key of one key can
/// change while it is held, with Shift on the keypad; its scan code cannot. An
/// injected key may have none.
fn key_of(vk: u16, scancode: u16, extended: bool) -> (u16, u16, bool) {
    (if scancode == 0 { vk } else { 0 }, scancode, extended)
}

/// How long a question about files must have been on the screen before an Enter
/// answers it. It appears by itself, some time after the drop, in a pane that
/// may be being typed in.
const ARM_MS: u32 = 750;

/// Whether an Enter pressed at `pressed` answers a question about files that
/// was first on the screen at `shown`. Both are times of messages in
/// milliseconds, which wrap around; a key pressed before the question was shown
/// counts as none, however late it is handled.
fn armed(shown: u32, pressed: u32) -> bool {
    pressed.wrapping_sub(shown).cast_signed() >= ARM_MS.cast_signed()
}

/// What the controller acts on.
pub trait Host {
    type Listener: EventListener;

    /// The terminal modes, without taking the terminal lock.
    fn mode(&self) -> TermMode;
    /// Runs `change` on the terminal; `None` if it may not be touched.
    fn term<R>(&mut self, change: impl FnOnce(&mut Term<Self::Listener>) -> R) -> Option<R>;
    fn write(&mut self, bytes: &[u8]) -> Result<(), InputError>;
    fn write_paste(&mut self, bytes: Vec<u8>) -> Result<(), InputError>;
    fn clipboard_text(&mut self) -> Result<Option<String>, String>;
    fn set_clipboard_text(&mut self, text: &str) -> Result<(), String>;
    /// What the shortcuts make of a key press.
    fn route_key(&mut self, event: &KeyEvent) -> Route;
    /// A press was used without asking [`route_key`](Self::route_key).
    fn forget_key(&mut self);
    /// Whether what is typed and pasted here goes to the other panes of the
    /// tab too.
    fn broadcasts(&self) -> bool;
    /// What a send through the pane lets it take from the user.
    fn gate(&self) -> Gate {
        Gate::Open
    }
}

/// What a send through a pane lets the pane take from the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Gate {
    #[default]
    Open,
    /// The yes has been given and the pane is looked at once more: any input
    /// ends the send, and reaches nothing.
    Looking,
    /// Files are typed into the pane: only the key that cancels that is taken.
    Sending,
}

/// Where the pane is and what its cells measure.
#[derive(Debug, Clone, Copy)]
pub struct View {
    pub pane: PixelRect,
    pub cell: CellMetrics,
    /// Columns and rows.
    pub grid: (u16, u16),
}

/// When two presses count as one double click.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClickRules {
    pub time_ms: u32,
    /// Size of the area around the last press in which the next one counts.
    pub width: i32,
    pub height: i32,
}

/// What the caller has to do after an event.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// The view or the selection changed: the terminal has to be copied again.
    pub redraw: bool,
    /// A key did something: the error that is shown goes.
    pub clear_error: bool,
    pub error: Option<String>,
    /// A shortcut was pressed: the command to run and how often.
    pub command: Option<(Command, u16)>,
    /// The wheel zooms by that many points, in for a positive number. Not a
    /// command: a turn of the wheel by accident must not answer a question,
    /// store a name or make its window the one used last.
    pub zoom: i32,
    /// What was done ends the send of the pane: Ctrl+C or Ctrl+Break while
    /// files are typed, any input before that.
    pub cancel_send: bool,
    /// The question about the far end was answered.
    pub far_end: Option<(FarShell, FarDrop)>,
    /// What the other panes of the tab are to get as well; only where the tab
    /// [broadcasts](Host::broadcasts).
    pub shared: Option<Shared>,
    /// Input of the user was handed to the program: a key or a paste. Not what
    /// the terminal says by itself, the mouse or the release of a key.
    pub typed: bool,
}

/// Input for the program of a pane that types into all panes of its tab. Each
/// pane encodes it for its own terminal.
#[derive(Debug, PartialEq, Eq)]
pub enum Typing {
    Key {
        event: KeyEvent,
        count: u16,
    },
    /// Shift, Ctrl and the other keys that are nothing on their own.
    Modifier(KeyEvent),
    Text(String),
}

/// What a controller leaves to the application of a tab that broadcasts.
#[derive(Debug, PartialEq, Eq)]
pub enum Shared {
    /// Typed, and written to the pane it was typed into: for the others.
    Typed(Typing),
    /// Clipboard text that no pane has got: for all of them, after a question
    /// if one of them needs it.
    Paste(String),
    /// Clipboard text the user has agreed to paste into these panes.
    Agreed { text: String, into: Vec<PaneId> },
}

/// The yes to a question about sending files through a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendAnswer {
    Send,
    /// A command that copies the files is wanted instead.
    CopyCommand,
}

/// Why the Ctrl+C and Ctrl+Break of a pane that sends are not typed.
fn cancels_send(event: &KeyEvent) -> bool {
    let mods = event.mods;
    let ctrl = mods.ctrl && !(mods.alt || mods.shift || mods.win);
    // `VK_CANCEL` is Ctrl+Break.
    ctrl && (event.vk == u16::from(b'C') || event.vk == 0x03)
}

/// Dropped paths that wait to learn which shell reads them.
#[derive(Debug, PartialEq, Eq)]
pub struct FarDrop {
    pub paths: Vec<PathBuf>,
    /// The session the question is about.
    pub session: Session,
    /// What is to be said on the pane once they are typed.
    pub note: Option<String>,
}

/// Counts clicks: one, two, three, then one again.
#[derive(Debug, Default)]
struct Clicks {
    last: Option<(u32, i32, i32)>,
    count: u8,
}

impl Clicks {
    fn press(&mut self, rules: ClickRules, time: u32, x: i32, y: i32) -> u8 {
        let again = self.last.is_some_and(|(at, last_x, last_y)| {
            time.wrapping_sub(at) <= rules.time_ms
                && x.abs_diff(last_x) <= rules.width.unsigned_abs() / 2
                && y.abs_diff(last_y) <= rules.height.unsigned_abs() / 2
        });
        self.count = if again { self.count % 3 + 1 } else { 1 };
        self.last = Some((time, x, y));
        self.count
    }
}

/// Collects wheel movement into whole steps: precision wheels and touch pads
/// report parts of a notch.
#[derive(Debug, Default)]
struct Accumulator(i32);

impl Accumulator {
    /// Adds `amount` in 120ths of a step and returns the whole steps.
    fn add(&mut self, amount: i32) -> i32 {
        // A change of direction starts over.
        if self.0.signum() * amount.signum() < 0 {
            self.0 = 0;
        }
        self.0 = self.0.saturating_add(amount);
        let steps = self.0 / NOTCH;
        self.0 %= NOTCH;
        steps
    }
}

fn button_bit(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 4,
        MouseButton::WheelUp | MouseButton::WheelDown | MouseButton::None => 0,
    }
}

/// Writes to the program, and nothing else.
fn write<H: Host>(bytes: &[u8], host: &mut H, out: &mut Outcome) {
    match host.write(bytes) {
        // The pane has ended, which it says itself; or files are being sent
        // through it, and what is written by itself is dropped.
        Ok(()) | Err(InputError::Closed | InputError::Wired) => {}
        Err(error) => out.error = Some(error.to_string()),
    }
}

/// The terminal position of a cell of the screen.
fn point_at<T>(term: &Term<T>, hit: CellHit) -> Point {
    let offset = i32::try_from(term.grid().display_offset()).unwrap_or(i32::MAX);
    let row = usize::from(hit.row).min(term.screen_lines().saturating_sub(1));
    let col = usize::from(hit.col).min(term.columns().saturating_sub(1));
    Point::new(
        Line(i32::try_from(row).unwrap_or(0).saturating_sub(offset)),
        Column(col),
    )
}

fn side(hit: CellHit) -> Side {
    if hit.left_half {
        Side::Left
    } else {
        Side::Right
    }
}

/// How many lines a text of a paste will run as.
fn line_count(text: &str) -> usize {
    let mut breaks = 0;
    let mut after_cr = false;
    for ch in text.chars() {
        if ch == '\r' || ch == '\n' && !after_cr {
            breaks += 1;
        }
        after_cr = ch == '\r';
    }
    breaks + usize::from(!text.ends_with(['\r', '\n']))
}

/// What waits for the user's word.
#[derive(Debug)]
enum Waiting {
    /// Clipboard text to be pasted: into this pane, or into the panes of its
    /// tab that are named.
    Paste {
        text: String,
        into: Option<Vec<PaneId>>,
    },
    /// Whether files may be overwritten. Dropped without an answer it cancels
    /// the whole copy: the other end sees that.
    Overwrite(SyncSender<bool>),
    /// Whether files may be sent through the pane. Dropped without an answer
    /// nothing is sent.
    Send {
        reply: SyncSender<SendAnswer>,
        /// It goes when the pane is left.
        leaves: bool,
        /// The letter C answers it too.
        command: bool,
    },
    /// Which shell is at the far end, to type the paths of dropped files.
    FarEnd(FarDrop),
}

#[derive(Debug)]
struct Pending {
    waiting: Waiting,
    /// Made once: counting the lines of a large text is not free. Longest
    /// first.
    wordings: Vec<String>,
    /// When the first frame with the question was presented: only then can
    /// Enter be an answer to it.
    shown: Option<u32>,
}

impl Pending {
    /// Whether an Enter pressed at `pressed` is an answer to this.
    fn takes_enter(&self, pressed: u32) -> bool {
        match self.waiting {
            // Asked for by what the user just did.
            Waiting::Paste { .. } => self.shown.is_some(),
            Waiting::Overwrite(_) | Waiting::Send { .. } => self.armed(pressed),
            // Enter is no answer to this one: it cancels, like any other key.
            Waiting::FarEnd(_) => true,
        }
    }

    /// Whether a key pressed at `pressed` may answer a question about files.
    fn armed(&self, pressed: u32) -> bool {
        self.shown.is_some_and(|shown| armed(shown, pressed))
    }
}

impl Pending {
    fn new(text: String) -> Self {
        let lines = line_count(&text);
        let noun = if lines == 1 { "line" } else { "lines" };
        Self {
            wordings: vec![format!("Paste {lines} {noun}? Enter = paste, Esc = cancel")],
            waiting: Waiting::Paste { text, into: None },
            shown: None,
        }
    }

    /// The question about pasting into the panes `into`.
    fn into_all(text: String, into: Vec<PaneId>) -> Self {
        let lines = line_count(&text);
        let noun = if lines == 1 { "line" } else { "lines" };
        let count = into.len();
        let panes = if count == 1 { "pane" } else { "panes" };
        let answers = "Enter = paste, Esc = cancel";
        Self {
            wordings: vec![
                format!("Paste {lines} {noun} into {count} {panes}? {answers}"),
                format!("Paste into {count} {panes}? {answers}"),
                format!("Paste into {count} {panes}? Enter/Esc"),
                format!("{count} {panes}? Enter/Esc"),
                "Enter/Esc?".to_owned(),
            ],
            waiting: Waiting::Paste {
                text,
                into: Some(into),
            },
            shown: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct Control {
    keyboard: Keyboard,
    rules: ClickRules,
    clicks: Clicks,
    pending: Option<Pending>,
    /// Keys whose press went to a program that wants to know of releases, as
    /// they were encoded.
    held: Vec<KeyEvent>,
    /// Buttons whose press went to the program.
    reported: u8,
    /// The cell of the last mouse report.
    reported_cell: Option<(u16, u16)>,
    /// Where the pointer is while it drags a selection.
    drag: Option<(i32, i32)>,
    scroll_due: Option<Instant>,
    wheel_notches: Accumulator,
    wheel_lines: Accumulator,
    /// Of the wheel turned with Ctrl.
    zoom_notches: Accumulator,
    /// The view may be scrolled back or a selection shown, so that typing has
    /// to look at the terminal.
    marked: bool,
    /// Until when no line end goes to the program, see
    /// [`Control::hold_enter`].
    held_until: Option<Instant>,
    /// The last press of a key that ends a line was kept from the program, and
    /// so are its repeats.
    kept: bool,
    /// The key whose press a send or its question took; its repeats are not for
    /// the program either, however long it is held.
    swallowed: Option<u16>,
    /// A question about sending got a yes; reset by the next question.
    agreed: bool,
    /// Until when nothing typed or pasted is taken, see
    /// [`Control::hold_input`].
    deaf_until: Option<Instant>,
}

/// Whether a key ends a line at a shell: Enter of either block, alone or with
/// anything held, a key that types a line end, Ctrl+M and Ctrl+J.
fn ends_line(event: &KeyEvent) -> bool {
    event.vk == vk::RETURN
        || holds_line_end(&event.text)
        || event.mods.ctrl && (event.vk == u16::from(b'M') || event.vk == u16::from(b'J'))
}

fn holds_line_end(text: &str) -> bool {
    text.contains(['\r', '\n'])
}

impl Control {
    pub fn new(rules: ClickRules) -> Self {
        Self {
            rules,
            ..Self::default()
        }
    }

    /// The question to show while something waits, in its longest wording.
    pub fn prompt(&self) -> Option<&str> {
        self.prompt_within(usize::MAX)
    }

    /// [`Control::prompt`] in the wording for a line of `width` cells.
    pub fn prompt_within(&self, width: usize) -> Option<&str> {
        self.pending
            .as_ref()
            .map(|pending| fitting(&pending.wordings, width))
    }

    /// Whether the press of the key of `stroke` went to the program, which is
    /// then owed its release.
    pub fn holds(&self, stroke: &KeyStroke) -> bool {
        self.held_at(key_of(stroke.vk, stroke.scancode, stroke.extended))
            .is_some()
    }

    fn held_at(&self, key: (u16, u16, bool)) -> Option<usize> {
        self.held
            .iter()
            .position(|press| key_of(press.vk, press.scancode, press.extended) == key)
    }

    /// Keeps every line end from the program until `until`, or until
    /// [`Control::release_enter`] or the question about overwriting: files have
    /// been dropped, and an Enter typed now is meant for them and not for what
    /// stands on the line of the shell.
    pub fn hold_enter(&mut self, until: Instant) {
        self.held_until = Some(until);
    }

    pub fn release_enter(&mut self) {
        self.held_until = None;
    }

    fn holds_enter(&self) -> bool {
        self.held_until.is_some_and(|until| Instant::now() < until)
    }

    /// Takes nothing typed or pasted until `until`: input has just ended a
    /// send between its yes and its start, and what was typed with it was not
    /// meant for the program. Commands of the application still run.
    pub fn hold_input(&mut self, until: Instant) {
        self.deaf_until = Some(until);
    }

    fn holds_input(&self) -> bool {
        self.deaf_until.is_some_and(|until| Instant::now() < until)
    }

    fn keeps_text(&self, text: &str) -> bool {
        self.holds_enter() && holds_line_end(text)
    }

    /// Whether this press is kept from the program. Without a drop that is all
    /// of it: two flags are read.
    fn keeps_key(&mut self, event: &KeyEvent) -> bool {
        if (self.held_until.is_none() && !self.kept) || !ends_line(event) {
            return false;
        }
        self.kept = self.holds_enter() || event.repeat && self.kept;
        self.kept
    }

    /// Whether a paste waits: of the clipboard, or of the paths of dropped
    /// files.
    pub fn pastes(&self) -> bool {
        matches!(
            self.waiting(),
            Some(Waiting::Paste { .. } | Waiting::FarEnd(_))
        )
    }

    fn waiting(&self) -> Option<&Waiting> {
        self.pending.as_ref().map(|pending| &pending.waiting)
    }

    /// Asks whether files may be overwritten; `yes` gets `true` for Enter and
    /// is dropped for anything else. `false` if a question is shown already,
    /// and nothing is asked then.
    pub fn ask_overwrite(&mut self, wordings: Vec<String>, yes: SyncSender<bool>) -> bool {
        let free = self.pending.is_none();
        if free {
            self.pending = Some(Pending {
                waiting: Waiting::Overwrite(yes),
                wordings,
                shown: None,
            });
            // The question takes every key from now on.
            self.release_enter();
        }
        free
    }

    /// Asks whether files may be sent through the pane. `reply` gets the yes
    /// and is dropped for anything else. `leaves` says that the question goes
    /// when the pane is left, `command` that the letter C answers it too.
    /// `false` if a question is shown already, and nothing is asked then.
    pub fn ask_send(
        &mut self,
        wordings: Vec<String>,
        reply: SyncSender<SendAnswer>,
        leaves: bool,
        command: bool,
    ) -> bool {
        let free = self.pending.is_none();
        if free {
            self.agreed = false;
            // A new send takes input by its own rules.
            self.deaf_until = None;
            self.pending = Some(Pending {
                waiting: Waiting::Send {
                    reply,
                    leaves,
                    command,
                },
                wordings,
                shown: None,
            });
            // The question takes every key from now on.
            self.release_enter();
        }
        free
    }

    /// Whether the last question about sending was answered with a yes.
    pub fn agreed_send(&self) -> bool {
        self.agreed
    }

    /// Takes a question about sending away unanswered.
    pub fn cancel_send_question(&mut self) {
        if matches!(self.waiting(), Some(Waiting::Send { .. })) {
            self.pending = None;
        }
    }

    /// Asks which shell reads what is typed, before the paths of `drop` are.
    /// `false` if a question is shown already, and nothing is asked then.
    pub fn ask_far_end(&mut self, drop: FarDrop) -> bool {
        let free = self.pending.is_none();
        if free {
            self.pending = Some(Pending {
                waiting: Waiting::FarEnd(drop),
                wordings: QUESTION.map(str::to_owned).to_vec(),
                shown: None,
            });
        }
        free
    }

    /// Asks on this pane whether `text` may be pasted into the panes `into`.
    /// `false` if a question is shown already, and nothing is asked then.
    pub fn ask_paste_all(&mut self, text: String, into: Vec<PaneId>) -> bool {
        let free = self.pending.is_none();
        if free {
            self.pending = Some(Pending::into_all(text, into));
        }
        free
    }

    /// Forgets a question about pasting into several panes, as when their tab
    /// no longer broadcasts. Returns whether there was one.
    pub fn cancel_paste_all(&mut self) -> bool {
        let all = matches!(self.waiting(), Some(Waiting::Paste { into: Some(_), .. }));
        if all {
            self.pending = None;
        }
        all
    }

    /// Whether what is typed into another pane of the tab, or pasted into all
    /// of them, goes to this one: not while it has a question of its own, which
    /// nothing from elsewhere may answer or take away.
    pub fn takes_broadcast(&self) -> bool {
        self.pending.is_none()
    }

    /// The question is not on the screen any more: one about files has to be
    /// seen again, and for as long as the first time, before a key answers it.
    /// Returns whether it had been seen.
    pub fn out_of_sight(&mut self) -> bool {
        match &mut self.pending {
            // A question about the clipboard goes with the focus instead.
            Some(pending) if !matches!(pending.waiting, Waiting::Paste { .. }) => {
                pending.shown.take().is_some()
            }
            _ => false,
        }
    }

    /// Takes the question about overwriting away unanswered, which cancels its
    /// copy.
    pub fn cancel_overwrite(&mut self) {
        if matches!(self.waiting(), Some(Waiting::Overwrite(_))) {
            self.pending = None;
        }
    }

    /// A frame has reached the screen at `time`, on the clock of the times of
    /// messages. It carried the question, if one waits: the question is put on
    /// the screen as soon as it is made.
    pub fn presented(&mut self, time: u32) {
        if let Some(pending) = &mut self.pending {
            pending.shown.get_or_insert(time);
        }
    }

    /// The view was scrolled for the user, as by a search: the next thing typed
    /// returns to the bottom.
    pub fn mark_view(&mut self) {
        self.marked = true;
    }

    /// Forgets a waiting paste, the question about the far end included. The
    /// question about overwriting stays: its copy waits for an answer however
    /// long the user is elsewhere.
    pub fn cancel_paste(&mut self) {
        if self.pastes() || matches!(self.waiting(), Some(Waiting::Send { leaves: true, .. })) {
            self.pending = None;
        }
    }

    /// Pastes a text without a question: one the application made itself, such
    /// as the paths of dropped files, which must hold no line end then, or one
    /// pasted into all panes of a tab, which was asked about where that was
    /// needed. `bracketed` is the mode the caller decided by. The caller does
    /// not paste while a question waits; one that does wait is left as it is.
    pub fn paste_made<H: Host>(&mut self, text: &str, bracketed: bool, host: &mut H) -> Outcome {
        let mut out = Outcome {
            clear_error: true,
            ..Outcome::default()
        };
        if self.refuses_paste(host, &mut out) {
        } else if self.keeps_text(text) {
            out.error = Some(HELD_PASTE.to_owned());
        } else {
            self.deliver(text, bracketed, host, &mut out);
        }
        out
    }

    /// When [`Control::tick`] is wanted: only while a selection is dragged
    /// outside the pane.
    pub fn deadline(&self) -> Option<Instant> {
        self.scroll_due
    }

    pub fn handle<H: Host>(
        &mut self,
        event: InputEvent,
        view: &View,
        host: &mut H,
        now: Instant,
    ) -> Outcome {
        let mut out = Outcome::default();
        match event {
            InputEvent::Key(stroke) => {
                // A press anew: an earlier release was lost.
                if !stroke.repeat {
                    self.lost_release(key_of(stroke.vk, stroke.scancode, stroke.extended));
                }
                if is_modifier_key(stroke.vk) {
                    self.modifier(&stroke, host, &mut out);
                } else if let Some(typed) = self.keyboard.key(&stroke) {
                    self.typed(typed, stroke.time, host, &mut out);
                }
            }
            InputEvent::KeyUp(stroke) => self.released(&stroke, host, &mut out),
            InputEvent::Text { unit, repeat } => {
                if let Some(typed) = self.keyboard.text(unit, repeat) {
                    // No key press brought it, so it has no time and is never
                    // the Enter that answers.
                    self.typed(typed, 0, host, &mut out);
                }
            }
            InputEvent::Mouse(mouse) => self.mouse(mouse, view, host, now, &mut out),
            InputEvent::PointerLeft => {}
            InputEvent::CaptureLost => self.release_all(host, &mut out),
            // Whoever comes back later may not remember the question.
            InputEvent::FocusLost => {
                self.release_keys(host, &mut out);
                self.cancel_paste();
            }
        }
        out
    }

    /// Gives the program of this pane what was typed into another pane of its
    /// tab, encoded for this terminal. A pane that does not
    /// [take it](Self::takes_broadcast) is left as it is.
    pub fn receive<H: Host>(&mut self, typing: &Typing, host: &mut H) -> Outcome {
        let mut out = Outcome::default();
        if let Typing::Key { event, .. } | Typing::Modifier(event) = typing
            && !event.repeat
        {
            self.lost_release(key_of(event.vk, event.scancode, event.extended));
        }
        if !self.takes_broadcast() || host.gate() != Gate::Open {
            return out;
        }
        match typing {
            Typing::Key { event, .. } if self.keeps_key(event) => {}
            Typing::Text(text) if self.keeps_text(text) => {}
            Typing::Key { event, count } => self.press(event, *count, host, &mut out),
            Typing::Modifier(event) => self.press_modifier(event, host, &mut out),
            Typing::Text(text) => {
                out.clear_error = true;
                self.send(&encode_text(text, host.mode()), host, &mut out);
            }
        }
        out
    }

    /// Does what a command of the menu asks, as the shortcut of it would.
    pub fn run<H: Host>(&mut self, action: Action, host: &mut H) -> Outcome {
        let mut out = Outcome {
            clear_error: !self.holds_input(),
            ..Outcome::default()
        };
        // A command is no answer to a waiting paste: it is dropped.
        self.cancel_paste();
        if !(action.scrolls() && host.mode().contains(TermMode::ALT_SCREEN)) {
            self.perform(action, host, &mut out);
        }
        out
    }

    /// The work of a shortcut or a command within this pane.
    fn perform<H: Host>(&mut self, action: Action, host: &mut H, out: &mut Outcome) {
        match action {
            Action::Copy => {
                self.copy(host, out);
            }
            Action::Paste => self.paste(host, out),
            Action::PageUp => self.scroll(Scroll::PageUp, host, out),
            Action::PageDown => self.scroll(Scroll::PageDown, host, out),
            Action::Top => self.scroll(Scroll::Top, host, out),
            Action::Bottom => self.scroll(Scroll::Bottom, host, out),
        }
    }

    /// Scrolls on while a selection is dragged outside the pane.
    pub fn tick<H: Host>(&mut self, view: &View, host: &mut H, now: Instant) -> Outcome {
        let mut out = Outcome::default();
        let (Some(due), Some((x, y))) = (self.scroll_due, self.drag) else {
            return out;
        };
        if now < due {
            return out;
        }
        let hit = cell_at(&view.cell, view.pane, view.grid, x, y);
        let distance = hit.above.max(hit.below);
        let lines = (distance.saturating_sub(1) / view.cell.height.max(1) + 1).min(MAX_SCROLL_STEP);
        // At most `MAX_SCROLL_STEP`.
        let lines = lines as i32;
        let delta = if hit.above > 0 { lines } else { -lines };
        self.scroll(Scroll::Delta(delta), host, &mut out);
        self.drag_to(hit, host, &mut out);
        self.scroll_due = now.checked_add(SCROLL_TICK);
        out
    }

    fn typed<H: Host>(&mut self, typed: Typed, time: u32, host: &mut H, out: &mut Outcome) {
        match typed {
            Typed::Text(_) if self.pending.is_none() && self.holds_input() => {}
            Typed::Text(text) => {
                // Text that arrives while a question waits is an answer: no.
                let answered = self.pending.take().is_some();
                out.cancel_send = !answered && host.gate() == Gate::Looking;
                // What is said of a send that this ended stays on the pane.
                out.clear_error = !out.cancel_send;
                if !answered && !self.keeps_text(&text) && host.gate() == Gate::Open {
                    self.send(&encode_text(&text, host.mode()), host, out);
                    if host.broadcasts() {
                        out.shared = Some(Shared::Typed(Typing::Text(text)));
                    }
                }
            }
            Typed::Key { event, count } => self.key(&event, count, time, host, out),
        }
    }

    fn key<H: Host>(
        &mut self,
        event: &KeyEvent,
        count: u16,
        time: u32,
        host: &mut H,
        out: &mut Outcome,
    ) {
        if !event.repeat {
            self.swallowed = None;
        } else if self.swallowed == Some(event.vk) {
            host.forget_key();
            return;
        }
        if self.pending.is_none() && self.holds_input() {
            let route = host.route_key(event);
            self.commands_only(event.vk, count, route, host, out);
            return;
        }
        // A question is answered by a plain Enter only; with a modifier it is
        // a key like any other.
        let mods = event.mods;
        let enter = event.vk == vk::RETURN && !(mods.ctrl || mods.alt || mods.shift || mods.win);
        if let Some(pending) = &self.pending {
            // A key that is still held from before the question says nothing,
            // and neither does an Enter typed before the question could be
            // seen and read. Such an Enter does not reach the program either:
            // the user may have meant it as the answer, and the line it would
            // run is then not the one meant.
            if event.repeat {
                return;
            }
            if enter && !pending.takes_enter(time) {
                host.forget_key();
                return;
            }
        }
        // A letter alone answers the question about the far end.
        let letter = !event.mods.ctrl && !event.mods.alt && !event.mods.win;
        if let Some(shell) = FarShell::of_key(event.vk).filter(|_| letter)
            && let Some(pending) = &self.pending
            && matches!(pending.waiting, Waiting::FarEnd(_))
        {
            // The program gets neither an answer nor one that came too early.
            host.forget_key();
            if pending.armed(time)
                && let Some(Waiting::FarEnd(drop)) = self.pending.take().map(|p| p.waiting)
            {
                out.clear_error = true;
                out.far_end = Some((shell, drop));
            }
            return;
        }
        // So does the letter that asks for the command.
        if letter
            && event.vk == u16::from(b'C')
            && let Some(pending) = &self.pending
            && matches!(pending.waiting, Waiting::Send { command: true, .. })
        {
            host.forget_key();
            self.swallowed = Some(event.vk);
            if pending.armed(time)
                && let Some(Waiting::Send { reply, .. }) = self.pending.take().map(|p| p.waiting)
            {
                out.clear_error = true;
                // Room for one answer, and there is only one.
                let _ = reply.try_send(SendAnswer::CopyCommand);
            }
            return;
        }
        let route = host.route_key(event);
        // No shortcut answers a question about files, and none takes it away.
        let kept = matches!(
            self.waiting(),
            Some(Waiting::Overwrite(_) | Waiting::Send { leaves: false, .. })
        ) && matches!(route, Route::Run(_) | Route::Swallow);
        if !kept && let Some(pending) = self.pending.take() {
            // A command of the application is no answer to a paste: it drops
            // the question and runs. Everything else answers, the shortcuts of
            // the pane too. A question about files gets here only with a key
            // that would reach the program.
            let elsewhere = matches!(
                route,
                Route::Run(command) if keymap::pane_action(command).is_none()
            );
            if !elsewhere {
                // Its repeats are not for the program either.
                host.forget_key();
                if matches!(pending.waiting, Waiting::Send { .. }) || host.gate() != Gate::Open {
                    self.swallowed = Some(event.vk);
                }
                out.clear_error = true;
                match pending.waiting {
                    Waiting::Paste { text, into: None } if enter => {
                        // The program may have changed the mode since the
                        // question.
                        let bracketed = host.mode().contains(TermMode::BRACKETED_PASTE);
                        self.deliver(&text, bracketed, host, out);
                    }
                    Waiting::Paste {
                        text,
                        into: Some(into),
                    } if enter => out.shared = Some(Shared::Agreed { text, into }),
                    Waiting::Overwrite(yes) if enter => {
                        // Room for one answer, and there is only one.
                        let _ = yes.try_send(true);
                    }
                    Waiting::Send { reply, .. } if enter => {
                        self.agreed = true;
                        // Room for one answer, and there is only one.
                        let _ = reply.try_send(SendAnswer::Send);
                    }
                    Waiting::Paste { .. }
                    | Waiting::Overwrite(_)
                    | Waiting::Send { .. }
                    | Waiting::FarEnd(_) => {}
                }
                return;
            }
        }
        if host.gate() == Gate::Looking {
            self.ends_look(event, count, route, host, out);
            return;
        }
        match route {
            Route::Run(command) => {
                out.clear_error = true;
                out.command = Some((command, dispatch::times(command, count)));
            }
            Route::Swallow => {}
            Route::Program if host.gate() == Gate::Sending => {
                host.forget_key();
                self.swallowed = Some(event.vk);
                // A message gives way to the progress of the send again.
                out.clear_error = true;
                out.cancel_send = cancels_send(event);
            }
            // Not for this pane and not for the others of its tab.
            Route::Program if self.keeps_key(event) => host.forget_key(),
            Route::Program => {
                self.press(event, count, host, out);
                // Also where this terminal has nothing to send for the key:
                // another may have.
                if host.broadcasts() {
                    let event = event.clone();
                    out.shared = Some(Shared::Typed(Typing::Key { event, count }));
                }
            }
        }
    }

    /// A press between the yes of a send and its start: it ends the send, and
    /// the program does not get it. A command of the application runs.
    fn ends_look<H: Host>(
        &mut self,
        event: &KeyEvent,
        count: u16,
        route: Route,
        host: &mut H,
        out: &mut Outcome,
    ) {
        out.cancel_send = true;
        self.swallowed = Some(event.vk);
        if self.commands_only(event.vk, count, route, host, out) {
            out.error = Some(PASTE_ENDS_SEND.to_owned());
        }
    }

    /// Takes a press that the program is not to get: a command of the
    /// application runs all the same, unless it pastes, and then `true` is
    /// returned.
    fn commands_only<H: Host>(
        &mut self,
        vk: u16,
        count: u16,
        route: Route,
        host: &mut H,
        out: &mut Outcome,
    ) -> bool {
        let pastes = matches!(
            route,
            Route::Run(command) if keymap::pane_action(command) == Some(Action::Paste)
        );
        match route {
            Route::Run(command) if !pastes => {
                out.command = Some((command, dispatch::times(command, count)));
            }
            // Its repeats are not for the program either.
            _ => {
                self.swallowed = Some(vk);
                host.forget_key();
            }
        }
        pastes
    }

    /// Whether a send keeps a paste from the pane, which is then said.
    fn refuses_paste<H: Host>(&mut self, host: &mut H, out: &mut Outcome) -> bool {
        let why = match host.gate() {
            Gate::Open => return false,
            Gate::Looking => {
                out.cancel_send = true;
                PASTE_ENDS_SEND
            }
            Gate::Sending => NOT_PASTED,
        };
        out.error = Some(why.to_owned());
        true
    }

    /// Sends the program a key press that stands for `count` presses, and notes
    /// that its release is wanted.
    fn press<H: Host>(&mut self, event: &KeyEvent, count: u16, host: &mut H, out: &mut Outcome) {
        let mode = host.mode();
        if let Some(mut bytes) = encode_key(event, mode) {
            out.clear_error = true;
            if count > 1 {
                // One message can stand for several presses; all but the first
                // are repeats.
                let again = KeyEvent {
                    repeat: true,
                    ..event.clone()
                };
                let again = encode_key(&again, mode).unwrap_or_default();
                for _ in 1..count {
                    bytes.extend_from_slice(&again);
                }
            }
            self.send(&bytes, host, out);
            self.hold(event, mode);
        }
    }

    /// Forgets that the release of a key is wanted: the key is pressed anew, so
    /// an earlier release was lost.
    fn lost_release(&mut self, key: (u16, u16, bool)) {
        if let Some(at) = self.held_at(key) {
            self.held.remove(at);
        }
    }

    /// Notes that the release of this press is wanted. A repeat takes the
    /// place of its press: the modifiers may have changed in between.
    fn hold(&mut self, press: &KeyEvent, mode: TermMode) {
        if !mode.contains(TermMode::REPORT_EVENT_TYPES) {
            return;
        }
        let at = self.held_at(key_of(press.vk, press.scancode, press.extended));
        if let Some(held) = at.and_then(|at| self.held.get_mut(at)) {
            held.clone_from(press);
        } else if self.held.len() < MAX_HELD_KEYS {
            self.held.push(press.clone());
        }
    }

    /// Shift, Ctrl and the other keys that are nothing on their own, which a
    /// program hears of when it asks for all keys. They are no input of the
    /// user's in any other sense: the selection and the view stay as they are.
    fn modifier<H: Host>(&mut self, stroke: &KeyStroke, host: &mut H, out: &mut Outcome) {
        if self.pending.is_some() || host.gate() != Gate::Open || self.holds_input() {
            return;
        }
        let shares = host.broadcasts();
        // The other panes may want to hear of it even if this one does not.
        if !shares && !host.mode().contains(TermMode::REPORT_ALL_KEYS_AS_ESC) {
            return;
        }
        let event = key_event(stroke, String::new());
        self.press_modifier(&event, host, out);
        if shares {
            out.shared = Some(Shared::Typed(Typing::Modifier(event)));
        }
    }

    fn press_modifier<H: Host>(&mut self, event: &KeyEvent, host: &mut H, out: &mut Outcome) {
        let mode = host.mode();
        if !mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC) {
            return;
        }
        if let Some(bytes) = encode_key(event, mode) {
            write(&bytes, host, out);
            self.hold(event, mode);
        }
    }

    fn released<H: Host>(&mut self, stroke: &KeyStroke, host: &mut H, out: &mut Outcome) {
        let Some(at) = self.held_at(key_of(stroke.vk, stroke.scancode, stroke.extended)) else {
            return;
        };
        let press = self.held.remove(at);
        let now = KeyEvent {
            mods: stroke.mods,
            caps_lock: stroke.caps_lock,
            num_lock: stroke.num_lock,
            ..press.clone()
        };
        if let Some(bytes) = encode_release(&press, &now, host.mode()) {
            write(&bytes, host, out);
        }
    }

    /// The releases of the keys still held would go to another window, so the
    /// program is told now. What is held with them is not known any more, so
    /// they go without modifiers.
    fn release_keys<H: Host>(&mut self, host: &mut H, out: &mut Outcome) {
        let mode = host.mode();
        for press in std::mem::take(&mut self.held).into_iter().rev() {
            let now = KeyEvent {
                mods: Mods::default(),
                ..press.clone()
            };
            if let Some(bytes) = encode_release(&press, &now, mode) {
                write(&bytes, host, out);
            }
        }
    }

    /// Sends typed input, which also ends the selection and returns the view to
    /// the bottom.
    fn send<H: Host>(&mut self, bytes: &[u8], host: &mut H, out: &mut Outcome) {
        write(bytes, host, out);
        out.typed = true;
        self.return_to_bottom(host, out);
    }

    fn return_to_bottom<H: Host>(&mut self, host: &mut H, out: &mut Outcome) {
        if !self.marked {
            return;
        }
        self.marked = false;
        host.term(|term| {
            term.selection = None;
            term.scroll_display(Scroll::Bottom);
        });
        out.redraw = true;
    }

    fn scroll<H: Host>(&mut self, scroll: Scroll, host: &mut H, out: &mut Outcome) {
        let moved = host.term(|term| {
            let before = term.grid().display_offset();
            term.scroll_display(scroll);
            before != term.grid().display_offset()
        });
        if moved == Some(true) {
            self.marked = true;
            out.redraw = true;
        }
    }

    /// Puts the selection on the clipboard. Returns whether it was done, or
    /// `None` if nothing is selected.
    fn copy<H: Host>(&mut self, host: &mut H, out: &mut Outcome) -> Option<bool> {
        let text = host.term(|term| copy_text(term)).flatten()?;
        match host.set_clipboard_text(&text) {
            Ok(()) => Some(true),
            Err(error) => {
                out.error = Some(format!("copy failed: {error}"));
                Some(false)
            }
        }
    }

    fn paste<H: Host>(&mut self, host: &mut H, out: &mut Outcome) {
        // Pasting again while the question is up is not a yes: it cancels.
        // The keys have taken the question away before; a right click has not.
        // A question about files stays, and nothing is pasted beside it.
        if self.pending.is_some() {
            self.cancel_paste();
            return;
        }
        // What a send was ended by may still be coming; its message stays.
        if self.holds_input() || self.refuses_paste(host, out) {
            return;
        }
        match host.clipboard_text() {
            // Neither into this pane nor, from it, into those of its tab.
            Ok(Some(text)) if self.keeps_text(&text) => out.error = Some(HELD_PASTE.to_owned()),
            // Whether a broadcast takes pastes along with the keys is decided
            // here and nowhere else.
            Ok(Some(text)) if !text.is_empty() && host.broadcasts() => {
                out.shared = Some(Shared::Paste(text));
            }
            Ok(Some(text)) if !text.is_empty() => {
                let bracketed = host.mode().contains(TermMode::BRACKETED_PASTE);
                if paste_needs_confirmation(&text, bracketed) {
                    self.pending = Some(Pending::new(text));
                } else {
                    // With the value that decided against asking: read again,
                    // it could send the lines bare after all.
                    self.deliver(&text, bracketed, host, out);
                }
            }
            Ok(_) => {}
            Err(error) => out.error = Some(format!("paste failed: {error}")),
        }
    }

    fn deliver<H: Host>(&mut self, text: &str, bracketed: bool, host: &mut H, out: &mut Outcome) {
        let bytes = prepare_paste(text, bracketed);
        if bytes.is_empty() {
            return;
        }
        match host.write_paste(bytes) {
            Ok(()) => {
                out.typed = true;
                self.return_to_bottom(host, out);
            }
            Err(InputError::Wired) => out.error = Some(NOT_PASTED.to_owned()),
            // Unlike a key, a paste that goes nowhere is said.
            Err(error) => out.error = Some(format!("paste failed: {error}")),
        }
    }

    fn report<H: Host>(
        &mut self,
        button: MouseButton,
        action: MouseAction,
        cell: (u16, u16),
        mods: Mods,
        host: &mut H,
        out: &mut Outcome,
    ) {
        self.reported_cell = Some(cell);
        let event = MouseEvent {
            button,
            action,
            column: cell.0,
            row: cell.1,
            mods,
        };
        if let Some(bytes) = encode_mouse(&event, host.mode(), 0) {
            match host.write(&bytes) {
                Ok(()) | Err(InputError::Closed | InputError::Wired) => {}
                Err(error) => out.error = Some(error.to_string()),
            }
        }
    }

    fn mouse<H: Host>(
        &mut self,
        input: MouseInput,
        view: &View,
        host: &mut H,
        now: Instant,
        out: &mut Outcome,
    ) {
        let hit = cell_at(&view.cell, view.pane, view.grid, input.x, input.y);
        let cell = (hit.col, hit.row);
        let reporting = host.mode().intersects(TermMode::MOUSE_MODE);
        // Shift takes the mouse back from a program that reads it.
        let for_program = reporting && !input.mods.shift;
        match input.kind {
            MouseKind::Down(button) if for_program => {
                self.reported |= button_bit(button);
                self.report(button, MouseAction::Press, cell, input.mods, host, out);
                // A click also takes an old highlight away.
                if button == MouseButton::Left && self.marked {
                    host.term(|term| term.selection = None);
                    out.redraw = true;
                }
            }
            MouseKind::Down(MouseButton::Left) => self.select(input, hit, host, out),
            MouseKind::Down(MouseButton::Right) if self.drag.is_none() => {
                match self.copy(host, out) {
                    Some(true) => {
                        host.term(|term| term.selection = None);
                        out.redraw = true;
                    }
                    Some(false) => {}
                    None => self.paste(host, out),
                }
            }
            MouseKind::Down(_) => {}
            MouseKind::Up(button) => {
                if self.reported & button_bit(button) != 0 {
                    self.reported &= !button_bit(button);
                    self.report(button, MouseAction::Release, cell, input.mods, host, out);
                } else if button == MouseButton::Left {
                    self.drag = None;
                    self.scroll_due = None;
                }
            }
            MouseKind::Move => {
                if self.drag.is_some() {
                    self.drag = Some((input.x, input.y));
                    self.drag_to(hit, host, out);
                    let outside = hit.above > 0 || hit.below > 0;
                    if outside && !host.mode().contains(TermMode::ALT_SCREEN) {
                        if self.scroll_due.is_none() {
                            self.scroll_due = now.checked_add(SCROLL_TICK);
                        }
                    } else {
                        self.scroll_due = None;
                    }
                    return;
                }
                let held = [MouseButton::Left, MouseButton::Middle, MouseButton::Right]
                    .into_iter()
                    .find(|&button| self.reported & button_bit(button) != 0);
                let button = match held {
                    Some(button) => button,
                    None if for_program => MouseButton::None,
                    None => return,
                };
                // Programs are told about cells, not about pixels.
                if self.reported_cell != Some(cell) {
                    self.report(button, MouseAction::Motion, cell, input.mods, host, out);
                }
            }
            MouseKind::Wheel { delta, lines } => {
                self.wheel(input, hit, i32::from(delta), lines, view, host, out);
            }
        }
    }

    fn select<H: Host>(
        &mut self,
        input: MouseInput,
        hit: CellHit,
        host: &mut H,
        out: &mut Outcome,
    ) {
        let count = self.clicks.press(self.rules, input.time, input.x, input.y);
        let ty = match count {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ if input.mods.alt => SelectionType::Block,
            _ => SelectionType::Simple,
        };
        let extend = input.mods.shift && count == 1;
        host.term(|term| {
            let point = point_at(term, hit);
            match &mut term.selection {
                Some(selection) if extend => selection.update(point, side(hit)),
                slot => *slot = Some(Selection::new(ty, point, side(hit))),
            }
        });
        self.drag = Some((input.x, input.y));
        self.marked = true;
        out.redraw = true;
    }

    fn drag_to<H: Host>(&mut self, hit: CellHit, host: &mut H, out: &mut Outcome) {
        let changed = host.term(|term| {
            let point = point_at(term, hit);
            term.selection.as_mut().is_some_and(|selection| {
                let before = selection.clone();
                selection.update(point, side(hit));
                *selection != before
            })
        });
        out.redraw |= changed == Some(true);
    }

    #[allow(clippy::too_many_arguments)] // The parts of one wheel message.
    fn wheel<H: Host>(
        &mut self,
        input: MouseInput,
        hit: CellHit,
        delta: i32,
        lines: u32,
        view: &View,
        host: &mut H,
        out: &mut Outcome,
    ) {
        // With Ctrl the wheel is the size of the text, away from the user for a
        // larger one. Also where the program reads the mouse: it never gets it.
        if input.mods.ctrl {
            out.zoom = self.zoom_notches.add(delta);
            return;
        }
        let mode = host.mode();
        let reporting = mode.intersects(TermMode::MOUSE_MODE);
        let towards = |steps: i32| {
            if steps > 0 {
                MouseButton::WheelUp
            } else {
                MouseButton::WheelDown
            }
        };
        if reporting && !input.mods.shift {
            let notches = self.wheel_notches.add(delta);
            for _ in 0..notches.unsigned_abs() {
                let cell = (hit.col, hit.row);
                self.report(
                    towards(notches),
                    MouseAction::Press,
                    cell,
                    input.mods,
                    host,
                    out,
                );
            }
            return;
        }
        // The system setting may ask for a page per notch (`u32::MAX`).
        let per_notch = i32::try_from(lines.min(u32::from(view.grid.1))).unwrap_or(0);
        if mode.contains(TermMode::ALT_SCREEN) {
            // No history here: a program that does not read the mouse gets
            // arrow keys, if it left alternate scroll on.
            if reporting || input.mods.shift {
                return;
            }
            let steps = self.wheel_lines.add(delta.saturating_mul(per_notch));
            let event = MouseEvent {
                button: towards(steps),
                action: MouseAction::Press,
                column: hit.col,
                row: hit.row,
                mods: input.mods,
            };
            let arrows = u8::try_from(steps.unsigned_abs()).unwrap_or(u8::MAX);
            if let Some(bytes) = encode_mouse(&event, mode, arrows) {
                match host.write(&bytes) {
                    Ok(()) | Err(InputError::Closed | InputError::Wired) => {}
                    Err(error) => out.error = Some(error.to_string()),
                }
            }
            return;
        }
        let steps = self.wheel_lines.add(delta.saturating_mul(per_notch));
        if steps != 0 {
            self.scroll(Scroll::Delta(steps), host, out);
            if self.drag.is_some() {
                self.drag_to(hit, host, out);
            }
        }
    }

    /// The mouse is gone: the program learns that its buttons are up.
    fn release_all<H: Host>(&mut self, host: &mut H, out: &mut Outcome) {
        self.drag = None;
        self.scroll_due = None;
        let cell = self.reported_cell.unwrap_or_default();
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            if self.reported & button_bit(button) != 0 {
                self.reported &= !button_bit(button);
                self.report(
                    button,
                    MouseAction::Release,
                    cell,
                    Mods::default(),
                    host,
                    out,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;
