//! Web addresses in the text of a terminal: which one a cell belongs to, and
//! which addresses may be handed to a browser. An address is one the program
//! set with OSC 8, or one that stands in the text, also across a soft wrap.
//! Only `http` and `https` count.

use std::ops::Range;

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};

/// Most characters of an address; a longer one is not offered.
pub const MAX_ADDRESS: usize = 2048;

const SCHEMES: [&str; 2] = ["http://", "https://"];

/// An address on the screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// Its first cell, as the terminal counts lines.
    pub start: Point,
    /// Its last cell, the second column of a wide character included.
    pub end: Point,
    /// What is to be opened.
    pub address: String,
    /// The program set it with OSC 8, so the text need not show the address.
    pub hyperlink: bool,
}

/// Whether `text` may be opened in a browser: an `http` or `https` address with
/// a host, without whitespace, control or invisible characters and without a
/// double quote, which could end an argument of the program that gets it.
pub fn is_web_address(text: &str) -> bool {
    let rest = SCHEMES.iter().find_map(|scheme| {
        let head = text.get(..scheme.len())?;
        head.eq_ignore_ascii_case(scheme)
            .then(|| &text[scheme.len()..])
    });
    rest.is_some_and(|rest| rest.starts_with(starts_host))
        && text.chars().take(MAX_ADDRESS + 1).count() <= MAX_ADDRESS
        && !text
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '"' || is_invisible(c))
}

fn starts_host(c: char) -> bool {
    c.is_alphanumeric() || c == '['
}

/// Characters that show nothing or turn the text around them.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{34f}'
            // The fillers of Hangul, which count as letters.
            | '\u{115f}'
            | '\u{1160}'
            | '\u{3164}'
            | '\u{ffa0}'
            // The Arabic letter mark, which like those below turns text around.
            | '\u{61c}'
            | '\u{200b}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
    )
}

/// Whether `c` can stand in an address as it appears in text. Beyond ASCII
/// only letters, digits and combining accents do, so that typographic quotes,
/// the punctuation of other scripts and the lines of a box end an address.
fn in_address(c: char) -> bool {
    match c {
        '<' | '>' | '"' | '{' | '}' | '|' | '\\' | '^' | '`' => false,
        '!'..='~' => true,
        '\u{300}'..='\u{36f}' => !is_invisible(c),
        _ => !c.is_ascii() && c.is_alphanumeric() && !is_invisible(c),
    }
}

/// The length of the scheme that `text` starts with.
fn scheme_length(text: &[char]) -> Option<usize> {
    SCHEMES.iter().find_map(|scheme| {
        let head = text.get(..scheme.len())?;
        head.iter()
            .zip(scheme.chars())
            .all(|(c, expected)| c.eq_ignore_ascii_case(&expected))
            .then_some(scheme.len())
    })
}

/// Punctuation that is not part of an address it ends.
const TRAILING: [char; 7] = ['.', ',', ';', ':', '!', '?', '\''];

/// Where the address that begins at `from` ends, before `limit`: at a closing
/// bracket that it did not open, and without the punctuation at its end.
fn address_end(line: &[char], from: usize, limit: usize) -> usize {
    let (mut round, mut square) = (0_usize, 0_usize);
    let mut end = from;
    for &c in &line[from..limit] {
        match c {
            '(' => round += 1,
            '[' => square += 1,
            ')' if round == 0 => break,
            ')' => round -= 1,
            ']' if square == 0 => break,
            ']' => square -= 1,
            _ => {}
        }
        end += 1;
    }
    while end > from && TRAILING.contains(&line[end - 1]) {
        end -= 1;
    }
    end
}

/// The address that the character at `at` of `line` belongs to, as the range of
/// its characters. `line` is a whole line, its wrapped rows joined.
pub fn address_in(line: &[char], at: usize) -> Option<Range<usize>> {
    if !line.get(at).copied().is_some_and(in_address) {
        return None;
    }
    let run_start = line[..at]
        .iter()
        .rposition(|&c| !in_address(c))
        .map_or(0, |before| before + 1);
    let run_end = line[at..]
        .iter()
        .position(|&c| !in_address(c))
        .map_or(line.len(), |after| at + after);
    let mut from = run_start;
    while from <= at {
        let begins = from == run_start || !line[from - 1].is_ascii_alphanumeric();
        let Some(scheme) = scheme_length(&line[from..run_end]).filter(|_| begins) else {
            from += 1;
            continue;
        };
        let end = address_end(line, from, run_end);
        let host = from + scheme;
        if host >= end || !starts_host(line[host]) {
            from += 1;
            continue;
        }
        if at < end {
            return (end - from <= MAX_ADDRESS).then_some(from..end);
        }
        // The next one can only begin after this one.
        from = end;
    }
    None
}

