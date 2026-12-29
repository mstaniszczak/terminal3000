use std::time::Instant;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;

use super::*;

struct Terminal {
    term: Term<VoidListener>,
    parser: Processor,
}

impl Terminal {
    fn new(columns: usize, rows: usize, history: usize) -> Self {
        let config = Config {
            scrolling_history: history,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &TermSize::new(columns, rows), VoidListener),
            parser: Processor::new(),
        }
    }

    fn feed(&mut self, text: &str) {
        self.parser.advance(&mut self.term, text.as_bytes());
    }

    fn scan(&self, text: &str) -> Vec<Found> {
        let mut scan = Scan::default();
        let needle = Needle::new(text).expect("a needle");
        scan.run(self.term.grid(), &needle, usize::MAX);
        assert!(scan.is_done());
        scan.found().to_vec()
    }

    /// `(line, column)` of the first and the last cell of every match.
    fn spans(&self, text: &str) -> Vec<((i32, usize), (i32, usize))> {
        let at = |point: Point| (point.line.0, point.column.0);
        let found = self.scan(text);
        found.iter().map(|f| (at(f.start), at(f.end))).collect()
    }
}

#[test]
fn nothing_to_look_for_is_no_needle() {
    assert_eq!(Needle::new(""), None);
    let long = "a".repeat(MAX_NEEDLE_CHARS + 10);
    let needle = Needle::new(&long).expect("a needle");
    assert_eq!(needle.chars.len(), MAX_NEEDLE_CHARS);
}

#[test]
fn case_does_not_matter_in_any_alphabet() {
    let mut terminal = Terminal::new(40, 4, 10);
    terminal.feed("Error ERROR error\r\nZażółć GĘŚLĄ jaźń");

    assert_eq!(terminal.spans("error").len(), 3);
    assert_eq!(terminal.spans("ERROR").len(), 3);
    assert_eq!(terminal.spans("ZAŻÓŁĆ"), [((1, 0), (1, 5))]);
    assert_eq!(terminal.spans("gęślą Jaźń"), [((1, 7), (1, 16))]);
    // The letter without its mark is another letter.
    assert!(terminal.spans("gesla").is_empty());
}

#[test]
fn matches_are_listed_from_the_bottom_up_and_do_not_overlap() {
    let mut terminal = Terminal::new(20, 2, 10);
    terminal.feed("aaaaa\r\nx\r\naa aa");

    assert_eq!(
        terminal.spans("aa"),
        [
            ((1, 3), (1, 4)),
            ((1, 0), (1, 1)),
            // In the scrollback.
            ((-1, 2), (-1, 3)),
            ((-1, 0), (-1, 1)),
        ]
    );
}

#[test]
fn a_wide_character_takes_both_of_its_cells() {
    let mut terminal = Terminal::new(20, 2, 0);
    terminal.feed("ab漢字cd");

    assert_eq!(terminal.spans("漢字"), [((0, 2), (0, 5))]);
    assert_eq!(terminal.spans("b漢"), [((0, 1), (0, 3))]);
    assert_eq!(terminal.spans("字c"), [((0, 4), (0, 6))]);
}

#[test]
fn a_combining_mark_is_found_with_its_letter() {
    let mut terminal = Terminal::new(20, 2, 0);
    terminal.feed("xe\u{301}y");

    assert_eq!(terminal.spans("e\u{301}y"), [((0, 1), (0, 2))]);
}

#[test]
fn a_match_may_run_over_a_wrapped_line() {
    let mut terminal = Terminal::new(10, 4, 10);
    terminal.feed("01234567needle!\r\nnee\r\ndle");

    // Two rows were wrapped; a line break that was written is not bridged.
    assert_eq!(terminal.spans("needle"), [((0, 8), (1, 3))]);
}

#[test]
fn a_wide_character_that_wrapped_early_leaves_no_gap() {
    let mut terminal = Terminal::new(5, 3, 0);
    // The wide character does not fit in the last column.
    terminal.feed("abcd漢e");

    assert_eq!(terminal.spans("d漢e"), [((0, 3), (1, 2))]);
}

#[test]
fn blank_cells_after_a_line_are_not_its_text() {
    let mut terminal = Terminal::new(20, 3, 0);
    terminal.feed("end\r\n a b ");

    assert!(terminal.spans("end ").is_empty());
    assert_eq!(terminal.spans("a "), [((1, 1), (1, 2))]);
    assert_eq!(terminal.spans(" "), [((1, 2), (1, 2)), ((1, 0), (1, 0))]);
}

#[test]
fn concealed_text_is_not_found() {
    let mut terminal = Terminal::new(20, 2, 0);
    terminal.feed("\x1b[8msecret\x1b[0m");

    assert!(terminal.spans("secret").is_empty());
}

