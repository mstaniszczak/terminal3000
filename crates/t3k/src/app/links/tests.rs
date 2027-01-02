//! Links with the application: events are given to it directly and its message
//! loop never runs, so neither the real pointer nor the real keyboard has a
//! say. The windows never take the focus and nothing is opened.

use std::cell::{RefCell, RefMut};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use t3k_core::ShellCommand;
use t3k_core::alacritty_terminal::grid::Scroll;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::alacritty_terminal::vte::ansi::Processor;
use t3k_core::command::Command;
use t3k_core::model::Side;

use super::super::event::KeyStroke;
use super::super::preferences::{Editor, Preferences};
use super::super::{ClipboardChoice, Serve, Settings, start_tabs};
use super::*;
use crate::frame::CellFlags;
use crate::frame::PixelRect;
use crate::frame::chrome::FindHit;
use crate::frame::geometry::{CellMetrics, FontUnits, em_pixels};
use crate::frame::recovery::DeviceKind;
use crate::platform::types::PointerShape;

const ROWS: u16 = 10;
const NONE: &str = "";
const ONE: &str = "https://example.com/one";
const TWO: &str = "https://example.com/two";

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        ..Mods::default()
    }
}

/// An application of one pane, whose shell, a `cmd`, waits at its prompt.
struct Fixture {
    app: Rc<RefCell<App>>,
    directory: PathBuf,
    /// The time of the next mouse message, apart enough that no two clicks
    /// make a double one.
    time: std::cell::Cell<u32>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.app().close();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Fixture {
    fn new(name: &str) -> Self {
        let directory = format!("t3k-links-test-{}-{name}", std::process::id());
        let directory = std::env::temp_dir().join(directory);
        std::fs::create_dir_all(&directory).expect("a directory");
        let file = directory.join("settings.json");
        std::fs::write(&file, "{}").expect("the settings file");
        let system = crate::platform::system_directory().expect("the system");
        let shell = ShellCommand::new(system.join("cmd.exe"), ["/d", "/k", "prompt $G"]);
        let settings = Settings {
            shells: vec![shell.clone()],
            cells: (60, u32::from(ROWS)),
            device: DeviceKind::Warp,
            activate: false,
            clipboard: ClipboardChoice::Private(None),
            trace_input: true,
            preferences: Preferences::load(
                Some(file),
                Editor::Recorded(Vec::new()),
                Path::new(&system),
            ),
            serve: Serve::Nobody,
        };
        let app = start_tabs(settings, 1, 1, (1, 1), shell).expect("the application");
        app.borrow_mut().ignore_pointer();
        let fixture = Self {
            app,
            directory,
            time: std::cell::Cell::new(0),
        };
        // The shell runs from the start: what it writes then, which clears the
        // screen, must not come after what a test writes.
        fixture.settle();
        fixture
    }

    fn app(&self) -> RefMut<'_, App> {
        self.app.borrow_mut()
    }

    fn pane(&self) -> PaneId {
        self.app().focused_pane().expect("a pane")
    }

    /// Has the terminal take `output`, as from the program, and nothing more.
    fn output(&self, output: &str) {
        let pane = self.pane();
        let app = self.app();
        let pane = &app.slot(pane).expect("the pane").pane;
        pane.update_term(|term| {
            let mut parser: Processor = Processor::new();
            parser.advance(term, output.as_bytes());
        })
        .expect("a terminal");
    }

    /// What the loop does with a pane that changed, its copy included.
    fn consume(&self) {
        let pane = self.pane();
        self.app().consume(pane, true, Instant::now());
    }

    /// [`Fixture::output`] that the loop has seen.
    fn feed(&self, output: &str) {
        self.output(output);
        self.consume();
    }

    fn mouse(&self, kind: MouseKind, mods: Mods, col: u16, row: u16) {
        let pane = self.pane();
        let view = self.app().win.view(pane).expect("a view");
        let at = |start: u32, cell: u32, index: u16| {
            i32::try_from(start + cell * u32::from(index) + cell / 2).expect("small")
        };
        let time = self.time.get() + 10_000;
        self.time.set(time);
        let event = InputEvent::Mouse(MouseInput {
            kind,
            x: at(view.pane.x, view.cell.width, col),
            y: at(view.pane.y, view.cell.height, row),
            mods,
            time,
        });
        self.app().route(event, Instant::now());
    }

