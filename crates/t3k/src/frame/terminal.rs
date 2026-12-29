//! Copies the state of a terminal into a [`PaneFrame`]: only the rows the
//! terminal reports as damaged are converted, and of those only the ones that
//! really differ are marked for drawing. A steady screen allocates nothing.
//!
//! The selection of the terminal is shown by the colours of its cells, and the
//! link under the pointer by their underline, so the renderer needs to know
//! nothing about either.
//!
//! The pane's own messages live here too: the one-line overlay for errors the
//! pane survived, and the notice written below the output of a pane that ended.

use std::ops::Range;

use t3k_core::Palette;
use t3k_core::alacritty_terminal::Term;
use t3k_core::alacritty_terminal::event::EventListener;
use t3k_core::alacritty_terminal::grid::{Dimensions, GridCell};
use t3k_core::alacritty_terminal::index::{Column, Line, Point};
use t3k_core::alacritty_terminal::selection::SelectionRange;
use t3k_core::alacritty_terminal::term::cell::{Cell as TermCell, Flags};
use t3k_core::alacritty_terminal::term::color::{self, Colors};
use t3k_core::alacritty_terminal::term::{TermDamage, TermMode};
use t3k_core::alacritty_terminal::vte::ansi::{
    self, Color, CursorShape as Shape, NamedColor, Processor,
};
use t3k_core::search::{self, Found, Needle, Stamp, moved_up};
use unicode_width::UnicodeWidthChar;

use super::chrome::{black_or_white, grey_apart_from, tinted_paper};
use super::damage::RowSet;
use super::{Cell, CellFlags, Cursor, CursorShape, PaneFrame, PixelRect, Rgb, Row};

const OVERLAY_FG: Rgb = 0xFF_FF_FF;
const OVERLAY_BG: Rgb = 0x8B_1E_1E;
/// Behind a question, which is nothing that went wrong.
const QUESTION_BG: Rgb = 0x1E_4E_8B;
/// A match of a search, and the current one.
const MATCH_FG: Rgb = 0xFF_FF_FF;
const MATCH_BG: Rgb = 0x6B_53_00;
const CURRENT_FG: Rgb = 0x0C_0C_0C;
const CURRENT_BG: Rgb = 0xF0_B4_3D;

/// A colour of a palette as a frame takes it.
pub fn packed(color: ansi::Rgb) -> Rgb {
    (u32::from(color.r) << 16) | (u32::from(color.g) << 8) | u32::from(color.b)
}

/// The entries of a palette as a frame takes them, indexed like `Term::colors`.
/// Worked out when the palette is set, so that a cell only looks one up.
type Table = [Rgb; color::COUNT];

fn table(palette: &Palette) -> Table {
    std::array::from_fn(|index| packed(palette.color(index)))
}

/// The colour of a cell: what the program has set, over the palette of the
/// settings.
fn rgb(color: Color, colors: &Colors, table: &Table) -> Rgb {
    let indexed = |index: usize| colors[index].map_or_else(|| table[index], packed);
    match color {
        Color::Named(name) => indexed(name as usize),
        Color::Indexed(index) => indexed(usize::from(index)),
        Color::Spec(value) => packed(value),
    }
}

fn background(colors: &Colors, table: &Table) -> Rgb {
    rgb(Color::Named(NamedColor::Background), colors, table)
}

/// The built-in background, which the chrome and the drop zones are drawn
/// against whatever the settings say.
pub fn default_background() -> Rgb {
    packed(Palette::BUILT_IN.background)
}

/// The text colour and the background of selected cells, if the palette has
/// either. A background alone gets black or white text, whichever reads on it.
/// A text colour alone gets a grey behind it that stands out both from the
/// text and from the background of the pane, so that the selection is seen.
pub fn selection_colors(palette: &Palette) -> Option<(Rgb, Rgb)> {
    let text = palette.selection_foreground.map(packed);
    let behind = palette.selection_background.map(packed);
    match (text, behind) {
        (None, None) => None,
        (Some(text), Some(behind)) => Some((text, behind)),
        (Some(text), None) => Some((text, grey_apart_from(text, packed(palette.background)))),
        (None, Some(behind)) => Some((black_or_white(behind), behind)),
    }
}

fn attributes(flags: Flags) -> CellFlags {
    let map = [
        (Flags::BOLD, CellFlags::BOLD),
        (Flags::ITALIC, CellFlags::ITALIC),
        (Flags::DIM, CellFlags::DIM),
        (Flags::INVERSE, CellFlags::INVERSE),
        (Flags::STRIKEOUT, CellFlags::STRIKEOUT),
        (Flags::WIDE_CHAR, CellFlags::WIDE),
        (Flags::WIDE_CHAR_SPACER, CellFlags::WIDE_SPACER),
    ];
    let mut out = CellFlags::default();
    for (from, to) in map {
        if flags.contains(from) {
            out = out | to;
        }
    }
    // Every kind of underline is drawn as the plain one.
    if flags.intersects(Flags::ALL_UNDERLINES) {
        out = out | CellFlags::UNDERLINE;
    }
    out
}

/// Converts column `col` of a terminal row. `paper` stands for the default
/// background; a background the program chose stays as it is.
fn convert(
    source: &TermCell,
    (colors, table): (&Colors, &Table),
    paper: Rgb,
    col: u16,
    row: &mut Row,
) {
    let hidden = source.flags.contains(Flags::HIDDEN);
    // A tab leaves itself in the cell it started in, for copying.
    let ch = if hidden || source.c.is_control() {
        ' '
    } else {
        source.c
    };
    if let Some(target) = row.cells_mut().get_mut(usize::from(col)) {
        *target = Cell {
            ch,
            fg: rgb(source.fg, colors, table),
            bg: if source.bg == Color::Named(NamedColor::Background) {
                paper
            } else {
                rgb(source.bg, colors, table)
            },
            flags: attributes(source.flags),
        };
    }
    if !hidden && let Some(zero_width) = source.zerowidth() {
        for &ch in zero_width.iter().filter(|ch| !ch.is_control()) {
            row.push_zero_width(col, ch);
        }
    }
}

/// Shows a cell as selected: its colours change places.
fn invert(cell: &mut Cell, paper: Rgb, ink: Rgb) {
    let (mut fg, mut bg) = (cell.fg, cell.bg);
    if cell.flags.contains(CellFlags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    // Text in the colour of its background would stay unseen.
    (cell.fg, cell.bg) = if fg == bg { (paper, ink) } else { (bg, fg) };
    cell.flags = cell.flags.without(CellFlags::INVERSE | CellFlags::DIM);
}

/// Gives a cell these two colours and nothing that would change them.
fn recolour(cell: &mut Cell, (fg, bg): (Rgb, Rgb)) {
    (cell.fg, cell.bg) = (fg, bg);
    cell.flags = cell.flags.without(CellFlags::INVERSE | CellFlags::DIM);
}

/// The selection as it lies on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Selected {
    range: SelectionRange,
    /// Lines the view is scrolled back.
    offset: i32,
}

impl Selected {
    fn contains(&self, row: u16, col: usize) -> bool {
        let point = Point::new(Line(i32::from(row) - self.offset), Column(col));
        self.range.contains(point)
    }

    /// The rows of the screen it touches, of `rows`.
    fn rows(&self, rows: u16) -> std::ops::Range<usize> {
        let on_screen = |line: i32| {
            let row = line.saturating_add(self.offset);
            usize::try_from(row.clamp(0, i32::from(rows))).unwrap_or(0)
        };
        let (start, end) = (self.range.start.line.0, self.range.end.line.0);
        on_screen(start.min(end))..on_screen(start.max(end).saturating_add(1))
    }

    /// Underlines the cells of row `row` that are in the range.
    fn underline(&self, row: u16, target: &mut Row) {
        if !self.rows(u16::MAX).contains(&usize::from(row)) {
            return;
        }
        for (col, cell) in target.cells_mut().iter_mut().enumerate() {
            if self.contains(row, col) {
                cell.flags = cell.flags | CellFlags::UNDERLINE;
            }
        }
    }

    /// Changes the colours of the selected cells of row `row`: to `chosen`, or
    /// by swapping them. A wide character is selected as a whole.
    fn highlight(
        &self,
        row: u16,
        target: &mut Row,
        chosen: Option<(Rgb, Rgb)>,
        (paper, ink): (Rgb, Rgb),
    ) {
        if !self.rows(u16::MAX).contains(&usize::from(row)) {
            return;
        }
        for (col, cell) in target.cells_mut().iter_mut().enumerate() {
            let selected = self.contains(row, col)
                || cell.flags.contains(CellFlags::WIDE) && self.contains(row, col + 1)
                || cell.flags.contains(CellFlags::WIDE_SPACER)
                    && col > 0
                    && self.contains(row, col - 1);
            if !selected {
                continue;
            }
            match chosen {
                Some(colours) => recolour(cell, colours),
                None => invert(cell, paper, ink),
            }
        }
    }
}

/// Cells of one row of the screen that a match covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    pub row: u16,
    pub first: u16,
    /// Past the last column.
    pub end: u16,
    pub current: bool,
}

/// The matches a search shows: what it looks for, and what is in view of that.
#[derive(Default)]
struct Matches {
    needle: Option<Needle>,
    /// The current match and the stamp made when it was there; gone once it
    /// cannot be followed any more.
    current: Option<(Found, Stamp)>,
    /// The lines the grid had above the current match at the last copy.
    above: Option<usize>,
    rows: search::Rows,
    /// Those the frame shows, in the order of rows and columns.
    marks: Vec<Mark>,
    /// Memory for those of the next copy.
    next: Vec<Mark>,
}

