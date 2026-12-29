use t3k_core::PaneSize;
use t3k_core::alacritty_terminal::Term;
use t3k_core::alacritty_terminal::event::VoidListener;
use t3k_core::alacritty_terminal::grid::{Dimensions, Scroll};
use t3k_core::alacritty_terminal::term::{Config, TermMode};
use t3k_core::alacritty_terminal::vte::ansi::Processor;
use t3k_core::search::MAX_NEEDLE_CHARS;

use super::super::event::KeyStroke;
use super::*;
use crate::frame::terminal::Screen;

struct Terminal {
    term: Term<VoidListener>,
    parser: Processor,
}

impl Terminal {
    fn new(columns: u16, rows: u16, history: usize) -> Self {
        let config = Config {
            scrolling_history: history,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &PaneSize::new(columns, rows), VoidListener),
            parser: Processor::new(),
        }
    }

    /// Lines `first` to `last`, every third of which has the word in it.
    fn numbered(first: usize, last: usize) -> String {
        let lines: Vec<String> = (first..=last)
            .map(|i| {
                let word = if i % 3 == 0 { " here" } else { "" };
                format!("line {i}{word}")
            })
            .collect();
        lines.join("\r\n")
    }

    fn feed(&mut self, text: &str) {
        self.parser.advance(&mut self.term, text.as_bytes());
    }

    fn pane(&self) -> Pane<'_> {
        Pane {
            grid: self.term.grid(),
            alternate: self.term.mode().contains(TermMode::ALT_SCREEN),
        }
    }

    /// A bar as it opens, looking upwards from the bottom row.
    fn open(&self, previous: &str) -> Finder {
        let bottom = i32::try_from(self.term.grid().screen_lines()).expect("rows") - 1;
        let mut finder = Finder::new(previous, Line(bottom), self.pane());
        finder.search(self.pane());
        finder
    }

    /// The text of the line on which the current match begins.
    fn current(&self, finder: &Finder) -> String {
        let (_, current) = finder.marked().expect("a needle");
        let (found, stamp) = current.expect("a current match");
        let moved = stamp.moved(self.term.grid()).expect("still there");
        let line = moved_up(found.start.line, moved);
        let row = &self.term.grid()[line];
        let text: String = row.into_iter().map(|cell| cell.c).collect();
        text.trim_end().to_owned()
    }
}

fn key(vk: u16, shift: bool) -> InputEvent {
    InputEvent::Key(KeyStroke {
        vk,
        count: 1,
        mods: Mods {
            shift,
            ..Mods::default()
        },
        ..KeyStroke::default()
    })
}

fn repeat(vk: u16, count: u16) -> InputEvent {
    let InputEvent::Key(mut stroke) = key(vk, false) else {
        unreachable!("a key");
    };
    (stroke.repeat, stroke.count) = (true, count);
    InputEvent::Key(stroke)
}

fn typed(finder: &mut Finder, terminal: &Terminal, text: &str) {
    for unit in text.encode_utf16() {
        let asked = finder.handle(&InputEvent::Text { unit, repeat: 1 });
        assert_eq!(asked, Asked::Text, "{text}");
        finder.search(terminal.pane());
    }
}

fn status(finder: &Finder) -> (String, bool) {
    finder.status()
}

fn said(text: &str) -> (String, bool) {
    (text.to_owned(), false)
}

#[test]
fn typing_searches_from_the_bottom_up() {
    let mut terminal = Terminal::new(30, 4, 100);
    terminal.feed(&Terminal::numbered(1, 20));
    let mut finder = terminal.open("");
    assert_eq!(status(&finder), said(""));
    assert!(finder.marked().is_none());

    typed(&mut finder, &terminal, "HERE");

    // Lines 18, 15, ... 3.
    assert_eq!(status(&finder), said("1 of 6"));
    assert_eq!(terminal.current(&finder), "line 18 here");
}

