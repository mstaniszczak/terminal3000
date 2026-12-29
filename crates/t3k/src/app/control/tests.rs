//! The controller against a real terminal and a fake pane and clipboard.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError};

use t3k_core::PaneSize;
use t3k_core::alacritty_terminal::event::VoidListener;
use t3k_core::alacritty_terminal::term::Config;
use t3k_core::alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};
use t3k_core::command::{self, Context};
use t3k_core::foreground::Session;
use t3k_core::keys::Bindings;
use t3k_core::model::{PaneId, Side as Direction};

use super::*;
use crate::app::event::KeyStroke;
use crate::app::keymap::KeyRouter;
use crate::app::route;
use crate::app::sending::{NOT_PASTED, PASTE_ENDS_SEND};

/// Cells of 10 x 20 pixels, 20 columns and 5 rows.
const COLS: u16 = 20;
const ROWS: u16 = 5;
const CELL: (i32, i32) = (10, 20);

fn view() -> View {
    let line = crate::frame::geometry::Line {
        top: 0,
        thickness: 1,
    };
    View {
        pane: PixelRect {
            x: 0,
            y: 0,
            width: 200,
            height: 100,
        },
        cell: CellMetrics {
            width: 10,
            height: 20,
            baseline: 15,
            underline: line,
            strikeout: line,
            line_width: 1,
        },
        grid: (COLS, ROWS),
    }
}

struct Fake {
    term: Term<VoidListener>,
    parser: Processor<StdSyncHandler>,
    written: Vec<u8>,
    pasted: Vec<Vec<u8>>,
    clipboard: Result<Option<String>, String>,
    copied: Vec<String>,
    write_error: Option<InputError>,
    paste_error: Option<InputError>,
    /// The next look at the modes, and only that one, sees bracketed paste.
    bracketed_once: Cell<bool>,
    keys: KeyRouter,
    /// There is another tab, and another pane in this one.
    other_panes: bool,
    /// What is typed goes to all panes of the tab.
    broadcasts: bool,
    /// Files are being sent through the pane.
    gate: Gate,
}

impl Host for Fake {
    type Listener = VoidListener;

    fn mode(&self) -> TermMode {
        let mut mode = *self.term.mode();
        mode.set(
            TermMode::BRACKETED_PASTE,
            self.bracketed_once.take() || mode.contains(TermMode::BRACKETED_PASTE),
        );
        mode
    }

    fn term<R>(&mut self, change: impl FnOnce(&mut Term<VoidListener>) -> R) -> Option<R> {
        Some(change(&mut self.term))
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), InputError> {
        match &self.write_error {
            Some(error) => Err(error.clone()),
            None => {
                self.written.extend_from_slice(bytes);
                Ok(())
            }
        }
    }

    fn write_paste(&mut self, bytes: Vec<u8>) -> Result<(), InputError> {
        match &self.paste_error {
            Some(error) => Err(error.clone()),
            None => {
                self.pasted.push(bytes);
                Ok(())
            }
        }
    }

    fn clipboard_text(&mut self) -> Result<Option<String>, String> {
        self.clipboard.clone()
    }

    fn set_clipboard_text(&mut self, text: &str) -> Result<(), String> {
        self.copied.push(text.to_owned());
        Ok(())
    }

    /// With the default shortcuts, as the application asks them.
    fn route_key(&mut self, event: &KeyEvent) -> Route {
        let count = if self.other_panes { 2 } else { 1 };
        let context = Context {
            tabs: count,
            panes_in_tab: count,
            alt_screen: self.term.mode().contains(TermMode::ALT_SCREEN),
            ..Context::default()
        };
        self.keys.route(
            &Bindings::new(&[]),
            event.vk,
            event.mods,
            event.repeat,
            |command| command::state(command, &context),
        )
    }

    fn forget_key(&mut self) {
        self.keys.reset();
    }

    fn broadcasts(&self) -> bool {
        self.broadcasts
    }

    fn gate(&self) -> Gate {
        self.gate
    }
}

struct Setup {
    control: Control,
    host: Fake,
    now: Instant,
    time: u32,
}

impl Setup {
    fn new(output: &str) -> Self {
        let size = PaneSize::new(COLS, ROWS);
        let rules = ClickRules {
            time_ms: 500,
            width: 4,
            height: 4,
        };
        let mut setup = Self {
            control: Control::new(rules),
            host: Fake {
                term: Term::new(Config::default(), &size, VoidListener),
                parser: Processor::new(),
                written: Vec::new(),
                pasted: Vec::new(),
                clipboard: Ok(None),
                copied: Vec::new(),
                write_error: None,
                paste_error: None,
                bracketed_once: Cell::new(false),
                keys: KeyRouter::default(),
                other_panes: false,
                broadcasts: false,
                gate: Gate::Open,
            },
            now: Instant::now(),
            time: 0,
        };
        setup.output(output);
        setup
    }

    fn output(&mut self, output: &str) {
        self.host
            .parser
            .advance(&mut self.host.term, output.as_bytes());
    }

    /// Gives the controller an event and, as the application does, hands the
    /// commands of a pane back to it. Other commands stay in the outcome.
    fn event(&mut self, event: InputEvent) -> Outcome {
        let mut out = self
            .control
            .handle(event, &view(), &mut self.host, self.now);
        let action = out
            .command
            .and_then(|(command, times)| Some((keymap::pane_action(command)?, times)));
        if let Some((action, times)) = action {
            out.command = None;
            for _ in 0..times {
                let done = self.control.run(action, &mut self.host);
                out.redraw |= done.redraw;
                out.error = done.error.or(out.error.take());
                out.shared = done.shared.or(out.shared.take());
            }
        }
        out
    }

    fn held_key(&mut self, vk: u16, mods: &str, text: &str) -> Outcome {
        self.event(InputEvent::Key(KeyStroke {
            vk,
            mods: held(mods),
            count: 1,
            repeat: true,
            text: text.encode_utf16().collect(),
            unshifted: u32::from(vk),
            time: self.time,
            ..KeyStroke::default()
        }))
    }

    fn key(&mut self, vk: u16, mods: &str, text: &str) -> Outcome {
        self.event(InputEvent::Key(KeyStroke {
            vk,
            mods: held(mods),
            count: 1,
            text: text.encode_utf16().collect(),
            unshifted: u32::from(vk),
            time: self.time,
            ..KeyStroke::default()
        }))
    }

    fn enter(&mut self) -> Outcome {
        self.key(vk::RETURN, "", "\r")
    }

    fn escape(&mut self) -> Outcome {
        self.key(vk::ESCAPE, "", "\x1b")
    }

    fn copy(&mut self) -> Outcome {
        self.key(u16::from(b'C'), "CS", "\x03")
    }

    fn paste(&mut self) -> Outcome {
        self.key(u16::from(b'V'), "CS", "\x16")
    }

    /// Pastes and lets the frame with the question, if any, reach the screen.
    fn paste_and_show(&mut self) {
        self.paste();
        self.control.presented(self.time);
    }

    /// A mouse message at the middle of the left or right half of a cell.
    fn mouse(&mut self, kind: MouseKind, mods: &str, col: i32, row: i32, right: bool) -> Outcome {
        let x = col * CELL.0 + if right { 7 } else { 2 };
        self.event(InputEvent::Mouse(MouseInput {
            kind,
            x,
            y: row * CELL.1 + CELL.1 / 2,
            mods: held(mods),
            time: self.time,
        }))
    }

    fn down(&mut self, mods: &str, col: i32, row: i32) -> Outcome {
        self.mouse(MouseKind::Down(MouseButton::Left), mods, col, row, false)
    }

    fn up(&mut self, mods: &str, col: i32, row: i32) -> Outcome {
        self.mouse(MouseKind::Up(MouseButton::Left), mods, col, row, true)
    }

    fn click(&mut self, mods: &str, col: i32, row: i32) {
        self.down(mods, col, row);
        self.up(mods, col, row);
    }

    /// Selects from the start of one cell to the end of another.
    fn drag(&mut self, mods: &str, from: (i32, i32), to: (i32, i32)) {
        self.time += 1000;
        self.down(mods, from.0, from.1);
        self.mouse(MouseKind::Move, mods, to.0, to.1, true);
        self.up(mods, to.0, to.1);
    }

    fn wheel(&mut self, mods: &str, delta: i16) -> Outcome {
        self.mouse(MouseKind::Wheel { delta, lines: 3 }, mods, 2, 1, false)
    }

    fn selected(&mut self) -> Option<String> {
        copy_text(&self.host.term)
    }

    fn offset(&self) -> usize {
        self.host.term.grid().display_offset()
    }

    fn written(&mut self) -> String {
        String::from_utf8(std::mem::take(&mut self.host.written)).expect("text")
    }
}

fn held(mods: &str) -> Mods {
    Mods {
        shift: mods.contains('S'),
        ctrl: mods.contains('C'),
        alt: mods.contains('A'),
        win: mods.contains('W'),
    }
}

fn numbered(count: usize) -> String {
    (1..=count).map(|n| format!("\r\nline {n}")).collect()
}

#[test]
fn keys_and_text_are_written() {
    let mut setup = Setup::new("");
    setup.key(u16::from(b'A'), "", "a");
    setup.key(u16::from(b'A'), "CA", "ą");
    setup.key(vk::RETURN, "S", "\r");
    setup.key(vk::TAB, "S", "\t");
    setup.key(vk::BACK, "C", "\x7f");
    setup.key(u16::from(b'C'), "C", "\x03");
    setup.event(InputEvent::Text {
        unit: u16::from(b'z'),
        repeat: 2,
    });
    assert_eq!(setup.written(), "aą\x1b\r\x1b[Z\x08\x03zz");
    // The cursor mode of the program decides.
    setup.key(vk::UP, "", "");
    setup.output("\x1b[?1h");
    setup.key(vk::UP, "", "");
    assert_eq!(setup.written(), "\x1b[A\x1bOA");
    assert!(setup.host.pasted.is_empty() && setup.host.copied.is_empty());
}