impl Matches {
    /// Finds the marks of the rows in view and marks in `wanted` the rows that
    /// look different for them.
    fn update<T>(&mut self, term: &Term<T>, offset: i32, rows: u16, wanted: &mut RowSet) {
        self.next.clear();
        if let Some(needle) = &self.needle {
            let grid = term.grid();
            let bottom = i32::from(rows).saturating_sub(1).saturating_sub(offset);
            let found = self
                .rows
                .search(grid, needle, Line(offset.saturating_neg()), Line(bottom));
            // Stamped anew, so that the next copy has only to look past what
            // was printed since this one.
            self.current = self.current.and_then(|(mut was, stamp)| {
                let moved = stamp.moved(grid)?;
                was.start.line = moved_up(was.start.line, moved);
                was.end.line = moved_up(was.end.line, moved);
                Some((was, Stamp::of(grid)))
            });
            self.above = self.current.and_then(|(was, _)| {
                let history = i64::try_from(grid.history_size()).ok()?;
                usize::try_from(history.checked_add(was.start.line.0.into())?).ok()
            });
            // That very place and no other: a line with the same text elsewhere
            // is not the current match.
            let current = self
                .current
                .and_then(|(was, _)| found.iter().position(|found| found.start == was.start));
            let columns = u16::try_from(term.columns()).unwrap_or(u16::MAX);
            let column = |column: Column| u16::try_from(column.0).unwrap_or(u16::MAX);
            for (index, found) in found.iter().enumerate() {
                for line in found.start.line.0..=found.end.line.0 {
                    let row = u16::try_from(line.saturating_add(offset));
                    let Some(row) = row.ok().filter(|&row| row < rows) else {
                        continue;
                    };
                    let first = if line == found.start.line.0 {
                        column(found.start.column)
                    } else {
                        0
                    };
                    let end = if line == found.end.line.0 {
                        column(found.end.column).saturating_add(1)
                    } else {
                        columns
                    };
                    self.next.push(Mark {
                        row,
                        first,
                        end,
                        current: current == Some(index),
                    });
                }
            }
            self.next
                .sort_unstable_by_key(|mark| (mark.row, mark.first));
        }
        if self.next != self.marks {
            for mark in self.marks.iter().chain(&self.next) {
                wanted.mark(usize::from(mark.row));
            }
            std::mem::swap(&mut self.marks, &mut self.next);
        }
    }

    /// Colours the cells of row `row` that are part of a match.
    fn highlight(&self, row: u16, target: &mut Row) {
        let from = self.marks.partition_point(|mark| mark.row < row);
        let cells = target.cells_mut();
        for mark in self.marks[from..].iter().take_while(|mark| mark.row == row) {
            let (fg, bg) = if mark.current {
                (CURRENT_FG, CURRENT_BG)
            } else {
                (MATCH_FG, MATCH_BG)
            };
            let end = usize::from(mark.end).min(cells.len());
            let first = usize::from(mark.first).min(end);
            for cell in &mut cells[first..end] {
                recolour(cell, (fg, bg));
            }
        }
    }
}

/// The snapshot of one pane and what is needed to keep it current.
pub struct Screen {
    frame: PaneFrame,
    /// The row being converted; swapped with the frame's if it differs.
    scratch: Row,
    /// Rows to convert, collected from the damage of the terminal.
    wanted: RowSet,
    /// The selection that the frame shows.
    selected: Option<Selected>,
    /// The first and last cell of the link to underline, and the underline
    /// that the frame shows.
    link: Option<(Point, Point)>,
    underlined: Option<Selected>,
    /// The cursor as the terminal has it, before focus and overlay.
    cursor: Cursor,
    focused: bool,
    ended: bool,
    /// The colour of the pane, mixed into its default background.
    tint: Option<Rgb>,
    /// The colours of the settings, what they make of a selection, and whether
    /// they changed since the last copy.
    palette: Palette,
    table: Box<Table>,
    selection_colors: Option<(Rgb, Rgb)>,
    recolored: bool,
    /// Rows and columns that fit into the pane.
    visible_rows: u16,
    visible_cols: u16,
    overlay: Option<String>,
    /// The overlay is a question and has its colour.
    question: bool,
    /// The row the overlay is on, and the terminal content below it.
    covered: Option<u16>,
    under: Row,
    matches: Matches,
    /// What a hyperlink under the pointer opens, and the row of the pointer.
    address: Option<(String, u16)>,
    /// The row the address is on, and the terminal content below it.
    addressed: Option<u16>,
    below_address: Row,
    /// The rows a search bar lies over, which the address keeps off.
    bar: Option<Range<u16>>,
}

impl Screen {
    pub fn new() -> Self {
        Self {
            frame: PaneFrame::new(PixelRect::default(), 0, 0, default_background()),
            scratch: Row::default(),
            wanted: RowSet::new(0),
            selected: None,
            link: None,
            underlined: None,
            cursor: Cursor::default(),
            focused: false,
            ended: false,
            tint: None,
            palette: Palette::BUILT_IN,
            table: Box::new(table(&Palette::BUILT_IN)),
            selection_colors: None,
            recolored: false,
            visible_rows: u16::MAX,
            visible_cols: u16::MAX,
            overlay: None,
            question: false,
            covered: None,
            under: Row::default(),
            matches: Matches::default(),
            address: None,
            addressed: None,
            below_address: Row::default(),
            bar: None,
        }
    }

    pub fn frame(&self) -> &PaneFrame {
        &self.frame
    }

    /// For the renderer, which clears the damage once it is on screen.
    pub fn frame_mut(&mut self) -> &mut PaneFrame {
        &mut self.frame
    }

    /// Where the pane lies in the window, and the size of a cell there.
    pub fn set_area(&mut self, rect: PixelRect, cell_width: u32, cell_height: u32) {
        let fit = |length: u32, cell: u32| u16::try_from(length / cell.max(1)).unwrap_or(u16::MAX);
        let (cols, rows) = (fit(rect.width, cell_width), fit(rect.height, cell_height));
        self.frame.rect = rect;
        if (cols, rows) != (self.visible_cols, self.visible_rows) {
            (self.visible_cols, self.visible_rows) = (cols, rows);
            self.uncover();
            self.cover();
            self.place_cursor();
        }
    }

