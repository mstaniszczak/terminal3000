use alacritty_terminal::event::VoidListener;
use alacritty_terminal::index::Point;
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::Config;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};

use super::*;
use crate::keyboard_guard::KeyboardGuard;

const HISTORY: usize = 100;

fn size(columns: usize, lines: usize) -> Size {
    Size { columns, lines }
}

/// A terminal and what a pane keeps beside it.
struct Screen {
    term: Term<VoidListener>,
    guard: KeyboardGuard,
    parser: Processor,
    resizer: HostResize,
    history: usize,
}

impl Screen {
    fn new(columns: usize, lines: usize, history: usize, output: &str) -> Self {
        let config = Config {
            scrolling_history: history,
            kitty_keyboard: true,
            ..Config::default()
        };
        let mut screen = Self {
            term: Term::new(config, &size(columns, lines), VoidListener),
            guard: KeyboardGuard::default(),
            parser: Processor::new(),
            resizer: HostResize::default(),
            history,
        };
        screen.print(output);
        screen
    }

    fn print(&mut self, output: &str) {
        let (parser, term) = (&mut self.parser, &mut self.term);
        self.guard
            .feed(output.as_bytes(), |bytes| parser.advance(term, bytes));
        self.resizer
            .after_output(&self.term, self.guard.alternate_left());
    }

    fn resize(&mut self, columns: usize, lines: usize) {
        self.resizer
            .resize(&mut self.term, size(columns, lines), self.history);
        assert_eq!(
            (self.term.columns(), self.term.screen_lines()),
            (columns, lines)
        );
        assert!(self.term.history_size() <= self.history);
    }

    fn row(&self, line: i32) -> String {
        let grid = self.term.grid();
        let text: String = (0..grid.columns())
            .map(|column| &grid[Line(line)][Column(column)])
            .filter(|cell| {
                !cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            })
            .map(|cell| cell.c)
            .collect();
        text.trim_end().to_owned()
    }

    /// The screen without the blank rows at its end.
    fn shown(&self) -> Vec<String> {
        let mut rows: Vec<String> = (0..self.term.screen_lines() as i32)
            .map(|line| self.row(line))
            .collect();
        while rows.last().is_some_and(String::is_empty) {
            rows.pop();
        }
        rows
    }

    /// The rows of the scrollback, the oldest first.
    fn above(&self) -> Vec<String> {
        (-(self.term.history_size() as i32)..0)
            .map(|line| self.row(line))
            .collect()
    }

    fn cursor(&self) -> (i32, usize) {
        let point = self.term.grid().cursor.point;
        (point.line.0, point.column.0)
    }
}

/// `count` numbered lines and a prompt after them.
fn numbered(count: usize) -> String {
    let mut text: String = (1..=count).map(|n| format!("row{n}\r\n")).collect();
    text.push_str("> ");
    text
}

#[test]
fn wrapped_lines_grow_downward_and_the_top_row_stays() {
    let mut screen = Screen::new(20, 6, HISTORY, "one\r\nabcdefghijklmnop\r\n> ");
    screen.resize(10, 6);
    assert_eq!(screen.shown(), ["one", "abcdefghij", "klmnop", ">"]);
    assert_eq!(screen.cursor(), (3, 2));
    assert!(screen.above().is_empty());

    screen.resize(30, 6);
    assert_eq!(screen.shown(), ["one", "abcdefghijklmnop", ">"]);
    assert_eq!(screen.cursor(), (2, 2));
}

#[test]
fn the_top_moves_only_when_the_content_no_longer_fits() {
    let mut screen = Screen::new(20, 4, HISTORY, "one\r\nabcdefghijklmnop\r\ntwo\r\n> ");
    screen.resize(10, 4);
    assert_eq!(screen.shown(), ["abcdefghij", "klmnop", "two", ">"]);
    assert_eq!(screen.above(), ["one"]);
    assert_eq!(screen.cursor(), (3, 2));
}