#[test]
fn polish_letters_match_whatever_their_case() {
    let mut terminal = Terminal::new(30, 4, 100);
    terminal.feed("Zażółć\r\nZAŻÓŁĆ\r\nzazolc");
    let mut finder = terminal.open("");

    typed(&mut finder, &terminal, "zaŻóŁć");

    assert_eq!(status(&finder), said("1 of 2"));
}

#[test]
fn enter_goes_up_with_shift_down_and_both_wrap_around() {
    let mut terminal = Terminal::new(30, 4, 100);
    terminal.feed(&Terminal::numbered(1, 9));
    let mut finder = terminal.open("here");
    let mut go = |vk, shift| {
        let Asked::Go(toward, times) = finder.handle(&key(vk, shift)) else {
            panic!("a move");
        };
        let found = finder.go(toward, times, terminal.pane()).expect("a match");
        assert_eq!(finder.marked().and_then(|m| m.1).map(|c| c.0), Some(found));
        (
            finder.position().0.expect("a place"),
            terminal.current(&finder),
        )
    };

    assert_eq!(go(vk::RETURN, false), (2, "line 6 here".to_owned()));
    assert_eq!(go(vk::F3, false), (3, "line 3 here".to_owned()));
    // Past the oldest comes the newest, and the other way round.
    assert_eq!(go(vk::RETURN, false), (1, "line 9 here".to_owned()));
    assert_eq!(go(vk::RETURN, true), (3, "line 3 here".to_owned()));
    assert_eq!(go(vk::F3, true), (2, "line 6 here".to_owned()));
}

#[test]
fn a_held_key_goes_on_and_one_held_from_before_the_bar_does_nothing() {
    let mut terminal = Terminal::new(30, 4, 100);
    terminal.feed(&Terminal::numbered(1, 9));
    let mut finder = terminal.open("here");

    assert_eq!(finder.handle(&repeat(vk::RETURN, 1)), Asked::Nothing);
    assert_eq!(
        finder.handle(&key(vk::RETURN, false)),
        Asked::Go(Toward::Older, 1)
    );
    assert_eq!(
        finder.handle(&repeat(vk::RETURN, 4)),
        Asked::Go(Toward::Older, 4)
    );
    finder.go(Toward::Older, 4, terminal.pane());
    assert_eq!(finder.position(), (Some(2), 3));
}

#[test]
fn escape_closes_and_the_editing_keys_edit() {
    let terminal = Terminal::new(30, 4, 0);
    let mut finder = terminal.open("old");
    assert!(finder.is_selected() && finder.has_keys);
    assert_eq!(finder.handle(&key(vk::ESCAPE, false)), Asked::Close);
    assert_eq!(finder.handle(&repeat(vk::ESCAPE, 1)), Asked::Nothing);
    // A move of the caret changes no match.
    assert_eq!(finder.handle(&key(vk::HOME, false)), Asked::Redraw);
    assert_eq!(finder.handle(&key(vk::DELETE, false)), Asked::Text);
    assert_eq!(finder.text(), "ld");
}

#[test]
fn what_is_typed_replaces_the_selected_text_of_a_bar_opened_again() {
    let terminal = Terminal::new(30, 4, 0);
    let mut finder = terminal.open("previous");
    typed(&mut finder, &terminal, "n");
    assert_eq!(finder.text(), "n");

    finder.has_keys = false;
    finder.take_keys();
    assert!(finder.has_keys && finder.is_selected());
    assert_eq!(finder.paste("ew\r\ntext"), Asked::Text);
    assert_eq!(finder.text(), "ewtext");
}

#[test]
fn the_field_takes_no_more_than_is_looked_for() {
    let terminal = Terminal::new(30, 4, 0);
    let mut finder = terminal.open("");
    finder.paste(&"a".repeat(MAX_NEEDLE_CHARS * 3));
    assert_eq!(finder.text().len(), MAX_NEEDLE_CHARS);
}

