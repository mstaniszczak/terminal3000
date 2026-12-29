//! Plain-text search over the grid of a terminal: the screen and, on the primary
//! screen, its scrollback.
//!
//! Letters match whatever their case. A match may run over the rows of a line
//! that was wrapped at the right edge. Matches do not overlap, and they are
//! listed newest first: from the bottom of the screen upwards.
//!
//! A scrollback may be far longer than what can be read without the user
//! noticing, so a [`Scan`] reads it in slices.
//!
//! Output moves the lines up between the slices, and between a match being found
//! and being used; a [`Stamp`] tells by how far.

use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags};

#[cfg(test)]
mod tests;

/// Most characters that are looked for.
pub const MAX_NEEDLE_CHARS: usize = 200;
/// Most matches a scan lists; it stops there.
pub const MAX_FOUND: usize = 10_000;
/// Cells that are read in one slice of a scan, a few milliseconds: a screen
/// with the default scrollback of 200 columns in one.
pub const SLICE_CELLS: usize = 1_200_000;
/// Most rows of a wrapped line that are read in one piece. A longer line is
/// read in pieces, so that no step is without bound.
const PIECE_ROWS: i32 = 256;

/// The text that is looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Needle {
    /// Folded as the text of the grid is.
    chars: Vec<char>,
    /// Where to go on in the needle after a mismatch (Knuth-Morris-Pratt).
    back: Vec<usize>,
}

impl Needle {
    /// `None` if there is nothing to look for. Text past
    /// [`MAX_NEEDLE_CHARS`] is left out.
    pub fn new(text: &str) -> Option<Self> {
        let chars: Vec<char> = text.chars().take(MAX_NEEDLE_CHARS).map(fold).collect();
        if chars.is_empty() {
            return None;
        }
        let mut back = vec![0; chars.len()];
        let mut matched = 0;
        for i in 1..chars.len() {
            while matched > 0 && chars[i] != chars[matched] {
                matched = back[matched - 1];
            }
            if chars[i] == chars[matched] {
                matched += 1;
            }
            back[i] = matched;
        }
        Some(Self { chars, back })
    }
}

/// The form of a letter in which case does not matter.
fn fold(c: char) -> char {
    if c.is_ascii() {
        c.to_ascii_lowercase()
    } else if c == 'ς' {
        // The sigma that ends a Greek word is the same letter as any other.
        'σ'
    } else {
        c.to_lowercase().next().unwrap_or(c)
    }
}

/// One match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    /// The first and the last cell, both part of the match; the lines of the
    /// scrollback are negative.
    pub start: Point,
    pub end: Point,
    /// Tells the text of the line it is on, to know the match again after the
    /// screen has moved on.
    pub line: u64,
}

/// Which way to move among the matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toward {
    /// Upwards, to what was written before.
    Older,
    /// Downwards.
    Newer,
}

/// The match after the one at `index` of `count`, newest first. Past the oldest
/// comes the newest and the other way round; while the matches are not all
/// known (`complete` is false) it stops at both ends instead.
pub fn step(index: usize, count: usize, toward: Toward, complete: bool) -> usize {
    let Some(last) = count.checked_sub(1) else {
        return 0;
    };
    let index = index.min(last);
    match toward {
        Toward::Older if index < last => index + 1,
        Toward::Older if complete => 0,
        Toward::Newer if index > 0 => index - 1,
        Toward::Newer if complete => last,
        _ => index,
    }
}

/// The newest match that begins on `line` or above it.
pub fn first_at_or_above(found: &[Found], line: Line) -> Option<usize> {
    let index = found.partition_point(|found| found.start.line > line);
    (index < found.len()).then_some(index)
}

/// The match of `found` that `was` has become after its line moved up by `moved`:
/// among the matches on a line with the same text, at the same column, the
/// nearest one that is not below where it should be now. Without any of those,
/// whatever begins at that very place.
pub fn same_as(found: &[Found], was: &Found, moved: i32) -> Option<usize> {
    let line = moved_up(was.start.line, moved);
    let alike = |other: &Found| other.line == was.line && other.start.column == was.start.column;
    let above = found
        .iter()
        .position(|other| alike(other) && other.start.line <= line);
    let start = Point::new(line, was.start.column);
    above
        .or_else(|| found.iter().rposition(alike))
        .or_else(|| found.iter().position(|other| other.start == start))
}