#[test]
fn a_taller_screen_does_not_pull_rows_out_of_the_scrollback() {
    let mut screen = Screen::new(20, 4, HISTORY, &numbered(10));
    screen.resize(20, 8);
    assert_eq!(screen.shown(), ["row8", "row9", "row10", ">"]);
    assert_eq!(screen.above().len(), 7);
    assert_eq!(screen.cursor(), (3, 2));

    screen.print("echo\r\nnext");
    assert_eq!(screen.shown()[3..], ["> echo", "next"]);
}

#[test]
fn a_shorter_screen_keeps_the_end_and_does_not_take_it_back() {
    let mut screen = Screen::new(20, 6, HISTORY, &numbered(10));
    screen.resize(20, 2);
    assert_eq!(screen.shown(), ["row10", ">"]);
    assert_eq!(screen.cursor(), (1, 2));

    screen.resize(20, 6);
    assert_eq!(screen.shown(), ["row10", ">"]);
    assert_eq!(screen.above().len(), 9);
}

#[test]
fn a_wider_screen_leaves_a_line_that_began_above_it_where_it_is() {
    // The top row of the screen is the second half of a line.
    let mut screen = Screen::new(10, 3, HISTORY, "abcdefghijklm\r\ntwo\r\n> ");
    assert_eq!(screen.shown(), ["klm", "two", ">"]);
    screen.resize(20, 3);
    assert_eq!(screen.shown(), ["klm", "two", ">"]);
    assert_eq!(screen.above(), ["abcdefghij"]);
}

#[test]
fn the_cursor_stays_on_its_character() {
    let mut screen = Screen::new(30, 5, HISTORY, "> echo abcdefghij\x1b[4D");
    assert_eq!(screen.cursor(), (0, 13));
    screen.resize(10, 5);
    assert_eq!(screen.shown(), ["> echo abc", "defghij"]);
    assert_eq!(screen.cursor(), (1, 3));
}

#[test]
fn content_below_the_cursor_counts() {
    let text = "a\r\nbbbbbbbbbbbbbbbb\r\nc\r\nd\x1b[3A\r";
    let mut screen = Screen::new(20, 4, HISTORY, text);
    assert_eq!(screen.cursor(), (0, 0));
    screen.resize(20, 6);
    assert_eq!(screen.shown(), ["a", "bbbbbbbbbbbbbbbb", "c", "d"]);
    assert_eq!(screen.cursor(), (0, 0));

    // Two rows for the second line: the whole no longer fits, and the cursor
    // is on the first row, so the last one goes.
    screen.resize(10, 4);
    assert_eq!(screen.shown(), ["a", "bbbbbbbbbb", "bbbbbb", "c"]);
    assert!(screen.above().is_empty());
}

#[test]
fn a_shorter_screen_keeps_the_rows_below_the_cursor() {
    let text = "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\x1b[3A\r";
    let mut screen = Screen::new(20, 8, HISTORY, text);
    assert_eq!(screen.cursor(), (4, 0));
    screen.resize(20, 6);
    assert_eq!(screen.shown(), ["3", "4", "5", "6", "7", "8"]);
    assert_eq!(screen.above(), ["1", "2"]);
    assert_eq!(screen.cursor(), (2, 0));
}

#[test]
fn what_does_not_fit_below_the_cursor_is_dropped() {
    let text = "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\x1b[6A\r";
    let mut screen = Screen::new(20, 8, HISTORY, text);
    assert_eq!(screen.cursor(), (1, 0));
    screen.resize(20, 4);
    assert_eq!(screen.shown(), ["2", "3", "4", "5"]);
    assert_eq!(screen.above(), ["1"]);
    assert_eq!(screen.cursor(), (0, 0));
}

#[test]
fn a_cursor_below_the_text_keeps_its_row() {
    let mut screen = Screen::new(20, 6, HISTORY, "one\r\n\r\n\r\n");
    screen.resize(20, 10);
    assert_eq!(
        (screen.shown(), screen.cursor()),
        (vec!["one".to_owned()], (3, 0))
    );

    let mut cleared = Screen::new(20, 4, HISTORY, &numbered(10));
    cleared.print("\x1b[2J\x1b[H");
    cleared.resize(10, 8);
    assert!(cleared.shown().is_empty());
    assert_eq!(cleared.cursor(), (0, 0));
}

