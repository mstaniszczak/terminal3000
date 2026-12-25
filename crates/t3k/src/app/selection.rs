//! The text of the selection that `alacritty_terminal` keeps, as it goes to the
//! clipboard.

use t3k_core::alacritty_terminal::Term;
use t3k_core::alacritty_terminal::grid::Dimensions;
use t3k_core::alacritty_terminal::index::{Column, Line, Point};
use t3k_core::alacritty_terminal::selection::{SelectionRange, SelectionType};
use t3k_core::alacritty_terminal::term::cell::Flags;

use super::clipboard::windows_line_ends;

/// The selected text with Windows line ends: wrapped lines are joined and
/// trailing spaces dropped, as the terminal library does it. `None` if there is
/// nothing to copy.
pub fn copy_text<T>(term: &Term<T>) -> Option<String> {
    let selection = term.selection.as_ref()?;
    let range = selection.to_range(term)?;
    let text = if range.is_block {
        // A block from the right half of a column to the left half of the same
        // one has its columns crossed: nothing is highlighted, so nothing is
        // selected. From the last column it starts past the grid, where
        // `selection_to_string` of 0.26.0 panics.
        if range.start.column > range.end.column {
            return None;
        }
        block_text(term, range)
    } else if is_leading_spacer(term, range.end) {
        let mut text = term.bounds_to_string(range.start, before(range.end));
        if selection.ty == SelectionType::Lines {
            text.push('\n');
        }
        text
    } else {
        term.selection_to_string()?
    };
    (!text.is_empty()).then(|| windows_line_ends(&text))
}

/// Whether the cell is the one left empty at the end of a row because a wide
/// character did not fit and went to the next row. `alacritty_terminal` 0.26.0
/// puts a character of the row above into a text that ends on it, so a range is
/// never handed to it with such an end. A range that goes on to the next row
/// gets the wide character there.
fn is_leading_spacer<T>(term: &Term<T>, point: Point) -> bool {
    point.column.0 < term.columns()
        && term.grid()[point]
            .flags
            .contains(Flags::LEADING_WIDE_CHAR_SPACER)
}

/// The cell to the left; the spacer is in the last of two columns or more.
fn before(point: Point) -> Point {
    Point::new(point.line, Column(point.column.0.saturating_sub(1)))
}

/// The rows of a block, as `selection_to_string` joins them.
fn block_text<T>(term: &Term<T>, range: SelectionRange) -> String {
    let mut text = String::new();
    for line in (range.start.line.0..=range.end.line.0).map(Line) {
        if line != range.start.line {
            text.push('\n');
        }
        let start = Point::new(line, range.start.column);
        let mut end = Point::new(line, range.end.column);
        if is_leading_spacer(term, end) {
            end = before(end);
        }
        text.push_str(term.bounds_to_string(start, end).trim_end());
    }
    text
}

#[cfg(test)]
mod tests {
    use t3k_core::PaneSize;
    use t3k_core::alacritty_terminal::event::VoidListener;
    use t3k_core::alacritty_terminal::index::Side;
    use t3k_core::alacritty_terminal::selection::Selection;
    use t3k_core::alacritty_terminal::term::Config;
    use t3k_core::alacritty_terminal::vte::ansi::{Processor, StdSyncHandler};

    use super::*;

    fn copied_from(
        columns: u16,
        output: &str,
        ty: SelectionType,
        from: (i32, usize, Side),
        to: (i32, usize, Side),
    ) -> Option<String> {
        let size = PaneSize::new(columns, 4);
        let mut term = Term::new(Config::default(), &size, VoidListener);
        Processor::<StdSyncHandler>::new().advance(&mut term, output.as_bytes());
        let point = |line, col| Point::new(Line(line), Column(col));
        let mut selection = Selection::new(ty, point(from.0, from.1), from.2);
        selection.update(point(to.0, to.1), to.2);
        term.selection = Some(selection);
        copy_text(&term)
    }

    fn copied(
        output: &str,
        ty: SelectionType,
        from: (i32, usize, Side),
        to: (i32, usize, Side),
    ) -> Option<String> {
        copied_from(10, output, ty, from, to)
    }

    const L: Side = Side::Left;
    const R: Side = Side::Right;

    #[test]
    fn lines_end_with_cr_lf_and_wrapped_lines_are_joined() {
        // "0123456789ab" wraps after ten columns.
        let output = "one   \r\n0123456789ab\r\nzażółć";
        assert_eq!(
            copied(output, SelectionType::Simple, (0, 0, L), (3, 9, R)).as_deref(),
            Some("one\r\n0123456789ab\r\nzażółć")
        );
        assert_eq!(
            copied(output, SelectionType::Lines, (2, 1, L), (2, 1, L)).as_deref(),
            Some("0123456789ab\r\n")
        );
        assert_eq!(
            copied(output, SelectionType::Block, (0, 1, L), (1, 2, R)).as_deref(),
            Some("ne\r\n12")
        );
        assert_eq!(
            copied(output, SelectionType::Semantic, (3, 2, L), (3, 2, L)).as_deref(),
            Some("zażółć")
        );
        // A click selects nothing.
        assert_eq!(
            copied(output, SelectionType::Simple, (0, 1, L), (0, 1, L)),
            None
        );
    }

    /// Regression: a selection that ended where a wide character had wrapped
    /// copied the first character of the row above in its place.
    #[test]
    fn a_wide_character_wrapped_at_the_edge_is_not_replaced() {
        // Six columns: "abcde" and the empty spacer, then "中f".
        let output = "XYZ\r\nabcde中f";
        let simple = |from, to| copied_from(6, output, SelectionType::Simple, from, to);
        assert_eq!(simple((1, 0, L), (1, 5, R)).as_deref(), Some("abcde"));
        assert_eq!(
            simple((0, 0, L), (1, 5, R)).as_deref(),
            Some("XYZ\r\nabcde")
        );
        assert_eq!(simple((1, 0, L), (2, 0, R)).as_deref(), Some("abcde中"));
        assert_eq!(simple((1, 0, L), (2, 2, R)).as_deref(), Some("abcde中f"));
        // The spacer alone holds nothing.
        assert_eq!(simple((1, 5, L), (1, 5, R)), None);
        let block = |from, to| copied_from(6, output, SelectionType::Block, from, to);
        assert_eq!(block((0, 0, L), (1, 5, R)).as_deref(), Some("XYZ\r\nabcde"));
        assert_eq!(block((1, 1, L), (2, 5, R)).as_deref(), Some("bcde\r\n中f"));
    }

    /// Regression: these blocks highlight nothing but copied empty lines, and
    /// the one from the last column made `selection_to_string` index past the
    /// row, which would have ended the program.
    #[test]
    fn a_block_with_crossed_columns_is_no_selection() {
        for column in [0, 1, 9] {
            assert_eq!(
                copied(
                    "abc\r\ndef",
                    SelectionType::Block,
                    (0, column, R),
                    (1, column, L)
                ),
                None,
                "{column}"
            );
        }
    }
}