/// Where `line` is after it moved up by `moved` lines; down if negative.
pub fn moved_up(line: Line, moved: i32) -> Line {
    Line(line.0.saturating_sub(moved))
}

/// Tells how far the lines of a grid have moved since it was made.
///
/// The size of the scrollback cannot: at its limit it stays the same while each
/// new line moves all the others up. So one row is watched, the newest of the
/// scrollback, and known again by where its cells are kept: the grid moves rows
/// about without moving their cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    /// The row watched: -1, or 0 while there is no scrollback.
    line: i32,
    cells: usize,
    /// Tells its text: the grid gives the cells of a dropped row to a new one.
    text: u64,
    history: usize,
    columns: usize,
}

impl Stamp {
    pub fn of(grid: &Grid<Cell>) -> Self {
        let history = grid.history_size();
        let line = if history > 0 { -1 } else { 0 };
        Self {
            line,
            cells: cells_at(grid, line),
            text: row_fingerprint(grid, line),
            history,
            columns: grid.columns(),
        }
    }

    /// By how many lines what was there has moved up since; negative where a
    /// taller screen has pulled lines back out of the scrollback.
    ///
    /// `None` where that cannot be told: the width has changed and the lines
    /// are broken anew, or the watched row is not there any more, as after the
    /// scrollback was cleared or replaced as a whole.
    pub fn moved(&self, grid: &Grid<Cell>) -> Option<i32> {
        if grid.columns() != self.columns {
            return None;
        }
        let is_it = |line: i32| {
            cells_at(grid, line) == self.cells && row_fingerprint(grid, line) == self.text
        };
        // With nothing above it the first row is the oldest line there is, and
        // stays that while it lasts.
        if self.history == 0 {
            let top = grid.topmost_line().0;
            let same = if top == 0 {
                // Still on the screen, where it may be written over in place.
                cells_at(grid, top) == self.cells
            } else {
                is_it(top)
            };
            return same.then(|| -top);
        }
        let shrunk = self.history.saturating_sub(grid.history_size());
        if shrunk > 0 {
            let shrunk = i32::try_from(shrunk).ok()?;
            let line = self.line.checked_add(shrunk)?;
            return (line <= grid.bottommost_line().0 && is_it(line)).then(|| -shrunk);
        }
        // It is near its old place unless much has been printed.
        let mut above = (grid.topmost_line().0..=self.line).rev();
        above.find(|&line| is_it(line)).map(|line| self.line - line)
    }

    /// Whether the scrollback is shorter than it was.
    fn has_shrunk(&self, grid: &Grid<Cell>) -> bool {
        grid.history_size() < self.history
    }
}

/// Where the cells of a row are in memory, which names the row. Only compared.
fn cells_at(grid: &Grid<Cell>, line: i32) -> usize {
    std::ptr::from_ref(&grid[Line(line)][Column(0)]).addr()
}

fn row_fingerprint(grid: &Grid<Cell>, line: i32) -> u64 {
    let row = &grid[Line(line)];
    fingerprint((0..grid.columns()).map(|column| row[Column(column)].c))
}

