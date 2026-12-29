//! The script of `dev pane --keys`: key presses, text and mouse actions that
//! enter the application where the Win32 layer would put them, after the state
//! of the keyboard has been read. Posted key messages carry no modifiers.
//!
//! Tokens are separated by spaces. `C-`, `S-` and `A-` before a key or a mouse
//! action hold Ctrl, Shift and Alt.
//!
//! | Token | Meaning |
//! |---|---|
//! | `Enter`, `Esc`, `Tab`, `Backspace`, `Space`, `Up`, `Down`, `Left`, `Right`, `Home`, `End`, `PageUp`, `PageDown`, `Insert`, `Delete`, `F1`..`F12`, `=`, `NumpadAdd`, `NumpadSubtract`, `Numpad0`, a letter or digit | a key press |
//! | `AltGr:ą` | the presses of AltGr and a letter of the Polish layout |
//! | `ctrl:down`, `ctrl:up` | the Ctrl key alone goes down or is let go, as for a pointer that rests on a link |
//! | `post:NAME` | posts the real message of an unmodified key to the window, `Alt` included: the only way through the Win32 reading of keys |
//! | `text:abc` | text without a key press; `\s` space, `\r`, `\n`, `\t`, `\\` |
//! | `click:C,R` `click2:C,R` `click3:C,R` `rclick:C,R` `mclick:C,R` | clicks on the cell in column `C`, row `R` |
//! | `drag:C,R-C,R` | left button down, move, up; rows outside the pane are allowed |
//! | `press:C,R` `move:C,R` `release:C,R` | the parts of a drag |
//! | `wheel:N@C,R` | `N` notches, positive away from the user |
//! | `wait:MS` | pause |
//! | `pane:N` | `dev grid` only: the cells of the following mouse tokens are those of pane `N`, counted from 0 |
//! | `focus:in`, `focus:out` | pretends the window gained or lost the keyboard focus, which it never does here |
//! | `snap` | records the view in the report |
//! | `served:N` | `dev workspace` only: waits until `N` requests of the control pipe have been answered; `--run-ms` bounds the wait |
//! | `events:N` | `dev workspace` only: waits until `N` events of hooks have been delivered to their panes; `--run-ms` bounds the wait |
//! | `untilask` | `dev workspace` only: waits until the focused pane shows a question; `--run-ms` bounds the wait |
//! | `untilcopy` | `dev workspace` only: waits until the dragged files are over a zone that copies, for 30 seconds at most; without one the run fails. A zone that is still being checked is none |
//! | `untilsend` | `dev workspace` only: as `untilcopy`, for a zone that sends the files through the pane |
//! | `untilsending:N` | `dev workspace` only: waits until at least `N` bytes of the send of the focused pane have been acknowledged, for 60 seconds at most |
//! | `untilsent` | `dev workspace` only: waits until no send runs in the focused pane, for 60 seconds at most |
//! | `sendwait:MS` | `dev workspace` only: every later send waits `MS` milliseconds for the far end where it would wait longer |
//! | `slowlook:MS` | `dev workspace` only: every later look for a copy, for a drag or a drop on the zone that copies, answers `MS` milliseconds late; so does the second look of a send, after its yes |
//! | `quit` | `dev workspace` only: ends the run now |
//!
//! `dev workspace` understands all of the above and, through
//! [`parse_workspace`], the tokens below. They take no `C-`, `S-` or `A-`. Its
//! `pane:N` is a pane of the visible tab, in reading order and counted from 0
//! as above; its `snap` also records the layout and the name that is being
//! typed; `text:` with `Enter` or `Esc` fills in a name that is edited in
//! place.
//!
//! | Token | Meaning |
//! |---|---|
//! | `cmd:ID` | a command of the application's table, such as `cmd:pane.split:right`, `cmd:tab.go:3` or `cmd:pane.color:#3d7dd8`; `ID` is printable ASCII and is looked up when the step runs |
//! | `win:N`, `tab:N` | the window and the tab of it that the following tokens are for, counted from 1 |
//! | `tabclick:N`, `tabclose:N` | a click on tab `N` of the tab bar, and closing it with the mouse: on its close mark when it shows one, with the middle button otherwise; counted from 1 |
//! | `tabnew` | a click on the button for a new tab |
//! | `find:PART` | a click on the search bar of the focused pane, on `field`, `older`, `newer` or `close` |
//! | `tabdbl:N`, `tabright:N` | a double click and a right click on tab `N`, counted from 1 |
//! | `tabhover:N`, `closehover:N` | moves the pointer onto tab `N` or onto its close mark, with no button down |
//! | `headerdbl:N`, `headerright:N` | a double click and a right click on the header of pane `N`, counted from 0 like `pane:N` |
//! | `leave` | the pointer leaves the window |
//! | `dragenter:C,R`, `dragover:C,R`, `drop:C,R` | files come over the window, move and are let go at the cell in column `C`, row `R`, with rows as for the mouse tokens; the files are those of `--drop-file`. They reach the application as those of a real drag do; no drag of the system is made |
//! | `dragleave` | the dragged files go away again |
//! | `winclose` | asks the window to close, as its close button and Alt+F4 do |
//! | `minimise`, `restore` | minimises the window and shows it again, without activating it either time |
//! | `menu:NAME` | records in the report how the items of the menu `NAME`, such as `menu:pane`, would look if it opened now; nothing opens |
//! | `choose:ID` | chooses the command `ID` in the popup menu recorded last: what a right click on a tab or header, the menu button or `cmd:pane.color` would have opened |
//! | `press:C,R@wK.P`, `move:C,R@wK.P`, `release:C,R@wK.P` | the parts of a drag whose pointer is over another window: at the cell of its pane `P` (counted from 0; `.P` may be left out for 0) of window `wK`, named as the snapshots name it, rows above the pane as for `press:`. The messages go to the window that is addressed, which holds the mouse, and that window is what is taken to be on top at that point |
//! | `press:C,R@none`, `move:C,R@none`, `release:C,R@none` | likewise with no window of the program on top at the pointer, which is at that cell of the addressed pane |
//! | `headerdrag:N-M@P` | drags the header of pane `N` onto pane `M`, both counted from 0 like `pane:N`; `P` is `center` (swap) or `left`, `right`, `up`, `down` (move beside that edge) |
//! | `divider:N:+C`, `divider:N:-C` | drags the `N`-th divider of the visible tab, counted from 1 in the order of `Solved::dividers`, by `C` cells: `+` is right or down |
//! | `alert:N:JSON` | `dev workspace` only: the input of a hook of Claude Code for the shown pane `N`, counted from 0, or for pane `pN` of the reports; `\s` stands for a space and `\|` separates several inputs, delivered in turn; `@MS` after the pane shifts their time, `*COUNT` delivers that many in all |
//! | `ticks:N` | `dev workspace` only: waits until the blinking tabs have changed `N` more times, counted from their next change; the run fails if nothing blinks for 10 seconds |
//! | `untilprompt`, `untilprompt:N` | `dev workspace` only: waits until the shell of every shown pane has marked `N` prompts (1 without `N`), for 30 seconds at most; without that the run fails |
//! | `untilnotice`, `untilnotice:N` | `dev workspace` only: waits until a shown pane has had `N` notifications of its programs (1 without `N`), for 30 seconds at most; without that the run fails |
//! | `untiltext:TEXT` | `dev workspace` only: waits until the screen of the focused pane holds `TEXT`, written as for `text:` (`\s` is a space); rows are joined, so that text that wraps is found. For 30 seconds at most; without it the run fails |
//! | `untilexit` | `dev workspace` only: waits until the program of the focused pane has ended, for 30 seconds at most; without that the run fails |
//!
//! The tokens for the tab bar, the headers and the dividers become the mouse
//! messages of the gesture, sent one a turn: a press, the moves (one for each
//! cell of a divider) and the release. The `drag:`, `press:`, `move:`,
//! `release:`, `mclick:` and `wheel:` tokens reach them too, as rows above a
//! pane are negative: row -1 is the middle of its header and row -2 that of the
//! tab bar if the pane is right below it; without a header row -1 is the bar.
//! Their column is where that column of the pane is, whatever the bar has there.

