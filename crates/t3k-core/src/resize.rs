//! Resizing a terminal the way the console host lays its own screen out.
//!
//! The host keeps the top row of its screen where it is, lets wrapped lines
//! grow downward and moves the top only when the content no longer fits.
//! [`Term::resize`] keeps the content at the bottom instead. A host that does
//! not send its screen again after a resize (the one in `OpenConsole.exe`)
//! then writes what comes next on the wrong row.
//!
//! The host lays the screen behind the alternate screen out only when the
//! program leaves the alternate screen, once, whatever sizes there were in
//! between. [`HostResize`] remembers how many lines that screen held, so that
//! every size gives what one step from the original size would give. Rows that
//! do not fit above meanwhile wait in the scrollback. Rows below the cursor
//! that do not fit at a size in between are lost, although the host, which
//! takes one step only, still has them.

use std::mem;

use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Grid, Scroll};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Handler, KeyboardModes, KeyboardModesApplyBehavior};

/// Room in the scrollback, above its limit, for the rows that are out of the
/// screen only while it is laid out. It is a limit, nothing is reserved.
const SPARE_HISTORY: usize = 1 << 20;

/// What a resize has to remember until the next one.
#[derive(Debug, Default)]
pub(crate) struct HostResize {
    /// How many lines the screen behind the alternate screen holds, from its
    /// first resize there on. A line that wraps counts once.
    hidden_lines: Option<usize>,
    /// How often the alternate screen had been left when output was last
    /// parsed.
    left: u32,
}

impl HostResize {
    /// To be called after output was parsed: a program that has left the
    /// alternate screen may have changed the screen since. `left` counts how
    /// often the output has left it, which also tells when it was taken again
    /// within the same piece of output.
    pub(crate) fn after_output<T>(&mut self, term: &Term<T>, left: u32) {
        if !term.mode().contains(TermMode::ALT_SCREEN) || left != self.left {
            self.hidden_lines = None;
        }
        self.left = left;
    }

    /// Resizes `term`, whose scrollback holds at most `scrollback` rows.
    pub(crate) fn resize<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        size: impl Dimensions,
        scrollback: usize,
    ) {
        let size = Size::of(&size);
        if size == Size::of(term) {
            return;
        }
        if term.mode().contains(TermMode::ALT_SCREEN) {
            self.resize_alternate(term, size, scrollback);
        } else {
            self.hidden_lines = None;
            lay_out(term, size, 0, scrollback);
        }
    }

    /// The alternate screen is resized as [`Term::resize`] does it, and the
    /// screen behind it as the host will do it. Only the shown screen can be
    /// reached, so the two are swapped for a moment. Swapping back empties the
    /// alternate screen, which is therefore kept aside.
    fn resize_alternate<T: EventListener>(
        &mut self,
        term: &mut Term<T>,
        size: Size,
        scrollback: usize,
    ) {
        let old = Size::of(term);
        let mut alternate = term.grid().clone();
        let selection = term.selection.take();
        let keyboard = keyboard_modes(*term.mode());

        term.swap_alt();
        let top = match self.hidden_lines {
            Some(lines) => start_of_last_lines(term.grid(), lines),
            None => {
                separate_from_above(term.grid_mut(), 0);
                0
            }
        };
        let overflow = lay_out(term, size, top, scrollback);
        // Counted after the resize: what it has dropped is gone.
        let first = (-(overflow as i32)).max(oldest_line(term.grid()));
        let last = last_used_line(term.grid(), first);
        self.hidden_lines = Some(count_lines(term.grid(), first, last));
        term.swap_alt();

        // As `Term::resize` keeps a selection when only the height changes.
        let scrolled = (alternate.cursor.point.line.0 + 1 - size.lines as i32).max(0);
        alternate.resize(false, size.lines, size.columns);
        *term.grid_mut() = alternate;
        Handler::set_keyboard_mode(term, keyboard, KeyboardModesApplyBehavior::Replace);
        if old.columns == size.columns {
            let screen = Line(0)..Line(old.lines.max(size.lines) as i32);
            term.selection = selection.and_then(|s| s.rotate(term, &screen, scrolled));
        }
    }
}

