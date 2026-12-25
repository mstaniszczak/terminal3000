//! Text of the chrome laid into the cells of one row. Widths are those of the
//! terminal: wide characters take two cells and zero-width ones go with the
//! character before them.

use unicode_width::UnicodeWidthChar;

use super::super::{Cell, CellFlags, Cursor, CursorShape, MAX_ZERO_WIDTH, PaneFrame, Rgb, Row};

/// The colours and attributes of a stretch of cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Style {
    pub fg: Rgb,
    pub bg: Rgb,
    pub flags: CellFlags,
}

impl Style {
    pub fn new(fg: Rgb, bg: Rgb) -> Self {
        Self {
            fg,
            bg,
            flags: CellFlags::default(),
        }
    }

    pub fn blank(self) -> Cell {
        self.cell(' ')
    }

    fn cell(self, ch: char) -> Cell {
        Cell {
            ch,
            fg: self.fg,
            bg: self.bg,
            flags: self.flags,
        }
    }
}

/// Characters that are never drawn: controls, and the ones that reorder the
/// text around them. Labels come from programs, so they are not trusted.
fn hidden(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// What is drawn of `text`: its characters and their widths in cells. A
/// character is 0, 1 or 2 cells here, as in the grid of a pane; the few that
/// Unicode makes wider are written as 2.
fn shown(text: &str) -> impl Iterator<Item = (char, usize)> + '_ {
    text.chars()
        .filter(|&ch| !hidden(ch))
        .map(|ch| (ch, ch.width().unwrap_or(0).min(2)))
}

/// The cells `text` takes.
pub(super) fn cells(text: &str) -> usize {
    shown(text).map(|(_, width)| width).sum()
}

/// Whether `text` takes at most `max` cells; looks no further than needed.
fn fits(text: &str, max: usize) -> bool {
    let mut used = 0;
    shown(text).all(|(_, width)| {
        used += width;
        used <= max
    })
}

/// The row being composed, from left to right.
///
/// A row is composed twice at most: the first pass only compares, so that a row
/// that stays as it is is neither written nor marked, and nothing is allocated.
pub(super) struct Canvas<'a> {
    row: &'a mut Row,
    write: bool,
    changed: bool,
    col: usize,
    /// The cell that takes zero-width characters, and how many it has.
    base: Option<u16>,
    marks: usize,
    /// Where the caret of a name being typed is.
    caret: Option<u16>,
}

impl<'a> Canvas<'a> {
    fn new(row: &'a mut Row, write: bool) -> Self {
        Self {
            row,
            write,
            changed: false,
            col: 0,
            base: None,
            marks: 0,
            caret: None,
        }
    }

    /// The next column to be written.
    pub fn col(&self) -> usize {
        self.col
    }

    fn set(&mut self, cell: Cell) {
        if self.write {
            if let Some(target) = self.row.cells_mut().get_mut(self.col) {
                *target = cell;
            }
        } else if self.row.cells().get(self.col).is_some_and(|&at| at != cell) {
            self.changed = true;
        }
        self.col += 1;
    }

    /// No more zero-width characters for the last cell.
    fn close(&mut self) {
        if let Some(base) = self.base.take()
            && !self.write
            && self.row.zero_width(base).len() != self.marks
        {
            self.changed = true;
        }
        self.marks = 0;
    }

    /// Writes a character of `width` 1 or 2; nothing past the end of the row. A
    /// wide character with one column left becomes a blank.
    pub fn put(&mut self, ch: char, width: usize, style: Style) {
        self.close();
        let left = self.row.cells().len().saturating_sub(self.col);
        if left == 0 {
            return;
        }
        if width > left {
            self.base = u16::try_from(self.col).ok();
            self.set(style.blank());
            self.close();
            return;
        }
        let base = u16::try_from(self.col).ok();
        if width == 2 {
            let mut lead = style.cell(ch);
            lead.flags = lead.flags | CellFlags::WIDE;
            self.set(lead);
            let mut spacer = style.blank();
            spacer.flags = spacer.flags | CellFlags::WIDE_SPACER;
            self.set(spacer);
            // The spacer never has any.
            if !self.write
                && base
                    .and_then(|col| col.checked_add(1))
                    .is_some_and(|col| !self.row.zero_width(col).is_empty())
            {
                self.changed = true;
            }
        } else {
            self.set(style.cell(ch));
        }
        self.base = base;
    }

    /// Adds a zero-width character to the last character written; dropped when
    /// there is none.
    fn attach(&mut self, ch: char) {
        let Some(base) = self.base else {
            return;
        };
        if self.marks >= MAX_ZERO_WIDTH {
            return;
        }
        if self.write {
            self.row.push_zero_width(base, ch);
        } else if self.row.zero_width(base).get(self.marks) != Some(&(base, ch)) {
            self.changed = true;
        }
        self.marks += 1;
    }

    /// Blanks up to the column `end`.
    pub fn pad_to(&mut self, end: usize, style: Style) {
        while self.col < end.min(self.row.cells().len()) {
            self.put(' ', 1, style);
        }
    }