#[test]
fn a_shortcut_becomes_a_command_and_the_program_gets_nothing() {
    let mut setup = Setup::new("");
    // With nothing to switch to, the keys are the program's.
    let outcome = setup.key(vk::TAB, "C", "\t");
    assert_eq!(outcome.command, None);
    assert!(!setup.written().is_empty());

    setup.host.other_panes = true;
    let outcome = setup.key(vk::TAB, "C", "\t");
    assert_eq!(outcome.command, Some((Command::TabNext, 1)));
    assert!(outcome.clear_error);
    let outcome = setup.key(vk::TAB, "CS", "\t");
    assert_eq!(outcome.command, Some((Command::TabPrevious, 1)));
    // Keypad 4 with Num Lock off has the code of the arrow: it is a digit of
    // an Alt code and starts no command. The arrow key itself does.
    assert_eq!(setup.key(vk::LEFT, "A", ""), Outcome::default());
    let outcome = setup.event(InputEvent::Key(KeyStroke {
        vk: vk::LEFT,
        extended: true,
        mods: held("A"),
        count: 3,
        ..KeyStroke::default()
    }));
    assert_eq!(
        outcome.command,
        Some((Command::PaneFocus(Direction::Left), 3))
    );
    assert_eq!(setup.written(), "");
    // Plain Tab still goes to the program.
    assert_eq!(setup.key(vk::TAB, "", "\t").command, None);
    assert_eq!(setup.written(), "\t");
}

#[test]
fn a_shortcut_with_nothing_to_do_that_the_program_could_not_tell_is_swallowed() {
    let mut setup = Setup::new("");
    // Zoom with one pane: the program would get Ctrl+X.
    let outcome = setup.key(u16::from(b'X'), "CS", "\x18");
    assert_eq!(outcome, Outcome::default());
    assert_eq!(
        setup.held_key(u16::from(b'X'), "CS", "\x18"),
        Outcome::default()
    );
    assert_eq!(setup.written(), "");
}

#[test]
fn leaving_a_pane_drops_its_waiting_paste() {
    let mut setup = Setup::new("");
    setup.host.other_panes = true;
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    setup.paste_and_show();
    assert!(setup.control.prompt().is_some());
    let outcome = setup.key(vk::TAB, "C", "\t");
    assert_eq!(outcome.command, Some((Command::TabNext, 1)));
    assert_eq!(setup.control.prompt(), None);
    assert!(setup.host.pasted.is_empty() && setup.host.written.is_empty());
}

/// The Enter that answers is not one the program got, so neither are its
/// repeats.
#[test]
fn holding_the_enter_that_answered_sends_nothing() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    // The router has seen an earlier Enter go to the program.
    setup.enter();
    assert_eq!(setup.written(), "\r");
    setup.paste_and_show();
    setup.enter();
    assert_eq!(setup.host.pasted, [b"a\rb".to_vec()]);
    setup.held_key(vk::RETURN, "", "\r");
    assert_eq!(setup.written(), "");

    // The same for an Enter that came too early to answer.
    setup.enter();
    assert_eq!(setup.written(), "\r");
    setup.paste();
    setup.enter();
    setup.control.cancel_paste();
    setup.held_key(vk::RETURN, "", "\r");
    assert_eq!(setup.written(), "");
}

#[test]
fn only_keys_that_do_something_clear_the_error() {
    let mut setup = Setup::new("");
    assert!(setup.key(u16::from(b'A'), "", "a").clear_error);
    assert!(setup.copy().clear_error);
    assert!(!setup.key(vk::SHIFT, "S", "").clear_error);
}

#[test]
fn a_failed_write_is_said_unless_the_pane_ended() {
    let mut setup = Setup::new("");
    setup.host.write_error = Some(InputError::Closed);
    assert_eq!(setup.key(u16::from(b'A'), "", "a").error, None);
    setup.host.write_error = Some(InputError::Wake("why".to_owned()));
    let error = setup.key(u16::from(b'A'), "", "a").error;
    assert_eq!(error.as_deref(), Some("cannot wake the pane: why"));
}

#[test]
fn a_single_line_is_pasted_at_once() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("dir \x1b[31m".to_owned()));
    setup.paste();
    assert_eq!(setup.host.pasted, [b"dir [31m".to_vec()]);
    assert_eq!(setup.control.prompt(), None);
    // Shift+Insert does the same.
    setup.key(vk::INSERT, "S", "");
    assert_eq!(setup.host.pasted.len(), 2);
    assert!(setup.host.written.is_empty());
}

#[test]
fn several_lines_wait_for_enter() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\r\nb\r\nc".to_owned()));
    setup.paste_and_show();
    assert_eq!(
        setup.control.prompt(),
        Some("Paste 3 lines? Enter = paste, Esc = cancel")
    );
    // Modifiers and keys still held are not an answer.
    setup.key(vk::SHIFT, "S", "");
    setup.event(InputEvent::Key(KeyStroke {
        vk: u16::from(b'V'),
        repeat: true,
        ..KeyStroke::default()
    }));
    assert!(setup.control.prompt().is_some() && setup.host.pasted.is_empty());
    setup.enter();
    assert_eq!(setup.host.pasted, [b"a\rb\rc".to_vec()]);
    assert_eq!(setup.control.prompt(), None);
    // The Enter that answered is not sent.
    assert_eq!(setup.written(), "");

    for answer in [Setup::escape, |setup: &mut Setup| {
        setup.key(u16::from(b'Y'), "", "y")
    }] {
        setup.paste_and_show();
        assert!(answer(&mut setup).clear_error);
        assert_eq!(setup.control.prompt(), None);
    }
    setup.paste_and_show();
    setup.event(InputEvent::Text {
        unit: u16::from(b'\r'),
        repeat: 1,
    });
    assert_eq!(setup.control.prompt(), None);
    assert_eq!(setup.host.pasted.len(), 1);
    assert_eq!(setup.written(), "");

    setup.host.clipboard = Ok(Some("runs\n".to_owned()));
    setup.paste();
    assert_eq!(
        setup.control.prompt(),
        Some("Paste 1 line? Enter = paste, Esc = cancel")
    );
    setup.control.cancel_paste();
    assert_eq!(setup.control.prompt(), None);
}

/// Regression: an Enter queued with the paste shortcut confirmed a question
/// that no frame had shown yet.
#[test]
fn enter_answers_only_a_question_that_was_shown() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    setup.paste();
    setup.enter();
    assert!(setup.control.prompt().is_some());
    assert!(setup.host.pasted.is_empty());
    // Not sent to the program either: it would run its current line.
    assert_eq!(setup.written(), "");
    // Saying no needs no frame.
    setup.escape();
    assert_eq!(setup.control.prompt(), None);

    // A frame of an earlier question does not count for the next one.
    setup.paste_and_show();
    setup.escape();
    setup.paste();
    setup.enter();
    assert!(setup.host.pasted.is_empty());
    setup.control.presented(setup.time);
    setup.enter();
    assert_eq!(setup.host.pasted, [b"a\rb".to_vec()]);
}

/// Regression: the question stayed while the window was away, and the first
/// Enter after coming back pasted.
#[test]
fn losing_the_focus_cancels_a_waiting_paste() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    setup.paste_and_show();
    setup.event(InputEvent::FocusLost);
    assert_eq!(setup.control.prompt(), None);
    setup.enter();
    assert!(setup.host.pasted.is_empty());
    assert_eq!(setup.written(), "\r");
}

#[test]
fn a_second_paste_cancels_the_question() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    let shortcuts: [fn(&mut Setup); 3] = [
        |setup| {
            setup.paste();
        },
        |setup| {
            setup.key(vk::INSERT, "S", "");
        },
        |setup| {
            setup.mouse(MouseKind::Down(MouseButton::Right), "", 1, 1, false);
        },
    ];
    for again in shortcuts {
        setup.paste_and_show();
        assert!(setup.control.prompt().is_some());
        again(&mut setup);
        assert_eq!(setup.control.prompt(), None);
        assert!(setup.host.pasted.is_empty());
        assert_eq!(setup.written(), "");
    }
}

/// The program turns bracketed paste on or off between the question and the
/// answer: the paste is made for the mode it meets.
#[test]
fn a_confirmed_paste_follows_the_mode_of_that_moment() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    setup.paste_and_show();
    assert!(setup.control.prompt().is_some());
    setup.output("\x1b[?2004h");
    setup.enter();
    assert_eq!(setup.host.pasted, [b"\x1b[200~a\rb\x1b[201~".to_vec()]);

    setup.output("\x1b[?2004l");
    setup.paste_and_show();
    setup.output("\x1b[?2004h\x1b[?2004l");
    setup.enter();
    assert_eq!(setup.host.pasted.last(), Some(&b"a\rb".to_vec()));
}

/// Regression: the mode was read once to decide against a question and again
/// to send, so that several lines could go out bare and unasked.
#[test]
fn an_unasked_paste_is_sent_for_the_mode_that_needed_no_question() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    // The program turns the mode off right after it has been read.
    setup.host.bracketed_once.set(true);
    let mut out = Outcome::default();
    setup.control.paste(&mut setup.host, &mut out);
    assert_eq!(setup.control.prompt(), None);
    assert_eq!(setup.host.pasted, [b"\x1b[200~a\rb\x1b[201~".to_vec()]);
}