    /// The cursor is hollow while the window does not have the focus.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        self.place_cursor();
    }

    /// The colour of the pane: its default background, margins included, is
    /// drawn with [`tinted_paper`], until a program sets a default background
    /// of its own. Shown by the next [`Screen::sync`], which then copies the
    /// whole pane.
    pub fn set_tint(&mut self, tint: Option<Rgb>) {
        self.tint = tint;
    }

    /// Takes the colours of the settings and returns whether they are others
    /// than before. Shown by the next [`Screen::sync`].
    pub fn set_palette(&mut self, palette: &Palette) -> bool {
        if *palette == self.palette {
            return false;
        }
        self.palette = *palette;
        *self.table = table(palette);
        self.selection_colors = selection_colors(palette);
        self.recolored = true;
        // Before the first copy the frame is its background and nothing else.
        if self.frame.cols() == 0 {
            self.frame.background = packed(palette.background);
            self.frame.damage.mark_all();
        }
        true
    }

    /// The colours of the settings it draws with.
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// Highlights the matches of `needle` that are in view, the current one
    /// more: `current` is that match and the stamp made when it was there.
    /// `None` takes the highlighting away. Shown by the next [`Screen::sync`].
    pub fn set_search(&mut self, search: Option<(&Needle, Option<(Found, Stamp)>)>) {
        match search {
            Some((needle, current)) => {
                if self.matches.needle.as_ref() != Some(needle) {
                    self.matches.needle = Some(needle.clone());
                }
                self.matches.current = current;
            }
            None => {
                self.matches.needle = None;
                self.matches.current = None;
            }
        }
    }

    /// The lines the grid had above the current match at the last copy.
    pub fn current_above(&self) -> Option<usize> {
        self.matches.above
    }

    /// The highlighted cells, as they were copied last.
    pub fn marks(&self) -> &[Mark] {
        &self.matches.marks
    }

    /// The default background to draw with.
    fn paper(&self, colors: &Colors) -> Rgb {
        let paper = background(colors, &self.table);
        match self.tint {
            Some(tint) if colors[NamedColor::Background as usize].is_none() => {
                tinted_paper(paper, tint)
            }
            _ => paper,
        }
    }

    /// The program of the pane is gone: no cursor any more.
    pub fn set_ended(&mut self) {
        self.ended = true;
        self.place_cursor();
    }

    /// Shows `text` on the bottom row, over the output, or takes it away.
    pub fn set_overlay(&mut self, text: Option<&str>) {
        self.set_message(text, false);
    }

    /// [`Screen::set_overlay`] for a question, which does not look like an
    /// error.
    pub fn set_question(&mut self, text: &str) {
        self.set_message(Some(text), true);
    }

    fn set_message(&mut self, text: Option<&str>, question: bool) {
        if text.is_none() && self.overlay.is_none() {
            return;
        }
        self.uncover();
        self.question = question;
        self.overlay = text.map(str::to_owned);
        self.cover();
        self.place_cursor();
    }

    pub fn overlay(&self) -> Option<&str> {
        self.overlay.as_deref()
    }

    /// Whether the overlay is on this row, which then does not show the text of
    /// the terminal.
    pub fn is_covered(&self, row: u16) -> bool {
        self.covered == Some(row)
    }

    /// The rows a search bar lies over, or none. Returns whether the address
    /// of a hyperlink moved to another row for them.
    pub fn set_bar(&mut self, rows: Option<Range<u16>>) -> bool {
        if rows == self.bar {
            return false;
        }
        let addressed = self.addressed;
        self.uncover();
        self.bar = rows;
        self.cover();
        self.place_cursor();
        addressed != self.addressed
    }

    /// The row of the cursor, unless there is none to see or the overlay is
    /// over it. The address of a link, which passes, does not count.
    pub fn cursor_row(&self) -> Option<u16> {
        let row = self.cursor.row;
        (self.cursor.visible && !self.ended && self.covered != Some(row)).then_some(row)
    }

    /// Shows where a hyperlink leads on a row of its own, or takes that away:
    /// the bottom row, or another if the overlay, a search bar or the pointer,
    /// which is on row `keep_off`, is there. Returns whether that is other than
    /// before.
    pub fn set_address(&mut self, address: Option<(&str, u16)>) -> bool {
        let shown = self.address.as_ref().map(|(text, row)| (&**text, *row));
        if address == shown {
            return false;
        }
        self.uncover();
        self.address = address.map(|(text, row)| (text.to_owned(), row));
        self.cover();
        self.place_cursor();
        true
    }

    /// The cells to underline, as the terminal counts them, or none. Shown by
    /// the next [`Screen::sync`]. Returns whether they are others than before.
    pub fn set_link(&mut self, link: Option<(Point, Point)>) -> bool {
        // A range that ends before it starts is none.
        let link = link.filter(|(start, end)| start <= end);
        let changed = link != self.link;
        self.link = link;
        changed
    }

    /// Copies what changed since the last call and resets the terminal's damage.
    pub fn sync<T: EventListener>(&mut self, term: &mut Term<T>) {
        let cols = u16::try_from(term.columns()).unwrap_or(u16::MAX);
        let rows = u16::try_from(term.screen_lines()).unwrap_or(u16::MAX);
        // Another tint is another paper, and so a full copy.
        let paper = self.paper(term.colors());
        let replaced = cols != self.frame.cols()
            || rows != self.frame.rows()
            || paper != self.frame.background;
        if replaced {
            let rect = self.frame.rect;
            // The key says whose frame this is; it outlives the cells.
            let key = self.frame.key;
            self.frame = PaneFrame::new(rect, cols, rows, paper);
            self.frame.key = key;
            self.covered = None;
            self.addressed = None;
            self.selected = None;
            self.matches.marks.clear();
            self.underlined = None;
            let blank = Cell::blank(paper, paper);
            self.scratch = Row::new(cols, blank);
            self.under = Row::new(cols, blank);
            self.below_address = Row::new(cols, blank);
            self.wanted = RowSet::new(usize::from(rows));
            self.wanted.mark_all();
        } else {
            self.wanted.clear();
        }
        // Any cell may have another colour now; only those that do are drawn.
        if std::mem::take(&mut self.recolored) {
            self.wanted.mark_all();
        }

        match term.damage() {
            TermDamage::Full => self.wanted.mark_all(),
            TermDamage::Partial(lines) => {
                for line in lines {
                    self.wanted.mark(line.line);
                }
            }
        }
        term.reset_damage();

        let offset = i32::try_from(term.grid().display_offset()).unwrap_or(i32::MAX);
        // The terminal does not report the selection as damage: the rows it was
        // on and the rows it is on are looked at when it changes.
        let selected = term
            .selection
            .as_ref()
            .and_then(|selection| selection.to_range(term))
            .map(|range| Selected { range, offset });
        if selected != self.selected {
            for selection in [self.selected, selected].into_iter().flatten() {
                for row in selection.rows(rows) {
                    self.wanted.mark(row);
                }
            }
            self.selected = selected;
        }

        if self.matches.needle.is_some() || !self.matches.marks.is_empty() {
            self.matches.update(term, offset, rows, &mut self.wanted);
        }
        // Nor the link, which is handled the same way.
        let underlined = self.link.map(|(start, end)| Selected {
            range: SelectionRange::new(start, end, false),
            offset,
        });
        if underlined != self.underlined {
            for link in [self.underlined, underlined].into_iter().flatten() {
                for row in link.rows(rows) {
                    self.wanted.mark(row);
                }
            }
            self.underlined = underlined;
        }

        let grid = term.grid();
        let colors = term.colors();
        let table = &*self.table;
        let ink = rgb(Color::Named(NamedColor::Foreground), colors, table);
        for row in 0..rows {
            if !self.wanted.contains(usize::from(row)) {
                continue;
            }
            let line = &grid[Line(i32::from(row) - offset)];
            self.scratch.clear(Cell::blank(paper, paper));
            for col in 0..cols {
                convert(
                    &line[Column(usize::from(col))],
                    (colors, table),
                    paper,
                    col,
                    &mut self.scratch,
                );
            }
            // Under the selection, which is shown over everything.
            self.matches.highlight(row, &mut self.scratch);
            if let Some(selected) = &selected {
                selected.highlight(row, &mut self.scratch, self.selection_colors, (paper, ink));
            }
            if let Some(link) = &underlined {
                link.underline(row, &mut self.scratch);
            }
            if self.covered == Some(row) {
                std::mem::swap(&mut self.under, &mut self.scratch);
            } else if self.addressed == Some(row) {
                std::mem::swap(&mut self.below_address, &mut self.scratch);
            } else if let Some(target) = self.frame.row_mut(row)
                && *target != self.scratch
            {
                std::mem::swap(target, &mut self.scratch);
                self.frame.damage.mark(usize::from(row));
            }
        }

        let mut point = grid.cursor.point;
        if point.column.0 > 0 && grid[point].flags.contains(Flags::WIDE_CHAR_SPACER) {
            point.column -= 1;
        }
        let row = point.line.0.saturating_add(offset);
        let shape = term.cursor_style().shape;
        self.cursor = Cursor {
            col: u16::try_from(point.column.0).unwrap_or(u16::MAX),
            row: u16::try_from(row).unwrap_or(0),
            shape: match shape {
                Shape::Underline => CursorShape::Underline,
                Shape::Beam => CursorShape::Beam,
                Shape::HollowBlock => CursorShape::HollowBlock,
                Shape::Block | Shape::Hidden => CursorShape::Block,
            },
            visible: term.mode().contains(TermMode::SHOW_CURSOR)
                && shape != Shape::Hidden
                && (0..i32::from(rows)).contains(&row),
            color: rgb(Color::Named(NamedColor::Cursor), colors, table),
        };
        self.cover();
        self.place_cursor();
    }

    /// The text on screen, one string per row without trailing spaces.
    pub fn lines(&self) -> Vec<String> {
        (0..self.frame.rows())
            .filter_map(|row| self.frame.row(row))
            .map(|row| {
                let mut line = String::new();
                for (col, cell) in (0u16..).zip(row.cells()) {
                    if cell.flags.contains(CellFlags::WIDE_SPACER) {
                        continue;
                    }
                    line.push(cell.ch);
                    line.extend(row.zero_width(col).iter().map(|&(_, ch)| ch));
                }
                line.truncate(line.trim_end_matches(' ').len());
                line
            })
            .collect()
    }

    /// Whether the text on screen, the rows joined without their trailing
    /// spaces, ends with `suffix`, ignoring the case of ASCII letters. For the
    /// latency probe; it allocates nothing.
    pub fn text_ends_with(&self, suffix: &str) -> bool {
        let shown = (0..self.frame.rows())
            .rev()
            .filter_map(|row| self.frame.row(row))
            .flat_map(|row| {
                let cells = row.cells();
                let end = cells
                    .iter()
                    .rposition(|cell| cell.ch != ' ')
                    .map_or(0, |last| last + 1);
                cells[..end]
                    .iter()
                    .rev()
                    .filter(|cell| !cell.flags.contains(CellFlags::WIDE_SPACER))
            });
        let mut shown = shown.map(|cell| cell.ch);
        suffix.chars().rev().all(|expected| {
            shown
                .next()
                .is_some_and(|ch| ch.eq_ignore_ascii_case(&expected))
        })
    }

    fn place_cursor(&mut self) {
        let mut cursor = self.cursor;
        if !self.focused {
            cursor.shape = CursorShape::HollowBlock;
        }
        cursor.visible &=
            !self.ended && self.covered != Some(cursor.row) && self.addressed != Some(cursor.row);
        // A hidden cursor that moves is no change: it would cost a frame.
        self.frame.cursor = if cursor.visible {
            cursor
        } else {
            Cursor {
                visible: false,
                ..Cursor::default()
            }
        };
    }

    /// Takes the overlay and the address off the rows they are on.
    fn uncover(&mut self) {
        let rows = [
            (self.addressed.take(), &mut self.below_address),
            (self.covered.take(), &mut self.under),
        ];
        for (row, below) in rows {
            if let Some(row) = row
                && let Some(target) = self.frame.row_mut(row)
            {
                std::mem::swap(target, below);
                self.frame.damage.mark(usize::from(row));
            }
        }
    }

    /// Puts the overlay and the address, where there is one that is not yet
    /// shown, on their rows.
    fn cover(&mut self) {
        let rows = self.frame.rows().min(self.visible_rows.max(1));
        let Some(last) = rows.checked_sub(1) else {
            return;
        };
        if let (None, Some(text)) = (self.covered, &self.overlay)
            && let Some(target) = self.frame.row_mut(last)
        {
            self.under.clone_from(target);
            let background = if self.question {
                QUESTION_BG
            } else {
                OVERLAY_BG
            };
            target.clear(Cell::blank(OVERLAY_FG, background));
            write_message(target, text);
            self.covered = Some(last);
            self.frame.damage.mark(usize::from(last));
        }
        let (None, Some((text, keep_off))) = (self.addressed, &self.address) else {
            return;
        };
        let free = |row: &u16| {
            *row < rows
                && *row != *keep_off
                && self.covered != Some(*row)
                && !self.bar.as_ref().is_some_and(|bar| bar.contains(row))
        };
        let places = [last, 0, last.saturating_sub(1), 1];
        let Some(row) = places.into_iter().find(free) else {
            return;
        };
        // Shortened here, for the width of this moment: the pane may be
        // narrower than the grid until the grid follows.
        let columns = self.frame.cols().min(self.visible_cols.max(1));
        let Some(target) = self.frame.row_mut(row) else {
            return;
        };
        self.below_address.clone_from(target);
        target.clear(Cell::blank(OVERLAY_FG, QUESTION_BG));
        write_message(target, &shorten_address(text, columns.into()));
        self.addressed = Some(row);
        self.frame.damage.mark(usize::from(row));
    }
}