#[test]
fn no_matches_and_an_empty_text() {
    let mut terminal = Terminal::new(30, 4, 100);
    terminal.feed("something");
    let mut finder = terminal.open("nothing");

    assert_eq!(status(&finder), ("No matches".to_owned(), true));
    assert_eq!(finder.go(Toward::Older, 1, terminal.pane()), None);
    assert_eq!(status(&finder), ("No matches".to_owned(), true));

    finder.take_keys();
    assert_eq!(finder.handle(&key(vk::BACK, false)), Asked::Text);
    assert_eq!(finder.search(terminal.pane()), None);
    assert_eq!(status(&finder), said(""));
    assert!(finder.marked().is_none());
    assert_eq!(finder.go(Toward::Older, 1, terminal.pane()), None);
}

#[test]
fn the_current_match_is_kept_while_output_arrives() {
    let mut terminal = Terminal::new(30, 4, 100);
    terminal.feed(&Terminal::numbered(1, 9));
    let mut finder = terminal.open("here");
    finder.go(Toward::Older, 1, terminal.pane());
    assert_eq!(terminal.current(&finder), "line 6 here");

    terminal.feed("\r\n");
    terminal.feed(&Terminal::numbered(10, 15));
    assert_eq!(terminal.current(&finder), "line 6 here");
    finder.go(Toward::Older, 1, terminal.pane());

    assert_eq!(terminal.current(&finder), "line 3 here");
    assert_eq!(status(&finder), said("5 of 5"));
}

#[test]
fn matches_that_appear_are_found_by_the_next_move() {
    let mut terminal = Terminal::new(30, 4, 100);
    let mut finder = terminal.open("here");
    assert_eq!(status(&finder), ("No matches".to_owned(), true));

    terminal.feed(&Terminal::numbered(1, 9));
    finder.go(Toward::Older, 1, terminal.pane());

    assert_eq!(status(&finder), said("1 of 3"));
}

#[test]
fn another_screen_is_searched_anew() {
    let mut terminal = Terminal::new(30, 4, 100);
    terminal.feed(&Terminal::numbered(1, 9));
    let mut finder = terminal.open("here");

    terminal.feed("\x1b[?1049h\x1b[Hhere and here");
    finder.go(Toward::Older, 1, terminal.pane());
    assert_eq!(finder.position().1, 2);
    assert_eq!(terminal.current(&finder), "here and here");

    terminal.feed("\x1b[?1049l");
    finder.go(Toward::Older, 1, terminal.pane());
    assert_eq!(finder.position().1, 3);
}

#[test]
fn a_long_scrollback_is_read_in_slices() {
    // Some 3.2 million cells: three slices.
    let mut terminal = Terminal::new(200, 40, 20_000);
    terminal.feed("needle\r\n");
    terminal.feed(&"filler\r\n".repeat(16_000));
    terminal.feed("needle");
    let mut finder = terminal.open("needle");

    assert_eq!(status(&finder), said("1 of 1+"));
    // Going past what has been read waits for the rest.
    assert_eq!(finder.go(Toward::Older, 1, terminal.pane()), None);
    let mut moved = None;
    while finder.is_scanning() {
        moved = finder.advance(terminal.pane()).or(moved);
    }

    assert!(moved.is_some());
    assert_eq!(status(&finder), said("2 of 2"));
}