#[test]
fn the_alternate_screen_has_only_its_own_rows() {
    let mut terminal = Terminal::new(20, 2, 10);
    terminal.feed("word\r\nword\r\nword\r\n");
    assert_eq!(terminal.spans("word").len(), 3);

    terminal.feed("\x1b[?1049h\x1b[Hword");
    assert_eq!(terminal.spans("word"), [((0, 0), (0, 3))]);
}

#[test]
fn a_very_long_line_is_read_in_pieces_and_nothing_is_lost_between_them() {
    let columns = 10;
    let rows = PIECE_ROWS as usize * 3;
    let mut terminal = Terminal::new(columns, 5, rows * 2);
    // A marker across every row boundary.
    let line = "....mark..".repeat(rows);
    let shifted = format!("1234{line}");
    terminal.feed(&shifted);

    assert_eq!(terminal.spans("mark").len(), rows);
    // One of them lies across the rows.
    let across = terminal.spans("mark");
    assert!(across.iter().all(|&(start, end)| end.0 == start.0 + 1));
}

#[test]
fn a_scan_in_slices_finds_what_a_whole_one_does() {
    let mut terminal = Terminal::new(20, 4, 100);
    for i in 0..60 {
        terminal.feed(&format!("line {i} here\r\n"));
    }
    let needle = Needle::new("here").expect("a needle");

    let mut scan = Scan::default();
    let mut slices = 0;
    while !scan.is_done() {
        scan.run(terminal.term.grid(), &needle, 100);
        slices += 1;
    }

    assert!(slices > 5, "{slices}");
    assert_eq!(scan.found(), terminal.scan("here"));
}

#[test]
fn output_between_two_slices_does_not_make_matches_count_twice() {
    let mut terminal = Terminal::new(20, 4, 100);
    for i in 0..30 {
        terminal.feed(&format!("line {i} here\r\n"));
    }
    let needle = Needle::new("here").expect("a needle");
    let mut scan = Scan::default();
    scan.run(terminal.term.grid(), &needle, 100);
    let before = scan.found().len();

    terminal.feed("new\r\nnew\r\nnew\r\n");
    scan.run(terminal.term.grid(), &needle, usize::MAX);

    assert!(before > 0);
    assert_eq!(scan.found().len(), 30);
}

#[test]
fn a_scan_stops_at_the_most_it_lists() {
    let mut terminal = Terminal::new(100, 2, 200);
    for _ in 0..150 {
        terminal.feed(&"a".repeat(100));
        terminal.feed("\r\n");
    }
    let needle = Needle::new("a").expect("a needle");
    let mut scan = Scan::default();
    scan.run(terminal.term.grid(), &needle, usize::MAX);

    assert!(scan.is_done() && scan.is_capped());
    assert_eq!(scan.found().len(), MAX_FOUND);
}

#[test]
fn the_rows_asked_for_hold_every_match_that_reaches_into_them() {
    let mut terminal = Terminal::new(10, 4, 100);
    for i in 0..40 {
        terminal.feed(&format!("{i} key\r\n"));
    }
    terminal.feed("01234567key");
    let needle = Needle::new("key").expect("a needle");
    let grid = terminal.term.grid();

    let mut rows = Rows::default();
    // The second row from the bottom begins the wrapped line.
    let found = rows.search(grid, &needle, Line(2), Line(2));

    assert_eq!(found[0].start, Point::new(Line(2), Column(8)));
    assert_eq!(found[0].end, Point::new(Line(3), Column(0)));
    assert!(found.iter().all(|f| f.start.line >= Line(1)), "{found:?}");
    assert!(rows.search(grid, &needle, Line(-5), Line(-4)).len() >= 2);
}

#[test]
fn moving_past_either_end_wraps_around() {
    assert_eq!(step(0, 3, Toward::Older, true), 1);
    assert_eq!(step(2, 3, Toward::Older, true), 0);
    assert_eq!(step(0, 3, Toward::Newer, true), 2);
    assert_eq!(step(2, 3, Toward::Newer, true), 1);
    // Not while there may be older ones that are not read yet.
    assert_eq!(step(2, 3, Toward::Older, false), 2);
    assert_eq!(step(0, 3, Toward::Newer, false), 0);
    assert_eq!(step(0, 0, Toward::Older, true), 0);
    assert_eq!(step(9, 2, Toward::Newer, true), 0);
}

fn found(line: i32, column: usize, hash: u64) -> Found {
    let start = Point::new(Line(line), Column(column));
    Found {
        start,
        end: start,
        line: hash,
    }
}

#[test]
fn the_first_match_at_or_above_a_line() {
    let list = [found(3, 0, 1), found(1, 4, 2), found(-2, 0, 3)];

    assert_eq!(first_at_or_above(&list, Line(5)), Some(0));
    assert_eq!(first_at_or_above(&list, Line(2)), Some(1));
    assert_eq!(first_at_or_above(&list, Line(1)), Some(1));
    assert_eq!(first_at_or_above(&list, Line(0)), Some(2));
    assert_eq!(first_at_or_above(&list, Line(-3)), None);
}