use t3k_core::input::{Mods, MouseButton};
use t3k_core::keys::Chord;
use t3k_core::model::{MAX_PANES, MAX_PANES_PER_TAB, Side, WindowId};

use crate::app::attention::ScriptPane;
use crate::app::event::{InputEvent, KeyStroke, MouseInput, MouseKind};
use crate::app::keyboard::vk;
use crate::frame::chrome::FindHit;

/// Lines per notch of the scripted wheel: the default of Windows, so that a
/// check does not depend on the settings of the machine.
const WHEEL_LINES: u32 = 3;
/// Apart in time, so that two tokens never make a double click.
const TOKEN_MS: u32 = 10_000;
/// Most cells a `divider:` moves at once.
const MAX_DRAG_CELLS: i32 = 1000;

/// A mouse message by the cell it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pointer {
    pub kind: MouseKind,
    pub col: i32,
    pub row: i32,
    /// Where in the cell: it decides whether a selection includes it.
    pub right_half: bool,
    pub mods: Mods,
    pub time: u32,
}

impl Pointer {
    /// The message, for cells of this size in a pane at the top left.
    pub fn event(&self, width: u32, height: u32) -> InputEvent {
        let (width, height) = (
            i32::try_from(width).unwrap_or(i32::MAX),
            i32::try_from(height).unwrap_or(i32::MAX),
        );
        let part = if self.right_half {
            width - 1 - width / 4
        } else {
            width / 4
        };
        InputEvent::Mouse(MouseInput {
            kind: self.kind,
            x: self.col.saturating_mul(width).saturating_add(part),
            y: self.row.saturating_mul(height).saturating_add(height / 2),
            mods: self.mods,
            time: self.time,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Keys(Vec<InputEvent>),
    Mouse(Vec<Pointer>),
    Post {
        vk: u16,
        extended: bool,
        /// Sent as `WM_SYSKEYDOWN`, like Alt and F10.
        system: bool,
    },
    Wait(u32),
    Pane(usize),
    Focus(bool),
    Snap,
}

/// Where `headerdrag:` lets go of the header, on the target pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropPlace {
    /// The two panes change places.
    Center,
    /// The dragged pane moves to this side of the target.
    Edge(Side),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragAct {
    Enter,
    Over,
    Drop,
}

/// A part of the chrome that a token names by a number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromePart {
    /// Counted from 1.
    Tab(usize),
    /// The close mark of a tab, counted from 1.
    Close(usize),
    /// The header of a pane, counted from 0.
    Header(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointAct {
    DoubleClick,
    RightClick,
    /// A move with no button down.
    Hover,
}

/// One step of a `dev workspace` script. `time` is that of the mouse messages
/// the step makes, as in [`Pointer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceStep {
    /// What `dev pane` and `dev grid` understand too.
    Input(Step),
    /// What Windows sends as the logon session ends, posted to the window: it
    /// ends, or, with `false`, goes on after all.
    EndSession(bool),
    /// The name of a command, not looked up yet.
    Command(String),
    /// Waiting until this many requests have been answered.
    Served(u64),
    /// Waiting until this many events of hooks have been delivered.
    Events(u64),
    /// Waiting until the focused pane shows a question.
    Asked,
    /// Waiting until the drag is on a zone that sends through the pane.
    SendOffered,
    /// Waiting until this many bytes of the send of the focused pane have been
    /// acknowledged.
    Sending(u64),
    /// Waiting until no send runs in the focused pane.
    Sent,
    /// Every send from now on waits this many milliseconds for the far end.
    SendWait(u32),
    /// Waiting until the drag is on a zone that copies.
    CopyOffered,
    /// From here on every look for a copy answers this many milliseconds late.
    SlowLook(u32),
    /// An event of a hook of Claude Code for a pane, see
    /// [`App::script_alert`](crate::app::App::script_alert).
    Alert {
        pane: ScriptPane,
        offset_ms: i64,
        count: u32,
        inputs: Vec<String>,
    },
    /// Waiting until the blinking tabs have changed this many more times, counted
    /// from their next change.
    Ticks(u32),
    /// Waiting until the shell of every shown pane has begun this many prompts.
    Prompted(u32),
    /// Waiting until a shown pane has had this many notifications of its program.
    Noticed(u32),
    /// Waiting until the program of the focused pane has ended.
    Exited,
    /// Until this text is on the screen of the focused pane.
    TextShown(String),
    /// The end of the run.
    Quit,
    /// The title of a menu, not looked up yet.
    Menu(String),
    /// The name of a command of the last recorded popup, not looked up yet.
    Choose(String),
    /// Counted from 1.
    Window(usize),
    /// Counted from 1, within the window.
    Tab(usize),
    /// A click on this tab of the bar, counted from 1.
    TabClick { tab: usize, time: u32 },
    /// Closing this tab with the mouse, counted from 1.
    TabClose { tab: usize, time: u32 },
    /// A click on the button for a new tab.
    TabNew { time: u32 },
    /// A click on a part of the search bar of the focused pane.
    Find { part: FindHit, time: u32 },
    /// A mouse action without an effect of its own on a part of the chrome.
    Point {
        at: ChromePart,
        act: PointAct,
        time: u32,
    },
    /// The pointer leaves the window.
    Leave,
    /// A part of a drag whose pointer is not over the window that holds the
    /// mouse: at a cell of a pane of another one, counted from 0, or with no
    /// window of the program on top.
    Across {
        pointer: Pointer,
        there: Option<(WindowId, usize)>,
    },
    /// What files dragged over the window do, at a cell of the pane that the
    /// mouse tokens are for.
    Drag { act: DragAct, col: i32, row: i32 },
    /// The dragged files go away.
    DragLeave,
    /// A request to close the window.
    CloseWindow,
    /// The window minimised (`true`) or shown again.
    Minimise(bool),
    /// The header of pane `from` dropped on pane `onto`, both counted from 0
    /// in the reading order of the visible tab.
    HeaderDrag {
        from: usize,
        onto: usize,
        place: DropPlace,
        time: u32,
    },
    /// The divider `number` of the visible tab, counted from 1, dragged by
    /// `cells` cells: positive is right or down. Never zero.
    Divider {
        number: usize,
        cells: i32,
        time: u32,
    },
}

const fn held(shift: bool, ctrl: bool, alt: bool) -> Mods {
    Mods {
        shift,
        ctrl,
        alt,
        win: false,
    }
}

fn stroke(vk: u16, mods: Mods, text: &str, unshifted: char, extended: bool) -> InputEvent {
    InputEvent::Key(KeyStroke {
        vk,
        extended,
        count: 1,
        mods,
        text: text.encode_utf16().collect(),
        unshifted: u32::from(unshifted),
        ..KeyStroke::default()
    })
}

/// A press of the key a shortcut calls `name`, which types `typed`; with Ctrl
/// Windows makes no text of it.
fn chord_key(name: &str, mods: Mods, typed: &str) -> Option<InputEvent> {
    let key = Chord::parse(name).ok()?.vk;
    let text = if mods.ctrl { "" } else { typed };
    let unshifted = typed.chars().next()?;
    Some(stroke(key, mods, text, unshifted, false))
}

/// A press of the key called `name`, with the text Windows would make of it.
fn key(name: &str, mods: Mods) -> Option<InputEvent> {
    let named = |key, text: &str| Some(stroke(key, mods, text, '\0', false));
    let navigation = |key| Some(stroke(key, mods, "", '\0', true));
    match name {
        "Enter" => named(vk::RETURN, if mods.ctrl { "\n" } else { "\r" }),
        "Esc" => named(vk::ESCAPE, "\x1b"),
        "Tab" => named(vk::TAB, "\t"),
        "Backspace" => named(vk::BACK, if mods.ctrl { "\x7f" } else { "\x08" }),
        "Space" => Some(stroke(vk::SPACE, mods, " ", ' ', false)),
        "Up" => navigation(vk::UP),
        "Down" => navigation(vk::DOWN),
        "Left" => navigation(vk::LEFT),
        "Right" => navigation(vk::RIGHT),
        "Home" => navigation(vk::HOME),
        "End" => navigation(vk::END),
        "PageUp" => navigation(vk::PRIOR),
        "PageDown" => navigation(vk::NEXT),
        "Insert" => navigation(vk::INSERT),
        "Delete" => navigation(vk::DELETE),
        // The keys of the zoom shortcuts, under the names the settings give them.
        "=" => chord_key(name, mods, "="),
        "NumpadAdd" => chord_key(name, mods, "+"),
        "NumpadSubtract" => chord_key(name, mods, "-"),
        "Numpad0" => chord_key(name, mods, "0"),
        _ => {
            if let Some(number) = name.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
                return (1..=12)
                    .contains(&number)
                    .then(|| stroke(vk::F1 + number - 1, mods, "", '\0', false));
            }
            let mut chars = name.chars();
            let ch = chars.next().filter(char::is_ascii_alphanumeric)?;
            if chars.next().is_some() {
                return None;
            }
            let code = ch.to_ascii_uppercase() as u8;
            let text = if mods.ctrl && !mods.alt && ch.is_ascii_alphabetic() {
                char::from(code & 0x1F).to_string()
            } else if mods.shift {
                ch.to_ascii_uppercase().to_string()
            } else {
                ch.to_ascii_lowercase().to_string()
            };
            Some(stroke(
                u16::from(code),
                mods,
                &text,
                ch.to_ascii_lowercase(),
                false,
            ))
        }
    }
}

/// What a Polish keyboard sends for a letter typed with AltGr: a made-up left
/// Ctrl, the right Alt, then the key with Ctrl and Alt held.
fn altgr(letter: char) -> Option<Vec<InputEvent>> {
    let lower = letter.to_lowercase().next()?;
    let base = match lower {
        'ą' => 'a',
        'ć' => 'c',
        'ę' => 'e',
        'ł' => 'l',
        'ń' => 'n',
        'ó' => 'o',
        'ś' => 's',
        'ź' => 'x',
        'ż' => 'z',
        _ => return None,
    };
    let mods = held(lower != letter, true, true);
    let both = held(false, true, true);
    Some(vec![
        stroke(vk::CONTROL, held(false, true, false), "", '\0', false),
        stroke(vk::MENU, both, "", '\0', true),
        stroke(
            u16::from(base.to_ascii_uppercase() as u8),
            mods,
            &letter.to_string(),
            base,
            false,
        ),
    ])
}

/// `\s`, `\r`, `\n`, `\t`, `\e` and `\\`; anything else stays as written.
pub fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('r') => out.push('\r'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('e') => out.push('\x1b'),
            Some('\\') => out.push('\\'),
            other => {
                out.push('\\');
                out.extend(other);
            }
        }
    }
    out
}