/// The cells that `ch` takes in a message.
fn cells_of(ch: char) -> usize {
    ch.width().unwrap_or(0).min(2)
}

/// The cells of `text` in a message: those of its characters one by one, which
/// can be more than the width of the string as a whole.
fn cells_in(text: &str) -> usize {
    text.chars().map(cells_of).sum()
}

/// The longest end of `text` that takes `columns` cells at most.
fn tail(text: &str, columns: usize) -> &str {
    let mut cells = 0;
    let fits = |&(_, ch): &(usize, char)| {
        cells += cells_of(ch);
        cells <= columns
    };
    let start = text.char_indices().rev().take_while(fits).last();
    &text[start.map_or(text.len(), |(at, _)| at)..]
}

/// `address` as it is shown in `columns` cells. A user before the host is not
/// written out, as it can be made to read like the host. Of an address that is
/// too long the middle is left out, and of a host that is too long by itself
/// the start: its end says whose it is.
fn shorten_address(address: &str, columns: usize) -> String {
    let (scheme, after) = address.split_at(address.find("://").map_or(0, |at| at + 3));
    // A browser takes a backslash there for a slash.
    let end = after.find(['/', '\\', '?', '#']).unwrap_or(after.len());
    let (authority, path) = after.split_at(end);
    let (user, host) = authority
        .rsplit_once('@')
        .map_or(("", authority), |(_, host)| ("…@", host));
    let head = format!("{scheme}{user}{host}");
    let used = cells_in(&head);
    if used + cells_in(path) <= columns {
        head + path
    } else if used < columns {
        format!("{head}…{}", tail(path, columns - used - 1))
    } else {
        let more = if path.is_empty() { "" } else { "…" };
        let room = columns.saturating_sub(1 + cells_in(more));
        format!("…{}{more}", tail(host, room))
    }
}

/// Writes `text` into a blank row, a wide character into two cells; a cut
/// message ends in an ellipsis.
fn write_message(row: &mut Row, text: &str) {
    let columns = row.cells().len();
    let mut col = 0;
    let mut base = None;
    for ch in text.chars().filter(|ch| !ch.is_control()) {
        let width = cells_of(ch);
        if width == 0 {
            if let Some(base) = base {
                row.push_zero_width(base, ch);
            }
            continue;
        }
        if col + width > columns {
            let cells = row.cells_mut();
            // Half of a wide character must not stay.
            if columns >= 2 && cells[columns - 1].flags.contains(CellFlags::WIDE_SPACER) {
                cells[columns - 2].ch = ' ';
                cells[columns - 2].flags = CellFlags::default();
            }
            if let Some(last) = cells.last_mut() {
                last.ch = '…';
                last.flags = CellFlags::default();
            }
            return;
        }
        let cells = row.cells_mut();
        cells[col].ch = ch;
        if width == 2 {
            cells[col].flags = CellFlags::WIDE;
            cells[col + 1].flags = CellFlags::WIDE_SPACER;
        }
        base = u16::try_from(col).ok();
        col += width;
    }
}

/// Writes `text` on a line of its own below the output of a pane whose program
/// is gone, so that it scrolls like output and hides nothing: below the last
/// line with something on it, and not above the cursor. Only for a terminal
/// that nothing else writes to any more.
pub fn write_notice<T: EventListener>(term: &mut Term<T>, text: &str) {
    let mut parser: Processor = Processor::new();
    // Whatever the program left switched on must not garble the line: origin
    // mode and scroll region (keeping the cursor), line drawing, attributes and
    // insert mode. Line wrapping is switched on.
    parser.advance(
        term,
        b"\x1b7\x1b[?6l\x1b[r\x1b8\x0f\x1b(B\x1b[0m\x1b[4l\x1b[?7h",
    );
    // A program may end with the cursor anywhere above its output.
    let grid = term.grid();
    let height = i32::try_from(grid.screen_lines()).unwrap_or(i32::MAX);
    let used = (0..height).rev().find(|&line| {
        let line = &grid[Line(line)];
        (0..grid.columns()).any(|col| !line[Column(col)].is_empty())
    });
    let cursor = grid.cursor.point.line.0;
    let target = used.map_or(cursor, |used| cursor.max(used.saturating_add(1)));
    let row = target.min(height.saturating_sub(1)).saturating_add(1);
    parser.advance(term, format!("\x1b[{row};1H").as_bytes());
    if target >= height {
        parser.advance(term, b"\r\n");
    }
    // The text holds reasons with paths in them: nothing of it may be read as
    // an escape sequence.
    let clean: String = text.chars().filter(|ch| !ch.is_control()).collect();
    parser.advance(term, clean.as_bytes());
}

#[cfg(test)]
mod tests {
    use t3k_core::PaneSize;
    use t3k_core::alacritty_terminal::event::VoidListener;
    use t3k_core::alacritty_terminal::grid::Scroll;
    use t3k_core::alacritty_terminal::index::Side;
    use t3k_core::alacritty_terminal::selection::{Selection, SelectionType};
    use t3k_core::alacritty_terminal::term::Config;

    use super::*;

    struct Terminal {
        term: Term<VoidListener>,
        parser: Processor,
        screen: Screen,
    }

    impl Terminal {
        fn new(cols: u16, rows: u16) -> Self {
            let size = PaneSize::new(cols, rows);
            let mut screen = Screen::new();
            screen.set_focused(true);
            Self {
                term: Term::new(Config::default(), &size, VoidListener),
                parser: Processor::new(),
                screen,
            }
        }

        /// Feeds output, copies it and returns the rows marked for drawing.
        fn feed(&mut self, bytes: &str) -> Vec<usize> {
            self.screen.frame_mut().damage.clear();
            self.parser.advance(&mut self.term, bytes.as_bytes());
            self.screen.sync(&mut self.term);
            self.damaged()
        }

        fn damaged(&self) -> Vec<usize> {
            let frame = self.screen.frame();
            (0..usize::from(frame.rows()))
                .filter(|&row| frame.damage.contains(row))
                .collect()
        }

        fn ends_with(&self, suffix: &str) -> bool {
            self.screen.text_ends_with(suffix)
        }

        fn cell(&self, row: u16, col: usize) -> Cell {
            self.screen.frame().row(row).expect("a row").cells()[col]
        }
    }

    #[test]
    fn text_wide_characters_and_marks_are_copied() {
        let mut terminal = Terminal::new(10, 3);
        terminal.feed("zażółć e\u{301}\r\n中x\ty");
        assert_eq!(
            terminal.screen.lines(),
            ["zażółć e\u{301}", "中x     y", ""]
        );
        assert!(terminal.cell(1, 0).flags.contains(CellFlags::WIDE));
        assert!(terminal.cell(1, 1).flags.contains(CellFlags::WIDE_SPACER));
        assert_eq!(terminal.cell(1, 2).ch, 'x');
        // The tab is kept by the terminal but drawn as a space.
        assert_eq!(terminal.cell(1, 3).ch, ' ');
        let row = terminal.screen.frame().row(0).expect("a row");
        assert_eq!(row.zero_width(7), [(7, '\u{301}')]);
    }

    #[test]
    fn colours_are_resolved_through_the_palette() {
        let mut terminal = Terminal::new(10, 2);
        terminal.feed("a\x1b[31;44mb\x1b[38;5;196;48;5;232mc\x1b[38;2;1;2;3;48;2;4;5;6md\x1b[0me");
        let colours = |terminal: &Terminal, col| {
            let cell = terminal.cell(0, col);
            (cell.fg, cell.bg)
        };
        assert_eq!(colours(&terminal, 0), (0xCCCCCC, 0x0C0C0C));
        assert_eq!(colours(&terminal, 1), (0xC50F1F, 0x0037DA));
        assert_eq!(colours(&terminal, 2), (0xFF0000, 0x080808));
        assert_eq!(colours(&terminal, 3), (0x010203, 0x040506));
        assert_eq!(colours(&terminal, 4), (0xCCCCCC, 0x0C0C0C));

        // Colours the program changes: palette entry, foreground, background
        // and cursor.
        terminal.feed("\x1b]4;1;#102030\x07\x1b]10;#405060\x07\x1b]11;#708090\x07");
        assert_eq!(colours(&terminal, 0), (0x405060, 0x708090));
        assert_eq!(colours(&terminal, 1).0, 0x102030);
        assert_eq!(terminal.screen.frame().background, 0x708090);
        terminal.feed("\x1b]12;#a0b0c0\x07");
        assert_eq!(terminal.screen.frame().cursor.color, 0xA0B0C0);
        terminal.feed("\x1b]111\x07\x1b]104\x07");
        assert_eq!(terminal.screen.frame().background, 0x0C0C0C);
        assert_eq!(colours(&terminal, 1).0, 0xC50F1F);
    }

    /// A light palette, with each of these colours changed.
    fn light() -> Palette {
        let mut palette = Palette::BUILT_IN;
        for (name, color) in [
            ("foreground", 0x58_6E_75),
            ("background", 0xFD_F6_E3),
            ("red", 0xDC_32_2F),
        ] {
            assert!(palette.set(name, unpacked(color)));
        }
        palette
    }

    fn unpacked(color: Rgb) -> ansi::Rgb {
        let [_, r, g, b] = color.to_be_bytes();
        ansi::Rgb { r, g, b }
    }

    fn colours(terminal: &Terminal, row: u16, col: usize) -> (Rgb, Rgb) {
        let cell = terminal.cell(row, col);
        (cell.fg, cell.bg)
    }