    /// Writes `text` into at most `max` cells, cut with an ellipsis when it is
    /// longer. A wide character is never split.
    pub fn label(&mut self, text: &str, max: usize, style: Style) {
        if max == 0 {
            return;
        }
        self.close();
        let cut = !fits(text, max);
        let end = self.col + if cut { max - 1 } else { max };
        for (ch, width) in shown(text) {
            if width == 0 {
                self.attach(ch);
            } else if self.col + width <= end {
                self.put(ch, width, style);
            } else {
                break;
            }
        }
        if cut {
            self.put('…', 1, style);
        }
        self.close();
    }

    /// The field of a name being typed, `max` cells wide, with `caret` cells of
    /// `text` before the caret. The text is shifted left as far as it takes to
    /// keep the caret, and the character at it, inside the field.
    pub fn field(&mut self, text: &str, caret: u16, max: usize, style: Style) {
        if max == 0 {
            return;
        }
        self.close();
        // The caret, moved back to the start of a character it is inside of,
        // and the width of the character it stands on.
        let (mut at, mut under) = (0, 1);
        for (_, width) in shown(text).filter(|&(_, width)| width > 0) {
            if at + width > usize::from(caret) {
                under = width;
                break;
            }
            at += width;
        }
        let need = (at + under).saturating_sub(max).min(at);
        let start = self.col;
        let end = start + max;
        let (mut before, mut skipped) = (0, 0);
        let mut visible = false;
        for (ch, width) in shown(text) {
            if width == 0 {
                if visible {
                    self.attach(ch);
                }
            } else if before < need {
                before += width;
                skipped = before;
            } else if self.col + width <= end {
                visible = true;
                self.put(ch, width, style);
            } else {
                break;
            }
        }
        self.pad_to(end, style);
        self.close();
        let column = start + at.saturating_sub(skipped);
        if column < end.min(self.row.cells().len()) {
            self.caret = u16::try_from(column).ok();
        }
    }
}

/// Rewrites the first row of `frame` if what `compose` writes differs from it,
/// and marks what changed. `compose` is called once or twice and must write the
/// same each time; what it leaves unwritten is filled with `rest`. The frame
/// takes `background` for its margin, and the cursor for the caret.
pub(super) fn paint(
    frame: &mut PaneFrame,
    background: Rgb,
    rest: Style,
    compose: impl Fn(&mut Canvas<'_>),
) {
    if frame.background != background {
        frame.background = background;
        frame.damage.mark_all();
    }
    let Some(row) = frame.row_mut(0) else {
        return;
    };
    let finish = |canvas: &mut Canvas<'_>| {
        compose(canvas);
        canvas.pad_to(usize::MAX, rest);
        canvas.close();
    };
    let mut canvas = Canvas::new(row, false);
    finish(&mut canvas);
    let (changed, caret) = (canvas.changed, canvas.caret);
    if changed {
        row.clear(rest.blank());
        finish(&mut Canvas::new(row, true));
        frame.damage.mark(0);
    }
    frame.cursor = match caret {
        Some(col) => Cursor {
            col,
            row: 0,
            shape: CursorShape::Beam,
            visible: true,
            color: super::EDIT_FG,
        },
        None => Cursor::default(),
    };
}