/// A pass over a grid from the bottom up, in as many slices as it takes.
#[derive(Debug, Default)]
pub struct Scan {
    state: State,
    /// Made when the last slice ended.
    stamp: Option<Stamp>,
    found: Vec<Found>,
    capped: bool,
    piece: Piece,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum State {
    #[default]
    Unread,
    /// The bottom row of what is still to be read.
    At(i32),
    Done,
}

impl Scan {
    /// Reads whole lines upwards until about `budget` cells have been read or
    /// there is nothing left. What has been found so far moves with the lines.
    ///
    /// The scan begins anew if they did not simply move up: the width changed,
    /// the scrollback was cleared or got shorter, or so much was printed that
    /// none of what was read is left.
    pub fn run(&mut self, grid: &Grid<Cell>, needle: &Needle, budget: usize) {
        let (topmost, bottommost) = (grid.topmost_line().0, grid.bottommost_line().0);
        let mut bottom = match self.state {
            State::Unread => bottommost,
            State::At(line) => {
                let stamp = self.stamp.filter(|stamp| !stamp.has_shrunk(grid));
                match stamp.and_then(|stamp| stamp.moved(grid)) {
                    Some(moved) => {
                        self.follow(moved, topmost);
                        line.saturating_sub(moved)
                    }
                    None => {
                        self.found.clear();
                        bottommost
                    }
                }
            }
            State::Done => return,
        };
        self.stamp = Some(Stamp::of(grid));
        // All that was still to be read has left the grid.
        if bottom < topmost {
            self.state = State::Done;
            return;
        }
        bottom = bottom.min(bottommost);
        let mut read = 0;
        loop {
            let top = self.piece.search(grid, needle, bottom, &mut self.found);
            if self.found.len() >= MAX_FOUND {
                self.found.truncate(MAX_FOUND);
                self.capped = true;
                self.state = State::Done;
                return;
            }
            if top <= topmost {
                self.state = State::Done;
                return;
            }
            read += usize::try_from(bottom - top + 1).unwrap_or(0) * grid.columns();
            bottom = top - 1;
            if read >= budget {
                self.state = State::At(bottom);
                return;
            }
        }
    }

    /// Moves what was found up with its lines, and lets go of what has left the
    /// grid at the top.
    fn follow(&mut self, moved: i32, topmost: i32) {
        if moved == 0 {
            return;
        }
        for found in &mut self.found {
            found.start.line = moved_up(found.start.line, moved);
            found.end.line = moved_up(found.end.line, moved);
        }
        while self
            .found
            .last()
            .is_some_and(|found| found.start.line.0 < topmost)
        {
            self.found.pop();
        }
    }

    /// The bottom row of what is still to be read, as it was at the end of the
    /// last slice; `None` once all is read or before the first slice.
    pub fn unread(&self) -> Option<Line> {
        match self.state {
            State::At(line) => Some(Line(line)),
            State::Unread | State::Done => None,
        }
    }

    /// Whether there is nothing left to read.
    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }

    /// Whether the scan stopped at [`MAX_FOUND`] matches.
    pub fn is_capped(&self) -> bool {
        self.capped
    }

    /// The matches so far, newest first.
    pub fn found(&self) -> &[Found] {
        &self.found
    }
}

/// The matches of a few rows, such as those in view. Its memory is used again
/// for the next rows.
#[derive(Debug, Default)]
pub struct Rows {
    piece: Piece,
    found: Vec<Found>,
}

impl Rows {
    /// The matches of the lines that reach into the rows `top` to `bottom`,
    /// newest first. Some may lie just outside of those rows.
    pub fn search(
        &mut self,
        grid: &Grid<Cell>,
        needle: &Needle,
        top: Line,
        bottom: Line,
    ) -> &[Found] {
        let (topmost, bottommost) = (grid.topmost_line().0, grid.bottommost_line().0);
        let mut low = bottom.0.clamp(topmost, bottommost);
        let limit = low.saturating_add(PIECE_ROWS).min(bottommost);
        while low < limit && wraps(grid, low) {
            low += 1;
        }
        self.found.clear();
        loop {
            let first = self.piece.search(grid, needle, low, &mut self.found);
            if first <= top.0.max(topmost) {
                return &self.found;
            }
            low = first - 1;
        }
    }
}

/// Whether the text of this row goes on in the next one.
fn wraps(grid: &Grid<Cell>, line: i32) -> bool {
    let last = grid.columns().saturating_sub(1);
    grid[Line(line)][Column(last)]
        .flags
        .contains(Flags::WRAPLINE)
}

/// The text of one line, or of a part of a long one. Kept from line to line so
/// that nothing is allocated for each.
#[derive(Debug, Default)]
struct Piece {
    chars: Vec<char>,
    /// The cell of each character, counted along the rows from the first one.
    cells: Vec<u32>,
}