    #[test]
    fn the_palette_of_the_settings_colours_what_no_program_has() {
        let mut terminal = Terminal::new(8, 2);
        terminal.feed("a\x1b[31mb\x1b[38;5;196mc\x1b[38;2;1;2;3md\x1b[0m");
        assert_eq!(colours(&terminal, 0, 0), (0xCCCCCC, 0x0C0C0C));

        assert!(terminal.screen.set_palette(&light()));
        assert_eq!(terminal.screen.palette(), &light());
        // Every row with a changed cell, and the margins with the background.
        assert_eq!(terminal.feed(""), [0, 1]);
        assert_eq!(terminal.screen.frame().background, 0xFDF6E3);
        assert_eq!(colours(&terminal, 0, 0), (0x586E75, 0xFDF6E3));
        assert_eq!(colours(&terminal, 0, 1), (0xDC322F, 0xFDF6E3));
        // The cube and true colour are what they were.
        assert_eq!(colours(&terminal, 0, 2), (0xFF0000, 0xFDF6E3));
        assert_eq!(colours(&terminal, 0, 3), (0x010203, 0xFDF6E3));
        // A cursor without a colour of its own has that of the text.
        assert_eq!(terminal.screen.frame().cursor.color, 0x586E75);

        // The same again draws nothing.
        assert!(!terminal.screen.set_palette(&light()));
        assert!(terminal.feed("").is_empty());

        // Another colour with the same background: only the rows that have it.
        let mut other = light();
        assert!(other.set("red", unpacked(0x800000)));
        assert!(other.set("cursor", unpacked(0x112233)));
        assert!(terminal.screen.set_palette(&other));
        assert_eq!(terminal.feed(""), [0]);
        assert_eq!(colours(&terminal, 0, 1).0, 0x800000);
        assert_eq!(terminal.screen.frame().cursor.color, 0x112233);

        // What a program sets stays over the settings, old and new.
        terminal.feed("\x1b]4;1;#102030\x07\x1b]11;#708090\x07");
        assert!(terminal.screen.set_palette(&light()));
        terminal.feed("");
        assert_eq!(colours(&terminal, 0, 1), (0x102030, 0x708090));
        terminal.feed("\x1b]104\x07\x1b]111\x07");
        assert_eq!(colours(&terminal, 0, 1), (0xDC322F, 0xFDF6E3));

        assert!(terminal.screen.set_palette(&Palette::BUILT_IN));
        terminal.feed("");
        assert_eq!(colours(&terminal, 0, 0), (0xCCCCCC, 0x0C0C0C));
        assert_eq!(terminal.screen.frame().background, 0x0C0C0C);
    }

    #[test]
    fn a_screen_without_a_copy_has_the_background_of_the_palette() {
        let mut screen = Screen::new();
        assert!(screen.set_palette(&light()));
        assert_eq!(screen.frame().background, 0xFDF6E3);
    }

    #[test]
    fn selected_cells_take_the_colours_of_the_selection_where_there_are_any() {
        let mut terminal = Terminal::new(8, 1);
        terminal.feed("a\x1b[31;7mb\x1b[0;2mc");
        let mut palette = light();
        assert!(palette.set("selection_foreground", unpacked(0x010101)));
        assert!(palette.set("selection_background", unpacked(0xEEE8D5)));
        terminal.screen.set_palette(&palette);
        select(&mut terminal, SelectionType::Simple, (0, 0), (0, 2));
        terminal.feed("");
        for col in 0..3 {
            assert_eq!(colours(&terminal, 0, col), (0x010101, 0xEEE8D5), "{col}");
            assert_eq!(terminal.cell(0, col).flags, CellFlags::default(), "{col}");
        }
        assert_eq!(colours(&terminal, 0, 3), (0x586E75, 0xFDF6E3));
        terminal.term.selection = None;
        terminal.feed("");
        assert_eq!(colours(&terminal, 0, 0), (0x586E75, 0xFDF6E3));
        assert!(terminal.cell(0, 1).flags.contains(CellFlags::INVERSE));
    }

    #[test]
    fn the_selection_colour_that_is_missing_reads_on_the_other() {
        assert_eq!(selection_colors(&Palette::BUILT_IN), None);
        let with = |name, color| {
            let mut palette = Palette::BUILT_IN;
            assert!(palette.set(name, unpacked(color)));
            selection_colors(&palette).expect("chosen")
        };
        assert_eq!(with("selection_background", 0xEEE8D5), (0, 0xEEE8D5));
        assert_eq!(with("selection_background", 0x073642), (0xFFFFFF, 0x073642));

        // Text alone: what is behind it is apart from the text and from the
        // pane, dark or light.
        for (paper, text) in [
            (0x0C0C0C, 0xFFFFFF),
            (0x0C0C0C, 0x000000),
            (0xFFFFFF, 0x000000),
            (0xFDF6E3, 0xFDF6E3),
        ] {
            let mut palette = Palette::BUILT_IN;
            assert!(palette.set("background", unpacked(paper)));
            assert!(palette.set("selection_foreground", unpacked(text)));
            let (chosen, behind) = selection_colors(&palette).expect("chosen");
            assert_eq!(chosen, text);
            assert_eq!(behind, grey_apart_from(text, paper));
            assert!(behind != text && behind != paper, "#{behind:06X}");
        }
        // Black text on a dark pane has white behind it, the reported cases a
        // grey between their ends.
        for (text, paper) in [(0xFFFFFF, 0x0C0C0C), (0x000000, 0xFFFFFF)] {
            let grey = grey_apart_from(text, paper);
            assert!((0x404040..0xC0C0C0).contains(&grey), "#{grey:06X}");
        }
    }

    /// The bars, messages and links over a pane have colours of their own.
    #[test]
    fn what_lies_over_a_pane_keeps_its_colours_under_any_palette() {
        let mut terminal = Terminal::new(12, 3);
        terminal.screen.set_palette(&light());
        terminal.feed("cd ab cd");
        let (needle, current) = current_of(&terminal, "cd", 0);
        terminal.screen.set_search(Some((&needle, Some(current))));
        terminal.screen.set_overlay(Some("failed"));
        terminal.screen.set_address(Some(("to x", 0)));
        terminal.feed("");
        assert_eq!(colours(&terminal, 0, 0), (MATCH_FG, MATCH_BG));
        assert_eq!(colours(&terminal, 0, 6), (CURRENT_FG, CURRENT_BG));
        assert_eq!(colours(&terminal, 2, 0), (OVERLAY_FG, OVERLAY_BG));
        assert_eq!(colours(&terminal, 1, 0), (OVERLAY_FG, QUESTION_BG));
    }

    const TINT: Rgb = 0xD1_34_38;

    /// The default background with that tint.
    const TINTED: Rgb = 0x24_11_11;

    fn backgrounds(terminal: &Terminal, row: u16) -> Vec<Rgb> {
        let cells = terminal.screen.frame().row(row).expect("a row").cells();
        cells.iter().map(|cell| cell.bg).collect()
    }

    #[test]
    fn a_tint_colours_the_default_background_only() {
        let mut terminal = Terminal::new(6, 2);
        // Default, black as a colour of its own, a true colour equal to the
        // default, reversed, and default again after a reset.
        terminal.feed("a\x1b[40mb\x1b[48;2;12;12;12mc\x1b[0;7md\x1b[0;44me\x1b[49mf");
        let plain = backgrounds(&terminal, 0);
        assert_eq!(
            plain,
            [0x0C0C0C, 0x0C0C0C, 0x0C0C0C, 0x0C0C0C, 0x0037DA, 0x0C0C0C]
        );

        terminal.screen.frame_mut().key = 9;
        terminal.screen.set_tint(Some(TINT));
        // A new tint copies the whole pane.
        assert_eq!(terminal.feed(""), [0, 1]);
        assert!(terminal.screen.frame().damage.is_all());
        // The frame was replaced, and is still this pane's.
        assert_eq!(terminal.screen.frame().key, 9);
        assert_eq!(tinted_paper(0x0C0C0C, TINT), TINTED);
        // The margins are painted with the background of the frame.
        assert_eq!(terminal.screen.frame().background, TINTED);
        assert_eq!(
            backgrounds(&terminal, 0),
            [TINTED, 0x0C0C0C, 0x0C0C0C, TINTED, 0x0037DA, TINTED]
        );
        assert_eq!(backgrounds(&terminal, 1), [TINTED; 6]);
        assert_eq!(terminal.screen.lines()[0], "abcdef");
        assert_eq!(terminal.cell(0, 0).fg, 0xCCCCCC);
        // The same tint again is no change.
        terminal.screen.set_tint(Some(TINT));
        assert!(terminal.feed("").is_empty());

        terminal.screen.set_tint(None);
        assert_eq!(terminal.feed("").len(), 2);
        assert_eq!(backgrounds(&terminal, 0), plain);
        assert_eq!(terminal.screen.frame().background, 0x0C0C0C);
    }

    #[test]
    fn a_background_the_program_set_takes_no_tint() {
        let mut terminal = Terminal::new(4, 1);
        terminal.screen.set_tint(Some(TINT));
        terminal.feed("a");
        assert_eq!(terminal.screen.frame().background, TINTED);
        terminal.feed("\x1b]11;#708090\x07");
        assert_eq!(terminal.screen.frame().background, 0x708090);
        assert_eq!(backgrounds(&terminal, 0), [0x708090; 4]);
        // Also when it is the colour that was there before.
        terminal.feed("\x1b]11;#0c0c0c\x07");
        assert_eq!(backgrounds(&terminal, 0), [0x0C0C0C; 4]);
        // Given back, the tint returns.
        terminal.feed("\x1b]111\x07");
        assert_eq!(terminal.screen.frame().background, TINTED);
        assert_eq!(backgrounds(&terminal, 0), [TINTED; 4]);
    }