#[test]
fn bracketed_paste_needs_no_question() {
    let mut setup = Setup::new("\x1b[?2004h");
    setup.host.clipboard = Ok(Some("a\nb\x1b[201~c".to_owned()));
    setup.paste();
    assert_eq!(setup.control.prompt(), None);
    assert_eq!(setup.host.pasted, [b"\x1b[200~a\rbc\x1b[201~".to_vec()]);
}

#[test]
fn a_paste_that_fails_is_said() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Err("busy".to_owned());
    assert_eq!(setup.paste().error.as_deref(), Some("paste failed: busy"));
    setup.host.clipboard = Ok(Some("x".to_owned()));
    setup.host.paste_error = Some(InputError::Closed);
    assert_eq!(
        setup.paste().error.as_deref(),
        Some("paste failed: the pane is closed")
    );
    // Nothing to paste is not an error.
    setup.host.clipboard = Ok(None);
    assert_eq!(setup.paste().error, None);
}

#[test]
fn drag_word_line_and_block_selections() {
    let mut setup = Setup::new("hello brave world\r\nsecond line");
    setup.drag("", (2, 0), (8, 0));
    assert_eq!(setup.selected().as_deref(), Some("llo bra"));
    // Backwards, over two lines.
    setup.time += 1000;
    setup.mouse(MouseKind::Down(MouseButton::Left), "", 2, 1, true);
    setup.mouse(MouseKind::Move, "", 12, 0, false);
    setup.up("", 12, 0);
    assert_eq!(setup.selected().as_deref(), Some("world\r\nsec"));

    // Double and triple click.
    setup.time += 1000;
    setup.click("", 8, 0);
    assert_eq!(setup.selected(), None);
    setup.time += 100;
    setup.click("", 8, 0);
    assert_eq!(setup.selected().as_deref(), Some("brave"));
    setup.time += 100;
    setup.click("", 8, 0);
    assert_eq!(setup.selected().as_deref(), Some("hello brave world\r\n"));
    // The fourth starts again.
    setup.time += 100;
    setup.click("", 8, 0);
    assert_eq!(setup.selected(), None);

    setup.drag("A", (0, 0), (2, 1));
    assert_eq!(setup.selected().as_deref(), Some("hel\r\nsec"));

    // Shift+click extends from where the selection started.
    setup.drag("", (0, 0), (4, 0));
    setup.time += 1000;
    setup.mouse(MouseKind::Down(MouseButton::Left), "S", 10, 0, true);
    setup.up("S", 10, 0);
    assert_eq!(setup.selected().as_deref(), Some("hello brave"));
    assert!(setup.host.written.is_empty());
}

#[test]
fn copy_keeps_and_right_click_takes_the_selection() {
    let mut setup = Setup::new("hello world");
    setup.copy();
    assert!(setup.host.copied.is_empty());
    setup.drag("", (0, 0), (4, 0));
    setup.copy();
    setup.key(vk::INSERT, "C", "");
    assert_eq!(setup.host.copied, ["hello", "hello"]);
    assert_eq!(setup.selected().as_deref(), Some("hello"));

    let right = MouseKind::Down(MouseButton::Right);
    setup.host.clipboard = Ok(Some("from the clipboard".to_owned()));
    setup.mouse(right, "", 3, 2, false);
    assert_eq!(setup.host.copied.len(), 3);
    assert_eq!(setup.selected(), None);
    assert!(setup.host.pasted.is_empty());
    setup.mouse(right, "", 3, 2, false);
    assert_eq!(setup.host.pasted, [b"from the clipboard".to_vec()]);
}

#[test]
fn typing_ends_the_selection_and_returns_to_the_bottom() {
    let mut setup = Setup::new(&numbered(30));
    setup.wheel("", 120);
    setup.drag("", (0, 0), (3, 0));
    assert_eq!(setup.offset(), 3);
    assert!(setup.selected().is_some());
    let out = setup.key(u16::from(b'A'), "", "a");
    assert!(out.redraw);
    assert_eq!((setup.offset(), setup.selected()), (0, None));
    // Nothing left to undo: no redraw is asked for.
    assert!(!setup.key(u16::from(b'A'), "", "a").redraw);
}

#[test]
fn the_wheel_and_the_keys_scroll_the_history() {
    let mut setup = Setup::new(&numbered(30));
    assert!(setup.wheel("", 120).redraw);
    assert_eq!(setup.offset(), 3);
    // A precision wheel: thirds of a line add up, and turning back starts over.
    setup.wheel("", 13);
    assert_eq!(setup.offset(), 3);
    setup.wheel("", 27);
    assert_eq!(setup.offset(), 4);
    setup.wheel("", -240);
    assert_eq!(setup.offset(), 0);
    assert!(!setup.wheel("", -120).redraw);
    // A page per notch, then nothing at all.
    setup.mouse(
        MouseKind::Wheel {
            delta: 120,
            lines: u32::MAX,
        },
        "",
        0,
        0,
        false,
    );
    assert_eq!(setup.offset(), usize::from(ROWS));
    setup.mouse(
        MouseKind::Wheel {
            delta: 120,
            lines: 0,
        },
        "",
        0,
        0,
        false,
    );
    assert_eq!(setup.offset(), usize::from(ROWS));

    setup.key(vk::PRIOR, "S", "");
    assert_eq!(setup.offset(), 2 * usize::from(ROWS));
    setup.key(vk::NEXT, "S", "");
    assert_eq!(setup.offset(), usize::from(ROWS));
    setup.key(vk::HOME, "CS", "");
    assert_eq!(setup.offset(), setup.host.term.grid().history_size());
    setup.key(vk::END, "CS", "");
    assert_eq!(setup.offset(), 0);
    assert!(setup.host.written.is_empty());
}

#[test]
fn the_alternate_screen_gets_the_keys_and_arrows_for_the_wheel() {
    let mut setup = Setup::new("\x1b[?1049h");
    setup.wheel("", 120);
    setup.wheel("", -40);
    setup.wheel("S", 120);
    assert_eq!(setup.written(), "\x1b[A\x1b[A\x1b[A\x1b[B");
    setup.key(vk::PRIOR, "S", "");
    assert_eq!(setup.written(), "\x1b[5;2~");
    setup.output("\x1b[?1007l");
    setup.wheel("", 120);
    assert_eq!(setup.written(), "");
}

#[test]
fn a_program_that_reads_the_mouse_gets_it_and_shift_takes_it_back() {
    let mut setup = Setup::new("hello world\x1b[?1002h\x1b[?1006h");
    setup.down("", 2, 0);
    setup.mouse(MouseKind::Move, "", 2, 0, true);
    setup.mouse(MouseKind::Move, "", 4, 1, false);
    setup.up("", 4, 1);
    // Motion only when the cell changes.
    assert_eq!(setup.written(), "\x1b[<0;3;1M\x1b[<32;5;2M\x1b[<0;5;2m");
    // Without a button, mode 1002 reports no motion.
    setup.mouse(MouseKind::Move, "", 6, 2, false);
    assert_eq!(setup.written(), "");
    setup.output("\x1b[?1003h");
    setup.mouse(MouseKind::Move, "C", 7, 2, false);
    assert_eq!(setup.written(), "\x1b[<51;8;3M");

    setup.host.clipboard = Ok(Some("x".to_owned()));
    for button in [MouseButton::Middle, MouseButton::Right] {
        setup.mouse(MouseKind::Down(button), "", 1, 0, false);
        setup.mouse(MouseKind::Up(button), "", 1, 0, false);
    }
    assert_eq!(
        setup.written(),
        "\x1b[<1;2;1M\x1b[<1;2;1m\x1b[<2;2;1M\x1b[<2;2;1m"
    );
    assert!(setup.host.pasted.is_empty());

    setup.wheel("", 120);
    setup.wheel("", -60);
    setup.wheel("", -60);
    assert_eq!(setup.written(), "\x1b[<64;3;2M\x1b[<65;3;2M");

    setup.drag("S", (0, 0), (4, 0));
    assert_eq!(setup.selected().as_deref(), Some("hello"));
    setup.mouse(MouseKind::Down(MouseButton::Right), "S", 0, 0, false);
    assert_eq!(setup.host.copied, ["hello"]);
    setup.mouse(MouseKind::Up(MouseButton::Right), "S", 0, 0, false);
    assert_eq!(setup.written(), "");
}

/// The wheel with Ctrl is the size of the text and nothing else: not the
/// history, and nothing for a program, also one that reads the mouse.
#[test]
fn the_wheel_with_ctrl_zooms_and_the_program_gets_nothing() {
    for (output, mods) in [
        ("", "C"),
        ("", "CS"),
        ("\x1b[?1049h", "C"),
        ("\x1b[?1000h\x1b[?1006h", "C"),
        ("\x1b[?1000h\x1b[?1006h", "CS"),
    ] {
        let mut setup = Setup::new(&format!("{}{output}", numbered(30)));
        let larger = setup.wheel(mods, 120);
        assert_eq!((larger.zoom, larger.command), (1, None), "{output} {mods}");
        let smaller = setup.wheel(mods, -240);
        assert_eq!(
            (smaller.zoom, smaller.command),
            (-2, None),
            "{output} {mods}"
        );
        assert_eq!((setup.offset(), setup.written()), (0, String::new()));
        assert_eq!(larger.shared, None);
    }
}