#[test]
fn a_scrolled_up_view_keeps_its_top_line() {
    let mut screen = Screen::new(20, 4, HISTORY, &numbered(20));
    screen.term.scroll_display(Scroll::Delta(8));
    let top = |screen: &Screen| screen.row(-(screen.term.grid().display_offset() as i32));
    assert_eq!(top(&screen), "row10");

    screen.resize(20, 9);
    assert_eq!(top(&screen), "row10");
    screen.resize(4, 9);
    assert_eq!(top(&screen), "row1");
    screen.resize(20, 3);
    assert_eq!(top(&screen), "row10");
}

#[test]
fn wide_characters_move_whole() {
    let mut screen = Screen::new(12, 5, HISTORY, "ab\u{4e00}\u{4e8c}\u{4e09}\r\n> ");
    screen.resize(5, 5);
    // The second wide character does not fit into the last column.
    assert_eq!(screen.shown(), ["ab\u{4e00}", "\u{4e8c}\u{4e09}", ">"]);
    assert_eq!(screen.cursor(), (2, 2));
    screen.resize(3, 5);
    assert_eq!(
        screen.shown(),
        ["ab", "\u{4e00}", "\u{4e8c}", "\u{4e09}", ">"]
    );
    screen.resize(12, 5);
    assert_eq!(screen.shown(), ["ab\u{4e00}\u{4e8c}\u{4e09}", ">"]);
    assert_eq!(screen.cursor(), (1, 2));
}

#[test]
fn a_background_behind_blank_cells_does_not_wrap() {
    // A row painted to its end, as `ESC [ K` leaves it.
    let mut screen = Screen::new(20, 5, HISTORY, "\x1b[44mbar\x1b[K\x1b[0m\r\ntwo\r\n> ");
    screen.resize(10, 5);
    assert_eq!(screen.shown(), ["bar", "two", ">"]);
    assert_eq!(screen.cursor(), (2, 2));
    let blue = Color::Named(NamedColor::Blue);
    assert_eq!(screen.term.grid()[Line(0)][Column(9)].bg, blue);

    // Painted rows below the cursor push nothing out either.
    let painted = "\x1b[44m\x1b[2J\x1b[H\x1b[0mone\r\n> ";
    let mut screen = Screen::new(20, 4, HISTORY, painted);
    screen.resize(10, 4);
    assert_eq!(screen.shown(), ["one", ">"]);
    assert_eq!(screen.cursor(), (1, 2));
}

#[test]
fn new_rows_do_not_take_the_background_of_what_comes_next() {
    let mut screen = Screen::new(20, 4, HISTORY, &numbered(10));
    screen.print("\x1b[44m");
    screen.resize(20, 8);
    let plain = Color::Named(NamedColor::Background);
    assert_eq!(screen.term.grid()[Line(7)][Column(0)].bg, plain);
    assert_eq!(
        screen.term.grid().cursor.template.bg,
        Color::Named(NamedColor::Blue)
    );
}

#[test]
fn no_scrollback_loses_nothing_that_fits() {
    let mut screen = Screen::new(20, 6, 0, "abcdefghijklmnop\r\nqrstuvwxyzabcdef\r\n> ");
    screen.resize(8, 6);
    assert_eq!(
        screen.shown(),
        ["abcdefgh", "ijklmnop", "qrstuvwx", "yzabcdef", ">"]
    );
    assert_eq!(screen.cursor(), (4, 2));
    screen.resize(8, 2);
    assert_eq!(screen.shown(), ["yzabcdef", ">"]);
    assert!(screen.above().is_empty());
}