/// Regression: with a full scrollback the current match drifted, as its size
/// told of no output.
#[test]
fn the_current_match_is_kept_in_a_full_scrollback() {
    let mut terminal = Terminal::new(30, 4, 50);
    terminal.feed(&Terminal::numbered(1, 200));
    assert_eq!(terminal.term.grid().history_size(), 50);
    let mut finder = terminal.open("here");
    finder.go(Toward::Older, 2, terminal.pane());
    assert_eq!(terminal.current(&finder), "line 192 here");

    terminal.feed("\r\n");
    terminal.feed(&Terminal::numbered(201, 209));
    assert_eq!(terminal.current(&finder), "line 192 here");
    finder.go(Toward::Older, 1, terminal.pane());

    assert_eq!(terminal.current(&finder), "line 189 here");
    // Those of lines 207 down to 192 are newer.
    assert_eq!(finder.position().0, Some(7));

    // Lines that read the same are told apart all the same.
    let mut terminal = Terminal::new(30, 4, 50);
    terminal.feed(&"here\r\n".repeat(100));
    let mut finder = terminal.open("here");
    finder.go(Toward::Older, 9, terminal.pane());
    assert_eq!(finder.position().0, Some(10));
    terminal.feed(&"here\r\n".repeat(7));
    finder.go(Toward::Older, 1, terminal.pane());
    assert_eq!(finder.position().0, Some(18));
}

/// Regression: on a scrollback of more than one slice, going past the newest
/// match did not come round to the oldest.
#[test]
fn past_the_newest_match_of_a_long_scrollback_comes_the_oldest() {
    let mut terminal = Terminal::new(200, 40, 20_000);
    terminal.feed("needle\r\n");
    terminal.feed(&"filler\r\n".repeat(16_000));
    terminal.feed("needle");
    let mut finder = terminal.open("needle");
    while finder.is_scanning() {
        finder.advance(terminal.pane());
    }
    assert_eq!(status(&finder), said("1 of 2"));

    assert_eq!(finder.go(Toward::Newer, 1, terminal.pane()), None);
    let mut moved = None;
    while finder.is_scanning() {
        moved = finder.advance(terminal.pane()).or(moved);
    }

    assert!(moved.is_some_and(|found| found.start.line.0 < -15_000));
    assert_eq!(status(&finder), said("2 of 2"));
}

/// Regression: once more than the whole scrollback had been printed, the
/// current match was taken to be where it had been, and a line that read the
/// same there became it.
#[test]
fn a_current_match_that_left_the_scrollback_is_gone() {
    let mut terminal = Terminal::new(30, 4, 50);
    terminal.feed(&"here\r\n".repeat(100));
    let mut finder = terminal.open("here");
    finder.go(Toward::Older, 20, terminal.pane());
    assert_eq!(finder.position().0, Some(21));

    terminal.feed(&"here\r\n".repeat(200));
    finder.go(Toward::Older, 1, terminal.pane());

    // The one nearest to the view, as for a new text.
    assert_eq!(finder.position().0, Some(1));
    finder.go(Toward::Older, 1, terminal.pane());
    assert_eq!(finder.position().0, Some(2));
}

/// Lines `first` to `last` that take two rows each at 20 columns.
fn long_lines(first: usize, last: usize) -> String {
    let lines: Vec<String> = (first..=last)
        .map(|i| format!("row {i} here {}", "-".repeat(20)))
        .collect();
    lines.join("\r\n")
}

fn resize(terminal: &mut Terminal, columns: u16, rows: u16) {
    terminal.term.resize(PaneSize::new(columns, rows));
}

/// Reads the grid to its end; the match to bring into view, if any came up.
fn read(finder: &mut Finder, terminal: &Terminal) -> Option<Found> {
    let mut shown = finder.advance(terminal.pane());
    while finder.is_scanning() {
        shown = finder.advance(terminal.pane()).or(shown);
    }
    shown
}

#[test]
fn a_new_width_reads_the_lines_anew_and_keeps_the_current_match() {
    let mut terminal = Terminal::new(40, 6, 500);
    terminal.feed(&long_lines(1, 30));
    let mut finder = terminal.open("here");
    finder.go(Toward::Older, 9, terminal.pane());
    assert_eq!(
        terminal.current(&finder),
        format!("row 21 here {}", "-".repeat(20))
    );
    finder.looked_at((40, 6), true, None);
    assert!(!finder.sees((40, 6)));

    resize(&mut terminal, 20, 6);
    // Asked for once for each size of a copy.
    assert!(finder.sees((20, 6)));
    assert!(!finder.sees((20, 6)));
    let shown = read(&mut finder, &terminal);

    // It was in view and is to be seen there again.
    assert!(shown.is_some());
    assert_eq!(finder.position(), (Some(10), 30));
    assert_eq!(terminal.current(&finder), "row 21 here --------");
}