/// A wheel or a touchpad that turns in parts of a notch zooms by whole ones, and
/// what it has gathered stays apart from what scrolls.
#[test]
fn parts_of_a_notch_with_ctrl_add_up_apart_from_scrolling() {
    let mut setup = Setup::new(&numbered(30));
    assert_eq!(setup.wheel("C", 60).zoom, 0);
    // Not counted with the half a notch above.
    setup.wheel("", 20);
    assert_eq!(setup.offset(), 0);
    assert_eq!(setup.wheel("C", 60).zoom, 1);
    setup.wheel("", 20);
    assert_eq!(setup.offset(), 1);
}

#[test]
fn a_lost_capture_releases_the_buttons_of_the_program() {
    let mut setup = Setup::new("\x1b[?1000h\x1b[?1006h");
    setup.down("", 2, 0);
    setup.event(InputEvent::CaptureLost);
    assert_eq!(setup.written(), "\x1b[<0;3;1M\x1b[<0;3;1m");
    setup.event(InputEvent::CaptureLost);
    setup.up("", 2, 0);
    assert_eq!(setup.written(), "");
}

/// What a second button does to a drag: nothing, and it pastes nothing.
#[test]
fn a_second_button_leaves_the_drag_alone() {
    let mut setup = Setup::new("hello world");
    setup.host.clipboard = Ok(Some("x".to_owned()));
    setup.time += 1000;
    setup.down("", 0, 0);
    setup.mouse(MouseKind::Down(MouseButton::Right), "", 2, 0, false);
    setup.mouse(MouseKind::Up(MouseButton::Right), "", 2, 0, false);
    setup.mouse(MouseKind::Move, "", 4, 0, true);
    setup.up("", 4, 0);
    assert_eq!(setup.selected().as_deref(), Some("hello"));
    assert!(setup.host.pasted.is_empty() && setup.host.copied.is_empty());

    setup.output("\x1b[?1000h\x1b[?1006h");
    setup.down("", 2, 0);
    setup.mouse(MouseKind::Down(MouseButton::Right), "", 2, 0, false);
    setup.mouse(MouseKind::Up(MouseButton::Right), "", 2, 0, false);
    setup.up("", 2, 0);
    assert_eq!(
        setup.written(),
        "\x1b[<0;3;1M\x1b[<2;3;1M\x1b[<2;3;1m\x1b[<0;3;1m"
    );
}

/// Regression: this block highlights nothing, but it was copied as empty
/// lines, and a right click copied those instead of pasting.
#[test]
fn an_empty_block_leaves_the_clipboard_alone() {
    let mut setup = Setup::new("abc\r\ndef");
    setup.host.clipboard = Ok(Some("x".to_owned()));
    setup.time += 1000;
    setup.mouse(MouseKind::Down(MouseButton::Left), "A", 1, 0, true);
    setup.mouse(MouseKind::Move, "A", 1, 1, false);
    setup.mouse(MouseKind::Up(MouseButton::Left), "A", 1, 1, false);
    assert_eq!(setup.selected(), None);
    setup.copy();
    assert!(setup.host.copied.is_empty());
    setup.mouse(MouseKind::Down(MouseButton::Right), "", 1, 1, false);
    assert!(setup.host.copied.is_empty());
    assert_eq!(setup.host.pasted, [b"x".to_vec()]);
}

#[test]
fn dragging_out_of_the_pane_scrolls_until_the_button_is_up() {
    let mut setup = Setup::new(&numbered(30));
    setup.time += 1000;
    setup.down("", 3, 2);
    assert_eq!(setup.control.deadline(), None);
    setup.mouse(MouseKind::Move, "", 0, -2, false);
    let due = setup.control.deadline().expect("outside the pane");
    assert_eq!(setup.offset(), 0);
    // Early: nothing happens.
    let early = setup.control.tick(&view(), &mut setup.host, setup.now);
    assert_eq!((early, setup.offset()), (Outcome::default(), 0));
    let out = setup.control.tick(&view(), &mut setup.host, due);
    assert!(out.redraw);
    // 30 pixels above the pane: two lines.
    assert_eq!(setup.offset(), 2);
    assert!(
        setup
            .selected()
            .expect("selected")
            .starts_with("line 24\r\n")
    );
    let next = setup.control.deadline().expect("still outside");
    assert_eq!(next, due + SCROLL_TICK);
    // Far above: a step is limited.
    setup.mouse(MouseKind::Move, "", 0, -100, false);
    setup.control.tick(&view(), &mut setup.host, next);
    assert_eq!(setup.offset(), 2 + MAX_SCROLL_STEP as usize);
    // Back inside, the timer goes; so it does with the button.
    setup.mouse(MouseKind::Move, "", 0, 2, false);
    assert_eq!(setup.control.deadline(), None);
    setup.mouse(MouseKind::Move, "", 0, 8, false);
    assert!(setup.control.deadline().is_some());
    setup.up("", 0, 8);
    assert_eq!(setup.control.deadline(), None);
}

#[test]
fn a_selection_can_be_made_while_scrolled_back() {
    let mut setup = Setup::new(&numbered(30));
    setup.wheel("", 360);
    assert_eq!(setup.offset(), 9);
    setup.drag("", (0, 0), (6, 0));
    assert_eq!(setup.selected().as_deref(), Some("line 17"));
}

#[test]
fn accumulating_parts_of_a_notch() {
    let mut steps = Accumulator::default();
    assert_eq!(steps.add(50), 0);
    assert_eq!(steps.add(70), 1);
    assert_eq!(steps.add(130), 1);
    assert_eq!(steps.add(-119), 0);
    assert_eq!(steps.add(-1), -1);
    assert_eq!(steps.add(i32::MAX), i32::MAX / NOTCH);
}

#[test]
fn clicks_close_in_time_and_place_count_up() {
    let rules = ClickRules {
        time_ms: 500,
        width: 4,
        height: 4,
    };
    let mut clicks = Clicks::default();
    assert_eq!(clicks.press(rules, u32::MAX - 100, 10, 10), 1);
    // The clock of the messages wraps around.
    assert_eq!(clicks.press(rules, 300, 12, 8), 2);
    assert_eq!(clicks.press(rules, 800, 12, 8), 3);
    assert_eq!(clicks.press(rules, 900, 12, 8), 1);
    assert_eq!(clicks.press(rules, 1401, 12, 8), 1);
    assert_eq!(clicks.press(rules, 1500, 15, 8), 1);
}

#[test]
fn lines_of_a_paste_are_counted() {
    for (text, lines) in [
        ("a", 1),
        ("a\n", 1),
        ("a\r\n", 1),
        ("a\r\nb", 2),
        ("a\n\nb\n", 3),
        ("a\rb\r", 2),
        ("\n", 1),
    ] {
        assert_eq!(line_count(text), lines, "{text:?}");
    }
}

#[test]
fn a_command_does_what_the_shortcut_does() {
    let mut setup = Setup::new(&numbered(60));
    let run = |setup: &mut Setup, action| setup.control.run(action, &mut setup.host);
    assert!(run(&mut setup, Action::Top).clear_error);
    assert!(setup.offset() > 0);
    run(&mut setup, Action::Bottom);
    assert_eq!(setup.offset(), 0);
    setup.drag("", (0, 0), (3, 0));
    let selected = setup.selected().expect("a selection");
    run(&mut setup, Action::Copy);
    assert_eq!(setup.host.copied, [selected]);
    // A command is no answer to a question: a paste asks anew.
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    run(&mut setup, Action::Paste);
    setup.control.presented(setup.time);
    run(&mut setup, Action::Paste);
    assert!(setup.control.prompt().is_some() && setup.host.pasted.is_empty());
    run(&mut setup, Action::Copy);
    assert_eq!(setup.control.prompt(), None);
    // A full-screen program keeps its own view.
    setup.output("\x1b[?1049h");
    assert!(run(&mut setup, Action::PageUp).clear_error);
    assert_eq!(setup.written(), "");
}

/// Asks about overwriting and returns where the answer arrives.
fn ask(setup: &mut Setup) -> Receiver<bool> {
    let (yes, answer) = std::sync::mpsc::sync_channel(1);
    let wordings = vec!["Overwrite 1 of 2 files? Enter/Esc".to_owned()];
    assert!(setup.control.ask_overwrite(wordings, yes));
    answer
}

#[test]
fn only_an_enter_after_the_question_was_shown_and_read_overwrites() {
    let mut setup = Setup::new("");
    let answer = ask(&mut setup);
    // Not yet on the screen.
    setup.time = 5_000;
    setup.enter();
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    setup.control.presented(10_000);
    // A later frame does not start the time over.
    setup.control.presented(10_500);
    // Pressed before the question was on the screen and handled after it, and
    // pressed while it has not stood for long enough.
    for pressed in [9_000, 10_000, 10_749] {
        setup.time = pressed;
        setup.enter();
        assert_eq!(answer.try_recv(), Err(TryRecvError::Empty), "{pressed}");
    }
    assert!(setup.control.prompt().is_some());
    setup.time = 20_000;
    setup.held_key(vk::RETURN, "", "\r");
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    setup.time = 10_750;
    setup.enter();
    assert_eq!(answer.try_recv(), Ok(true));
    assert_eq!(setup.control.prompt(), None);
    // None of those presses reached the program.
    assert_eq!(setup.written(), "");
}

#[test]
fn a_question_about_files_is_cancelled_at_once() {
    let mut setup = Setup::new("");
    let answer = ask(&mut setup);
    setup.control.presented(10_000);
    setup.time = 10_001;
    setup.escape();
    assert_eq!(answer.try_recv(), Err(TryRecvError::Disconnected));
}

#[test]
fn a_paste_is_confirmed_as_soon_as_its_question_is_shown() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    setup.time = 10_000;
    setup.paste_and_show();
    setup.enter();
    assert_eq!(setup.host.pasted, [b"a\rb".to_vec()]);
}