    #[test]
    fn selection_and_overlay_work_on_a_tinted_pane() {
        let mut terminal = Terminal::new(8, 2);
        terminal.screen.set_tint(Some(TINT));
        terminal.feed("ab\x1b[30;40mc");
        select(&mut terminal, SelectionType::Simple, (0, 0), (0, 0));
        terminal.feed("");
        let cell = terminal.cell(0, 0);
        assert_eq!((cell.fg, cell.bg), (TINTED, 0xCCCCCC));
        terminal.term.selection = None;
        terminal.screen.set_overlay(Some("no"));
        terminal.screen.set_tint(None);
        terminal.feed("");
        assert_eq!(terminal.screen.lines(), ["abc", "no"]);
        terminal.screen.set_overlay(None);
        terminal.screen.set_tint(Some(TINT));
        terminal.feed("");
        assert_eq!(terminal.screen.lines(), ["abc", ""]);
        assert_eq!(backgrounds(&terminal, 1), [TINTED; 8]);
    }

    #[test]
    fn attributes_are_copied() {
        let mut terminal = Terminal::new(12, 1);
        terminal.feed(
            "\x1b[1ma\x1b[0;2mb\x1b[0;3mc\x1b[0;4md\x1b[0;4:3me\x1b[0;7mf\x1b[0;9mg\
             \x1b[0;4;8mh\x1b[0;1;3mi",
        );
        for (col, flags) in [
            CellFlags::BOLD,
            CellFlags::DIM,
            CellFlags::ITALIC,
            CellFlags::UNDERLINE,
            CellFlags::UNDERLINE,
            CellFlags::INVERSE,
            CellFlags::STRIKEOUT,
            CellFlags::UNDERLINE,
            CellFlags::BOLD | CellFlags::ITALIC,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(terminal.cell(0, col).flags, flags, "column {col}");
        }
        // Hidden text is not there to be seen.
        assert_eq!(terminal.cell(0, 7).ch, ' ');
    }

    #[test]
    fn only_rows_that_differ_are_marked() {
        let mut terminal = Terminal::new(10, 6);
        assert_eq!(terminal.feed("one\r\ntwo\r\nthree").len(), 6);
        // Nothing new, although the terminal always reports the cursor row.
        assert!(terminal.feed("").is_empty());
        assert_eq!(terminal.feed("\x1b[1;1Hx"), [0]);
        // The same text written again changes nothing.
        assert!(terminal.feed("\x1b[2;1Htwo").is_empty());
        assert_eq!(terminal.feed("\x1b[4;1Hfour\x1b[6;1Hsix"), [3, 5]);
        // Scrolling: every row whose text moved.
        assert_eq!(terminal.feed("\n"), [0, 1, 2, 3, 4, 5]);
        assert_eq!(
            terminal.screen.lines(),
            ["two", "three", "four", "", "six", ""]
        );
    }

    fn select(terminal: &mut Terminal, ty: SelectionType, from: (i32, usize), to: (i32, usize)) {
        let point = |(line, col): (i32, usize)| Point::new(Line(line), Column(col));
        let mut selection = Selection::new(ty, point(from), Side::Left);
        selection.update(point(to), Side::Right);
        terminal.term.selection = Some(selection);
    }

    fn underlined(terminal: &Terminal, row: u16) -> Vec<usize> {
        let cells = terminal.screen.frame().row(row).expect("a row").cells();
        (0..cells.len())
            .filter(|&col| cells[col].flags.contains(CellFlags::UNDERLINE))
            .collect()
    }

    #[test]
    fn a_link_underlines_its_cells_and_marks_only_their_rows() {
        let mut terminal = Terminal::new(6, 4);
        terminal.feed("abc\r\ndefghijk\r\nlmn");
        let span = |from: (i32, usize), to: (i32, usize)| {
            let point = |(line, col): (i32, usize)| Point::new(Line(line), Column(col));
            Some((point(from), point(to)))
        };
        assert!(terminal.screen.set_link(span((1, 4), (2, 1))));
        assert_eq!(terminal.feed(""), [1, 2]);
        assert_eq!(underlined(&terminal, 0), [] as [usize; 0]);
        assert_eq!(underlined(&terminal, 1), [4, 5]);
        assert_eq!(underlined(&terminal, 2), [0, 1]);
        // The same one again is no change.
        assert!(!terminal.screen.set_link(span((1, 4), (2, 1))));
        assert!(terminal.feed("").is_empty());
        // It stays with its text while the view scrolls.
        terminal.feed("\r\n\r\nx");
        assert!(terminal.screen.set_link(span((-1, 4), (0, 1))));
        terminal.feed("");
        assert_eq!(underlined(&terminal, 0), [0, 1]);
        terminal.term.scroll_display(Scroll::Delta(1));
        terminal.feed("");
        assert_eq!(underlined(&terminal, 0), [4, 5]);
        assert_eq!(underlined(&terminal, 1), [0, 1]);
        assert!(terminal.screen.set_link(None));
        assert_eq!(terminal.feed(""), [0, 1]);
        for row in 0..4 {
            assert_eq!(underlined(&terminal, row), [] as [usize; 0]);
        }
        // What the program underlined itself stays so.
        terminal.feed("\x1b[H\x1b[4mab\x1b[0m");
        terminal.screen.set_link(span((-1, 0), (-1, 0)));
        terminal.feed("");
        terminal.screen.set_link(None);
        terminal.feed("");
        assert_eq!(underlined(&terminal, 1), [0, 1]);
    }

    #[test]
    fn a_long_address_keeps_its_host() {
        let long = "https://example.com/a/very/long/path/to/the-end";
        assert_eq!(shorten_address(long, 80), long);
        assert_eq!(shorten_address(long, 30), "https://example.com…to/the-end");
        assert_eq!(shorten_address(long, 20), "https://example.com…");
        // Nothing before the host passes for it.
        assert_eq!(
            shorten_address("https://bank.example@evil.example/x", 80),
            "https://…@evil.example/x"
        );
        assert_eq!(
            shorten_address(r"https://evil.example\@bank.example", 80),
            r"https://evil.example\@bank.example"
        );
        // The end of a host says whose it is.
        let host = "https://bank.example.aaaaaaaaaaaaaaaaaaaa.evil.example/path";
        assert_eq!(shorten_address(host, 20), "…aaaaa.evil.example…");
        // Wide characters count twice.
        let wide = "https://中中中中.example";
        assert_eq!(shorten_address(wide, 12), "…中.example");
        // Regression: the string of each of these is narrower than its
        // characters one by one, so the row cut off the real end of the host.
        let pairs = ["\u{644}\u{627}", "\u{1f44d}\u{1f3fd}", "\u{a4f8}\u{a4fc}"];
        let narrow =
            pairs.map(|pair| format!("https://bank.example.{}.evil.example/", pair.repeat(40)));
        for address in &narrow {
            let shown = shorten_address(address, 80);
            assert!(shown.ends_with(".evil.example…"), "{shown}");
            assert!(cells_in(&shown) <= 80, "{shown}");
        }
        let others = [
            long,
            host,
            wide,
            "https://中中中中.example/中中中中中中中中",
        ];
        for columns in 3..130 {
            for address in others.into_iter().chain(narrow.iter().map(String::as_str)) {
                let shown = shorten_address(address, columns);
                assert!(cells_in(&shown) <= columns, "{columns}: {shown}");
            }
        }
    }

    /// Regression: the row kept the text made for the width before.
    #[test]
    fn a_narrower_pane_shortens_the_address_anew() {
        let address = "https://example.com/a/very/long/path/to/the-end";
        let mut terminal = Terminal::new(60, 3);
        let area = |width| PixelRect {
            x: 0,
            y: 0,
            width,
            height: 60,
        };
        terminal.screen.set_area(area(600), 10, 20);
        terminal.feed("a");
        terminal.screen.set_address(Some((address, 0)));
        assert_eq!(terminal.screen.lines()[2], address);
        // The pane is narrower before the grid is.
        terminal.screen.set_area(area(300), 10, 20);
        assert_eq!(terminal.screen.lines()[2], "https://example.com…to/the-end");
        terminal.term.resize(PaneSize::new(20, 3));
        terminal.feed("");
        assert_eq!(terminal.screen.lines()[2], "https://example.com…");
    }

    #[test]
    fn the_address_of_a_hyperlink_keeps_off_the_pointer_and_the_overlay() {
        let mut terminal = Terminal::new(8, 4);
        terminal.feed("aaa\r\nbbb\r\nccc\r\nddd");
        let lines = |terminal: &Terminal| terminal.screen.lines();
        assert!(terminal.screen.set_address(Some(("to x", 1))));
        assert_eq!(lines(&terminal), ["aaa", "bbb", "ccc", "to x"]);
        assert_eq!(terminal.cell(3, 0).bg, QUESTION_BG);
        // The same again is no change.
        assert!(!terminal.screen.set_address(Some(("to x", 1))));
        // The pointer is on the bottom row.
        assert!(terminal.screen.set_address(Some(("to x", 3))));
        assert_eq!(lines(&terminal), ["to x", "bbb", "ccc", "ddd"]);
        // Output below it is kept for when it goes.
        terminal.feed("\x1b[HAAA");
        assert_eq!(lines(&terminal)[0], "to x");
        terminal.screen.set_address(Some(("to x", 1)));
        assert_eq!(lines(&terminal), ["AAA", "bbb", "ccc", "to x"]);
        // A message takes the bottom row, and the address stays off it.
        terminal.screen.set_overlay(Some("no"));
        assert_eq!(lines(&terminal), ["to x", "bbb", "ccc", "no"]);
        assert!(terminal.screen.is_covered(3) && !terminal.screen.is_covered(0));
        // With the pointer on the top row it goes above the message.
        terminal.screen.set_address(Some(("to x", 0)));
        assert_eq!(lines(&terminal), ["AAA", "bbb", "to x", "no"]);
        assert!(terminal.screen.set_address(None));
        terminal.screen.set_overlay(None);
        assert_eq!(lines(&terminal), ["AAA", "bbb", "ccc", "ddd"]);
    }

    fn inverted(terminal: &Terminal, row: u16) -> Vec<usize> {
        let cells = terminal.screen.frame().row(row).expect("a row").cells();
        (0..cells.len())
            .filter(|&col| cells[col].bg != default_background())
            .collect()
    }