#[test]
fn a_new_size_does_not_take_the_view_to_a_match_that_was_not_in_it() {
    let mut terminal = Terminal::new(40, 6, 500);
    terminal.feed(&long_lines(1, 30));
    let mut finder = terminal.open("here");
    finder.looked_at((40, 6), false, None);

    // Fewer rows alone, and then another width.
    for size in [(40, 4), (30, 4)] {
        resize(&mut terminal, size.0, size.1);
        assert_eq!(read(&mut finder, &terminal), None);
        assert_eq!(finder.position(), (Some(1), 30));
    }
    // Until that is seen to have happened, what a copy shows says nothing.
    resize(&mut terminal, 20, 4);
    finder.looked_at((20, 4), true, None);
    assert_eq!(read(&mut finder, &terminal), None);
}

#[test]
fn a_move_asked_for_right_after_a_new_width_goes_from_the_current_match() {
    let mut terminal = Terminal::new(40, 6, 500);
    terminal.feed(&long_lines(1, 30));
    let mut finder = terminal.open("here");
    finder.go(Toward::Older, 4, terminal.pane());

    resize(&mut terminal, 20, 6);
    assert!(finder.go(Toward::Older, 1, terminal.pane()).is_some());

    assert_eq!(finder.position(), (Some(6), 30));
    assert_eq!(terminal.current(&finder), "row 25 here --------");
}

/// The current match of a long scrollback is waited for over several slices.
#[test]
fn a_new_width_of_a_long_scrollback_is_read_in_slices() {
    let mut terminal = Terminal::new(200, 40, 20_000);
    terminal.feed("a needle of old\r\n");
    terminal.feed(&"filler\r\n".repeat(16_000));
    terminal.feed("needle");
    let mut finder = terminal.open("needle");
    read(&mut finder, &terminal);
    finder.go(Toward::Older, 1, terminal.pane());
    read(&mut finder, &terminal);
    assert_eq!(status(&finder), said("2 of 2"));
    finder.looked_at((200, 40), true, None);

    resize(&mut terminal, 190, 40);
    assert_eq!(finder.advance(terminal.pane()), None);
    assert_eq!(status(&finder), said("1+ found"));
    let shown = read(&mut finder, &terminal);

    assert_eq!(terminal.current(&finder), "a needle of old");
    assert!(shown.is_some());
    assert_eq!(status(&finder), said("2 of 2"));
}

/// Numbered lines, each followed by one that always reads the same.
fn log(first: usize, last: usize) -> String {
    let lines: Vec<String> = (first..=last)
        .map(|i| format!("n={i}\r\nERROR retry\r\n"))
        .collect();
    lines.concat()
}

/// The text of the line above the current match, which tells which of the
/// lines that read the same it is.
fn above_current(terminal: &Terminal, finder: &Finder) -> String {
    let (_, current) = finder.marked().expect("a needle");
    let (found, stamp) = current.expect("a current match");
    let grid = terminal.term.grid();
    let line = moved_up(found.start.line, stamp.moved(grid).expect("still there"));
    let row = &grid[Line(line.0 - 1)];
    let text: String = row.into_iter().map(|cell| cell.c).collect();
    text.trim_end().to_owned()
}

/// What the loop does with a copy of the pane that shows the current match.
fn copied(finder: &mut Finder, terminal: &mut Terminal) {
    let mut screen = Screen::new();
    screen.set_search(finder.marked());
    screen.sync(&mut terminal.term);
    let size = (screen.frame().cols(), screen.frame().rows());
    finder.looked_at(size, true, screen.current_above());
}