#[test]
fn an_enter_counts_after_a_time_of_its_own_on_a_wrapping_clock() {
    assert!(!armed(1_000, 1_000));
    assert!(!armed(1_000, 1_749));
    assert!(armed(1_000, 1_750));
    // Before the question, and long before it.
    assert!(!armed(1_000, 999));
    assert!(!armed(1_000, 0));
    assert!(!armed(10, u32::MAX - 5_000));
    // The clock starts over between the two.
    assert!(!armed(u32::MAX - 100, 100));
    assert!(armed(u32::MAX - 100, 700));
}

#[test]
fn every_other_answer_is_a_no_and_reaches_no_program() {
    let answers: [fn(&mut Setup); 3] = [
        |setup| {
            setup.escape();
        },
        |setup| {
            setup.key(u16::from(b'Y'), "", "y");
        },
        |setup| setup.control.cancel_overwrite(),
    ];
    for no in answers {
        let mut setup = Setup::new("");
        let answer = ask(&mut setup);
        setup.control.presented(setup.time);
        no(&mut setup);
        assert_eq!(answer.try_recv(), Err(TryRecvError::Disconnected));
        assert_eq!(setup.control.prompt(), None);
        assert_eq!(setup.written(), "");
    }
}

#[test]
fn a_question_about_files_stays_through_a_lost_focus_commands_and_pastes() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    let answer = ask(&mut setup);
    setup.control.presented(setup.time);
    setup.event(InputEvent::FocusLost);
    setup.control.cancel_paste();
    setup.paste();
    setup.mouse(MouseKind::Down(MouseButton::Right), "", 1, 1, false);
    assert_eq!(
        setup.control.prompt(),
        Some("Overwrite 1 of 2 files? Enter/Esc")
    );
    assert!(setup.host.pasted.is_empty() && !setup.control.pastes());
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    // No second question is put over it.
    let (yes, other) = std::sync::mpsc::sync_channel(1);
    assert!(!setup.control.ask_overwrite(Vec::new(), yes));
    assert_eq!(other.try_recv(), Err(TryRecvError::Disconnected));
}

#[test]
fn enter_with_a_modifier_does_not_overwrite() {
    for mods in ["S", "C", "A"] {
        let mut setup = Setup::new("");
        let answer = ask(&mut setup);
        setup.control.presented(10_000);
        setup.time = 20_000;
        setup.key(vk::RETURN, mods, "\r");
        assert_eq!(answer.try_recv(), Err(TryRecvError::Disconnected), "{mods}");
        assert_eq!(setup.written(), "", "{mods}");
    }
}

#[test]
fn enter_with_a_modifier_does_not_paste() {
    // Also before the question could be seen: it is no answer that came early.
    for mods in ["S", "C", "A", "W"] {
        for seen in [true, false] {
            let mut setup = Setup::new("");
            setup.host.clipboard = Ok(Some("a\nb".to_owned()));
            if seen {
                setup.paste_and_show();
            } else {
                setup.paste();
            }
            assert!(setup.control.prompt().is_some(), "{mods} {seen}");
            setup.key(vk::RETURN, mods, "\r");
            // The question is gone, and neither the text nor the key was sent.
            assert_eq!(setup.control.prompt(), None, "{mods} {seen}");
            assert_eq!(setup.host.pasted, Vec::<Vec<u8>>::new(), "{mods} {seen}");
            assert_eq!(setup.written(), "", "{mods} {seen}");
        }
    }
}

/// A terminal in which programs may ask for the keyboard protocol, after one
/// has asked for `flags`.
fn with_protocol(flags: u8) -> Setup {
    let mut setup = Setup::new("");
    let config = Config {
        kitty_keyboard: true,
        ..Config::default()
    };
    setup.host.term = Term::new(config, &PaneSize::new(COLS, ROWS), VoidListener);
    setup.output(&format!("\x1b[>{flags}u"));
    setup
}

/// The key in the place of A, with its scan code.
fn a_key(mods: &str, text: &str) -> KeyStroke {
    KeyStroke {
        vk: u16::from(b'A'),
        scancode: 0x1E,
        count: 1,
        mods: held(mods),
        text: text.encode_utf16().collect(),
        unshifted: u32::from('A'),
        ..KeyStroke::default()
    }
}

fn shift_key(mods: &str) -> KeyStroke {
    KeyStroke {
        vk: 0x10,
        scancode: 0x2A,
        count: 1,
        mods: held(mods),
        ..KeyStroke::default()
    }
}

#[test]
fn a_release_is_sent_once_and_only_for_what_the_program_got() {
    let mut setup = with_protocol(3);
    setup.event(InputEvent::Key(a_key("C", "\x01")));
    assert_eq!(setup.written(), "\x1b[97;5u");
    assert!(setup.control.holds(&a_key("", "")));
    // Ctrl was let go of first.
    let outcome = setup.event(InputEvent::KeyUp(a_key("", "")));
    assert_eq!(outcome, Outcome::default());
    assert_eq!(setup.written(), "\x1b[97;1:3u");
    assert!(!setup.control.holds(&a_key("", "")));
    setup.event(InputEvent::KeyUp(a_key("", "")));
    assert_eq!(setup.written(), "");

    // A shortcut of the application is none of the program's business.
    setup.key(u16::from(b'C'), "CS", "\x03");
    setup.event(InputEvent::KeyUp(KeyStroke {
        vk: u16::from(b'C'),
        ..KeyStroke::default()
    }));
    assert_eq!(setup.written(), "");
}

/// Under all keys as escape codes, Alt+Tab left the program with an Alt that
/// was never let go of.
#[test]
fn a_loss_of_focus_releases_what_is_held() {
    let mut setup = with_protocol(11);
    let alt = KeyStroke {
        vk: 0x12,
        scancode: 0x38,
        count: 1,
        mods: held("A"),
        ..KeyStroke::default()
    };
    setup.event(InputEvent::Key(alt.clone()));
    setup.event(InputEvent::Key(a_key("A", "a")));
    setup.written();
    setup.event(InputEvent::FocusLost);
    // The last one first, without modifiers.
    assert_eq!(setup.written(), "\x1b[97;1:3u\x1b[57443;1:3u");
    assert!(!setup.control.holds(&alt));
    // Once only.
    setup.event(InputEvent::KeyUp(alt));
    setup.event(InputEvent::FocusLost);
    assert_eq!(setup.written(), "");
}

#[test]
fn a_release_is_for_the_pane_that_got_the_press() {
    let id = |n| PaneId::new(n).expect("not zero");
    let (first, mut second) = (with_protocol(3), with_protocol(3));
    second.event(InputEvent::Key(a_key("C", "\x01")));
    let panes = [(id(1), &first.control), (id(2), &second.control)];
    // The focus plays no part: it may be on the first pane by now.
    assert_eq!(route::holders(panes.into_iter(), &a_key("", "")), [id(2)]);
    assert_eq!(route::holders(panes.into_iter(), &shift_key("")), []);
}

#[test]
fn a_counted_press_is_a_press_and_repeats() {
    let mut setup = with_protocol(3);
    setup.event(InputEvent::Key(KeyStroke {
        count: 3,
        ..a_key("C", "\x01")
    }));
    assert_eq!(setup.written(), "\x1b[97;5u\x1b[97;5:2u\x1b[97;5:2u");
}

#[test]
fn modifier_keys_reach_a_program_that_asks_for_all_keys() {
    let mut setup = with_protocol(11);
    setup.output("some text");
    setup.down("", 0, 0);
    setup.mouse(MouseKind::Move, "", 3, 0, true);
    setup.up("", 3, 0);
    let selected = setup.host.term.selection.is_some();
    assert!(selected);
    let outcome = setup.event(InputEvent::Key(shift_key("S")));
    assert_eq!(outcome, Outcome::default());
    assert_eq!(setup.written(), "\x1b[57441;2u");
    setup.event(InputEvent::KeyUp(shift_key("")));
    assert_eq!(setup.written(), "\x1b[57441;1:3u");
    // Neither of them took the selection away.
    assert!(setup.host.term.selection.is_some());
}

#[test]
fn without_the_protocol_releases_and_modifiers_send_nothing() {
    for flags in [None, Some(1)] {
        let mut setup = flags.map_or_else(|| Setup::new(""), with_protocol);
        setup.event(InputEvent::Key(shift_key("S")));
        setup.event(InputEvent::KeyUp(shift_key("")));
        assert_eq!(setup.written(), "", "{flags:?}");
        setup.event(InputEvent::Key(a_key("C", "\x01")));
        setup.written();
        assert!(!setup.control.holds(&a_key("", "")), "{flags:?}");
        setup.event(InputEvent::KeyUp(a_key("", "")));
        assert_eq!(setup.written(), "", "{flags:?}");
    }
}

#[test]
fn an_enter_that_answers_a_question_has_no_release() {
    let mut setup = with_protocol(11);
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    setup.paste_and_show();
    let enter = KeyStroke {
        vk: vk::RETURN,
        scancode: 0x1C,
        count: 1,
        text: vec![u16::from(b'\r')],
        unshifted: 13,
        ..KeyStroke::default()
    };
    setup.event(InputEvent::Key(shift_key("S")));
    setup.event(InputEvent::Key(enter.clone()));
    setup.event(InputEvent::KeyUp(enter));
    assert_eq!(setup.written(), "");
}

/// Asks which shell is at the far end, about the paths of one file.
fn ask_far_end(setup: &mut Setup) {
    assert!(setup.control.ask_far_end(far_drop()));
}