    fn move_to(&self, mods: Mods, col: u16, row: u16) {
        self.mouse(MouseKind::Move, mods, col, row);
    }

    fn down(&self, mods: Mods, col: u16, row: u16) {
        self.mouse(MouseKind::Down(MouseButton::Left), mods, col, row);
    }

    fn up(&self, mods: Mods, col: u16, row: u16) {
        self.mouse(MouseKind::Up(MouseButton::Left), mods, col, row);
    }

    fn click(&self, mods: Mods, col: u16, row: u16) {
        self.down(mods, col, row);
        self.up(mods, col, row);
    }

    /// The address of the underlined link, or nothing.
    fn hovered(&self) -> String {
        let app = self.app();
        app.hovered_link()
            .map(|link| link.address.clone())
            .unwrap_or_default()
    }

    fn opened(&self) -> Vec<String> {
        self.app().opened_links().to_vec()
    }

    fn selection(&self) -> Option<String> {
        let pane = self.pane();
        let app = self.app();
        let pane = &app.slot(pane).expect("the pane").pane;
        pane.read_term(|term| term.selection_to_string())
            .expect("a terminal")
    }

    fn lines(&self) -> Vec<String> {
        let pane = self.pane();
        self.app().slot(pane).expect("the pane").screen.lines()
    }

    /// How many cells of the screen are underlined.
    fn underlined(&self) -> usize {
        let pane = self.pane();
        let app = self.app();
        let frame = app.slot(pane).expect("the pane").screen.frame();
        (0..frame.rows())
            .filter_map(|row| frame.row(row))
            .flat_map(|row| row.cells())
            .filter(|cell| cell.flags.contains(CellFlags::UNDERLINE))
            .count()
    }

    /// The bytes sent to the program since the last look.
    fn sent(&self) -> String {
        let pane = self.pane();
        let mut app = self.app();
        let slot = app.win.panes.get_mut(pane).expect("the pane");
        let trace = slot.trace.as_mut().expect("a record");
        std::mem::take(trace).head_hex()
    }

    /// Returns once a prompt is on the screen, which has then stayed as it is
    /// for a while.
    fn settle(&self) {
        let started = Instant::now();
        let mut last = (Vec::new(), Instant::now());
        loop {
            assert!(started.elapsed() < Duration::from_secs(60), "no prompt");
            std::thread::sleep(Duration::from_millis(100));
            self.consume();
            let lines = self.lines();
            if lines != last.0 {
                last = (lines, Instant::now());
            } else if last.1.elapsed() >= Duration::from_secs(1)
                && last.0.iter().any(|line| line.ends_with('>'))
            {
                return;
            }
        }
    }

    /// Consumes the pane, as the loop does, until `done`.
    fn until(&self, done: impl Fn(&Self) -> bool) {
        let started = Instant::now();
        while !done(self) {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "{:?}",
                self.lines()
            );
            std::thread::sleep(Duration::from_millis(100));
            self.consume();
        }
    }

    /// The columns of the grid that was copied last.
    fn columns(&self) -> u16 {
        let pane = self.pane();
        let app = self.app();
        app.slot(pane).expect("the pane").screen.frame().cols()
    }

    /// Has the program ask for the mouse. ConPTY does not
    /// hand every mode on, so it is given to the terminal itself; the pane
    /// publishes it once the shell has printed something after.
    fn read_the_mouse(&self) {
        let pane = self.pane();
        self.feed("\x1b[?1000h\x1b[?1006h");
        let started = Instant::now();
        loop {
            {
                let app = self.app();
                let pane = &app.slot(pane).expect("the pane").pane;
                if pane.mode().contains(TermMode::MOUSE_REPORT_CLICK) {
                    break;
                }
                pane.write_input(b"\r").expect("written");
            }
            assert!(started.elapsed() < Duration::from_secs(60), "no mode");
            std::thread::sleep(Duration::from_millis(100));
        }
        self.settle();
    }
}