fn cell(text: &str) -> Option<(i32, i32)> {
    let (col, row) = text.split_once(',')?;
    Some((col.parse().ok()?, row.parse().ok()?))
}

fn mouse(name: &str, argument: &str, mods: Mods, time: u32) -> Option<Vec<Pointer>> {
    let at = |kind, (col, row): (i32, i32), right_half| Pointer {
        kind,
        col,
        row,
        right_half,
        mods,
        time,
    };
    let clicks = |button, count: usize, place| {
        // Shift+click extends to the cell, so that it is included.
        let pair = [
            at(MouseKind::Down(button), place, mods.shift),
            at(MouseKind::Up(button), place, mods.shift),
        ];
        pair.repeat(count)
    };
    let left = MouseButton::Left;
    Some(match name {
        "click" => clicks(left, 1, cell(argument)?),
        "click2" => clicks(left, 2, cell(argument)?),
        "click3" => clicks(left, 3, cell(argument)?),
        "rclick" => clicks(MouseButton::Right, 1, cell(argument)?),
        "mclick" => clicks(MouseButton::Middle, 1, cell(argument)?),
        "press" => vec![at(MouseKind::Down(left), cell(argument)?, false)],
        "move" => vec![at(MouseKind::Move, cell(argument)?, true)],
        "release" => vec![at(MouseKind::Up(left), cell(argument)?, true)],
        "drag" => {
            // The `-` between the cells follows a digit; a sign does not.
            let split = argument
                .match_indices('-')
                .map(|(index, _)| index)
                .find(|&index| argument[..index].ends_with(|c: char| c.is_ascii_digit()))?;
            let (from, to) = (cell(&argument[..split])?, cell(&argument[split + 1..])?);
            let forwards = (to.1, to.0) >= (from.1, from.0);
            vec![
                at(MouseKind::Down(left), from, !forwards),
                at(MouseKind::Move, to, forwards),
                at(MouseKind::Up(left), to, forwards),
            ]
        }
        "wheel" => {
            let (notches, place) = argument.split_once('@')?;
            let delta = notches.parse::<i16>().ok()?.checked_mul(120)?;
            let kind = MouseKind::Wheel {
                delta,
                lines: WHEEL_LINES,
            };
            vec![at(kind, cell(place)?, false)]
        }
        _ => return None,
    })
}