fn far_drop() -> FarDrop {
    FarDrop {
        paths: vec![PathBuf::from(r"C:\w\a b")],
        session: Session { id: 40, created: 7 },
        note: None,
    }
}

fn letter(setup: &mut Setup, letter: u8, mods: &str) -> Outcome {
    let text = char::from(letter.to_ascii_lowercase()).to_string();
    setup.key(u16::from(letter), mods, &text)
}

#[test]
fn a_letter_after_the_question_was_read_names_the_far_shell() {
    for (key, shell) in [
        (b'L', FarShell::Linux),
        (b'P', FarShell::PowerShell),
        (b'C', FarShell::Cmd),
    ] {
        for mods in ["", "S"] {
            let mut setup = Setup::new("");
            ask_far_end(&mut setup);
            // Not yet on the screen, then not for long enough.
            setup.time = 5_000;
            assert_eq!(letter(&mut setup, key, mods).far_end, None);
            setup.control.presented(10_000);
            for pressed in [9_000, 10_000, 10_749] {
                setup.time = pressed;
                assert_eq!(letter(&mut setup, key, mods).far_end, None, "{pressed}");
            }
            assert!(setup.control.prompt().is_some());
            // A key held from before says nothing however long it is held.
            setup.time = 20_000;
            let held = setup.held_key(u16::from(key), mods, "x");
            assert_eq!(held.far_end, None);
            assert!(setup.control.prompt().is_some());
            setup.time = 10_750;
            let out = letter(&mut setup, key, mods);
            assert_eq!(out.far_end, Some((shell, far_drop())), "{mods}");
            assert!(out.clear_error);
            assert_eq!(setup.control.prompt(), None);
            // None of those presses reached the program.
            assert_eq!(setup.written(), "", "{mods}");
        }
    }
}

#[test]
fn every_other_key_cancels_the_far_end_question_and_reaches_no_program() {
    let others: [(u16, &str, &str); 8] = [
        // With the Win key a letter is a shortcut of the system.
        (b'L' as u16, "W", "l"),
        (vk::ESCAPE, "", "\x1b"),
        (vk::RETURN, "", "\r"),
        (b'Y' as u16, "", "y"),
        (b'L' as u16, "C", "\x0c"),
        (b'P' as u16, "A", "p"),
        (b'C' as u16, "CA", "ć"),
        (vk::SPACE, "", " "),
    ];
    for (key, mods, text) in others {
        // Before the question was on the screen and long after.
        for shown in [None, Some(10_000)] {
            let mut setup = Setup::new("");
            ask_far_end(&mut setup);
            if let Some(shown) = shown {
                setup.control.presented(shown);
            }
            setup.time = 20_000;
            let out = setup.key(key, mods, text);
            assert_eq!(out.far_end, None, "{key} {mods}");
            assert_eq!(setup.control.prompt(), None, "{key} {mods}");
            assert_eq!(setup.written(), "", "{key} {mods}");
        }
    }
    // Text that no key brought is an answer too: no.
    let mut setup = Setup::new("");
    ask_far_end(&mut setup);
    setup.event(InputEvent::Text {
        unit: u16::from(b'l'),
        repeat: 1,
    });
    assert_eq!(setup.control.prompt(), None);
    assert_eq!(setup.written(), "");
}

#[test]
fn the_far_end_question_goes_with_the_focus_and_is_the_only_one() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    ask_far_end(&mut setup);
    // It counts as a waiting paste, and no other question is put over it.
    assert!(setup.control.pastes());
    assert!(!setup.control.ask_far_end(far_drop()));
    let (yes, other) = std::sync::mpsc::sync_channel(1);
    assert!(!setup.control.ask_overwrite(Vec::new(), yes));
    assert_eq!(other.try_recv(), Err(TryRecvError::Disconnected));
    setup.event(InputEvent::FocusLost);
    assert_eq!(setup.control.prompt(), None);
    // A paste does not go beside it.
    ask_far_end(&mut setup);
    setup.mouse(MouseKind::Down(MouseButton::Right), "", 1, 1, false);
    assert_eq!(setup.control.prompt(), None);
    assert!(setup.host.pasted.is_empty());
    // Nor is it asked over another question.
    let answer = ask(&mut setup);
    assert!(!setup.control.ask_far_end(far_drop()));
    assert!(!setup.control.pastes());
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
}

#[test]
fn the_far_end_question_is_worded_to_fit_the_pane() {
    let mut setup = Setup::new("");
    ask_far_end(&mut setup);
    for (width, text) in [
        (
            200,
            "Shell at the far end? L = Linux, P = PowerShell, C = cmd, Esc = cancel",
        ),
        (40, "L = Linux, P = PowerShell, C = cmd"),
        (12, "Shell? L/P/C"),
        (10, "L/P/C?"),
        (0, "L/P/C?"),
    ] {
        assert_eq!(setup.control.prompt_within(width), Some(text), "{width}");
    }
}

/// A question that left the screen has to be read again from the start.
#[test]
fn a_question_that_was_out_of_sight_counts_its_time_again() {
    let mut setup = Setup::new("");
    let answer = ask(&mut setup);
    assert!(!setup.control.out_of_sight());
    setup.control.presented(10_000);
    assert!(setup.control.out_of_sight());
    // Long after it was first shown, and not on the screen.
    setup.time = 20_000;
    setup.enter();
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    setup.control.presented(30_000);
    setup.time = 30_749;
    setup.enter();
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    setup.time = 30_750;
    setup.enter();
    assert_eq!(answer.try_recv(), Ok(true));

    let mut setup = Setup::new("");
    ask_far_end(&mut setup);
    setup.control.presented(10_000);
    assert!(setup.control.out_of_sight());
    setup.time = 20_000;
    assert_eq!(letter(&mut setup, b'L', "").far_end, None);
    setup.control.presented(30_000);
    setup.time = 30_749;
    assert_eq!(letter(&mut setup, b'L', "").far_end, None);
    setup.time = 30_750;
    assert!(letter(&mut setup, b'L', "").far_end.is_some());
    assert_eq!(setup.written(), "");
}

#[test]
fn a_question_about_the_clipboard_is_not_taken_for_unseen() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    setup.paste_and_show();
    assert!(!setup.control.out_of_sight());
    setup.enter();
    assert_eq!(setup.host.pasted, [b"a\rb".to_vec()]);
}

/// A pane of a tab that types into all its panes, after `output`.
fn broadcasting(output: &str) -> Setup {
    let mut setup = Setup::new(output);
    setup.host.broadcasts = true;
    setup
}

/// Gives another pane what a broadcasting one handed on.
fn hand_on(from: &Outcome, to: &mut Setup) -> Outcome {
    match &from.shared {
        Some(Shared::Typed(typing)) => to.control.receive(typing, &mut to.host),
        other => panic!("nothing typed was handed on: {other:?}"),
    }
}

fn pane_ids(count: u32) -> Vec<PaneId> {
    (1..=count)
        .map(|n| PaneId::new(n).expect("not zero"))
        .collect()
}

#[test]
fn only_a_pane_of_a_broadcasting_tab_hands_input_on() {
    for broadcasts in [false, true] {
        let mut setup = with_protocol(11);
        setup.host.broadcasts = broadcasts;
        setup.host.clipboard = Ok(Some("a".to_owned()));
        let typed = [
            setup.key(u16::from(b'A'), "", "a"),
            setup.event(InputEvent::Text {
                unit: u16::from(b'z'),
                repeat: 1,
            }),
            setup.event(InputEvent::Key(shift_key("S"))),
        ];
        for out in typed {
            assert_eq!(out.shared.is_some(), broadcasts, "{out:?}");
        }
        let pasted = setup.paste();
        if broadcasts {
            // Left to the application, which pastes into every pane.
            assert_eq!(pasted.shared, Some(Shared::Paste("a".to_owned())));
            assert!(setup.host.pasted.is_empty());
        } else {
            assert_eq!(pasted.shared, None);
            assert_eq!(setup.host.pasted, [b"a".to_vec()]);
        }
    }
}