/// Clears the screen and writes `text` from its first cell.
fn page(text: &str) -> String {
    format!("\x1b[2J\x1b[3J\x1b[H{text}")
}

fn hyperlink(address: &str, text: &str) -> String {
    format!("\x1b]8;;{address}\x1b\\{text}\x1b]8;;\x1b\\")
}

#[test]
fn a_program_that_reads_the_mouse_gets_neither_press_nor_release() {
    let fixture = Fixture::new("reported");
    fixture.read_the_mouse();
    fixture.feed(&page(&format!("{ONE} and text")));
    fixture.sent();

    fixture.click(ctrl(), 4, 0);
    assert_eq!(fixture.opened(), [ONE]);
    assert_eq!(fixture.sent(), NONE);

    // It does read the mouse: beside the link, and without Ctrl on it.
    fixture.click(ctrl(), 30, 0);
    assert_ne!(fixture.sent(), NONE);
    fixture.click(Mods::default(), 4, 0);
    assert_ne!(fixture.sent(), NONE);
    assert_eq!(fixture.opened(), [ONE]);
}

#[test]
fn a_ctrl_click_on_a_link_leaves_the_selection_as_it_is() {
    let fixture = Fixture::new("selection");
    fixture.feed(&page(&format!("plain {ONE}")));
    fixture.down(Mods::default(), 0, 0);
    fixture.move_to(Mods::default(), 4, 0);
    fixture.up(Mods::default(), 4, 0);
    let selected = fixture.selection();
    assert!(selected.is_some(), "nothing was selected");

    fixture.click(ctrl(), 10, 0);
    assert_eq!(fixture.opened(), [ONE]);
    assert_eq!(fixture.selection(), selected);
    // A click without Ctrl takes it away, so this can be told apart.
    fixture.click(Mods::default(), 10, 0);
    assert_eq!(fixture.selection(), None);
}

#[test]
fn a_press_that_is_dragged_away_opens_and_selects_nothing() {
    let fixture = Fixture::new("away");
    fixture.feed(&page(ONE));
    fixture.down(ctrl(), 3, 0);
    fixture.move_to(ctrl(), 40, 4);
    fixture.up(ctrl(), 40, 4);
    assert_eq!(fixture.opened(), [NONE; 0]);
    assert_eq!(fixture.selection(), None);
}

#[test]
fn while_a_link_is_pressed_the_underline_stays() {
    let fixture = Fixture::new("pressed");
    fixture.feed(&page(&format!("{ONE}\r\n{TWO}")));
    fixture.down(ctrl(), 3, 0);
    fixture.move_to(ctrl(), 3, 1);
    assert_eq!(fixture.hovered(), ONE);
    fixture.consume();
    assert_eq!(fixture.hovered(), ONE);
    fixture.up(ctrl(), 3, 1);
    assert_eq!(fixture.opened(), [NONE; 0]);
    // Released: what is under the pointer now.
    assert_eq!(fixture.hovered(), TWO);
}

#[test]
fn a_move_or_a_click_without_ctrl_takes_the_underline_away() {
    let fixture = Fixture::new("released");
    fixture.feed(&page(ONE));
    fixture.move_to(ctrl(), 3, 0);
    fixture.consume();
    assert_eq!(
        (fixture.hovered().as_str(), fixture.underlined()),
        (ONE, 23)
    );
    fixture.move_to(Mods::default(), 3, 0);
    fixture.consume();
    assert_eq!(
        (fixture.hovered().as_str(), fixture.underlined()),
        (NONE, 0)
    );
    fixture.move_to(ctrl(), 3, 0);
    fixture.click(Mods::default(), 3, 0);
    assert_eq!(fixture.hovered(), NONE);
    assert_eq!(fixture.opened(), [NONE; 0]);
}

#[test]
fn losing_the_focus_ends_the_underline_and_the_press() {
    let fixture = Fixture::new("focus");
    fixture.feed(&page(ONE));
    fixture.down(ctrl(), 3, 0);
    assert_eq!(fixture.hovered(), ONE);
    fixture.app().route(InputEvent::FocusLost, Instant::now());
    fixture.consume();
    assert_eq!(
        (fixture.hovered().as_str(), fixture.underlined()),
        (NONE, 0)
    );
    // The release that comes when the button is let go at last.
    fixture.up(Mods::default(), 3, 0);
    assert_eq!(fixture.opened(), [NONE; 0]);
}