/// The modifiers in front of a token and what follows them.
fn modifiers(token: &str) -> (Mods, &str) {
    let mut mods = Mods::default();
    let mut rest = token;
    loop {
        if let Some(after) = rest.strip_prefix("C-") {
            (mods.ctrl, rest) = (true, after);
        } else if let Some(after) = rest.strip_prefix("S-") {
            (mods.shift, rest) = (true, after);
        } else if let Some(after) = rest.strip_prefix("A-") {
            (mods.alt, rest) = (true, after);
        } else {
            break;
        }
    }
    (mods, rest)
}

fn step(token: &str, time: u32) -> Option<Step> {
    let (mods, rest) = modifiers(token);
    if rest == "snap" {
        return Some(Step::Snap);
    }
    let Some((name, argument)) = rest.split_once(':') else {
        return key(rest, mods).map(|event| Step::Keys(vec![event]));
    };
    match name {
        "post" => post(argument),
        "ctrl" => ctrl_key(argument).map(|event| Step::Keys(vec![event])),
        "wait" => argument.parse().ok().map(Step::Wait),
        "pane" => argument.parse().ok().map(Step::Pane),
        "focus" => match argument {
            "in" => Some(Step::Focus(true)),
            "out" => Some(Step::Focus(false)),
            _ => None,
        },
        "text" => Some(Step::Keys(
            unescape(argument)
                .encode_utf16()
                .map(|unit| InputEvent::Text { unit, repeat: 1 })
                .collect(),
        )),
        "AltGr" => {
            let mut events = Vec::new();
            for letter in argument.chars() {
                events.extend(altgr(letter)?);
            }
            Some(Step::Keys(events))
        }
        _ => mouse(name, argument, mods, time).map(Step::Mouse),
    }
}

/// The Ctrl key going `down` or `up`.
fn ctrl_key(way: &str) -> Option<InputEvent> {
    let stroke = |mods| KeyStroke {
        vk: vk::CONTROL,
        count: 1,
        mods,
        ..KeyStroke::default()
    };
    match way {
        "down" => Some(InputEvent::Key(stroke(held(false, true, false)))),
        "up" => Some(InputEvent::KeyUp(stroke(Mods::default()))),
        _ => None,
    }
}

fn post(name: &str) -> Option<Step> {
    let (vk, extended) = match name {
        "Alt" => (vk::MENU, false),
        _ => match key(name, Mods::default())? {
            InputEvent::Key(stroke) => (stroke.vk, stroke.extended),
            _ => return None,
        },
    };
    Some(Step::Post {
        vk,
        extended,
        system: vk == vk::MENU || vk == vk::F1 + 9,
    })
}

/// The tokens of a script, each with the time of its mouse messages.
fn tokens(script: &str) -> impl Iterator<Item = (&str, u32)> {
    script
        .split_whitespace()
        .zip(1u32..)
        .map(|(token, index)| (token, index.wrapping_mul(TOKEN_MS)))
}

pub fn parse(script: &str) -> Result<Vec<Step>, String> {
    tokens(script)
        .map(|(token, time)| {
            step(token, time).ok_or_else(|| format!("--keys: not understood: '{token}'"))
        })
        .collect()
}

/// A number of digits only, within `min..=max`.
fn index(text: &str, min: usize, max: usize) -> Option<usize> {
    // `str::parse` alone would accept a leading `+`.
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| (min..=max).contains(n))
}

/// `N-M@PLACE` of `headerdrag:`.
fn header_drag(argument: &str, time: u32) -> Option<WorkspaceStep> {
    let (panes, place) = argument.split_once('@')?;
    let (from, onto) = panes.split_once('-')?;
    let pane = |text| index(text, 0, MAX_PANES_PER_TAB - 1);
    let place = match place {
        "center" => DropPlace::Center,
        "left" => DropPlace::Edge(Side::Left),
        "right" => DropPlace::Edge(Side::Right),
        "up" => DropPlace::Edge(Side::Up),
        "down" => DropPlace::Edge(Side::Down),
        _ => return None,
    };
    Some(WorkspaceStep::HeaderDrag {
        from: pane(from)?,
        onto: pane(onto)?,
        place,
        time,
    })
}

/// `N:+C` or `N:-C` of `divider:`.
fn divider(argument: &str, time: u32) -> Option<WorkspaceStep> {
    let (number, delta) = argument.split_once(':')?;
    // A tab of `n` panes has at most `n - 1` dividers.
    let number = index(number, 1, MAX_PANES_PER_TAB - 1)?;
    // The sign is required: the number is a distance, not a position.
    if !delta.starts_with(['+', '-']) {
        return None;
    }
    let cells = delta
        .parse::<i32>()
        .ok()
        .filter(|&cells| cells != 0 && (-MAX_DRAG_CELLS..=MAX_DRAG_CELLS).contains(&cells))?;
    Some(WorkspaceStep::Divider {
        number,
        cells,
        time,
    })
}

/// The step of a token that points at the numbered tab or header.
fn point(name: &str, number: usize, time: u32) -> Option<WorkspaceStep> {
    let (at, act) = match name {
        "tabdbl" => (ChromePart::Tab(number), PointAct::DoubleClick),
        "tabright" => (ChromePart::Tab(number), PointAct::RightClick),
        "tabhover" => (ChromePart::Tab(number), PointAct::Hover),
        "closehover" => (ChromePart::Close(number), PointAct::Hover),
        "headerdbl" => (ChromePart::Header(number), PointAct::DoubleClick),
        "headerright" => (ChromePart::Header(number), PointAct::RightClick),
        _ => return None,
    };
    Some(WorkspaceStep::Point { at, act, time })
}