#[test]
fn the_hidden_screen_is_laid_out_as_from_the_size_it_had() {
    let start = "row1\r\nrow2\r\nrow3\r\nabcdefghijklmnopqrst\r\nrow5\r\n> ";
    let mut screen = Screen::new(20, 6, HISTORY, start);
    screen.print("\x1b[?1049h\x1b[2J\x1b[Hfull");
    // Through sizes at which the content does not fit, and back.
    screen.resize(5, 2);
    screen.resize(40, 3);
    screen.resize(20, 6);
    assert_eq!(screen.shown(), ["full"]);
    screen.print("\x1b[?1049l");
    assert_eq!(
        screen.shown(),
        ["row1", "row2", "row3", "abcdefghijklmnopqrst", "row5", ">"]
    );
    assert_eq!(screen.cursor(), (5, 2));
}

#[test]
fn the_hidden_screen_keeps_its_top_row() {
    let mut screen = Screen::new(20, 4, HISTORY, &numbered(10));
    screen.print("\x1b[?1049h");
    screen.resize(10, 2);
    screen.resize(30, 8);
    screen.print("\x1b[?1049l");
    assert_eq!(screen.shown(), ["row8", "row9", "row10", ">"]);
    assert_eq!(screen.cursor(), (3, 2));
}

#[test]
fn a_new_alternate_screen_measures_anew() {
    let mut screen = Screen::new(20, 4, HISTORY, "one\r\n> ");
    screen.print("\x1b[?1049h");
    screen.resize(20, 5);
    screen.print("\x1b[?1049l\r\ntwo\r\nthree\r\n> \x1b[?1049h");
    screen.resize(20, 6);
    screen.print("\x1b[?1049l");
    assert_eq!(screen.shown(), ["one", ">", "two", "three", ">"]);
}

#[test]
fn the_alternate_screen_keeps_its_content_cursor_and_modes() {
    let mut screen = Screen::new(20, 6, HISTORY, "main\r\n> ");
    screen.print("\x1b[?1049h\x1b[2J\x1b[Htop\r\nnext\x1b[=1u\x1b[2;3H");
    let keyboard = screen
        .term
        .mode()
        .contains(TermMode::DISAMBIGUATE_ESC_CODES);
    let mut selection = Selection::new(
        SelectionType::Lines,
        Point::new(Line(1), Column(0)),
        alacritty_terminal::index::Side::Left,
    );
    selection.include_all();
    screen.term.selection = Some(selection);

    screen.resize(20, 4);
    assert_eq!(screen.shown(), ["top", "next"]);
    assert_eq!(screen.cursor(), (1, 2));
    assert!(screen.term.mode().contains(TermMode::ALT_SCREEN));
    assert!(keyboard);
    assert!(
        screen
            .term
            .mode()
            .contains(TermMode::DISAMBIGUATE_ESC_CODES)
    );
    assert_eq!(screen.term.selection_to_string().as_deref(), Some("next\n"));

    screen.resize(10, 4);
    assert_eq!(screen.term.selection, None);
    assert_eq!(screen.shown(), ["top", "next"]);
}

#[test]
fn a_selection_follows_its_text_when_the_height_changes() {
    let mut screen = Screen::new(20, 4, HISTORY, &numbered(10));
    let mut selection = Selection::new(
        SelectionType::Lines,
        Point::new(Line(1), Column(0)),
        alacritty_terminal::index::Side::Left,
    );
    selection.include_all();
    screen.term.selection = Some(selection);
    for lines in [8, 2, 5] {
        screen.resize(20, lines);
        assert_eq!(
            screen.term.selection_to_string().as_deref(),
            Some("row9\n"),
            "{lines} lines"
        );
    }
}

/// A shorter screen used to scroll inside the region a program had set, which
/// cleared rows instead of keeping them.
#[test]
fn a_scroll_region_does_not_cost_rows_when_the_screen_gets_shorter() {
    let text = "1\r\n2\r\n3\r\n4\r\n5\r\n> \x1b[2;6r\x1b[6;3H";
    let mut screen = Screen::new(20, 6, HISTORY, text);
    screen.resize(20, 3);
    assert_eq!(screen.shown(), ["4", "5", ">"]);
    assert_eq!(screen.above(), ["1", "2", "3"]);
    assert_eq!(screen.cursor(), (2, 2));
    // The region is cleared, as `Term::resize` does it.
    screen.print("\r\nx");
    assert_eq!(screen.above(), ["1", "2", "3", "4"]);
}