/// No event reaches the application here: the pane is consumed, as by the loop.
#[test]
fn output_under_a_resting_pointer_is_looked_at_again() {
    let fixture = Fixture::new("output");
    fixture.feed(&page(ONE));
    fixture.move_to(ctrl(), 3, 0);
    assert_eq!(fixture.hovered(), ONE);
    let longer = format!("{TWO}-longer");
    fixture.output(&page(&longer));
    assert_eq!(fixture.hovered(), ONE);
    fixture.consume();
    assert_eq!(fixture.hovered(), longer);
    assert_eq!(fixture.underlined(), longer.len());
}

#[test]
fn a_new_layout_under_a_resting_pointer_is_looked_at_again() {
    let fixture = Fixture::new("layout");
    let row = format!("https://example.com/{}", "a".repeat(30));
    fixture.feed(&page(&[row.as_str(); 6].join("\r\n")));
    fixture.move_to(ctrl(), 45, 4);
    assert_eq!(fixture.hovered(), row);
    // The new pane takes the right half, with the pointer in it.
    fixture
        .app()
        .run_command(Command::PaneSplit(Side::Right))
        .expect("the command");
    assert_eq!(fixture.hovered(), NONE);
}

/// Zooming out brings other text under a pointer that rests with Ctrl held,
/// here into a column that the pane does not have until its next size.
#[test]
fn a_zoom_under_a_resting_pointer_is_looked_at_again() {
    let fixture = Fixture::new("zoom");
    // Wraps in the 60 columns of the pane, and no longer in those of smaller
    // text. The shell writes it, so that the console host has it too.
    let link = "https://example.com/zoom-ed";
    let pane = fixture.pane();
    let typed = format!("cls&echo {} {link}\r", "x".repeat(40));
    fixture
        .app()
        .slot(pane)
        .expect("the pane")
        .pane
        .write_input(typed.as_bytes())
        .expect("written");
    fixture.until(|fixture| fixture.lines()[1] == "/zoom-ed");
    fixture.settle();
    fixture.move_to(ctrl(), 51, 0);
    assert_eq!(fixture.hovered(), link, "{:?}", fixture.lines());
    let pointer = fixture.app().win.pointer.expect("on the window");

    for _ in 0..2 {
        fixture
            .app()
            .run_command(Command::ZoomOut)
            .expect("zoomed out");
    }
    fixture.app().settle_text_size(Instant::now());
    let view = fixture.app().win.view(pane).expect("a view");
    let across = u32::try_from(pointer.0).expect("in the window") - view.pane.x;
    assert!(across / view.cell.width >= 60, "{across} {:?}", view.cell);
    // What the next frame does, and those after it.
    fixture.app().win.flush_grids();
    fixture.until(|fixture| fixture.columns() > 60);
    fixture.settle();
    assert_eq!(fixture.hovered(), link, "{:?}", fixture.lines());
    assert_eq!(fixture.underlined(), link.len());
}

/// The row that says where a hyperlink leads is cut to the columns of the
/// larger text as soon as it is that large, before the grid has followed.
#[test]
fn a_zoom_cuts_the_address_of_a_hyperlink_to_the_new_width() {
    let fixture = Fixture::new("address");
    let address = format!("https://example.com/{}/end", "b".repeat(60));
    fixture.feed(&page(&hyperlink(&address, "where it leads")));
    fixture.move_to(ctrl(), 3, 0);
    assert_eq!(fixture.hovered(), address);
    let shown = || {
        let lines = fixture.lines();
        let row = lines.iter().find(|line| line.starts_with("https://"));
        row.expect("the address").trim_end().to_owned()
    };
    assert_eq!(shown().chars().count(), 60);
    for _ in 0..2 {
        fixture
            .app()
            .run_command(Command::ZoomIn)
            .expect("zoomed in");
    }
    fixture.app().settle_text_size(Instant::now());
    fixture.consume();
    let pane = fixture.pane();
    let view = fixture.app().win.view(pane).expect("a view");
    let columns = usize::try_from(view.pane.width / view.cell.width).expect("small");
    assert!(columns < 60, "{columns}");
    assert_eq!(shown().chars().count(), columns, "{:?}", shown());
    assert!(shown().ends_with("/end"), "{:?}", shown());
}