/// A right click pastes, and so does the command of the menu.
#[test]
fn a_paste_by_mouse_or_menu_is_handed_on() {
    let mut setup = broadcasting("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    let click = setup.mouse(MouseKind::Down(MouseButton::Right), "", 1, 1, false);
    let menu = setup.control.run(Action::Paste, &mut setup.host);
    for out in [click, menu] {
        assert_eq!(out.shared, Some(Shared::Paste("a\nb".to_owned())));
    }
    assert_eq!(setup.control.prompt(), None);
    assert!(setup.host.pasted.is_empty() && setup.host.written.is_empty());
}

#[test]
fn shortcuts_and_the_mouse_stay_with_their_pane() {
    let mut setup = broadcasting(&numbered(20));
    setup.host.other_panes = true;
    for (key, mods) in [
        (u16::from(b'A'), "CS"),
        (u16::from(b'C'), "CS"),
        (u16::from(b'E'), "CS"),
        (u16::from(b'X'), "CS"),
        (vk::TAB, "C"),
        (vk::PRIOR, "S"),
    ] {
        assert_eq!(setup.key(key, mods, "").shared, None, "{key:#x} {mods}");
    }
    assert_eq!(setup.down("", 0, 0).shared, None);
    assert_eq!(setup.up("", 5, 0).shared, None);
    assert_eq!(setup.wheel("", 120).shared, None);
    assert_eq!(setup.written(), "");
}

#[test]
fn every_pane_encodes_what_is_typed_for_its_own_terminal() {
    let mut from = broadcasting("");
    let mut cursor = Setup::new("\x1b[?1h");
    let mut kitty = with_protocol(1);

    let up = from.event(InputEvent::Key(KeyStroke {
        vk: vk::UP,
        scancode: 0x48,
        extended: true,
        count: 1,
        ..KeyStroke::default()
    }));
    hand_on(&up, &mut cursor);
    hand_on(&up, &mut kitty);
    assert_eq!(from.written(), "\x1b[A");
    assert_eq!(cursor.written(), "\x1bOA");
    assert_eq!(kitty.written(), "\x1b[A");

    let escape = from.escape();
    hand_on(&escape, &mut cursor);
    hand_on(&escape, &mut kitty);
    assert_eq!(from.written(), "\x1b");
    assert_eq!(cursor.written(), "\x1b");
    assert_eq!(kitty.written(), "\x1b[27u");

    // A letter of AltGr is text to all of them.
    let letter = from.key(u16::from(b'A'), "CA", "ą");
    hand_on(&letter, &mut kitty);
    assert_eq!(from.written(), "ą");
    assert_eq!(kitty.written(), "ą");

    // So is composed text, and a counted press keeps its count.
    let composed = from.event(InputEvent::Text {
        unit: u16::from(b'z'),
        repeat: 3,
    });
    hand_on(&composed, &mut kitty);
    assert_eq!(kitty.written(), "zzz");
    let counted = from.event(InputEvent::Key(KeyStroke {
        count: 3,
        ..a_key("C", "\x01")
    }));
    hand_on(&counted, &mut kitty);
    assert_eq!(from.written(), "zzz\x01\x01\x01");
    assert_eq!(kitty.written(), "\x1b[97;5u\x1b[97;5u\x1b[97;5u");
}

/// The pane typed into has nothing to send for the menu key, another has.
#[test]
fn a_key_that_means_nothing_here_is_handed_on_all_the_same() {
    let mut from = broadcasting("");
    let mut kitty = with_protocol(11);
    let menu = from.key(0x5D, "", "");
    assert_eq!(from.written(), "");
    hand_on(&menu, &mut kitty);
    assert_eq!(kitty.written(), "\x1b[57363u");

    // Likewise a modifier on its own.
    let shift = from.event(InputEvent::Key(shift_key("S")));
    hand_on(&shift, &mut kitty);
    assert_eq!(from.written(), "");
    assert_eq!(kitty.written(), "\x1b[57441;2u");
    assert!(kitty.control.holds(&shift_key("")));
}

#[test]
fn a_release_goes_to_every_pane_that_got_the_press() {
    let mut from = with_protocol(3);
    from.host.broadcasts = true;
    let mut asks = with_protocol(3);
    let mut plain = Setup::new("");
    let press = from.event(InputEvent::Key(a_key("C", "\x01")));
    hand_on(&press, &mut asks);
    hand_on(&press, &mut plain);
    let ids = pane_ids(3);
    let panes = [
        (ids[0], &from.control),
        (ids[1], &asks.control),
        (ids[2], &plain.control),
    ];
    assert_eq!(
        route::holders(panes.into_iter(), &a_key("", "")),
        ids[..2].to_vec()
    );
}

#[test]
fn a_pane_with_a_question_takes_nothing_from_the_others() {
    let mut from = broadcasting("");
    let mut asked = Setup::new("");
    let answer = ask(&mut asked);
    asked.control.presented(0);
    asked.time = 10_000;
    let typed = [
        from.enter(),
        from.escape(),
        from.key(u16::from(b'L'), "", "l"),
        from.event(InputEvent::Text {
            unit: u16::from(b'z'),
            repeat: 1,
        }),
    ];
    assert!(!asked.control.takes_broadcast());
    for out in typed {
        assert_eq!(hand_on(&out, &mut asked), Outcome::default());
        assert!(asked.control.prompt().is_some());
    }
    assert_eq!(asked.written(), "");
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    // With the question gone it takes part again.
    asked.control.cancel_overwrite();
    assert!(asked.control.takes_broadcast());
    hand_on(&from.enter(), &mut asked);
    assert_eq!(asked.written(), "\r");
}

#[test]
fn one_answer_agrees_to_a_paste_into_all_panes() {
    let text = "a\r\nb\r\nc\r\n";
    let ids = pane_ids(4);
    let mut setup = broadcasting("");
    assert!(setup.control.ask_paste_all(text.to_owned(), ids.clone()));
    // One question at a time.
    assert!(!setup.control.ask_paste_all("x".to_owned(), ids.clone()));
    assert!(setup.control.pastes() && !setup.control.takes_broadcast());
    // An Enter before the question is on the screen answers nothing.
    assert_eq!(setup.enter().shared, None);
    setup.control.presented(setup.time);
    let out = setup.enter();
    assert_eq!(
        out.shared,
        Some(Shared::Agreed {
            text: text.to_owned(),
            into: ids.clone(),
        })
    );
    assert_eq!(setup.control.prompt(), None);
    assert!(setup.host.pasted.is_empty());
    assert_eq!(setup.written(), "");
}

#[test]
fn a_key_that_cancels_a_paste_into_all_panes_is_handed_to_none() {
    for (key, text) in [(vk::ESCAPE, "\x1b"), (u16::from(b'N'), "n")] {
        let mut setup = broadcasting("");
        assert!(setup.control.ask_paste_all("a\nb".to_owned(), pane_ids(2)));
        setup.control.presented(setup.time);
        assert_eq!(setup.key(key, "", text).shared, None);
        assert_eq!(setup.control.prompt(), None);
        assert_eq!(setup.written(), "");
    }
    // Composed text cancels it too.
    let mut setup = broadcasting("");
    assert!(setup.control.ask_paste_all("a\nb".to_owned(), pane_ids(2)));
    let out = setup.event(InputEvent::Text {
        unit: u16::from(b'z'),
        repeat: 1,
    });
    assert_eq!(out.shared, None);
    assert_eq!(setup.control.prompt(), None);
    assert_eq!(setup.written(), "");
}

#[test]
fn the_question_about_all_panes_has_shorter_wordings() {
    let mut setup = broadcasting("");
    assert!(
        setup
            .control
            .ask_paste_all("a\nb\nc".to_owned(), pane_ids(4))
    );
    for (width, wording) in [
        (
            80,
            "Paste 3 lines into 4 panes? Enter = paste, Esc = cancel",
        ),
        (50, "Paste into 4 panes? Enter = paste, Esc = cancel"),
        (40, "Paste into 4 panes? Enter/Esc"),
        (20, "4 panes? Enter/Esc"),
        (12, "Enter/Esc?"),
    ] {
        assert_eq!(setup.control.prompt_within(width), Some(wording), "{width}");
    }
    assert!(setup.control.cancel_paste_all());
    assert!(!setup.control.cancel_paste_all());

    assert!(
        setup
            .control
            .ask_paste_all("ls\r\n".to_owned(), pane_ids(1))
    );
    assert_eq!(
        setup.control.prompt(),
        Some("Paste 1 line into 1 pane? Enter = paste, Esc = cancel")
    );
    // A question about one pane's own paste is another matter.
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("a\nb".to_owned()));
    setup.paste();
    assert!(!setup.control.cancel_paste_all());
    assert!(setup.control.prompt().is_some());
}

/// Holds Enter for longer than a test runs.
fn hold(setup: &mut Setup) {
    let until = Instant::now() + Duration::from_secs(600);
    setup.control.hold_enter(until);
}

/// Every press that ends a line, the Enter of the keypad included.
fn press_line_ends(setup: &mut Setup) {
    setup.enter();
    setup.key(vk::RETURN, "S", "\r");
    setup.key(vk::RETURN, "C", "\n");
    setup.key(vk::RETURN, "A", "");
    setup.key(u16::from(b'M'), "C", "\r");
    setup.key(u16::from(b'J'), "C", "\n");
    // Without the character that Windows makes of them.
    setup.key(u16::from(b'M'), "CS", "");
    setup.event(InputEvent::Key(KeyStroke {
        vk: vk::RETURN,
        extended: true,
        count: 1,
        ..KeyStroke::default()
    }));
    for unit in *b"\r\n" {
        setup.event(InputEvent::Text {
            unit: u16::from(unit),
            repeat: 1,
        });
    }
}

#[test]
fn after_a_drop_no_line_end_reaches_the_program() {
    let mut setup = Setup::new("");
    hold(&mut setup);
    press_line_ends(&mut setup);
    assert_eq!(setup.written(), "");
    // What ends no line goes on.
    setup.key(u16::from(b'M'), "", "m");
    setup.key(vk::TAB, "", "\t");
    setup.escape();
    assert_eq!(setup.written(), "m\t\x1b");
    setup.control.release_enter();
    setup.enter();
    assert_eq!(setup.written(), "\r");
}

#[test]
fn a_hold_that_has_run_out_keeps_nothing() {
    let mut setup = Setup::new("");
    setup.control.hold_enter(Instant::now());
    setup.enter();
    assert_eq!(setup.written(), "\r");
}

#[test]
fn an_enter_that_was_kept_is_not_sent_by_its_repeats() {
    let mut setup = Setup::new("");
    hold(&mut setup);
    setup.enter();
    setup.control.release_enter();
    setup.held_key(vk::RETURN, "", "\r");
    setup.held_key(vk::RETURN, "", "\r");
    assert_eq!(setup.written(), "");
    // Pressed anew it is the shell's again, and so are its repeats.
    setup.enter();
    setup.held_key(vk::RETURN, "", "\r");
    assert_eq!(setup.written(), "\r\r");
}