#[test]
fn a_match_is_known_again_after_output_moved_it() {
    let was = found(2, 4, 7);
    // It moved up by three lines; a new line with the same text came below.
    let now = [found(3, 4, 7), found(0, 4, 9), found(-1, 4, 7)];
    assert_eq!(same_as(&now, &was, 3), Some(2));
    // Nothing alike above: the lowest of those alike.
    assert_eq!(same_as(&[found(5, 4, 7)], &was, 0), Some(0));
    // The line itself changed: whatever begins at the same place.
    assert_eq!(same_as(&[found(2, 4, 8)], &was, 0), Some(0));
    assert_eq!(same_as(&[found(1, 4, 8)], &was, 1), Some(0));
    assert_eq!(same_as(&[found(1, 4, 8)], &was, 0), None);
}

#[test]
fn the_sigma_that_ends_a_word_is_a_sigma() {
    let mut terminal = Terminal::new(20, 2, 0);
    terminal.feed("ΟΔΟΣ οδος");

    for text in ["οδος", "οδοσ", "ΟΔΟΣ"] {
        assert_eq!(terminal.spans(text).len(), 2, "{text}");
    }
}

/// `count` lines, numbered from `first`, each of which has the word.
fn needles(first: usize, count: usize) -> String {
    (first..first + count)
        .map(|i| format!("\r\nneedle {i}"))
        .collect()
}

/// The lines of a terminal whose scrollback is full.
fn full(history: usize) -> Terminal {
    let mut terminal = Terminal::new(20, 4, history);
    terminal.feed(&needles(0, history * 2));
    assert_eq!(terminal.term.grid().history_size(), history);
    terminal
}

#[test]
fn a_stamp_tells_how_far_the_lines_of_a_full_scrollback_have_moved() {
    for more in [0, 1, 5, 19, 30] {
        let mut terminal = full(20);
        let stamp = Stamp::of(terminal.term.grid());
        terminal.feed(&needles(1000, more));
        let moved = i32::try_from(more).expect("a few");
        // The watched row is the last of the scrollback: after 20 more lines
        // it has left the grid at the top.
        let expected = (more < 20).then_some(moved);
        assert_eq!(stamp.moved(terminal.term.grid()), expected, "{more}");
    }
    // Lines that read the same are told apart all the same.
    let mut terminal = Terminal::new(20, 4, 20);
    terminal.feed(&"same\r\n".repeat(50));
    let stamp = Stamp::of(terminal.term.grid());
    terminal.feed(&"same\r\n".repeat(7));
    assert_eq!(stamp.moved(terminal.term.grid()), Some(7));
}

#[test]
fn a_stamp_follows_a_new_height_and_gives_up_where_lines_are_replaced() {
    let mut terminal = full(20);
    let stamp = Stamp::of(terminal.term.grid());
    terminal.term.resize(TermSize::new(20, 7));
    // Three lines came back out of the scrollback.
    assert_eq!(stamp.moved(terminal.term.grid()), Some(-3));

    let mut terminal = full(20);
    let stamp = Stamp::of(terminal.term.grid());
    terminal.term.resize(TermSize::new(30, 4));
    assert_eq!(stamp.moved(terminal.term.grid()), None);

    let mut terminal = full(20);
    let stamp = Stamp::of(terminal.term.grid());
    terminal.feed("\x1b[3J");
    assert_eq!(stamp.moved(terminal.term.grid()), None);
}

/// With nothing in the scrollback the first row of the screen is watched, which
/// may be written over in place while it is there.
#[test]
fn a_stamp_made_with_an_empty_scrollback_follows_the_first_row() {
    let mut terminal = Terminal::new(20, 4, 20);
    terminal.feed("a\r\nb");
    let stamp = Stamp::of(terminal.term.grid());
    assert_eq!(terminal.term.grid().history_size(), 0);
    assert_eq!(stamp.moved(terminal.term.grid()), Some(0));
    terminal.feed("\x1b[s\x1b[Hwritten over\x1b[u");
    assert_eq!(stamp.moved(terminal.term.grid()), Some(0));
    let stamp = Stamp::of(terminal.term.grid());
    terminal.feed("\r\nc\r\nd\r\ne\r\nf");
    assert_eq!(stamp.moved(terminal.term.grid()), Some(2));
    // Once it is dropped it stays gone, though the grid comes to use its cells
    // for new lines.
    for more in 0..3000 {
        let expected = (more <= 18).then_some(2 + more);
        assert_eq!(stamp.moved(terminal.term.grid()), expected, "{more}");
        terminal.feed("\r\nx");
    }
}