#[test]
fn a_link_in_a_view_that_is_scrolled_back_is_the_one_on_screen() {
    let fixture = Fixture::new("history");
    let lines: Vec<String> = (0..30)
        .map(|line| format!("https://example.com/line-{line}"))
        .collect();
    fixture.feed(&page(&lines.join("\r\n")));
    let pane = fixture.pane();
    fixture
        .app()
        .slot(pane)
        .expect("the pane")
        .pane
        .update_term(|term| term.scroll_display(Scroll::Delta(5)))
        .expect("a terminal");
    fixture.consume();
    let shown = fixture.lines()[2].clone();
    assert_eq!(shown, "https://example.com/line-17");
    fixture.click(ctrl(), 3, 2);
    assert_eq!(fixture.opened(), [shown]);
}

#[test]
fn a_row_under_a_message_offers_nothing() {
    let fixture = Fixture::new("covered");
    fixture.feed(&page(&format!("\x1b[{ROWS};1H{ONE}")));
    let bottom = ROWS - 1;
    fixture.move_to(ctrl(), 3, bottom);
    assert_eq!(fixture.hovered(), ONE);
    let pane = fixture.pane();
    fixture
        .app()
        .show_error(pane, "something went wrong".to_owned());
    fixture.consume();
    assert_eq!(fixture.hovered(), NONE);
    fixture.click(ctrl(), 3, bottom);
    assert_eq!(fixture.opened(), [NONE; 0]);
}

#[test]
fn the_second_row_of_a_wrapped_link_is_the_link() {
    let fixture = Fixture::new("wrapped");
    let long = format!("https://example.com/{}", "abcdefghij".repeat(6));
    fixture.feed(&page(&long));
    fixture.move_to(ctrl(), 3, 1);
    fixture.consume();
    assert_eq!(fixture.underlined(), long.len());
    fixture.click(ctrl(), 3, 1);
    assert_eq!(fixture.opened(), [long]);
}

#[test]
fn a_hyperlink_says_where_it_leads_while_it_is_underlined() {
    let fixture = Fixture::new("target");
    let target = "https://target.example/page";
    let text = format!("{}\r\n{ONE}", hyperlink(target, "click here"));
    fixture.feed(&page(&text));
    let bottom = usize::from(ROWS - 1);

    fixture.move_to(ctrl(), 1, 0);
    fixture.consume();
    assert_eq!(fixture.lines()[bottom], target);
    // The text of an address says it already.
    fixture.move_to(ctrl(), 1, 1);
    fixture.consume();
    assert_eq!(fixture.lines()[bottom], NONE);
    fixture.move_to(ctrl(), 1, 0);
    fixture.move_to(Mods::default(), 1, 0);
    fixture.consume();
    assert_eq!(fixture.lines()[bottom], NONE);

    // A link on the bottom row is not hidden by its own address.
    let low = format!("\x1b[{ROWS};1H{}", hyperlink(target, "down here"));
    fixture.feed(&page(&low));
    fixture.move_to(ctrl(), 1, ROWS - 1);
    fixture.consume();
    let lines = fixture.lines();
    assert_eq!(
        (lines[0].as_str(), lines[bottom].as_str()),
        (target, "down here")
    );
    fixture.click(ctrl(), 1, ROWS - 1);
    assert_eq!(fixture.opened(), [target]);
}

#[test]
fn only_ctrl_alone_looks_for_links() {
    let held = |shift, ctrl, alt, win| {
        ctrl_alone(Mods {
            shift,
            ctrl,
            alt,
            win,
        })
    };
    assert!(held(false, true, false, false));
    assert!(!held(false, false, false, false));
    // AltGr comes as Ctrl and Alt.
    assert!(!held(false, true, true, false));
    assert!(!held(true, true, false, false));
    assert!(!held(false, true, false, true));
}