/// `C,R@wK.P` or `C,R@none` of `press:`, `move:` and `release:`.
fn across(name: &str, argument: &str, time: u32) -> Option<WorkspaceStep> {
    let (cell, place) = argument.split_once('@')?;
    let there = match place {
        "none" => None,
        _ => {
            let (window, pane) = place.split_once('.').unwrap_or((place, "0"));
            let pane = index(pane, 0, MAX_PANES_PER_TAB - 1)?;
            Some((window.parse().ok()?, pane))
        }
    };
    let pointer = *mouse(name, cell, Mods::default(), time)?.first()?;
    Some(WorkspaceStep::Across { pointer, there })
}

/// A token of the language of `dev workspace`. The error says what was
/// expected instead.
fn workspace_step(token: &str, time: u32) -> Result<WorkspaceStep, String> {
    let (mods, rest) = modifiers(token);
    let (name, argument) = match rest.split_once(':') {
        Some((name, argument)) => (name, Some(argument)),
        None => (rest, None),
    };
    // Every tab holds a pane, so there are no more tabs or windows than panes.
    let open = |text| index(text, 1, MAX_PANES);
    let (parsed, expected) = match name {
        "cmd" => (
            argument
                .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_graphic()))
                .map(|id| WorkspaceStep::Command(id.to_owned())),
            "cmd:ID, the ID in printable ASCII without spaces".to_owned(),
        ),
        "served" => (
            argument
                .and_then(|n| n.parse().ok())
                .map(WorkspaceStep::Served),
            "served:N with N a number".to_owned(),
        ),
        "events" => (
            argument
                .and_then(|n| n.parse().ok())
                .map(WorkspaceStep::Events),
            "events:N with N a number".to_owned(),
        ),
        "untilask" => (
            argument.is_none().then_some(WorkspaceStep::Asked),
            "untilask without an argument".to_owned(),
        ),
        "untilcopy" => (
            argument.is_none().then_some(WorkspaceStep::CopyOffered),
            "untilcopy without an argument".to_owned(),
        ),
        "untilsend" => (
            argument.is_none().then_some(WorkspaceStep::SendOffered),
            "untilsend without an argument".to_owned(),
        ),
        "untilsending" => (
            argument
                .and_then(|n| n.parse().ok())
                .map(WorkspaceStep::Sending),
            "untilsending:N with N a number of bytes".to_owned(),
        ),
        "untilsent" => (
            argument.is_none().then_some(WorkspaceStep::Sent),
            "untilsent without an argument".to_owned(),
        ),
        "sendwait" => (
            argument
                .and_then(|n| n.parse().ok().filter(|&n| n > 0))
                .map(WorkspaceStep::SendWait),
            "sendwait:MS with MS a number of milliseconds above 0".to_owned(),
        ),
        "slowlook" => (
            argument
                .and_then(|argument| argument.parse().ok())
                .map(WorkspaceStep::SlowLook),
            "slowlook:MS with MS a number of milliseconds".to_owned(),
        ),
        "alert" => (
            argument.and_then(alert),
            "alert:[p]N[@MS][*COUNT]:JSON, with \\s for a space and | between several inputs"
                .to_owned(),
        ),
        "untilprompt" => (
            argument
                .map_or(Some(1), |n| n.parse().ok().filter(|&n| n > 0))
                .map(WorkspaceStep::Prompted),
            "untilprompt or untilprompt:N with N a number above 0".to_owned(),
        ),
        "untilnotice" => (
            argument
                .map_or(Some(1), |n| n.parse().ok().filter(|&n| n > 0))
                .map(WorkspaceStep::Noticed),
            "untilnotice or untilnotice:N with N a number above 0".to_owned(),
        ),
        "untilexit" => (
            argument.is_none().then_some(WorkspaceStep::Exited),
            "untilexit without an argument".to_owned(),
        ),
        "untiltext" => (
            argument
                .map(unescape)
                .filter(|text| !text.is_empty())
                .map(WorkspaceStep::TextShown),
            "untiltext:TEXT, with \\s for a space".to_owned(),
        ),
        "ticks" => (
            argument
                .and_then(|n| n.parse().ok())
                .filter(|n| (1..=MAX_TICKS).contains(n))
                .map(WorkspaceStep::Ticks),
            format!("ticks:N with N from 1 to {MAX_TICKS}"),
        ),
        "find" => (
            argument.and_then(|part| {
                let part = match part {
                    "field" => FindHit::Field,
                    "older" => FindHit::Older,
                    "newer" => FindHit::Newer,
                    "close" => FindHit::Close,
                    _ => return None,
                };
                Some(WorkspaceStep::Find { part, time })
            }),
            "find:PART with PART field, older, newer or close".to_owned(),
        ),
        "endsession" => (
            match argument {
                None => Some(WorkspaceStep::EndSession(true)),
                Some("cancel") => Some(WorkspaceStep::EndSession(false)),
                Some(_) => None,
            },
            "endsession or endsession:cancel".to_owned(),
        ),
        "quit" => (
            argument.is_none().then_some(WorkspaceStep::Quit),
            "quit without an argument".to_owned(),
        ),
        "choose" => (
            argument
                .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_graphic()))
                .map(|id| WorkspaceStep::Choose(id.to_owned())),
            "choose:ID, the ID in printable ASCII without spaces".to_owned(),
        ),
        "menu" => (
            argument
                .filter(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphabetic()))
                .map(|name| WorkspaceStep::Menu(name.to_owned())),
            "menu:NAME, the title of a menu in ASCII letters".to_owned(),
        ),
        "win" => (
            argument.and_then(open).map(WorkspaceStep::Window),
            format!("win:N with N from 1 to {MAX_PANES}"),
        ),
        "tab" => (
            argument.and_then(open).map(WorkspaceStep::Tab),
            format!("tab:N with N from 1 to {MAX_PANES}"),
        ),
        "tabclick" => (
            argument
                .and_then(open)
                .map(|tab| WorkspaceStep::TabClick { tab, time }),
            format!("tabclick:N with N from 1 to {MAX_PANES}"),
        ),
        "tabclose" => (
            argument
                .and_then(open)
                .map(|tab| WorkspaceStep::TabClose { tab, time }),
            format!("tabclose:N with N from 1 to {MAX_PANES}"),
        ),
        "tabnew" => (
            argument.is_none().then_some(WorkspaceStep::TabNew { time }),
            "tabnew without an argument".to_owned(),
        ),
        "tabdbl" | "tabright" | "tabhover" | "closehover" => (
            argument
                .and_then(open)
                .and_then(|tab| point(name, tab, time)),
            format!("{name}:N with N from 1 to {MAX_PANES}"),
        ),
        "headerdbl" | "headerright" => (
            argument
                .and_then(|text| index(text, 0, MAX_PANES_PER_TAB - 1))
                .and_then(|pane| point(name, pane, time)),
            format!("{name}:N with N from 0 to {}", MAX_PANES_PER_TAB - 1),
        ),
        "press" | "move" | "release" if argument.is_some_and(|text| text.contains('@')) => (
            argument.and_then(|argument| across(name, argument, time)),
            format!("{name}:C,R@wK, {name}:C,R@wK.P or {name}:C,R@none"),
        ),
        "leave" => (
            argument.is_none().then_some(WorkspaceStep::Leave),
            "leave without an argument".to_owned(),
        ),
        "dragenter" | "dragover" | "drop" => (
            argument.and_then(cell).map(|(col, row)| {
                let act = match name {
                    "dragenter" => DragAct::Enter,
                    "dragover" => DragAct::Over,
                    _ => DragAct::Drop,
                };
                WorkspaceStep::Drag { act, col, row }
            }),
            format!("{name}:C,R, a column and a row"),
        ),
        "dragleave" => (
            argument.is_none().then_some(WorkspaceStep::DragLeave),
            "dragleave without an argument".to_owned(),
        ),
        "winclose" => (
            argument.is_none().then_some(WorkspaceStep::CloseWindow),
            "winclose without an argument".to_owned(),
        ),
        "minimise" | "restore" => (
            argument
                .is_none()
                .then_some(WorkspaceStep::Minimise(name == "minimise")),
            format!("{name} without an argument"),
        ),
        "headerdrag" => (
            argument.and_then(|argument| header_drag(argument, time)),
            format!(
                "headerdrag:N-M@center|left|right|up|down with panes from 0 to {}",
                MAX_PANES_PER_TAB - 1
            ),
        ),
        "divider" => (
            argument.and_then(|argument| divider(argument, time)),
            format!(
                "divider:N:+C or divider:N:-C with N from 1 to {} and C from 1 to \
                 {MAX_DRAG_CELLS}",
                MAX_PANES_PER_TAB - 1
            ),
        ),
        _ => {
            return step(token, time).map(WorkspaceStep::Input).ok_or_else(|| {
                format!("--keys: not understood: '{token}': expected a key or a script token")
            });
        }
    };
    match parsed {
        _ if mods != Mods::default() => Err(format!(
            "--keys: '{token}': expected {name} without C-, S- or A-"
        )),
        Some(step) => Ok(step),
        None => Err(format!("--keys: '{token}': expected {expected}")),
    }
}