fn is_spacer(cell: &Cell) -> bool {
    cell.flags
        .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
}

/// Whether the line at `line` goes on in the one below it.
fn wraps<T>(term: &Term<T>, line: Line) -> bool {
    let last = Column(term.columns().saturating_sub(1));
    term.grid()[line][last].flags.contains(Flags::WRAPLINE)
}

/// The cell before `point` in its logical line.
fn before<T>(term: &Term<T>, point: Point) -> Option<Point> {
    if point.column.0 > 0 {
        return Some(Point::new(point.line, Column(point.column.0 - 1)));
    }
    let above = point.line - 1;
    (point.line > term.topmost_line() && wraps(term, above))
        .then(|| Point::new(above, Column(term.columns().saturating_sub(1))))
}

/// The cell after `point` in its logical line.
fn after<T>(term: &Term<T>, point: Point) -> Option<Point> {
    if point.column.0 + 1 < term.columns() {
        return Some(Point::new(point.line, Column(point.column.0 + 1)));
    }
    (point.line < term.bottommost_line() && wraps(term, point.line))
        .then(|| Point::new(point.line + 1, Column(0)))
}

/// Whether `cell` goes on the text that an address can be read from: it shows
/// a character of one, or one that shows nothing. Text that is hidden is not on
/// the screen, and that of a hyperlink has its address already.
fn is_text(cell: &Cell) -> bool {
    !cell.flags.contains(Flags::HIDDEN)
        && cell.hyperlink().is_none()
        && (in_address(cell.c) || is_invisible(cell.c))
}

/// Whether something that shows nothing is in `cell`: a character of its own,
/// or one without a width, which the terminal keeps behind the one before it.
/// What stands on its two sides looks like one text and is not.
fn holds_unseen(cell: &Cell) -> bool {
    is_invisible(cell.c)
        || cell
            .zerowidth()
            .is_some_and(|marks| marks.iter().any(|&c| !in_address(c)))
}

/// The characters of a cell up to the first that is none of an address.
fn address_characters(cell: &Cell) -> impl Iterator<Item = char> + '_ {
    let marks = cell.zerowidth().unwrap_or_default();
    std::iter::once(cell.c)
        .chain(marks.iter().copied())
        .take_while(|&c| in_address(c))
}

/// The end of a link that ends with the character at `point`.
fn last_cell<T>(term: &Term<T>, point: Point) -> Point {
    let wide = term.grid()[point].flags.contains(Flags::WIDE_CHAR);
    match after(term, point).filter(|_| wide) {
        Some(spacer) => spacer,
        None => point,
    }
}

/// The link of the cells that carry the hyperlink of the cell at `point`, or of
/// the address in the text around it; `None` if there is no address that may be
/// opened. A cell with a hyperlink is never looked at as text. `point` is a
/// cell of the grid, history included.
pub fn link_at<T>(term: &Term<T>, point: Point) -> Option<Link> {
    let inside = (term.topmost_line()..=term.bottommost_line()).contains(&point.line)
        && point.column.0 < term.columns();
    if !inside {
        return None;
    }
    let grid = term.grid();
    let point = if grid[point].flags.contains(Flags::WIDE_CHAR_SPACER) {
        before(term, point)?
    } else {
        point
    };
    let cell = &grid[point];
    match cell.hyperlink() {
        Some(hyperlink) => {
            if cell.flags.contains(Flags::HIDDEN) || !is_web_address(hyperlink.uri()) {
                return None;
            }
            let same = |&at: &Point| grid[at].hyperlink().as_ref() == Some(&hyperlink);
            // Bounded, however much of the screen carries it.
            let extend = |step: fn(&Term<T>, Point) -> Option<Point>| {
                std::iter::successors(Some(point), |&at| step(term, at).filter(same))
                    .take(MAX_ADDRESS)
                    .last()
                    .unwrap_or(point)
            };
            Some(Link {
                start: extend(before),
                end: extend(after),
                address: hyperlink.uri().to_owned(),
                hyperlink: true,
            })
        }
        None => link_in_text(term, point),
    }
}