#[test]
fn the_cell_under_a_point_is_one_of_the_grid() {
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
    let (width, height) = (cell.width, cell.height);
    let view = View {
        // With a margin beside and below the grid.
        pane: PixelRect {
            x: 100,
            y: 50,
            width: 10 * width + 3,
            height: 2 * height + 3,
        },
        cell,
        grid: (10, 2),
    };
    let signed = |value: u32| i32::try_from(value).expect("small");
    let at = |x: u32, y: u32| cell_under(&view, signed(x), signed(y));
    assert_eq!(at(100, 50), Some((0, 0)));
    assert_eq!(at(100 + 10 * width - 1, 50 + 2 * height - 1), Some((9, 1)));
    assert_eq!(at(99, 50), None);
    assert_eq!(at(100, 49), None);
    assert_eq!(at(100 + 10 * width, 50), None);
    assert_eq!(at(100, 50 + 2 * height), None);
    assert_eq!(cell_under(&view, -5, -5), None);
}

/// The search bar and the links of the pane it lies over.
impl Fixture {
    /// Opens the search bar and types `text` into it.
    fn search(&self, text: &str) {
        self.app().run_command(Command::Search).expect("the bar");
        for unit in text.encode_utf16() {
            let typed = InputEvent::Text { unit, repeat: 1 };
            self.app().route(typed, Instant::now());
        }
        self.app().refresh_chrome();
    }

    /// The middle of a part of the search bar, in the window.
    fn part(&self, part: FindHit) -> (i32, i32) {
        let area = self.app().find_area(part).expect("a bar");
        let middle = |from: u32, size: u32| i32::try_from(from + size / 2).expect("small");
        (middle(area.x, area.width), middle(area.y, area.height))
    }

    fn mouse_at(&self, kind: MouseKind, mods: Mods, (x, y): (i32, i32)) {
        let time = self.time.get() + 10_000;
        self.time.set(time);
        let event = InputEvent::Mouse(MouseInput {
            kind,
            x,
            y,
            mods,
            time,
        });
        self.app().route(event, Instant::now());
    }

    fn pointer(&self) -> PointerShape {
        self.app().cursor()
    }

    fn has_keys(&self) -> bool {
        let pane = self.pane();
        self.app().search_has_keys(pane)
    }

    /// The rows of the pane, whole or in part, that the search bar lies over.
    fn bar_rows(&self) -> std::ops::Range<u16> {
        let pane = self.pane();
        let mut app = self.app();
        app.refresh_chrome();
        let view = app.search_view(pane).expect("a bar");
        let (rect, _) = view.bar.expect("drawn");
        let view = app.win.view(pane).expect("a view");
        let top = rect.y - view.pane.y;
        let row = |row: u32| u16::try_from(row).expect("small");
        row(top / view.cell.height)..row((top + rect.height).div_ceil(view.cell.height))
    }

    fn key(&self, vk: u16, mods: Mods) {
        let stroke = KeyStroke {
            vk,
            mods,
            count: 1,
            unshifted: u32::from(vk),
            time: 1_000_000,
            ..KeyStroke::default()
        };
        self.app().route(InputEvent::Key(stroke), Instant::now());
    }
}

#[test]
fn a_ctrl_click_on_a_match_opens_its_link_and_takes_the_keys_from_the_bar() {
    let fixture = Fixture::new("match");
    fixture.feed(&page(&format!("\r\n\r\n\r\nsee {ONE}\r\n\r\n\r\n")));
    fixture.search("example");
    fixture.consume();
    assert!(fixture.has_keys());

    fixture.move_to(ctrl(), 6, 3);
    assert_eq!(fixture.hovered(), ONE);
    fixture.consume();
    // Underlined and highlighted at once.
    assert_eq!(fixture.underlined(), ONE.len());
    let pane = fixture.pane();
    let marks = fixture.app().search_view(pane).expect("a bar").marks;
    assert_eq!(marks.len(), 1, "{marks:?}");

    fixture.sent();
    fixture.click(ctrl(), 6, 3);
    assert_eq!(fixture.opened(), [ONE]);
    // As after any click in the pane: what is typed now is for the shell.
    assert!(!fixture.has_keys());
    assert_eq!(fixture.sent(), NONE);
    let typed = InputEvent::Text {
        unit: u16::from(b'a'),
        repeat: 1,
    };
    fixture.app().route(typed, Instant::now());
    assert_ne!(fixture.sent(), NONE);
}