/// A size in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Size {
    columns: usize,
    lines: usize,
}

impl Size {
    fn of(of: &impl Dimensions) -> Self {
        Self {
            columns: of.columns(),
            lines: of.screen_lines(),
        }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

/// Resizes the shown screen. What starts on the row `top`, which is negative
/// for a row of the scrollback, goes to the first row of the new screen, unless
/// the content no longer fits. Returns how many rows of it are above the new
/// screen.
fn lay_out<T: EventListener>(term: &mut Term<T>, size: Size, top: i32, scrollback: usize) -> usize {
    let old = Size::of(term);
    let offset = term.grid().display_offset();
    // Where the view is, as lines above `top` and rows into one of them.
    let view = (offset > 0).then(|| {
        let first = -(offset as i32);
        let start = line_start(term.grid(), first);
        if start < top {
            (count_lines(term.grid(), start, top - 1), first - start)
        } else {
            (0, first - top)
        }
    });
    term.scroll_display(Scroll::Bottom);

    if old.columns != size.columns {
        separate_from_above(term.grid_mut(), top);
    }
    let wanted = measure(term.grid_mut(), top, size.columns);
    let needs_wrap = term.grid().cursor.input_needs_wrap;

    let history = scrollback.saturating_add(SPARE_HISTORY);
    term.grid_mut().update_history(history);
    // Not shorter yet: `Term::resize` drops the rows below the cursor.
    term.resize(Size {
        lines: size.lines.max(old.lines),
        ..size
    });

    // `Term::resize` has put the content somewhere: find it by its last row
    // of text, or by the cursor if there is no text.
    let found = match (wanted.text_rows, last_text_line(term.grid())) {
        (rows @ 1.., Some(last)) => last - (rows as i32 - 1),
        _ => term.grid().cursor.point.line.0 - wanted.cursor_row as i32,
    };
    // The cursor stays on the screen: what does not fit below it is dropped.
    let overflow = wanted
        .rows
        .saturating_sub(size.lines)
        .min(wanted.cursor_row);
    let line = (found + overflow as i32).max(oldest_line(term.grid()));
    move_to_top(term, line);

    let cursor = &mut term.grid_mut().cursor;
    let line = wanted.cursor_row.saturating_sub(overflow);
    cursor.point.line = Line(line.min(size.lines - 1) as i32);
    // Now that the cursor is where it belongs, only rows that do not fit go.
    term.resize(size);
    let cursor = &mut term.grid_mut().cursor;
    if old.columns == size.columns {
        cursor.input_needs_wrap = needs_wrap;
    } else {
        // With a wrap pending the cursor is behind its character, not on it.
        let column = wanted.cursor_column + usize::from(needs_wrap);
        cursor.point.column = Column(column.min(size.columns - 1));
        cursor.input_needs_wrap = column >= size.columns;
    }
    term.grid_mut().update_history(scrollback);

    if let Some((above, into)) = view {
        let mut first = -(overflow as i32);
        for _ in 0..above {
            first = line_start(term.grid(), first - 1);
        }
        let first = first + into;
        term.scroll_display(Scroll::Delta((-first).max(0)));
    }
    overflow
}

/// Moves the screen's content, so that the row `line` becomes its first row. A
/// row of the scrollback has a negative number.
fn move_to_top<T: EventListener>(term: &mut Term<T>, line: i32) {
    let size = Size::of(term);
    // Rows that appear must not take the background of what is printed next.
    let template = mem::take(&mut term.grid_mut().cursor.template);
    if line > 0 {
        clear_scroll_region(term);
        let mut left = line as usize;
        while left > 0 {
            let step = left.min(size.lines);
            Handler::scroll_up(term, step);
            left -= step;
        }
    } else if line < 0 {
        let pulled = line.unsigned_abs() as usize;
        // With the cursor on the first row, shrinking drops rows at the bottom.
        term.grid_mut().cursor.point.line = Line(0);
        term.resize(Size {
            lines: size.lines + pulled,
            ..size
        });
        term.grid_mut().cursor.point.line = Line(0);
        term.resize(size);
    }
    term.grid_mut().cursor.template = template;
}

/// Makes the whole screen scroll again. `Handler::scroll_up` scrolls inside the
/// region a program has set, and loses the rows of one that starts further
/// down. `Term::resize` clears the region only when the size changes, which a
/// resize to the size it has does not, but the one that is being done does.
fn clear_scroll_region<T: EventListener>(term: &mut Term<T>) {
    let cursor = &term.grid().cursor;
    let (point, needs_wrap) = (cursor.point, cursor.input_needs_wrap);
    // This also moves the cursor home.
    Handler::set_scrolling_region(term, 1, None);
    let cursor = &mut term.grid_mut().cursor;
    cursor.point = point;
    cursor.input_needs_wrap = needs_wrap;
}

/// What the rows from `top` to the last used one take at another width.
#[derive(Debug, Default)]
struct Measure {
    rows: usize,
    /// The rows up to the last one with text.
    text_rows: usize,
    cursor_row: usize,
    cursor_column: usize,
}

/// Measures the rows from `top` on as the host wraps them at `columns`. Cells
/// that only show a background and no longer fit into the last row of their
/// line are cleared, as the host drops them instead of wrapping them.
fn measure(grid: &mut Grid<Cell>, top: i32, columns: usize) -> Measure {
    let width = grid.columns();
    let cursor = grid.cursor.point;
    let last = last_used_line(grid, top);
    let mut measure = Measure::default();
    let mut line = top;
    while line <= last {
        let mut end = line;
        while end < last && wraps(grid, end) {
            end += 1;
        }
        // The row within this line and the column in it.
        let (mut row, mut column) = (0_usize, 0_usize);
        let mut walked = 0;
        for current in line..=end {
            let text = if current < end {
                width
            } else {
                text_length(grid, current)
            };
            let at_cursor = current == cursor.line.0;
            walked = if at_cursor {
                text.max(cursor.column.0 + 1)
            } else {
                text
            };
            for index in 0..walked {
                let cell = &grid[Line(current)][Column(index)];
                let here = at_cursor && index == cursor.column.0;
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    if here {
                        measure.cursor_row = measure.rows + row;
                        measure.cursor_column = column.saturating_sub(1);
                    }
                    if cell.flags.contains(Flags::WIDE_CHAR_SPACER) && index < text {
                        measure.text_rows = measure.rows + row + 1;
                    }
                    continue;
                }
                let cells = if cell.flags.contains(Flags::WIDE_CHAR) {
                    2
                } else {
                    1
                };
                if column + cells > columns {
                    row += 1;
                    column = 0;
                }
                if here {
                    measure.cursor_row = measure.rows + row;
                    measure.cursor_column = column;
                }
                if is_text(cell) {
                    measure.text_rows = measure.rows + row + 1;
                }
                column += cells;
            }
        }
        clear_from(grid, end, walked + columns.saturating_sub(column));
        measure.rows += row + 1;
        line = end + 1;
    }
    for line in last + 1..grid.screen_lines() as i32 {
        clear_from(grid, line, columns);
    }
    measure
}

/// Resets the cells of a row from `column` on, unless the row wraps.
fn clear_from(grid: &mut Grid<Cell>, line: i32, column: usize) {
    if wraps(grid, line) {
        return;
    }
    for column in column..grid.columns() {
        let cell = &mut grid[Line(line)][Column(column)];
        if !is_text(cell) {
            *cell = Cell::default();
        }
    }
}

fn is_text(cell: &Cell) -> bool {
    // A tab is kept in the cell where it starts.
    !matches!(cell.c, ' ' | '\t') || cell.flags.contains(Flags::WIDE_CHAR_SPACER)
}

/// The columns up to the last one with text.
fn text_length(grid: &Grid<Cell>, line: i32) -> usize {
    (0..grid.columns())
        .rev()
        .find(|&column| is_text(&grid[Line(line)][Column(column)]))
        .map_or(0, |column| column + 1)
}

fn wraps(grid: &Grid<Cell>, line: i32) -> bool {
    grid[Line(line)][Column(grid.columns() - 1)]
        .flags
        .contains(Flags::WRAPLINE)
}

fn oldest_line(grid: &Grid<Cell>) -> i32 {
    -(grid.history_size() as i32)
}

/// The last row with text, in the screen or in the scrollback.
fn last_text_line(grid: &Grid<Cell>) -> Option<i32> {
    (oldest_line(grid)..grid.screen_lines() as i32)
        .rev()
        .find(|&line| text_length(grid, line) > 0)
}

/// The last row from `top` on that holds text or the cursor.
fn last_used_line(grid: &Grid<Cell>, top: i32) -> i32 {
    let cursor = grid.cursor.point.line.0;
    (cursor + 1..grid.screen_lines() as i32)
        .rev()
        .find(|&line| line >= top && text_length(grid, line) > 0)
        .unwrap_or(cursor)
}

/// The first row of the line that `line` is a row of.
fn line_start(grid: &Grid<Cell>, mut line: i32) -> i32 {
    let oldest = oldest_line(grid);
    while line > oldest && wraps(grid, line - 1) {
        line -= 1;
    }
    line.max(oldest)
}

/// How many lines start in the rows from `first`, itself a start, to `last`.
fn count_lines(grid: &Grid<Cell>, first: i32, last: i32) -> usize {
    1 + (first + 1..=last)
        .filter(|&line| !wraps(grid, line - 1))
        .count()
}

/// The first row of the last `lines` lines of what is used.
fn start_of_last_lines(grid: &Grid<Cell>, lines: usize) -> i32 {
    let mut start = line_start(grid, last_used_line(grid, 0));
    for _ in 1..lines {
        if start <= oldest_line(grid) {
            break;
        }
        start = line_start(grid, start - 1);
    }
    start
}

/// Ends the wrapping of the row above `line`, if there is one. The host has no
/// scrollback: what is at the top of its screen starts a line for it.
fn separate_from_above(grid: &mut Grid<Cell>, line: i32) {
    if line > oldest_line(grid) {
        let last = Column(grid.columns() - 1);
        grid[Line(line - 1)][last].flags.remove(Flags::WRAPLINE);
    }
}

fn keyboard_modes(mode: TermMode) -> KeyboardModes {
    [
        (
            TermMode::DISAMBIGUATE_ESC_CODES,
            KeyboardModes::DISAMBIGUATE_ESC_CODES,
        ),
        (
            TermMode::REPORT_EVENT_TYPES,
            KeyboardModes::REPORT_EVENT_TYPES,
        ),
        (
            TermMode::REPORT_ALTERNATE_KEYS,
            KeyboardModes::REPORT_ALTERNATE_KEYS,
        ),
        (
            TermMode::REPORT_ALL_KEYS_AS_ESC,
            KeyboardModes::REPORT_ALL_KEYS_AS_ESC,
        ),
        (
            TermMode::REPORT_ASSOCIATED_TEXT,
            KeyboardModes::REPORT_ASSOCIATED_TEXT,
        ),
    ]
    .into_iter()
    .filter(|(on, _)| mode.contains(*on))
    .fold(KeyboardModes::NO_MODE, |modes, (_, mode)| modes | mode)
}

#[cfg(test)]
mod tests;