/// [`link_at`] for a cell without a hyperlink, which is not a spacer of a wide
/// character behind it. Where something unseen parts what would read as one
/// address, nothing is offered: a part of an address is another address.
fn link_in_text<T>(term: &Term<T>, point: Point) -> Option<Link> {
    let grid = term.grid();
    // Nothing to walk back from, for a cell that is none of an address.
    if !(is_text(&grid[point]) && in_address(grid[point].c)) {
        return None;
    }
    // The characters around the cell that an address could be made of, each
    // with its cell.
    let mut earlier: Vec<(char, Point)> = Vec::new();
    let mut at = point;
    while let Some(previous) = before(term, at) {
        at = previous;
        let cell = &grid[at];
        if is_spacer(cell) {
            continue;
        }
        if !is_text(cell) {
            break;
        }
        // The text goes on behind it, so the address would not begin there.
        if holds_unseen(cell) {
            return None;
        }
        let added = earlier.len();
        earlier.extend(address_characters(cell).map(|c| (c, at)));
        earlier[added..].reverse();
        // Where such a stretch begins is not known.
        if earlier.len() > MAX_ADDRESS {
            return None;
        }
    }
    let pointed = earlier.len();
    let mut line = earlier;
    line.reverse();
    let mut at = Some(point);
    let mut parted = false;
    // The text goes on behind what was read of it.
    let mut cut = false;
    while let Some(position) = at {
        at = after(term, position);
        let cell = &grid[position];
        if is_spacer(cell) {
            continue;
        }
        if !is_text(cell) {
            // A hyperlink has an address of its own, but its text reads as the
            // rest of this one.
            cut = !cell.flags.contains(Flags::HIDDEN)
                && cell.hyperlink().is_some()
                && (in_address(cell.c) || is_invisible(cell.c));
            break;
        }
        if parted {
            return None;
        }
        // More than this makes it too long wherever it began.
        if line.len() > pointed + MAX_ADDRESS {
            cut = true;
            break;
        }
        line.extend(address_characters(cell).map(|c| (c, position)));
        // The address may end with this cell, if the text does.
        parted = holds_unseen(cell);
    }
    let characters: Vec<char> = line.iter().map(|&(c, _)| c).collect();
    let range = address_in(&characters, pointed)?;
    // It reaches the cut, or only punctuation parts them that would belong to
    // it with more behind: what was read is a part, which is another address.
    if cut && characters[range.end..].iter().all(|c| TRAILING.contains(c)) {
        return None;
    }
    Some(Link {
        start: line[range.start].1,
        end: last_cell(term, line[range.end - 1].1),
        address: characters[range].iter().collect(),
        hyperlink: false,
    })
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::event::VoidListener;
    use alacritty_terminal::term::Config;
    use alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    use super::*;
    use crate::PaneSize;

    /// The address around the `§` of `marked`, which is taken out: it
    /// stands before the character that is pointed at.
    fn found(marked: &str) -> Option<String> {
        let at = marked.chars().position(|c| c == '§').expect("a mark");
        let line: Vec<char> = marked.chars().filter(|&c| c != '§').collect();
        address_in(&line, at).map(|range| line[range].iter().collect())
    }

    fn some(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    #[test]
    fn an_address_in_the_middle_of_other_text() {
        let text = "see h§ttps://example.com/a?b=1&c=%20#d for more";
        assert_eq!(found(text), some("https://example.com/a?b=1&c=%20#d"));
        assert_eq!(found("http://example.com/§x"), some("http://example.com/x"));
        assert_eq!(found("HTTPS://Example.com§"), None);
        assert_eq!(found("HTTPS://Example.co§m"), some("HTTPS://Example.com"));
        assert_eq!(found("url=https://a.§b"), some("https://a.b"));
        assert_eq!(found("http://[::1]:80§80/"), some("http://[::1]:8080/"));
        // Beside it there is nothing.
        assert_eq!(found("se§e https://example.com"), None);
        assert_eq!(found("see§ https://example.com"), None);
        assert_eq!(found("u§rl=https://a.b"), None);
    }

    #[test]
    fn only_http_and_https_with_something_after_them() {
        for text in [
            "h§ttp://",
            "h§ttps:// x",
            "h§ttps://.",
            "h§ttp:///path",
            "h§ttps://<host>",
            "f§tp://example.com",
            "f§ile:///C:/a",
            "x§http://example.com",
            "e§xample.com",
            "h§ttp:/example.com",
        ] {
            assert_eq!(found(text), None, "{text}");
        }
    }

    #[test]
    fn punctuation_at_the_end_is_not_part_of_it() {
        for end in [
            ".", ",", ";", ":", "!", "?", "'", "\"", ")", "]", "}", ">", ").", "'),", "...",
        ] {
            let text = format!("h§ttps://example.com/p{end}");
            assert_eq!(found(&text), some("https://example.com/p"), "{end}");
            let after = format!("https://example.com/p{end}§");
            assert_eq!(found(&after), None, "{end}");
        }
        assert_eq!(found("(h§ttps://a.com/) and"), some("https://a.com/"));
        assert_eq!(found("'h§ttps://a.com/'"), some("https://a.com/"));
        assert_eq!(found("\"h§ttps://a.com\""), some("https://a.com"));
        assert_eq!(found("h§ttps://a.com/a.b,c"), some("https://a.com/a.b,c"));
    }

    #[test]
    fn brackets_that_belong_to_the_address_stay() {
        let wiki = "https://en.wikipedia.org/wiki/Mercury_(planet)";
        assert_eq!(found(&format!("h§{}", &wiki[1..])), some(wiki));
        assert_eq!(found(&format!("(see h§{}).", &wiki[1..])), some(wiki));
        assert_eq!(found("h§ttps://a.com/x[1]"), some("https://a.com/x[1]"));
        assert_eq!(found("h§ttps://a.com/(a(b))"), some("https://a.com/(a(b))"));
        // A closing bracket without its opening one ends the address.
        assert_eq!(found("h§ttps://a.com/x)y"), some("https://a.com/x"));
        assert_eq!(found("https://a.com/x)§y"), None);
        // Two addresses in one stretch, as in Markdown.
        let markdown = "[https://a.com](h§ttps://b.com)";
        assert_eq!(found(markdown), some("https://b.com"));
        let markdown = "[h§ttps://a.com](https://b.com)";
        assert_eq!(found(markdown), some("https://a.com"));
        // One inside another is part of it.
        let nested = "https://web.example/1/h§ttps://a.com";
        assert_eq!(found(nested), some("https://web.example/1/https://a.com"));
    }

    #[test]
    fn other_scripts_before_and_after() {
        assert_eq!(found("zażółć h§ttps://a.com"), some("https://a.com"));
        assert_eq!(found("詳しくは：h§ttps://a.com。"), some("https://a.com"));
        assert_eq!(found("„h§ttps://a.com”"), some("https://a.com"));
        assert_eq!(found("│h§ttps://a.com│"), some("https://a.com"));
        assert_eq!(found("中h§ttps://a.com 中"), some("https://a.com"));
        assert_eq!(found("→h§ttps://a.com🎉"), some("https://a.com"));
        // Letters of any script are part of a path.
        let polish = "https://pl.wikipedia.org/wiki/Łódź";
        assert_eq!(found(&format!("h§{}", &polish[1..])), some(polish));
    }

    #[test]
    fn controls_and_invisible_characters_never_pass() {
        for breaks in ['\0', '\t', '\x1b', '\x7f', '\u{9b}', '\u{202e}', '\u{200b}'] {
            let text = format!("h§ttps://a.com/{breaks}evil");
            assert_eq!(found(&text), some("https://a.com/"), "{breaks:?}");
        }
    }

    #[test]
    fn an_address_that_is_too_long_is_none() {
        let longest = format!("http://{}", "a".repeat(MAX_ADDRESS - 7));
        let line: Vec<char> = longest.chars().collect();
        assert_eq!(address_in(&line, 0), Some(0..MAX_ADDRESS));
        assert!(is_web_address(&longest));
        let longer = format!("{longest}a");
        let line: Vec<char> = longer.chars().collect();
        assert_eq!(address_in(&line, 0), None);
        assert_eq!(address_in(&line, MAX_ADDRESS), None);
        assert!(!is_web_address(&longer));
    }

    #[test]
    fn what_may_be_opened() {
        for good in [
            "http://a",
            "https://example.com/x?y=1&z=%22#f",
            "HtTpS://EXAMPLE.com",
            "http://[::1]/",
            "https://example.com/a|b{c}",
            "https://zażółć.pl/łąka",
        ] {
            assert!(is_web_address(good), "{good}");
        }
        for bad in [
            "",
            "http://",
            "https://",
            "https:///x",
            "ftp://a.com",
            "file:///C:/Windows/System32/cmd.exe",
            r"C:\Windows\System32\cmd.exe",
            "javascript:alert(1)",
            "ms-msdt:/id",
            " https://a.com",
            "https://a b",
            "https://a.com/\"--flag",
            "https://a.com/\r\n",
            "https://a.com/\0",
            "https://a.com/\u{202e}",
            "https:/a.com",
            "httpsx://a.com",
            "zażółć://a",
        ] {
            assert!(!is_web_address(bad), "{bad:?}");
        }
    }

    fn terminal(columns: u16, rows: u16, output: &str) -> Term<VoidListener> {
        let size = PaneSize::new(columns, rows);
        let mut term = Term::new(Config::default(), &size, VoidListener);
        Processor::<StdSyncHandler>::new().advance(&mut term, output.as_bytes());
        term
    }

    fn point(line: i32, column: usize) -> Point {
        Point::new(Line(line), Column(column))
    }

    fn link(start: (i32, usize), end: (i32, usize), address: &str) -> Option<Link> {
        Some(Link {
            start: point(start.0, start.1),
            end: point(end.0, end.1),
            address: address.to_owned(),
            hyperlink: false,
        })
    }

    /// [`link`] for one that the program set.
    fn set_link(start: (i32, usize), end: (i32, usize), address: &str) -> Option<Link> {
        link(start, end, address).map(|link| Link {
            hyperlink: true,
            ..link
        })
    }

    /// The addresses that the cells of the first row offer, each once.
    fn offered(term: &Term<VoidListener>) -> Vec<String> {
        let mut found: Vec<String> = (0..term.columns())
            .filter_map(|column| link_at(term, point(0, column)))
            .map(|link| link.address)
            .collect();
        found.dedup();
        found
    }

    #[test]
    fn a_wrapped_address_is_one_link() {
        // Ten columns: the address takes three rows.
        let term = terminal(10, 5, "go https://example.com/abc.\r\nnext");
        let whole = link((0, 3), (2, 5), "https://example.com/abc");
        for at in [(0, 3), (0, 9), (1, 0), (2, 5)] {
            assert_eq!(link_at(&term, point(at.0, at.1)), whole, "{at:?}");
        }
        for at in [(0, 0), (0, 2), (2, 6), (3, 0), (4, 0)] {
            assert_eq!(link_at(&term, point(at.0, at.1)), None, "{at:?}");
        }
        // A line that ends at the edge does not go on in the next one.
        let term = terminal(14, 3, "https://a.com/\r\nrest");
        assert_eq!(
            link_at(&term, point(0, 0)),
            link((0, 0), (0, 13), "https://a.com/")
        );
        assert_eq!(link_at(&term, point(1, 0)), None);
    }

    #[test]
    fn wide_characters_and_accents_in_the_cells() {
        let term = terminal(20, 3, "中 https://a.com/中 x");
        let expected = link((0, 3), (0, 18), "https://a.com/中");
        assert_eq!(link_at(&term, point(0, 3)), expected);
        // Both columns of the wide character.
        assert_eq!(link_at(&term, point(0, 17)), expected);
        assert_eq!(link_at(&term, point(0, 18)), expected);
        for column in [0, 1, 2, 19] {
            assert_eq!(link_at(&term, point(0, column)), None, "{column}");
        }
        // A wide character that did not fit leaves an empty cell behind.
        let term = terminal(16, 3, "https://a.com/x中y");
        let expected = link((0, 0), (1, 2), "https://a.com/x中y");
        assert_eq!(link_at(&term, point(0, 0)), expected);
        assert_eq!(link_at(&term, point(1, 1)), expected);
        assert_eq!(link_at(&term, point(0, 15)), None);
        // An accent that is put on its letter is opened with it.
        let term = terminal(30, 1, "https://a.com/o\u{301}");
        assert_eq!(
            link_at(&term, point(0, 0)),
            link((0, 0), (0, 14), "https://a.com/o\u{301}")
        );
    }

    #[test]
    fn hidden_text_is_no_address() {
        let term = terminal(40, 1, "https://a.com/\x1b[8mevil\x1b[0m");
        assert_eq!(
            link_at(&term, point(0, 0)),
            link((0, 0), (0, 13), "https://a.com/")
        );
        assert_eq!(link_at(&term, point(0, 15)), None);
    }

    #[test]
    fn an_address_in_the_history_and_a_point_outside() {
        let term = terminal(20, 2, "https://a.com\r\n1\r\n2\r\n3");
        assert_eq!(
            link_at(&term, point(-2, 0)),
            link((-2, 0), (-2, 12), "https://a.com")
        );
        for outside in [point(-3, 0), point(2, 0), point(0, 20)] {
            assert_eq!(link_at(&term, outside), None, "{outside:?}");
        }
    }

    #[test]
    fn a_wrapped_line_longer_than_the_cap() {
        let long = format!("https://{}", "a".repeat(MAX_ADDRESS));
        let term = terminal(100, 30, &long);
        assert_eq!(link_at(&term, point(0, 0)), None);
        assert_eq!(link_at(&term, point(10, 0)), None);
        assert_eq!(link_at(&term, point(20, 0)), None);
        // And an address right before such a stretch is still found.
        let text = format!("https://a.com {long}");
        let term = terminal(100, 30, &text);
        assert_eq!(
            link_at(&term, point(0, 0)),
            link((0, 0), (0, 12), "https://a.com")
        );
    }

    fn hyperlink(address: &str, text: &str) -> String {
        format!("\x1b]8;;{address}\x1b\\{text}\x1b]8;;\x1b\\")
    }

    #[test]
    fn a_hyperlink_of_the_program_is_a_link() {
        let output = format!(
            "a {} {}",
            hyperlink("https://target.example/x;y", "click here now"),
            "b"
        );
        let term = terminal(10, 4, &output);
        let expected = set_link((0, 2), (1, 5), "https://target.example/x;y");
        for at in [(0, 2), (0, 9), (1, 0), (1, 5)] {
            assert_eq!(link_at(&term, point(at.0, at.1)), expected, "{at:?}");
        }
        assert_eq!(link_at(&term, point(0, 0)), None);
        assert_eq!(link_at(&term, point(1, 6)), None);
    }

    #[test]
    fn two_hyperlinks_side_by_side_stay_apart() {
        let output = format!(
            "{}{}",
            hyperlink("https://a.example", "aa"),
            hyperlink("https://b.example", "bb")
        );
        let term = terminal(20, 2, &output);
        assert_eq!(
            link_at(&term, point(0, 1)),
            set_link((0, 0), (0, 1), "https://a.example")
        );
        assert_eq!(
            link_at(&term, point(0, 2)),
            set_link((0, 2), (0, 3), "https://b.example")
        );
    }

    /// The target of the program counts, not what the text says, and a target
    /// that may not be opened offers nothing.
    #[test]
    fn a_hyperlink_that_is_not_of_the_web_offers_nothing() {
        for target in ["file:///C:/a.exe", "mailto:a@b.c", "https://a b"] {
            let output = hyperlink(target, "https://shown.example");
            let term = terminal(40, 1, &output);
            assert_eq!(link_at(&term, point(0, 3)), None, "{target}");
        }
        let output = hyperlink("https://real.example", "https://shown.example");
        let term = terminal(40, 1, &output);
        assert_eq!(
            link_at(&term, point(0, 3)),
            set_link((0, 0), (0, 20), "https://real.example")
        );
    }

    /// Regression: the whole cell that a character without a width is kept in
    /// was left out, which offered `https://example.co`.
    #[test]
    fn an_address_ends_before_something_unseen_that_nothing_follows() {
        for unseen in [
            '\u{200b}', '\u{200c}', '\u{200d}', '\u{2060}', '\u{fe0f}', '\u{ad}',
        ] {
            let term = terminal(40, 1, &format!("https://example.com{unseen} x"));
            assert_eq!(offered(&term), ["https://example.com"], "{unseen:?}");
            assert_eq!(
                link_at(&term, point(0, 18)),
                link((0, 0), (0, 18), "https://example.com"),
                "{unseen:?}"
            );
        }
    }

    /// What goes on behind it would be another host or path if cut there.
    #[test]
    fn nothing_is_offered_where_something_unseen_parts_an_address() {
        for unseen in [
            '\u{200b}', '\u{200c}', '\u{200d}', '\u{2060}', '\u{fe0f}', '\u{ad}',
        ] {
            for text in [
                format!("https://exa{unseen}mple.com/path"),
                format!("https://example.com{unseen}.evil.net"),
                format!("https://example.com/pa{unseen}th"),
                format!("https://example.co{unseen}m"),
            ] {
                let term = terminal(40, 1, &text);
                assert_eq!(offered(&term), [] as [&str; 0], "{text:?}");
            }
        }
        // Across a wrap as well.
        let term = terminal(11, 3, "https://exa\u{200b}mple.com");
        for at in [(0, 0), (0, 10), (1, 0)] {
            assert_eq!(link_at(&term, point(at.0, at.1)), None, "{at:?}");
        }
        // A filler that counts as a letter and shows nothing.
        let term = terminal(40, 1, "https://exa\u{3164}mple.com");
        assert_eq!(offered(&term), [] as [&str; 0]);
    }

    #[test]
    fn text_beside_a_hyperlink_is_read_up_to_it() {
        let target = "https://target.example";
        // Something that ends the address stands before the hyperlink.
        for (before, after) in [
            ("https://a.example/x ", "tail"),
            ("https://a.example/x", " tail"),
        ] {
            let output = format!("{before}{}", hyperlink(target, after));
            let term = terminal(40, 1, &output);
            assert_eq!(
                offered(&term),
                ["https://a.example/x", target],
                "{before}|{after}"
            );
        }
        let output = format!("(https://a.example/x){}", hyperlink(target, "tail"));
        let term = terminal(40, 1, &output);
        assert_eq!(offered(&term), ["https://a.example/x", target]);
        // Behind one the text begins anew.
        let output = format!("{}https://c.example", hyperlink(target, "abc"));
        let term = terminal(40, 1, &output);
        assert_eq!(
            link_at(&term, point(0, 3)),
            link((0, 3), (0, 19), "https://c.example")
        );
    }

    /// Regression: `https://example.co` with a hyperlinked `m` behind it reads
    /// as one address and offered the other, with nothing to tell.
    #[test]
    fn an_address_that_goes_on_in_a_hyperlink_is_not_offered() {
        let target = "https://target.example";
        for (plain, linked) in [
            ("https://example.co", "m"),
            ("https://example.com.", "evil.net"),
            ("https://a.example/", "path"),
            ("https://example.co\u{200b}", "m"),
        ] {
            let output = format!("{plain}{}", hyperlink(target, linked));
            let term = terminal(40, 1, &output);
            assert_eq!(offered(&term), [target], "{plain:?}|{linked}");
        }
        // Across a wrap as well.
        let output = format!("https://example.co{}", hyperlink(target, "m"));
        let term = terminal(18, 2, &output);
        assert_eq!(link_at(&term, point(0, 0)), None);
    }

    /// Regression: cut at the cap inside some dots, which were then taken for
    /// the punctuation at the end, a part of an address fitted and was offered.
    #[test]
    fn a_text_cut_at_the_cap_offers_no_part_of_itself() {
        let short = format!("https://a.com/{}", "a".repeat(MAX_ADDRESS - 20));
        let text = format!("{short}{}x", ".".repeat(40));
        let term = terminal(100, 30, &text);
        for at in [(0, 0), (0, 50), (10, 0)] {
            assert_eq!(link_at(&term, point(at.0, at.1)), None, "{at:?}");
        }
        // Read to its end, the dots are only punctuation.
        let term = terminal(100, 30, &format!("{short}..."));
        let found = link_at(&term, point(0, 0)).map(|link| link.address);
        assert_eq!(found, Some(short));
    }

    /// The marks and controls that turn the direction of text around.
    #[test]
    fn a_bidirectional_control_is_unseen_and_refused() {
        let controls = ['\u{61c}', '\u{200e}', '\u{200f}']
            .into_iter()
            .chain('\u{202a}'..='\u{202e}')
            .chain('\u{2066}'..='\u{2069}');
        for control in controls {
            assert!(
                !is_web_address(&format!("https://a{control}b.example")),
                "{control:?}"
            );
            let term = terminal(40, 1, &format!("https://exa{control}mple.com"));
            assert_eq!(offered(&term), [] as [&str; 0], "{control:?}");
            let output = hyperlink(&format!("https://a{control}b.example"), "text");
            let term = terminal(40, 1, &output);
            assert_eq!(link_at(&term, point(0, 0)), None, "{control:?}");
        }
    }
}