/// The most phases a script waits for, and events one token delivers.
const MAX_TICKS: u32 = 1000;
const MAX_ALERTS: u32 = 10_000;

/// The argument of `alert:`: `[p]N[@MS][*COUNT]:JSON[|JSON...]`. Without a
/// count every input is delivered once; a count that would leave one out is
/// refused.
fn alert(argument: &str) -> Option<WorkspaceStep> {
    let (target, inputs) = argument.split_once(':')?;
    let (target, count) = match target.split_once('*') {
        Some((target, count)) => (target, Some(count.parse().ok()?)),
        None => (target, None),
    };
    let (target, offset_ms) = match target.split_once('@') {
        Some((target, offset)) => (target, offset.parse().ok()?),
        None => (target, 0),
    };
    let pane = match target.strip_prefix('p') {
        Some(id) => ScriptPane::Id(id.parse().ok()?),
        None => ScriptPane::Place(target.parse().ok()?),
    };
    let inputs: Vec<String> = inputs
        .split('|')
        .map(|input| input.replace("\\s", " "))
        .collect();
    let least = u32::try_from(inputs.len()).ok()?;
    let count = count.unwrap_or(least);
    let valid =
        (least..=MAX_ALERTS).contains(&count) && inputs.iter().all(|input| !input.is_empty());
    valid.then_some(WorkspaceStep::Alert {
        pane,
        offset_ms,
        count,
        inputs,
    })
}