    #[test]
    fn a_selection_changes_colours_and_marks_only_its_rows() {
        let mut terminal = Terminal::new(10, 4);
        terminal.feed("abc\r\ndef\r\nghi\r\njkl");
        select(&mut terminal, SelectionType::Simple, (1, 1), (2, 0));
        assert_eq!(terminal.feed(""), [1, 2]);
        assert_eq!(inverted(&terminal, 0), [] as [usize; 0]);
        assert_eq!(inverted(&terminal, 1), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(inverted(&terminal, 2), [0]);
        assert_eq!(
            (terminal.cell(1, 1).fg, terminal.cell(1, 1).bg),
            (0x0C0C0C, 0xCCCCCC)
        );
        // The same selection again changes nothing.
        assert!(terminal.feed("").is_empty());
        // A block, on other rows: the old ones are given back.
        select(&mut terminal, SelectionType::Block, (2, 1), (3, 1));
        assert_eq!(terminal.feed(""), [1, 2, 3]);
        assert_eq!(inverted(&terminal, 1), [] as [usize; 0]);
        assert_eq!(inverted(&terminal, 2), [1]);
        assert_eq!(inverted(&terminal, 3), [1]);
        terminal.term.selection = None;
        assert_eq!(terminal.feed(""), [2, 3]);
        assert_eq!(inverted(&terminal, 2), [] as [usize; 0]);
    }

    #[test]
    fn selected_wide_and_reversed_cells() {
        let mut terminal = Terminal::new(10, 2);
        // A wide character, then reversed text and text in its own background.
        terminal.feed("中\x1b[7mr\x1b[0;30;40mh\x1b[0;2md");
        // Only the second column of the wide character.
        select(&mut terminal, SelectionType::Block, (0, 1), (0, 1));
        terminal.feed("");
        assert_eq!(inverted(&terminal, 0), [0, 1]);
        select(&mut terminal, SelectionType::Simple, (0, 2), (0, 4));
        terminal.feed("");
        // Reversed text shows as normal text while selected.
        let cell = terminal.cell(0, 2);
        assert_eq!((cell.fg, cell.bg), (0xCCCCCC, 0x0C0C0C));
        assert!(!cell.flags.contains(CellFlags::INVERSE));
        let hidden = terminal.cell(0, 3);
        assert_ne!(hidden.fg, hidden.bg);
        assert!(!terminal.cell(0, 4).flags.contains(CellFlags::DIM));
    }

    /// The columns of a row with the background of a match, and of the current
    /// one.
    fn highlighted(terminal: &Terminal, row: u16) -> (Vec<usize>, Vec<usize>) {
        let with = |bg| {
            (0..usize::from(terminal.screen.frame().cols()))
                .filter(|&col| terminal.cell(row, col).bg == bg)
                .collect()
        };
        (with(MATCH_BG), with(CURRENT_BG))
    }

    #[test]
    fn the_matches_of_a_search_are_highlighted_and_taken_away() {
        let mut terminal = Terminal::new(10, 4);
        terminal.feed("ab cd\r\n\x1b[7mcd\x1b[0m\r\nxx\r\nyy");
        let needle = Needle::new("cd").expect("a needle");
        let grid = terminal.term.grid();
        let mut scan = search::Scan::default();
        scan.run(grid, &needle, usize::MAX);
        // The newest match first: that of the second row.
        let current = (scan.found()[1], Stamp::of(grid));

        terminal.screen.set_search(Some((&needle, Some(current))));
        assert_eq!(terminal.feed(""), [0, 1]);
        assert_eq!(highlighted(&terminal, 0), (vec![], vec![3, 4]));
        assert_eq!(highlighted(&terminal, 1), (vec![0, 1], vec![]));
        assert!(!terminal.cell(1, 0).flags.contains(CellFlags::INVERSE));
        // The same again draws nothing.
        assert!(terminal.feed("").is_empty());

        // Output moves the lines up: the highlighting goes with its text, and
        // new matches get one.
        terminal.feed("\r\ncd");
        assert_eq!(highlighted(&terminal, 0), (vec![0, 1], vec![]));
        assert_eq!(highlighted(&terminal, 3), (vec![0, 1], vec![]));
        terminal.term.scroll_display(Scroll::Delta(1));
        terminal.feed("");
        assert_eq!(highlighted(&terminal, 0), (vec![], vec![3, 4]));
        assert_eq!(terminal.screen.marks().len(), 2);

        // A selection is shown over a match, and can still be read.
        select(&mut terminal, SelectionType::Simple, (-1, 3), (-1, 4));
        terminal.feed("");
        let cell = terminal.cell(0, 3);
        assert_eq!((cell.fg, cell.bg), (CURRENT_BG, CURRENT_FG));
        terminal.term.selection = None;

        terminal.screen.set_search(None);
        assert_eq!(terminal.feed(""), [0, 1]);
        for row in 0..4 {
            assert_eq!(highlighted(&terminal, row), (vec![], vec![]));
        }
        assert!(terminal.screen.marks().is_empty());
    }

    #[test]
    fn the_address_of_a_hyperlink_keeps_off_the_rows_of_a_search_bar() {
        let mut terminal = Terminal::new(8, 6);
        terminal.feed("aaa\r\nbbb\r\nccc\r\nddd\r\neee\r\nfff");
        let lines = |terminal: &Terminal| terminal.screen.lines();
        // Without an address the bar is nothing to the screen.
        assert!(!terminal.screen.set_bar(Some(4..6)));
        assert!(terminal.screen.set_address(Some(("to x", 2))));
        assert_eq!(lines(&terminal)[0], "to x");
        assert_eq!(lines(&terminal)[5], "fff");

        // The bar goes to the top: the address moves to the bottom.
        assert!(terminal.screen.set_bar(Some(0..2)));
        assert_eq!(
            lines(&terminal),
            ["aaa", "bbb", "ccc", "ddd", "eee", "to x"]
        );
        assert!(!terminal.screen.set_bar(Some(0..2)));

        // The cursor is under the address and is still where the terminal has
        // it: the bar does not move for an address that passes.
        assert!(!terminal.screen.frame().cursor.visible);
        assert_eq!(terminal.screen.cursor_row(), Some(5));
        // A message is another thing.
        terminal.screen.set_overlay(Some("no"));
        assert_eq!(terminal.screen.cursor_row(), None);
        terminal.screen.set_overlay(None);

        // Nowhere left: no address rather than one over the bar.
        assert!(terminal.screen.set_bar(Some(0..6)));
        assert_eq!(lines(&terminal)[5], "fff");
        assert!(terminal.screen.set_bar(None));
        assert_eq!(lines(&terminal)[5], "to x");
    }

    #[test]
    fn a_link_that_is_a_match_has_the_colours_of_the_match_and_the_underline() {
        let mut terminal = Terminal::new(10, 3);
        terminal.feed("cd ab cd");
        let (needle, current) = current_of(&terminal, "cd", 0);
        terminal.screen.set_search(Some((&needle, Some(current))));
        let point = |col: usize| Point::new(Line(0), Column(col));
        terminal.screen.set_link(Some((point(0), point(7))));
        terminal.feed("");

        for (col, colours) in [(0, (MATCH_FG, MATCH_BG)), (6, (CURRENT_FG, CURRENT_BG))] {
            let cell = terminal.cell(0, col);
            assert_eq!((cell.fg, cell.bg), colours);
            assert!(cell.flags.contains(CellFlags::UNDERLINE));
        }
        assert_eq!(underlined(&terminal, 0), [0, 1, 2, 3, 4, 5, 6, 7]);
    }

    /// The current match of a search of `text`, the one at `index` from the
    /// newest, and what to look for.
    fn current_of(terminal: &Terminal, text: &str, index: usize) -> (Needle, (Found, Stamp)) {
        let needle = Needle::new(text).expect("a needle");
        let grid = terminal.term.grid();
        let mut scan = search::Scan::default();
        scan.run(grid, &needle, usize::MAX);
        let current = (scan.found()[index], Stamp::of(grid));
        (needle, current)
    }

    /// Regression: with the current match out of view, a line with the same
    /// text took its colour.
    #[test]
    fn no_other_line_is_shown_as_the_current_match() {
        let mut terminal = Terminal::new(10, 3);
        terminal.feed(&"cd\r\n".repeat(8));
        let (needle, current) = current_of(&terminal, "cd", 7);
        terminal.screen.set_search(Some((&needle, Some(current))));
        terminal.feed("");
        for row in 0..2 {
            assert_eq!(highlighted(&terminal, row), (vec![0, 1], vec![]));
        }
        terminal.term.scroll_display(Scroll::Top);
        terminal.feed("");
        assert_eq!(highlighted(&terminal, 0), (vec![], vec![0, 1]));
        assert_eq!(highlighted(&terminal, 1), (vec![0, 1], vec![]));
    }

    #[test]
    fn the_current_match_keeps_its_line_in_a_full_scrollback() {
        let mut terminal = Terminal::new(10, 3);
        let config = Config {
            scrolling_history: 6,
            ..Config::default()
        };
        terminal.term = Term::new(config, &PaneSize::new(10, 3), VoidListener);
        terminal.feed(&"cd\r\n".repeat(20));
        assert_eq!(terminal.term.grid().history_size(), 6);
        // The one on the upper row.
        let (needle, current) = current_of(&terminal, "cd", 1);
        terminal.screen.set_search(Some((&needle, Some(current))));
        terminal.term.scroll_display(Scroll::Delta(2));
        terminal.feed("");
        assert_eq!(highlighted(&terminal, 2), (vec![], vec![0, 1]));

        // A view that is scrolled back stays on its lines while there is room.
        for _ in 0..2 {
            terminal.feed("cd\r\n");
            let current: Vec<u16> = terminal
                .screen
                .marks()
                .iter()
                .filter(|mark| mark.current)
                .map(|mark| mark.row)
                .collect();
            assert_eq!(current, [2]);
        }
    }

    /// The selection stays on its text while the view scrolls and output comes.
    #[test]
    fn a_selection_follows_scrolling() {
        let mut terminal = Terminal::new(10, 3);
        terminal.feed("one\r\ntwo\r\nthree");
        select(&mut terminal, SelectionType::Simple, (1, 0), (1, 2));
        terminal.feed("");
        assert_eq!(inverted(&terminal, 1), [0, 1, 2]);
        terminal.feed("\r\nfour");
        assert_eq!(inverted(&terminal, 0), [0, 1, 2]);
        assert_eq!(inverted(&terminal, 1), [] as [usize; 0]);
        terminal.term.scroll_display(Scroll::Delta(1));
        terminal.feed("");
        assert_eq!(terminal.screen.lines(), ["one", "two", "three"]);
        assert_eq!(inverted(&terminal, 1), [0, 1, 2]);
        // New output does not move a view that is scrolled back, and no row of
        // it has to be drawn again.
        let cursor = terminal.screen.frame().cursor;
        assert!(terminal.feed("\r\nfive\r\nsix").is_empty());
        // Regression: the cursor below the view moved and cost a frame.
        assert_eq!(terminal.screen.frame().cursor, cursor);
        assert_eq!(terminal.screen.lines(), ["one", "two", "three"]);
        assert_eq!(inverted(&terminal, 1), [0, 1, 2]);
    }

    #[test]
    fn a_new_size_replaces_the_frame() {
        let mut terminal = Terminal::new(10, 2);
        terminal.feed("abc");
        terminal.term.resize(PaneSize::new(20, 4));
        assert_eq!(terminal.feed("").len(), 4);
        let frame = terminal.screen.frame();
        assert_eq!((frame.cols(), frame.rows()), (20, 4));
        assert_eq!(terminal.screen.lines()[0], "abc");
    }

    #[test]
    fn the_cursor_follows_the_terminal_and_the_focus() {
        let mut terminal = Terminal::new(10, 3);
        let cursor = |terminal: &Terminal| terminal.screen.frame().cursor;
        terminal.feed("ab");
        let at = cursor(&terminal);
        assert_eq!((at.col, at.row, at.visible), (2, 0, true));
        assert_eq!(at.shape, CursorShape::Block);
        for (sequence, shape) in [
            ("\x1b[4 q", CursorShape::Underline),
            ("\x1b[6 q", CursorShape::Beam),
            ("\x1b[2 q", CursorShape::Block),
        ] {
            terminal.feed(sequence);
            assert_eq!(cursor(&terminal).shape, shape);
        }
        terminal.screen.set_focused(false);
        assert_eq!(cursor(&terminal).shape, CursorShape::HollowBlock);
        terminal.screen.set_focused(true);
        assert_eq!(cursor(&terminal).shape, CursorShape::Block);
        terminal.feed("\x1b[?25l");
        assert!(!cursor(&terminal).visible);
        // On the second column of a wide character it sits on the character.
        terminal.feed("\x1b[?25h\x1b[2;1H中\x1b[2;2H");
        assert_eq!((cursor(&terminal).col, cursor(&terminal).row), (0, 1));
        terminal.screen.set_ended();
        assert!(!cursor(&terminal).visible);
    }

    #[test]
    fn a_wide_character_of_a_message_takes_two_cells() {
        let mut terminal = Terminal::new(6, 2);
        terminal.feed("a");
        terminal.screen.set_overlay(Some("中e\u{301}x"));
        assert_eq!(terminal.screen.lines()[1], "中e\u{301}x");
        assert!(terminal.cell(1, 0).flags.contains(CellFlags::WIDE));
        assert!(terminal.cell(1, 1).flags.contains(CellFlags::WIDE_SPACER));
        // Cut in front of a wide character, and over the second half of one.
        terminal.screen.set_overlay(Some("abcde中"));
        assert_eq!(terminal.screen.lines()[1], "abcde…");
        terminal.screen.set_overlay(Some("abcd中f"));
        assert_eq!(terminal.screen.lines()[1], "abcd …");
        assert_eq!(terminal.cell(1, 4).flags, CellFlags::default());
    }

    #[test]
    fn a_question_does_not_look_like_an_error() {
        let mut terminal = Terminal::new(12, 2);
        terminal.feed("a");
        terminal.screen.set_question("Close?");
        assert_eq!(terminal.cell(1, 0).bg, QUESTION_BG);
        terminal.screen.set_overlay(Some("failed"));
        assert_eq!(terminal.cell(1, 0).bg, OVERLAY_BG);
    }

    #[test]
    fn the_overlay_covers_the_bottom_row_and_gives_it_back() {
        let mut terminal = Terminal::new(12, 3);
        terminal.screen.set_area(
            PixelRect {
                x: 0,
                y: 0,
                width: 120,
                height: 60,
            },
            10,
            20,
        );
        terminal.feed("a\r\nb\r\nc");
        terminal.screen.frame_mut().damage.clear();
        terminal
            .screen
            .set_overlay(Some("paste refused: too large"));
        assert_eq!(terminal.screen.lines(), ["a", "b", "paste refus…"]);
        assert_eq!(terminal.damaged(), [2]);
        assert_eq!(terminal.cell(2, 0).bg, OVERLAY_BG);
        assert!(!terminal.screen.frame().cursor.visible);
        // Output under the overlay is kept and does not show through.
        assert!(terminal.feed("cc").is_empty());
        assert_eq!(terminal.screen.lines()[2], "paste refus…");
        terminal.screen.set_overlay(None);
        assert_eq!(terminal.screen.lines(), ["a", "b", "ccc"]);
        assert!(terminal.screen.frame().cursor.visible);

        // A pane lower than the grid shows it on its last visible row, and a
        // new grid size keeps it.
        terminal.screen.set_overlay(Some("x\x1by"));
        terminal.screen.set_area(
            PixelRect {
                x: 0,
                y: 0,
                width: 120,
                height: 40,
            },
            10,
            20,
        );
        assert_eq!(terminal.screen.lines(), ["a", "xy", "ccc"]);
        terminal.term.resize(PaneSize::new(20, 2));
        terminal.feed("");
        assert_eq!(terminal.screen.lines()[1], "xy");
        terminal.screen.set_overlay(None);
        assert_eq!(terminal.screen.lines(), ["b", "ccc"]);
    }

    #[test]
    fn the_notice_goes_below_the_output_and_hides_nothing() {
        let mut terminal = Terminal::new(40, 4);
        terminal.feed("1\r\n2\r\n3\r\nlast line");
        write_notice(&mut terminal.term, "[process exited with code 3]");
        terminal.feed("");
        assert_eq!(
            terminal.screen.lines(),
            ["2", "3", "last line", "[process exited with code 3]"]
        );

        // After a final newline no empty line is left; colours, a scroll region
        // and origin mode of the program do not apply.
        let mut terminal = Terminal::new(40, 4);
        terminal.feed("\x1b[31m\x1b[2;3r\x1b[?6h\x1b[1;1Hdone\r\n");
        write_notice(&mut terminal.term, "[over]");
        terminal.feed("");
        assert_eq!(terminal.screen.lines(), ["", "done", "[over]", ""]);
        assert_eq!(terminal.cell(2, 0).fg, 0xCCCCCC);
    }

    /// Regression: a program that ended with the cursor above its output had
    /// the start of an occupied line overwritten.
    #[test]
    fn the_notice_goes_below_what_is_under_the_cursor() {
        let mut terminal = Terminal::new(20, 5);
        // The cursor is left on the first line; the third holds text.
        terminal.feed("one\r\ntwo\r\nthree\x1b[1;1H");
        write_notice(&mut terminal.term, "[over]");
        terminal.feed("");
        assert_eq!(
            terminal.screen.lines(),
            ["one", "two", "three", "[over]", ""]
        );

        // Text on the bottom line: the screen scrolls for the notice.
        let mut terminal = Terminal::new(20, 3);
        terminal.feed("one\x1b[3;1Hstatus\x1b[2;1H");
        write_notice(&mut terminal.term, "[over]");
        terminal.feed("");
        assert_eq!(terminal.screen.lines(), ["", "status", "[over]"]);

        // A painted line counts as output even without a character on it.
        let mut terminal = Terminal::new(20, 4);
        terminal.feed("\x1b[3;1H\x1b[44m \x1b[0m\x1b[1;1H");
        write_notice(&mut terminal.term, "[over]");
        terminal.feed("");
        assert_eq!(terminal.screen.lines(), ["", "", "", "[over]"]);

        // A cursor below the output keeps its place.
        let mut terminal = Terminal::new(20, 5);
        terminal.feed("one\x1b[4;5H");
        write_notice(&mut terminal.term, "[over]");
        terminal.feed("");
        assert_eq!(terminal.screen.lines(), ["one", "", "", "[over]", ""]);
    }

    /// The notice holds reasons with paths: nothing in it is obeyed.
    #[test]
    fn the_notice_is_text_and_wraps() {
        let mut terminal = Terminal::new(10, 5);
        write_notice(&mut terminal.term, "a\x1b[2J\r\nb: 0123456789");
        terminal.feed("");
        assert_eq!(
            terminal.screen.lines(),
            ["a[2Jb: 012", "3456789", "", "", ""]
        );
    }

    #[test]
    fn the_end_of_the_text_is_found_across_rows() {
        let mut terminal = Terminal::new(6, 4);
        terminal.feed("READY\r\nabcdefgh");
        assert!(terminal.ends_with("h"));
        assert!(terminal.ends_with("efgh"));
        // Across the wrap and across the line break, in either case.
        assert!(terminal.ends_with("YabCDefgh"));
        assert!(!terminal.ends_with("g"));
        assert!(!terminal.ends_with("xefgh"));
        assert!(terminal.ends_with(""));
        assert!(!terminal.ends_with("xxxxxxxxREADYabcdefgh"));
    }
}