#[test]
fn a_link_under_the_search_bar_is_none_and_the_pointer_fits_what_it_is_over() {
    let fixture = Fixture::new("covered");
    // One link where the bar will be, one below, and the cursor far down.
    let right = " ".repeat(25);
    fixture.feed(&page(&format!(
        "{right}{ONE}\r\n\r\n\r\n\r\n\r\n{TWO}\r\n\r\n"
    )));
    fixture.move_to(ctrl(), 45, 0);
    assert_eq!(fixture.hovered(), ONE);
    assert_eq!(fixture.pointer(), PointerShape::Hand);

    // The bar opens over the pointer, which does not move.
    fixture.app().run_command(Command::Search).expect("the bar");
    fixture.app().refresh_chrome();
    let pointer = fixture.app().win.pointer.expect("on the window");
    let over_bar = |fixture: &Fixture| {
        let (x, y) = pointer;
        fixture.app().win.chrome.find_hit(x, y).is_some()
    };
    assert!(over_bar(&fixture), "{:?}", fixture.bar_rows());
    assert_eq!(fixture.hovered(), NONE);
    assert_ne!(fixture.pointer(), PointerShape::Hand);
    fixture.click(ctrl(), 45, 0);
    assert_eq!(fixture.opened(), [] as [&str; 0]);

    // The field, a button, and a part of the pane without a link.
    let field = fixture.part(FindHit::Field);
    fixture.mouse_at(MouseKind::Move, ctrl(), field);
    assert_eq!(fixture.pointer(), PointerShape::Text);
    let older = fixture.part(FindHit::Older);
    fixture.mouse_at(MouseKind::Move, ctrl(), older);
    assert_eq!(fixture.pointer(), PointerShape::Arrow);
    fixture.move_to(ctrl(), 45, 8);
    assert_eq!(fixture.pointer(), PointerShape::Arrow);
    fixture.move_to(ctrl(), 3, 5);
    assert_eq!(fixture.hovered(), TWO);
    assert_eq!(fixture.pointer(), PointerShape::Hand);

    // Closing the bar uncovers the link under a pointer that rests.
    fixture.move_to(ctrl(), 45, 0);
    assert_eq!(fixture.hovered(), NONE);
    let pane = fixture.pane();
    fixture.app().close_search(pane);
    fixture.app().refresh_chrome();
    assert_eq!(fixture.hovered(), ONE);
}

#[test]
fn the_address_of_a_hyperlink_and_a_bar_at_the_bottom_keep_off_each_other() {
    let fixture = Fixture::new("bottom");
    let address = "https://example.com/where";
    // The cursor on the first row, which sends the bar to the bottom.
    let link = hyperlink(address, "there");
    fixture.feed(&page(&format!("\r\n\r\n\r\n{link}\x1b[H")));
    fixture.search("");
    fixture.consume();
    let bar = fixture.bar_rows();
    assert!(bar.start > 3 && bar.end >= ROWS, "{bar:?}");

    fixture.move_to(ctrl(), 2, 3);
    assert_eq!(fixture.hovered(), address);
    for _ in 0..3 {
        fixture.consume();
        fixture.app().refresh_chrome();
    }
    let shown = fixture
        .lines()
        .iter()
        .position(|line| line.starts_with("https://"));
    let shown = u16::try_from(shown.expect("the address")).expect("small");
    assert!(!bar.contains(&shown), "{shown} {bar:?}");
    // It lies over the cursor, and the bar stays where it was for all that.
    assert_eq!(shown, 0);
    assert_eq!(fixture.bar_rows(), bar);
}