#[test]
fn a_kept_line_end_goes_to_no_pane_of_the_tab_and_comes_from_none() {
    let mut setup = Setup::new("");
    setup.host.broadcasts = true;
    hold(&mut setup);
    assert_eq!(setup.enter().shared, None);
    assert!(setup.key(u16::from(b'A'), "", "a").shared.is_some());
    // From another pane of the tab.
    let event = key_event(
        &KeyStroke {
            vk: vk::RETURN,
            count: 1,
            ..KeyStroke::default()
        },
        "\r".to_owned(),
    );
    for typing in [
        Typing::Key { event, count: 1 },
        Typing::Text("\r".to_owned()),
        Typing::Text("b".to_owned()),
    ] {
        setup.control.receive(&typing, &mut setup.host);
    }
    assert_eq!(setup.written(), "ab");
}

#[test]
fn a_paste_with_a_line_end_is_refused_after_a_drop() {
    let mut setup = Setup::new("");
    setup.host.clipboard = Ok(Some("echo one\r\necho two".to_owned()));
    hold(&mut setup);
    for broadcasts in [false, true] {
        setup.host.broadcasts = broadcasts;
        let out = setup.paste();
        assert_eq!(out.error.as_deref(), Some(HELD_PASTE), "{broadcasts}");
        assert_eq!(out.shared, None);
        assert_eq!(setup.control.prompt(), None);
    }
    // From a paste into all panes of the tab, bracketed or not.
    for bracketed in [false, true] {
        let out = setup
            .control
            .paste_made("echo\n", bracketed, &mut setup.host);
        assert_eq!(out.error.as_deref(), Some(HELD_PASTE), "{bracketed}");
    }
    assert!(setup.host.pasted.is_empty());
    // The paths of another drop hold no line end.
    let out = setup
        .control
        .paste_made(r"C:\a.txt ", false, &mut setup.host);
    assert_eq!(out.error, None);
    assert_eq!(setup.host.pasted.len(), 1);
}

#[test]
fn the_question_about_overwriting_takes_the_hold_over() {
    let mut setup = Setup::new("");
    hold(&mut setup);
    let answer = ask(&mut setup);
    setup.escape();
    assert_eq!(answer.try_recv(), Err(TryRecvError::Disconnected));
    setup.enter();
    assert_eq!(setup.written(), "\r");
}

#[test]
fn a_pane_that_sends_takes_only_the_key_that_cancels() {
    let mut setup = Setup::new("");
    setup.host.gate = Gate::Sending;
    setup.host.broadcasts = true;
    setup.host.clipboard = Ok(Some("echo".to_owned()));
    for (vk, mods, text) in [
        (u16::from(b'A'), "", "a"),
        (vk::RETURN, "", "\r"),
        (0x1B, "", "\x1b"),
        (u16::from(b'D'), "C", "\x04"),
    ] {
        let out = setup.key(vk, mods, text);
        assert_eq!(
            (out.cancel_send, out.shared, out.typed),
            (false, None, false),
            "{vk}"
        );
    }
    for vk in [u16::from(b'C'), 0x03] {
        let out = setup.key(vk, "C", "\x03");
        assert!(out.cancel_send, "{vk}");
        assert_eq!(out.shared, None);
    }
    let out = setup.paste();
    assert_eq!(out.error.as_deref(), Some(NOT_PASTED));
    assert_eq!(out.shared, None);
    let typing = Typing::Text("b".to_owned());
    setup.control.receive(&typing, &mut setup.host);
    assert_eq!(setup.written(), "");
    assert!(setup.host.pasted.is_empty());
}

#[test]
fn any_input_between_the_yes_and_the_start_ends_the_send_and_reaches_nothing() {
    let looking = || {
        let mut setup = Setup::new("");
        setup.host.gate = Gate::Looking;
        setup.host.broadcasts = true;
        setup.host.clipboard = Ok(Some("echo".to_owned()));
        setup
    };
    for (vk, mods, text) in [
        (u16::from(b'A'), "", "a"),
        (vk::RETURN, "", "\r"),
        (0x1B, "", "\x1b"),
        (u16::from(b'C'), "C", "\x03"),
    ] {
        let mut setup = looking();
        let out = setup.key(vk, mods, text);
        assert_eq!(
            (out.cancel_send, out.shared, out.typed),
            (true, None, false),
            "{vk}"
        );
        assert!(!out.clear_error);
        assert_eq!(setup.written(), "");
    }
    let mut setup = looking();
    let out = setup.paste();
    assert!(out.cancel_send);
    assert_eq!(out.error.as_deref(), Some(PASTE_ENDS_SEND));
    assert!(setup.host.pasted.is_empty());
    // What another pane of the tab types is not input of this one.
    let typing = Typing::Text("b".to_owned());
    let out = setup.control.receive(&typing, &mut setup.host);
    assert!(!out.cancel_send);
    assert_eq!(setup.written(), "");
}

#[test]
fn after_input_ended_a_send_nothing_typed_is_taken_for_a_while() {
    let mut setup = Setup::new("");
    setup.host.broadcasts = true;
    setup.host.clipboard = Ok(Some("echo".to_owned()));
    let long = Instant::now() + Duration::from_secs(600);
    setup.control.hold_input(long);
    for (vk, mods, text) in [
        (u16::from(b'A'), "", "a"),
        (vk::RETURN, "", "\r"),
        (u16::from(b'C'), "C", "\x03"),
    ] {
        let out = setup.key(vk, mods, text);
        // Nothing, and the message of the pane stays.
        assert_eq!(out, Outcome::default(), "{vk}");
    }
    let out = setup.paste();
    assert_eq!(out, Outcome::default());
    assert_eq!(setup.written(), "");
    assert!(setup.host.pasted.is_empty());
    // A command of the application still runs.
    let out = setup.key(u16::from(b'T'), "CS", "\x14");
    assert!(out.command.is_some() && !out.clear_error, "{out:?}");
    // Once the time is over, a key is taken and clears the message.
    setup.control.hold_input(Instant::now());
    let out = setup.key(u16::from(b'B'), "", "b");
    assert!(out.clear_error);
    assert_eq!(setup.written(), "b");

    // A key held through it says nothing until it is pressed anew.
    setup.control.hold_input(long);
    setup.key(u16::from(b'D'), "", "d");
    setup.control.hold_input(Instant::now());
    setup.held_key(u16::from(b'D'), "", "d");
    assert_eq!(setup.written(), "");

    // A question of a new send is answered all the same.
    setup.control.hold_input(long);
    let (yes, answer) = std::sync::mpsc::sync_channel(1);
    let wordings = vec!["Send? Enter/Esc".to_owned()];
    assert!(setup.control.ask_send(wordings, yes, true, false));
    setup.control.presented(setup.time);
    setup.time += ARM_MS;
    setup.enter();
    assert_eq!(answer.try_recv(), Ok(SendAnswer::Send));
}

#[test]
fn the_yes_to_a_send_is_remembered_until_the_next_question() {
    let mut setup = Setup::new("");
    let ask = |setup: &mut Setup| {
        let (yes, answer) = std::sync::mpsc::sync_channel(1);
        let wordings = vec!["Send? Enter/Esc".to_owned()];
        assert!(setup.control.ask_send(wordings, yes, true, false));
        setup.control.presented(setup.time);
        setup.time += ARM_MS;
        answer
    };
    let _answer = ask(&mut setup);
    assert!(!setup.control.agreed_send());
    setup.enter();
    assert!(setup.control.agreed_send());
    let _answer = ask(&mut setup);
    assert!(!setup.control.agreed_send());
    setup.key(0x1B, "", "\x1b");
    assert!(!setup.control.agreed_send());
}

#[test]
fn what_finds_the_pane_wired_is_dropped_but_a_paste_is_said() {
    let mut setup = Setup::new("");
    setup.host.write_error = Some(InputError::Wired);
    setup.host.paste_error = Some(InputError::Wired);
    assert_eq!(setup.key(u16::from(b'A'), "", "a").error, None);
    let out = setup.control.paste_made("echo", false, &mut setup.host);
    assert_eq!(out.error.as_deref(), Some(NOT_PASTED));
}

#[test]
fn a_question_about_sending_waits_for_a_read_enter_or_the_letter() {
    let ask = |setup: &mut Setup, leaves, command| {
        let (yes, answer) = std::sync::mpsc::sync_channel(1);
        let wordings = vec!["Send? Enter/Esc".to_owned()];
        assert!(setup.control.ask_send(wordings, yes, leaves, command));
        answer
    };
    let letter = u16::from(b'C');
    // Too early, then read.
    let mut setup = Setup::new("");
    let answer = ask(&mut setup, true, false);
    setup.enter();
    assert_eq!(answer.try_recv(), Err(TryRecvError::Empty));
    setup.control.presented(setup.time);
    setup.time += ARM_MS;
    setup.enter();
    assert_eq!(answer.try_recv(), Ok(SendAnswer::Send));
    // C answers only where there is a command; else it is any other key.
    for (command, got) in [
        (true, Ok(SendAnswer::CopyCommand)),
        (false, Err(TryRecvError::Disconnected)),
    ] {
        let answer = ask(&mut setup, false, command);
        setup.control.presented(setup.time);
        setup.time += ARM_MS;
        setup.key(letter, "", "c");
        assert_eq!(answer.try_recv(), got, "{command}");
    }
    // Leaving the pane takes only the question that goes with it.
    for (leaves, got) in [
        (true, TryRecvError::Disconnected),
        (false, TryRecvError::Empty),
    ] {
        setup.control.cancel_send_question();
        let answer = ask(&mut setup, leaves, false);
        setup.control.cancel_paste();
        assert_eq!(answer.try_recv(), Err(got), "{leaves}");
    }
    assert_eq!(setup.written(), "");
}