/// The text of the row on which a match begins.
fn row_of(terminal: &Terminal, found: &Found) -> String {
    let row = &terminal.term.grid()[found.start.line];
    let text: String = row.into_iter().map(|cell| cell.c).collect();
    text.trim_end().to_owned()
}

/// Every match stands where it says, and none is listed twice.
fn assert_sound(terminal: &Terminal, found: &[Found]) {
    for pair in found.windows(2) {
        assert!(pair[0].start.line > pair[1].start.line, "{pair:?}");
    }
    for found in found {
        assert!(row_of(terminal, found).starts_with("needle"), "{found:?}");
    }
}

/// Regression: at the limit of the scrollback its size says nothing of what has
/// been printed, so that a slice read rows again that had moved up.
#[test]
fn output_between_the_slices_of_a_full_scrollback_is_followed() {
    let mut terminal = full(100);
    let needle = Needle::new("needle").expect("a needle");
    let mut scan = Scan::default();
    let mut printed = 0;
    loop {
        // Some ten rows.
        scan.run(terminal.term.grid(), &needle, 200);
        assert_sound(&terminal, scan.found());
        if scan.is_done() {
            break;
        }
        terminal.feed(&needles(1000 + printed, 3));
        printed += 3;
    }
    // From the newest line of the first slice to the oldest that is left, and
    // none of them left out.
    let number = |found: &Found| {
        let text = row_of(&terminal, found);
        text["needle ".len()..].parse::<usize>().expect("a number")
    };
    let numbers: Vec<usize> = scan.found().iter().map(number).collect();
    assert_eq!(numbers.first(), Some(&199));
    assert!(
        numbers.windows(2).all(|pair| pair[0] == pair[1] + 1),
        "{numbers:?}"
    );
    let oldest = &scan.found()[scan.found().len() - 1];
    assert_eq!(oldest.start.line, terminal.term.grid().topmost_line());
}

#[test]
fn a_scan_begins_anew_after_a_new_size_or_a_cleared_scrollback() {
    let needle = Needle::new("needle").expect("a needle");
    let changes: [fn(&mut Terminal); 4] = [
        |terminal| terminal.term.resize(TermSize::new(12, 4)),
        |terminal| terminal.term.resize(TermSize::new(20, 9)),
        |terminal| terminal.feed("\x1b[3J"),
        // So much that nothing of what was read is left.
        |terminal| terminal.feed(&needles(2000, 300)),
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut terminal = full(100);
        let mut scan = Scan::default();
        scan.run(terminal.term.grid(), &needle, 200);
        assert!(!scan.is_done());
        change(&mut terminal);
        while !scan.is_done() {
            scan.run(terminal.term.grid(), &needle, 200);
        }
        assert_eq!(scan.found(), terminal.scan("needle"), "change {index}");
    }
}

#[test]
#[ignore = "a measurement, for --release with --nocapture"]
fn how_long_a_full_scrollback_takes() {
    const COLUMNS: usize = 200;
    let mut terminal = Terminal::new(COLUMNS, 50, 5000);
    let words = "the quick brown fox jumps over the lazy dog and runs on ";
    for i in 0..5100 {
        let mut line = format!("{i:05} ");
        while line.len() < COLUMNS - 1 {
            line.push_str(words);
        }
        line.truncate(COLUMNS - 1);
        if i % 1000 == 500 {
            line.replace_range(100..106, "needle");
        }
        terminal.feed(&line);
        terminal.feed("\r\n");
    }
    let grid = terminal.term.grid();
    assert_eq!(grid.history_size(), 5000);

    for text in ["the", "e", "needle", "not there at all"] {
        let needle = Needle::new(text).expect("a needle");
        let (mut whole, mut slices, mut longest) = (Vec::new(), 0, Vec::new());
        let mut count = 0;
        for _ in 0..20 {
            let mut scan = Scan::default();
            let began = Instant::now();
            let mut most = 0.0_f64;
            slices = 0;
            while !scan.is_done() {
                let slice = Instant::now();
                scan.run(grid, &needle, SLICE_CELLS);
                most = most.max(slice.elapsed().as_secs_f64() * 1000.0);
                slices += 1;
            }
            whole.push(began.elapsed().as_secs_f64() * 1000.0);
            longest.push(most);
            count = scan.found().len();
        }
        whole.sort_by(f64::total_cmp);
        longest.sort_by(f64::total_cmp);
        let mut rows = Rows::default();
        let began = Instant::now();
        for _ in 0..1000 {
            std::hint::black_box(rows.search(grid, &needle, Line(-50), Line(-1)));
        }
        let visible = began.elapsed().as_secs_f64();
        println!(
            "'{text}': {count} matches, whole {:.2} ms (median) in {slices} slices, \
             longest slice {:.2} ms, 50 visible rows {:.3} ms",
            whole[10], longest[10], visible
        );
    }
}