#[test]
fn the_wheel_over_the_search_bar_does_what_it_does_over_the_text() {
    let fixture = Fixture::new("wheel");
    fixture.feed(&page(&"line\r\n".repeat(40)));
    fixture.search("line");
    fixture.consume();
    let field = fixture.part(FindHit::Field);
    let size = fixture.app().text_size.points();
    let turn = MouseKind::Wheel {
        delta: 120,
        lines: 3,
    };

    fixture.mouse_at(turn, Mods::default(), field);
    fixture.consume();
    let pane = fixture.pane();
    let offset = fixture.app().search_view(pane).expect("a bar").offset;
    assert!(offset > 0);

    fixture.mouse_at(turn, ctrl(), field);
    assert_eq!(fixture.app().text_size.points(), size + 1);
    // And by the keys, which the bar has.
    fixture.key(0xBB, ctrl()); // VK_OEM_PLUS
    assert_eq!(fixture.app().text_size.points(), size + 2);
    assert!(fixture.has_keys());
    assert_eq!(fixture.app().search_view(pane).expect("a bar").text, "line");
}

/// The rows the shell writes here are known to the console host, which writes
/// the screen anew after a new size.
#[test]
fn a_zoom_with_the_bar_open_keeps_its_size_and_its_match() {
    let fixture = Fixture::new("zoomed-search");
    let pane = fixture.pane();
    // The second line wraps in the narrower pane of larger text.
    let typed = format!(
        "cls&echo needle one&echo {} needle two&echo needle three\r",
        "x".repeat(44)
    );
    fixture
        .app()
        .slot(pane)
        .expect("the pane")
        .pane
        .write_input(typed.as_bytes())
        .expect("written");
    fixture.until(|fixture| fixture.lines().iter().any(|line| line == "needle three"));
    fixture.settle();
    fixture.search("needle");
    fixture.key(0x0D, Mods::default()); // VK_RETURN, to the older one
    fixture.consume();
    let step = |fixture: &Fixture| {
        // What the loop does between two frames.
        fixture.app().search_step();
        fixture.consume();
        fixture.app().refresh_chrome();
    };
    step(&fixture);
    let view = |fixture: &Fixture| fixture.app().search_view(pane).expect("a bar");
    assert_eq!(view(&fixture).status, "2 of 3");
    let (before, _) = view(&fixture).bar.expect("drawn");

    for _ in 0..3 {
        fixture
            .app()
            .run_command(Command::ZoomIn)
            .expect("zoomed in");
    }
    fixture.app().settle_text_size(Instant::now());
    fixture.app().win.flush_grids();
    fixture.until(|fixture| fixture.columns() < 60);
    fixture.settle();
    for _ in 0..3 {
        step(&fixture);
    }

    let after = view(&fixture);
    assert_eq!(after.status, "2 of 3", "{:?}", fixture.lines());
    // The bar is drawn in the font of the interface.
    let (rect, _) = after.bar.expect("drawn");
    let body = fixture
        .app()
        .slot(pane)
        .expect("the pane")
        .screen
        .frame()
        .rect;
    assert_eq!(rect.height, before.height);
    assert_eq!((rect.x, rect.width), (before.x, before.width));
    // In the upper corner or, where that would hide what matters, the lower
    // one, whatever the size of the cells.
    let (above, below) = (
        rect.y - body.y,
        body.y + body.height - (rect.y + rect.height),
    );
    assert!(above < 8 || below < 8, "{rect:?} {body:?}");
    // The highlights are on the words, the current one on that of the line
    // that now takes two rows.
    let lines = fixture.lines();
    let text = |&(row, first, end, _): &(u16, u16, u16, bool)| {
        let row = lines[usize::from(row)].chars();
        row.skip(first.into())
            .take((end - first).into())
            .collect::<String>()
    };
    // The word of the second line, broken in two by the narrower pane, is the
    // current one and is marked on both rows.
    let said = |current: bool| {
        let marks = after.marks.iter().filter(|mark| mark.3 == current);
        marks.map(text).collect::<String>()
    };
    assert_eq!(said(false), "needleneedle", "{lines:?} {:?}", after.marks);
    assert_eq!(said(true), "needle", "{lines:?} {:?}", after.marks);
    let rows: Vec<u16> = after
        .marks
        .iter()
        .filter(|mark| mark.3)
        .map(|mark| mark.0)
        .collect();
    assert_eq!(rows.len(), 2, "{lines:?} {:?}", after.marks);
    let bar = fixture.bar_rows();
    assert!(
        rows.iter().all(|row| !bar.contains(row)),
        "{rows:?} {bar:?}"
    );
}