#[test]
fn a_region_of_the_alternate_screen_leaves_the_hidden_one_alone() {
    let mut screen = Screen::new(20, 6, HISTORY, "1\r\n2\r\n3\r\n4\r\n5\r\n> ");
    screen.print("\x1b[?1049h\x1b[2;5r");
    screen.resize(20, 3);
    assert_eq!(screen.above(), Vec::<String>::new());
    // The whole alternate screen scrolls again.
    screen.print("\x1b[Ha\r\nb\r\nc\r\nd");
    assert_eq!(screen.shown(), ["b", "c", "d"]);
    screen.print("\x1b[?1049l");
    assert_eq!(screen.shown(), ["4", "5", ">"]);
    assert_eq!(screen.above(), ["1", "2", "3"]);
}

/// The count of the hidden lines used to include rows that were dropped, and
/// as many rows came out of the scrollback instead.
#[test]
fn rows_dropped_behind_the_alternate_screen_are_not_counted_again() {
    let mut screen = Screen::new(20, 6, HISTORY, &numbered(10));
    screen.print("\x1b[3A\r\x1b[?1049h");
    screen.resize(20, 2);
    screen.resize(20, 6);
    screen.print("\x1b[?1049l");
    assert_eq!(screen.shown(), ["row6", "row7", "row8", "row9"]);
    assert_eq!(screen.cursor(), (2, 0));
}

#[test]
fn a_pending_wrap_keeps_the_cursor_behind_the_last_character() {
    let mut wider = Screen::new(10, 4, HISTORY, "abcdefghij");
    wider.resize(20, 4);
    assert_eq!(wider.cursor(), (0, 10));
    wider.print("k");
    assert_eq!(wider.shown(), ["abcdefghijk"]);

    // It stays pending where the line fills the new width.
    let mut narrower = Screen::new(10, 4, HISTORY, "abcdefghij");
    narrower.resize(5, 4);
    assert_eq!(narrower.cursor(), (1, 4));
    narrower.print("k");
    assert_eq!(narrower.shown(), ["abcde", "fghij", "k"]);
}

/// With a full scrollback and the cursor on the last row, nothing but the
/// leaving itself tells that the hidden screen is another one.
#[test]
fn a_full_scrollback_does_not_hide_that_the_alternate_screen_was_left() {
    let mut screen = Screen::new(20, 4, 5, &numbered(30));
    screen.print("\x1b[?1049h");
    screen.resize(20, 3);
    screen.print("\x1b[?1049l\r\na\r\nb\r\n> \x1b[?1049h");
    screen.resize(20, 6);
    screen.print("\x1b[?1049l");
    assert_eq!(screen.shown(), ["a", "b", ">"]);
}

/// Prints the time of a resize beside that of `Term::resize`.
///
/// `cargo test -p t3k-core --release resize_cost -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, not a check"]
fn resize_cost() {
    use std::time::{Duration, Instant};

    let line = "x".repeat(70);
    for history in [10_000, 100_000] {
        let text: String = (0..history + 40)
            .map(|n| format!("{n} {line}\r\n"))
            .collect();
        for (name, sizes) in [
            ("width", [size(80, 30), size(100, 30)]),
            ("height", [size(100, 20), size(100, 30)]),
        ] {
            for alternate in [false, true] {
                let mut times = [Duration::ZERO; 2];
                for (like_host, time) in times.iter_mut().enumerate() {
                    let mut screen = Screen::new(100, 30, history, &text);
                    if alternate {
                        screen.print("\x1b[?1049h");
                    }
                    let start = Instant::now();
                    for size in sizes.iter().cycle().take(20) {
                        if like_host == 1 {
                            screen.resize(size.columns, size.lines);
                        } else {
                            screen.term.resize(*size);
                        }
                    }
                    *time = start.elapsed() / 20;
                }
                println!(
                    "history {history} {name} alternate={alternate}: plain {:?}, like host {:?}",
                    times[0], times[1]
                );
            }
        }
    }
}