/// The first row of `frame` as text, for tests: a wide character once, its
/// zero-width characters after it.
#[cfg(test)]
pub(super) fn read(frame: &PaneFrame) -> String {
    let Some(row) = frame.row(0) else {
        return String::new();
    };
    let mut text = String::new();
    for (col, cell) in (0u16..).zip(row.cells()) {
        if cell.flags.contains(CellFlags::WIDE_SPACER) {
            continue;
        }
        text.push(cell.ch);
        text.extend(row.zero_width(col).iter().map(|&(_, ch)| ch));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::super::super::PixelRect;
    use super::*;

    const PLAIN: Style = Style {
        fg: 1,
        bg: 2,
        flags: CellFlags(0),
    };

    fn frame(cols: u16) -> PaneFrame {
        PaneFrame::new(PixelRect::default(), cols, 1, 2)
    }

    #[test]
    fn a_character_wider_than_two_cells_counts_as_two() {
        // U+17D8 is three cells wide by the Unicode tables, and is written
        // into two; what is counted has to be what is written.
        assert_eq!('\u{17D8}'.width(), Some(3));
        assert_eq!(cells("\u{17D8}ab"), 4);
        assert_eq!(cells("a中b"), 4);
    }

    fn label(cols: u16, text: &str, max: usize) -> String {
        let mut frame = frame(cols);
        paint(&mut frame, 2, PLAIN, |canvas| {
            canvas.label(text, max, PLAIN);
            canvas.put('|', 1, PLAIN);
        });
        read(&frame)
    }

    #[test]
    fn labels_are_clipped_at_every_width() {
        let expected = [
            "|          ",
            "…|         ",
            "z…|        ",
            "za…|       ",
            "zaż…|      ",
            "zażó…|     ",
            "zażółć|    ",
            "zażółć|    ",
            "zażółć|    ",
        ];
        for (max, expected) in expected.iter().enumerate() {
            assert_eq!(label(11, "zażółć", max), *expected, "{max}");
        }
    }

    #[test]
    fn a_wide_character_is_never_split() {
        // Two cells each.
        let expected = [
            "|        ",
            "…|       ",
            "…|       ",
            "中…|     ",
            "中…|     ",
            "中文…|   ",
            "中文字|  ",
        ];
        for (max, expected) in expected.iter().enumerate() {
            assert_eq!(label(9, "中文字", max), *expected, "{max}");
        }
        assert_eq!(label(9, "😀x", 3), "😀x|     ");
        assert_eq!(label(9, "😀x", 2), "…|       ");
    }

    #[test]
    fn combining_marks_stay_with_their_character() {
        let text = "e\u{301}a\u{328}\u{301}z";
        assert_eq!(cells(text), 3);
        assert_eq!(label(5, text, 3), format!("{text}| "));
        // The mark of a character that is cut off goes with it.
        assert_eq!(label(5, text, 2), "e\u{301}…|  ");
        // A mark with nothing before it is dropped.
        assert_eq!(label(4, "\u{301}a", 2), "a|  ");
        // The number per cell is bounded.
        let flood = format!("a{}", "\u{301}".repeat(1000));
        assert_eq!(
            label(3, &flood, 1),
            format!("a{}| ", "\u{301}".repeat(MAX_ZERO_WIDTH))
        );
    }

    #[test]
    fn controls_and_direction_marks_are_not_drawn() {
        assert_eq!(label(6, "a\x1b\r\n\u{202E}b\u{9b}\tc", 4), "abc|  ");
        assert_eq!(cells("\x07\u{2066}"), 0);
    }

    #[test]
    fn labels_stay_inside_the_row() {
        assert_eq!(label(0, "abc", 2), "");
        assert_eq!(label(1, "abc", 9), "a");
        assert_eq!(label(1, "中", 9), " ");
        assert_eq!(label(3, "ab中", 9), "ab ");
    }

    #[test]
    fn an_unchanged_row_is_not_marked_and_a_changed_mark_is() {
        let mut frame = frame(8);
        let draw = |frame: &mut PaneFrame, text: &str| {
            frame.damage.clear();
            paint(frame, 2, PLAIN, |canvas| canvas.label(text, 8, PLAIN));
            !frame.damage.is_empty()
        };
        assert!(draw(&mut frame, "e\u{301}中x"));
        assert!(!draw(&mut frame, "e\u{301}中x"));
        // Only a zero-width character differs.
        assert!(draw(&mut frame, "e\u{302}中x"));
        assert!(draw(&mut frame, "e中x"));
        assert!(draw(&mut frame, "e中x\u{301}"));
        assert!(draw(&mut frame, "e中\u{301}x"));
        assert!(!draw(&mut frame, "e中\u{301}x"));
        assert!(draw(&mut frame, ""));
        assert!(!draw(&mut frame, ""));
    }

    #[test]
    fn the_field_keeps_the_caret_in_view() {
        let field = |text: &str, caret: u16, max: usize| {
            let mut frame = frame(8);
            paint(&mut frame, 2, PLAIN, |canvas| {
                canvas.field(text, caret, max, PLAIN);
                canvas.put('|', 1, PLAIN);
            });
            let cursor = frame.cursor;
            (read(&frame), cursor.visible.then_some(cursor.col))
        };
        let at = |text: &str, col| (text.to_owned(), Some(col));
        assert_eq!(field("", 0, 4), at("    |   ", 0));
        assert_eq!(field("abc", 0, 4), at("abc |   ", 0));
        assert_eq!(field("abc", 3, 4), at("abc |   ", 3));
        assert_eq!(field("abcd", 3, 4), at("abcd|   ", 3));
        // The caret behind the last character needs a column of its own.
        assert_eq!(field("abcd", 4, 4), at("bcd |   ", 3));
        assert_eq!(field("abcdefg", 7, 4), at("efg |   ", 3));
        assert_eq!(field("abcdefg", 5, 4), at("cdef|   ", 3));
        assert_eq!(field("abcdefg", 2, 4), at("abcd|   ", 2));
        // Past the end is the end.
        assert_eq!(field("ab", 99, 4), at("ab  |   ", 2));
        // A wide character under the caret is shown whole, and one cut by the
        // shift leaves no half.
        assert_eq!(field("abc中", 3, 4), at("bc中|   ", 2));
        assert_eq!(field("中abc", 5, 4), at("abc |   ", 3));
        assert_eq!(field("中中中", 6, 4), at("中  |   ", 2));
        // Inside a wide character the caret moves to its start.
        assert_eq!(field("a中b", 2, 4), at("a中b|   ", 1));
        // Combining marks take no column.
        assert_eq!(field("e\u{301}x", 1, 4), at("e\u{301}x  |   ", 1));
        assert_eq!(field("abc", 3, 1), at(" |      ", 0));
        assert_eq!(field("中", 0, 1), at(" |      ", 0));
        assert_eq!(field("abc", 3, 0), ("|       ".to_owned(), None));
    }
}