/// The script of `dev workspace`: everything [`parse`] reads, and the tokens
/// for commands, tabs, windows and what the mouse does outside the panes.
pub fn parse_workspace(script: &str) -> Result<Vec<WorkspaceStep>, String> {
    tokens(script)
        .map(|(token, time)| workspace_step(token, time))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(script: &str) -> Vec<KeyStroke> {
        parse(script)
            .expect("valid")
            .into_iter()
            .flat_map(|step| match step {
                Step::Keys(events) => events,
                other => panic!("not keys: {other:?}"),
            })
            .map(|event| match event {
                InputEvent::Key(stroke) => stroke,
                other => panic!("not a key: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn keys_carry_their_modifiers_and_text() {
        let strokes = keys("S-Enter C-S-v A-v C-Backspace F5 AltGr:Ł");
        let summary: Vec<_> = strokes
            .iter()
            .map(|s| {
                (
                    s.vk,
                    (s.mods.shift, s.mods.ctrl, s.mods.alt),
                    String::from_utf16_lossy(&s.text),
                )
            })
            .collect();
        let expected = |vk: u16, mods, text: &str| (vk, mods, text.to_owned());
        assert_eq!(
            summary,
            [
                expected(vk::RETURN, (true, false, false), "\r"),
                expected(0x56, (true, true, false), "\x16"),
                expected(0x56, (false, false, true), "v"),
                expected(vk::BACK, (false, true, false), "\x7f"),
                expected(vk::F1 + 4, (false, false, false), ""),
                expected(vk::CONTROL, (false, true, false), ""),
                expected(vk::MENU, (false, true, true), ""),
                expected(0x4C, (true, true, true), "Ł"),
            ]
        );
    }

    #[test]
    fn text_waits_and_snaps() {
        assert_eq!(
            parse(r"text:a\sb\r wait:250 snap pane:3 focus:in").expect("valid"),
            [
                Step::Keys(
                    "a b\r"
                        .encode_utf16()
                        .map(|unit| InputEvent::Text { unit, repeat: 1 })
                        .collect()
                ),
                Step::Wait(250),
                Step::Snap,
                Step::Pane(3),
                Step::Focus(true),
            ]
        );
        assert_eq!(unescape(r"a\e[\\x\q\"), "a\x1b[\\x\\q\\");
    }

    #[test]
    fn mouse_actions_are_cells() {
        let steps = parse("drag:2,3-20,-2 S-click2:1,1 wheel:-3@4,5").expect("valid");
        let [Step::Mouse(drag), Step::Mouse(clicks), Step::Mouse(wheel)] = steps.as_slice() else {
            panic!("three mouse steps: {steps:?}");
        };
        // Backwards: from the far side of the first cell to the near side of
        // the last.
        assert_eq!(
            drag.iter()
                .map(|p| (p.col, p.row, p.right_half))
                .collect::<Vec<_>>(),
            [(2, 3, true), (20, -2, false), (20, -2, false)]
        );
        assert_eq!(clicks.len(), 4);
        assert!(clicks.iter().all(|p| p.mods.shift && p.time == 20_000));
        assert_eq!(
            wheel[0].kind,
            MouseKind::Wheel {
                delta: -360,
                lines: 3
            }
        );
        let InputEvent::Mouse(input) = drag[0].event(9, 18) else {
            panic!("a mouse event");
        };
        assert_eq!((input.x, input.y), (2 * 9 + 6, 3 * 18 + 9));
    }

    #[test]
    fn posted_keys_know_the_system_ones() {
        let steps = parse("post:a post:F10 post:Alt post:Up").expect("valid");
        let post = |vk, extended, system| Step::Post {
            vk,
            extended,
            system,
        };
        assert_eq!(
            steps,
            [
                post(0x41, false, false),
                post(vk::F1 + 9, false, true),
                post(vk::MENU, false, true),
                post(vk::UP, true, false),
            ]
        );
    }

    /// Scripts of the tests above and of the checks run by hand.
    const OLD_SCRIPTS: &[&str] = &[
        "S-Enter C-S-v A-v C-Backspace F5 AltGr:Ł",
        r"text:a\sb\r wait:250 snap pane:3 focus:in focus:out",
        "drag:2,3-20,-2 S-click2:1,1 wheel:-3@4,5",
        "press:1,1 move:2,1 release:2,1 click:0,0 click3:4,2 rclick:1,1 mclick:1,1",
        "post:a post:F10 post:Alt post:Up",
        "a Enter Tab C-S-e A-Right C-snap",
    ];

    #[test]
    fn a_workspace_script_reads_every_older_script_the_same() {
        for script in OLD_SCRIPTS {
            let old: Vec<_> = parse(script)
                .expect(script)
                .into_iter()
                .map(WorkspaceStep::Input)
                .collect();
            assert_eq!(parse_workspace(script).expect(script), old, "{script}");
        }
        assert_eq!(parse_workspace("  "), Ok(Vec::new()));
    }

    #[test]
    fn the_new_tokens_are_not_part_of_the_older_language() {
        for script in [
            "cmd:tab.new",
            "menu:pane",
            "choose:pane.color:red",
            "win:1",
            "tab:1",
            "tabclick:1",
            "tabclose:1",
            "tabnew",
            "headerdrag:0-1@center",
            "divider:1:+1",
            "dragenter:1,1",
            "dragover:1,1",
            "drop:1,1",
            "dragleave",
            "untilask",
            "untilcopy",
            "slowlook:1",
        ] {
            assert!(parse(script).is_err(), "{script}");
            assert!(parse_workspace(script).is_ok(), "{script}");
        }
    }

    #[test]
    fn a_request_to_close_the_window_takes_nothing() {
        assert_eq!(
            parse_workspace("winclose"),
            Ok(vec![WorkspaceStep::CloseWindow])
        );
        assert!(parse_workspace("winclose:1").is_err());
        assert!(parse_workspace("C-winclose").is_err());
        assert!(parse("winclose").is_err());
    }

    #[test]
    fn alert_tokens_name_a_pane_a_time_a_count_and_inputs() {
        assert_eq!(
            parse_workspace(r#"alert:1:{"a":"b\sc"} alert:p7@-5*3:x|y ticks:2"#),
            Ok(vec![
                WorkspaceStep::Alert {
                    pane: ScriptPane::Place(1),
                    offset_ms: 0,
                    count: 1,
                    inputs: vec![r#"{"a":"b c"}"#.to_owned()],
                },
                WorkspaceStep::Alert {
                    pane: ScriptPane::Id(7),
                    offset_ms: -5,
                    count: 3,
                    inputs: vec!["x".to_owned(), "y".to_owned()],
                },
                WorkspaceStep::Ticks(2),
            ])
        );
        assert_eq!(
            parse_workspace(r"alert:0:x|y|z untilprompt untilprompt:2 untilexit untiltext:a\sb$"),
            Ok(vec![
                WorkspaceStep::Alert {
                    pane: ScriptPane::Place(0),
                    offset_ms: 0,
                    count: 3,
                    inputs: ["x", "y", "z"].map(str::to_owned).to_vec(),
                },
                WorkspaceStep::Prompted(1),
                WorkspaceStep::Prompted(2),
                WorkspaceStep::Exited,
                WorkspaceStep::TextShown("a b$".to_owned()),
            ])
        );
        for bad in [
            "alert",
            "alert:1",
            "alert:x:a",
            "alert:1:",
            "alert:1:a|",
            "alert:1*0:a",
            "alert:1*2:x|y|z",
            "untilprompt:0",
            "untilexit:1",
            "untiltext",
            "untiltext:",
            "alert:1@:a",
            "ticks",
            "ticks:0",
            "ticks:1001",
        ] {
            assert!(parse_workspace(bad).is_err(), "{bad}");
        }
        assert!(parse("ticks:1").is_err());
    }

    #[test]
    fn the_window_is_minimised_and_restored_by_name() {
        assert_eq!(
            parse_workspace("minimise restore"),
            Ok(vec![
                WorkspaceStep::Minimise(true),
                WorkspaceStep::Minimise(false)
            ])
        );
        assert!(parse_workspace("minimise:1").is_err());
        assert!(parse("restore").is_err());
    }

    #[test]
    fn workspace_tokens_name_commands_and_targets() {
        assert_eq!(
            parse_workspace(
                "cmd:pane.split:right cmd:tab.go:3 cmd:pane.color:#3d7dd8 \
                 win:2 tab:1 tab:256 tabclick:2 tabclose:3 tabnew pane:1 snap"
            )
            .expect("valid"),
            [
                WorkspaceStep::Command("pane.split:right".to_owned()),
                WorkspaceStep::Command("tab.go:3".to_owned()),
                WorkspaceStep::Command("pane.color:#3d7dd8".to_owned()),
                WorkspaceStep::Window(2),
                WorkspaceStep::Tab(1),
                WorkspaceStep::Tab(256),
                WorkspaceStep::TabClick {
                    tab: 2,
                    time: 70_000
                },
                WorkspaceStep::TabClose {
                    tab: 3,
                    time: 80_000
                },
                WorkspaceStep::TabNew { time: 90_000 },
                WorkspaceStep::Input(Step::Pane(1)),
                WorkspaceStep::Input(Step::Snap),
            ]
        );
    }

    #[test]
    fn workspace_tokens_drag_files_over_cells() {
        let drag = |act, col, row| WorkspaceStep::Drag { act, col, row };
        assert_eq!(
            parse_workspace("dragenter:1,2 dragover:3,-1 drop:0,0 dragleave"),
            Ok(vec![
                drag(DragAct::Enter, 1, 2),
                drag(DragAct::Over, 3, -1),
                drag(DragAct::Drop, 0, 0),
                WorkspaceStep::DragLeave,
            ])
        );
        // The drag of the mouse stays what it was.
        assert!(matches!(
            parse_workspace("drag:1,1-2,2").expect("valid").as_slice(),
            [WorkspaceStep::Input(Step::Mouse(_))]
        ));
    }

    #[test]
    fn workspace_tokens_drag_headers_and_dividers() {
        let drag = |from, onto, place, token: u32| WorkspaceStep::HeaderDrag {
            from,
            onto,
            place,
            time: token * TOKEN_MS,
        };
        let divider = |number, cells, token: u32| WorkspaceStep::Divider {
            number,
            cells,
            time: token * TOKEN_MS,
        };
        assert_eq!(
            parse_workspace(
                "headerdrag:0-1@center headerdrag:1-0@left headerdrag:2-63@right \
                 headerdrag:63-2@up headerdrag:3-3@down \
                 divider:1:+3 divider:2:-2 divider:63:+1000 divider:1:-1000"
            )
            .expect("valid"),
            [
                drag(0, 1, DropPlace::Center, 1),
                drag(1, 0, DropPlace::Edge(Side::Left), 2),
                drag(2, 63, DropPlace::Edge(Side::Right), 3),
                drag(63, 2, DropPlace::Edge(Side::Up), 4),
                drag(3, 3, DropPlace::Edge(Side::Down), 5),
                divider(1, 3, 6),
                divider(2, -2, 7),
                divider(63, 1000, 8),
                divider(1, -1000, 9),
            ]
        );
    }

    #[test]
    fn bad_workspace_tokens_are_named_with_what_was_expected() {
        for (token, expected) in [
            ("cmd", "cmd:ID"),
            ("cmd:", "cmd:ID"),
            ("menu", "menu:NAME"),
            ("menu:", "menu:NAME"),
            ("menu:a1", "menu:NAME"),
            ("choose", "choose:ID"),
            ("choose:", "choose:ID"),
            ("cmd:tab.néw", "cmd:ID"),
            ("cmd:tab.new\u{7}", "cmd:ID"),
            ("win:0", "win:N with N from 1 to 256"),
            ("win:257", "win:N"),
            ("win", "win:N"),
            ("tab:0", "tab:N with N from 1 to 256"),
            ("tab:257", "tab:N"),
            ("tab:", "tab:N"),
            ("tab:+1", "tab:N"),
            ("tab:-1", "tab:N"),
            ("tab:x", "tab:N"),
            ("tab", "tab:N"),
            ("tabclick:0", "tabclick:N"),
            ("tabclick", "tabclick:N"),
            ("tabclose:0", "tabclose:N"),
            ("tabclose:1:2", "tabclose:N"),
            ("tabnew:1", "tabnew without an argument"),
            ("tabnew:", "tabnew without an argument"),
            ("headerdrag", "headerdrag:N-M@"),
            ("press:1,2@", "press:C,R@wK"),
            ("move:1,2@2", "move:C,R@wK"),
            ("move:1,2@w0", "move:C,R@wK"),
            ("move:1,2@w2.64", "move:C,R@wK"),
            ("release:1@w2", "release:C,R@wK"),
            ("S-release:1,2@w2", "without C-, S- or A-"),
            ("headerdrag:0-1", "headerdrag:N-M@"),
            ("headerdrag:0-1@", "headerdrag:N-M@"),
            ("headerdrag:0-1@middle", "headerdrag:N-M@"),
            ("headerdrag:0-1@Left", "headerdrag:N-M@"),
            ("headerdrag:1@left", "headerdrag:N-M@"),
            ("headerdrag:-1@left", "headerdrag:N-M@"),
            ("headerdrag:0--1@left", "headerdrag:N-M@"),
            ("headerdrag:0-64@left", "panes from 0 to 63"),
            ("headerdrag:64-0@left", "panes from 0 to 63"),
            ("divider", "divider:N:+C"),
            ("divider:1", "divider:N:+C"),
            ("divider:1:+0", "divider:N:+C"),
            ("divider:1:-0", "divider:N:+C"),
            ("divider:1:3", "divider:N:+C"),
            ("divider:1:++3", "divider:N:+C"),
            ("divider:1:+", "divider:N:+C"),
            ("divider:1:+1001", "C from 1 to 1000"),
            ("divider:1:-1001", "C from 1 to 1000"),
            ("divider:1:+99999999999", "divider:N:+C"),
            ("divider:0:+1", "N from 1 to 63"),
            ("divider:64:+1", "N from 1 to 63"),
            ("dragenter", "dragenter:C,R"),
            ("dragover:1", "dragover:C,R"),
            ("drop:x,1", "drop:C,R"),
            ("dragleave:1", "dragleave without an argument"),
            ("untilask:1", "untilask without an argument"),
            ("untilcopy:1", "untilcopy without an argument"),
            ("C-dragover:1,1", "dragover without C-, S- or A-"),
            ("C-tabnew", "tabnew without C-, S- or A-"),
            ("S-cmd:tab.new", "cmd without C-, S- or A-"),
            ("A-tab:1", "tab without C-, S- or A-"),
            ("C-divider:1:+1", "divider without C-, S- or A-"),
            ("Entr", "a key or a script token"),
            ("nope:1,1", "a key or a script token"),
            ("Tabnew", "a key or a script token"),
            ("wait:x", "a key or a script token"),
        ] {
            // The good token in front must not hide which one is bad.
            let error = parse_workspace(&format!("snap {token}")).expect_err(token);
            assert!(error.starts_with("--keys: "), "{error}");
            assert!(error.contains(&format!("'{token}'")), "{error}");
            assert!(error.contains(expected), "{token}: {error}");
        }
    }

    #[test]
    fn bad_tokens_are_named() {
        for script in [
            "Entr", "F13", "ab", "AltGr:q", "click:1", "drag:1,1", "wheel:1", "wait:x", "nope:1,1",
        ] {
            let error = parse(script).expect_err(script);
            assert!(error.contains(script), "{error}");
        }
    }
}