impl Piece {
    /// Appends the matches of the piece that ends with the row `bottom`, newest
    /// first, and returns its first row.
    fn search(
        &mut self,
        grid: &Grid<Cell>,
        needle: &Needle,
        bottom: i32,
        found: &mut Vec<Found>,
    ) -> i32 {
        let topmost = grid.topmost_line().0;
        let mut top = bottom;
        while top > topmost && bottom - top + 1 < PIECE_ROWS && wraps(grid, top - 1) {
            top -= 1;
        }
        let own = self.read(grid, needle, top, bottom);
        self.matches(grid, needle, top, own, found);
        top
    }

    /// Reads the rows `top` to `bottom` and, if the line goes on below them, as
    /// much more as a match that begins above can reach. Returns how many of
    /// the characters belong to the rows asked for.
    fn read(&mut self, grid: &Grid<Cell>, needle: &Needle, top: i32, bottom: i32) -> usize {
        self.chars.clear();
        self.cells.clear();
        let mut offset = 0;
        for line in top..=bottom {
            self.push_row(grid, line, offset);
            offset += 1;
        }
        let own = self.chars.len();
        let mut last = bottom;
        while last < grid.bottommost_line().0
            && wraps(grid, last)
            && self.chars.len() < own + needle.chars.len()
        {
            last += 1;
            self.push_row(grid, last, offset);
            offset += 1;
        }
        // Blank cells after the end of a line are not part of its text.
        if !wraps(grid, last) {
            while self.chars.last() == Some(&' ') {
                self.chars.pop();
                self.cells.pop();
            }
        }
        own
    }

    fn push_row(&mut self, grid: &Grid<Cell>, line: i32, offset: u32) {
        let row = &grid[Line(line)];
        let columns = grid.columns();
        let first = offset * columns as u32;
        for column in 0..columns {
            let cell = &row[Column(column)];
            // The other half of a wide character, or the gap left before one
            // that did not fit at the edge.
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let at = first + column as u32;
            let c = if cell.flags.contains(Flags::HIDDEN) || cell.c.is_control() {
                ' '
            } else {
                fold(cell.c)
            };
            self.chars.push(c);
            self.cells.push(at);
            for &mark in cell.zerowidth().unwrap_or_default() {
                self.chars.push(fold(mark));
                self.cells.push(at);
            }
        }
    }

    /// Appends the matches that begin within the first `own` characters.
    fn matches(
        &self,
        grid: &Grid<Cell>,
        needle: &Needle,
        top: i32,
        own: usize,
        found: &mut Vec<Found>,
    ) {
        let first = found.len();
        let columns = grid.columns() as u32;
        let point = |cell: u32| {
            let line = top.saturating_add((cell / columns) as i32);
            Point::new(Line(line), Column((cell % columns) as usize))
        };
        let mut hash = None;
        let mut matched = 0;
        for (i, &c) in self.chars.iter().enumerate() {
            while matched > 0 && needle.chars[matched] != c {
                matched = needle.back[matched - 1];
            }
            if needle.chars[matched] == c {
                matched += 1;
            }
            if matched < needle.chars.len() {
                continue;
            }
            let start = i + 1 - matched;
            matched = 0;
            if start >= own {
                break;
            }
            let start = point(self.cells[start]);
            let mut end = point(self.cells[i]);
            if grid[end].flags.contains(Flags::WIDE_CHAR) && end.column.0 + 1 < grid.columns() {
                end.column += 1;
            }
            let line = *hash.get_or_insert_with(|| {
                fingerprint(self.chars[..own.min(self.chars.len())].iter().copied())
            });
            found.push(Found { start, end, line });
        }
        found[first..].reverse();
    }
}

/// FNV-1a over the characters.
fn fingerprint(chars: impl Iterator<Item = char>) -> u64 {
    chars.fold(0xcbf2_9ce4_8422_2325, |hash, c| {
        (hash ^ u64::from(c)).wrapping_mul(0x0100_0000_01b3)
    })
}