/// Regression: after output and a new size, the current match of a line that
/// repeats was taken to be as many of them from the newest as before, and so
/// became a newer one, and the view went there.
#[test]
fn a_new_size_keeps_the_very_match_among_lines_that_read_the_same() {
    // Rows alone, shorter and taller, and then another width; the scrollback
    // with room to spare, and full, where the output drops old lines.
    for history in [1000, 60] {
        for (columns, rows) in [(30, 4), (30, 12), (20, 6)] {
            let case = format!("{history} {columns}x{rows}");
            let mut terminal = Terminal::new(30, 6, history);
            terminal.feed(&log(1, 40));
            let mut finder = terminal.open("ERROR");
            finder.go(Toward::Older, 5, terminal.pane());
            assert_eq!(above_current(&terminal, &finder), "n=35", "{case}");
            copied(&mut finder, &mut terminal);

            terminal.feed(&log(41, 50));
            copied(&mut finder, &mut terminal);
            resize(&mut terminal, columns, rows);
            let shown = read(&mut finder, &terminal);

            assert!(shown.is_some(), "{case}");
            assert_eq!(above_current(&terminal, &finder), "n=35", "{case}");
            assert_eq!(finder.position().0, Some(16), "{case}");
        }
    }
}

/// Regression: with the line of the current match gone, the next Enter went to
/// the newest match however far from it the view was.
#[test]
fn a_current_match_that_is_not_found_again_gives_way_to_the_one_in_view() {
    let mut terminal = Terminal::new(30, 6, 500);
    terminal.feed(&Terminal::numbered(1, 60));
    let mut finder = terminal.open("here");
    finder.go(Toward::Older, 1, terminal.pane());
    assert_eq!(terminal.current(&finder), "line 57 here");
    copied(&mut finder, &mut terminal);

    // Its line is written over, and the user scrolls far up.
    terminal.feed("\x1b7\x1b[3;1H\x1b[2Kgone\x1b8");
    terminal.term.scroll_display(Scroll::Delta(40));
    resize(&mut terminal, 20, 6);
    // The view is not taken anywhere by the size alone.
    assert_eq!(read(&mut finder, &terminal), None);
    assert_eq!(terminal.current(&finder), "line 18 here");

    finder.go(Toward::Older, 1, terminal.pane());
    assert_eq!(terminal.current(&finder), "line 15 here");
}

/// Regression: narrowing a pane with a full scrollback cuts its oldest lines,
/// so that counted from the oldest the current match became a newer one, or
/// the newest.
#[test]
fn a_new_width_that_cuts_old_lines_keeps_the_current_match() {
    // Each entry takes two rows at 30 columns, and three at 20.
    let log: String = (1..=40)
        .map(|i| format!("n={i} {}\r\nERROR retry\r\n", "-".repeat(20)))
        .collect();
    // With more older ones than will be left, and with fewer.
    for (steps, entry) in [(5, "n=35 "), (15, "n=25 ")] {
        let mut terminal = Terminal::new(30, 6, 60);
        terminal.feed(&log);
        let mut finder = terminal.open("ERROR");
        finder.go(Toward::Older, steps, terminal.pane());
        let before = finder.position();
        copied(&mut finder, &mut terminal);

        resize(&mut terminal, 20, 6);
        let shown = read(&mut finder, &terminal);

        assert!(shown.is_some(), "{steps}");
        assert!(finder.position().1 < before.1, "{steps}: nothing was cut");
        assert_eq!(finder.position().0, before.0, "{steps}");
        let (_, current) = finder.marked().expect("a needle");
        let line = current.expect("a current match").0.start.line;
        // The entry of the line takes the two rows above it.
        let row = &terminal.term.grid()[Line(line.0 - 2)];
        let text: String = row.into_iter().map(|cell| cell.c).collect();
        assert!(text.starts_with(entry), "{steps}: {text}");
    }
}
