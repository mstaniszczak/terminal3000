//! What the renderer is given to draw, and the pure logic around it: damage,
//! geometry, atlas bookkeeping and frame pacing. Nothing here uses `unsafe` or
//! a Windows type, so all of it is tested without a window.
//!
//! The source of a pane (the terminal state, or the synthetic generator of the
//! developer command) owns a [`PaneFrame`], rewrites the rows that changed and
//! marks them in `damage`. The renderer draws them and clears the marks once they are on
//! screen.

pub mod atlas;
pub mod chrome;
pub mod compose;
pub mod damage;
pub mod geometry;
pub mod grid;
pub mod pacing;
pub mod picture;
pub mod recovery;
pub mod synthetic;
pub mod terminal;

use damage::RowSet;
/// A rectangle in physical pixels of the window's client area: the one of the
/// layout model.
pub use t3k_core::model::Rect as PixelRect;

/// 0xRRGGBB.
pub type Rgb = u32;

/// Colour of the window where no pane is: the lines between panes.
pub const SEPARATOR: Rgb = 0x50_50_60;

/// Colour of the lines around the focused pane.
pub const ACCENT: Rgb = 0x3D_9C_F0;

/// Zero-width characters kept per cell; a source sending more is ignored past
/// this, so output cannot grow a row without bound.
pub const MAX_ZERO_WIDTH: usize = 4;

/// Attributes of one cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellFlags(u16);

impl CellFlags {
    pub const BOLD: Self = Self(1);
    pub const ITALIC: Self = Self(2);
    pub const UNDERLINE: Self = Self(4);
    pub const STRIKEOUT: Self = Self(8);
    /// Foreground and background are swapped by the renderer, not the source.
    pub const INVERSE: Self = Self(16);
    /// The foreground is darkened by the renderer, not the source.
    pub const DIM: Self = Self(32);
    /// The character covers this cell and the next one.
    pub const WIDE: Self = Self(64);
    /// The second column of the wide character to the left.
    pub const WIDE_SPACER: Self = Self(128);

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    #[must_use]
    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl std::ops::BitOr for CellFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub flags: CellFlags,
}

impl Cell {
    pub fn blank(fg: Rgb, bg: Rgb) -> Self {
        Self {
            ch: ' ',
            fg,
            bg,
            flags: CellFlags::default(),
        }
    }
}

/// One row of a pane. Its width is fixed; rewriting it allocates nothing once
/// the zero-width list has grown to what the row needs.
#[derive(Debug, PartialEq, Eq, Default)]
pub struct Row {
    cells: Vec<Cell>,
    /// `(column, character)`, sorted by column, in the order pushed.
    zero_width: Vec<(u16, char)>,
}

impl Clone for Row {
    fn clone(&self) -> Self {
        Self {
            cells: self.cells.clone(),
            zero_width: self.zero_width.clone(),
        }
    }

    // The derived version would allocate anew; this one reuses the buffers.
    fn clone_from(&mut self, source: &Self) {
        self.cells.clone_from(&source.cells);
        self.zero_width.clone_from(&source.zero_width);
    }
}

impl Row {
    pub fn new(cols: u16, fill: Cell) -> Self {
        Self {
            cells: vec![fill; usize::from(cols)],
            zero_width: Vec::new(),
        }
    }

    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    pub fn cells_mut(&mut self) -> &mut [Cell] {
        &mut self.cells
    }

    pub fn clear(&mut self, fill: Cell) {
        self.cells.fill(fill);
        self.zero_width.clear();
    }

    /// Attaches a zero-width character to a cell.
    pub fn push_zero_width(&mut self, col: u16, ch: char) {
        if usize::from(col) >= self.cells.len() {
            return;
        }
        let end = self.zero_width.partition_point(|&(at, _)| at <= col);
        let start = self.zero_width[..end].partition_point(|&(at, _)| at < col);
        if end - start < MAX_ZERO_WIDTH {
            self.zero_width.insert(end, (col, ch));
        }
    }

    /// The zero-width characters of a cell, as `(column, character)` pairs.
    pub fn zero_width(&self, col: u16) -> &[(u16, char)] {
        let start = self.zero_width.partition_point(|&(at, _)| at < col);
        let end = self.zero_width.partition_point(|&(at, _)| at <= col);
        &self.zero_width[start..end]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Beam,
    HollowBlock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cursor {
    pub col: u16,
    pub row: u16,
    pub shape: CursorShape,
    pub visible: bool,
    pub color: Rgb,
}

/// Everything the renderer needs to draw one pane.
#[derive(Debug)]
pub struct PaneFrame {
    /// Where the pane lies in the window. Cells start at its top left corner;
    /// what does not fit is clipped and the rest is painted with `background`.
    pub rect: PixelRect,
    pub background: Rgb,
    /// A hidden pane is never drawn.
    pub visible: bool,
    pub cursor: Cursor,
    /// Rows changed since the last presented frame. The renderer itself takes
    /// care of cursor moves, layout changes and the age of the back buffer.
    pub damage: RowSet,
    /// Tells frames of the same geometry apart, such as the panes of two tabs: a
    /// frame whose key is not the one last drawn in its place is drawn
    /// completely. The owner gives each pane its own; 0 if there is only one.
    pub key: u32,
    /// Shapes and text over the background, in place of cells; empty for a pane.
    /// Whoever changes it marks the whole frame in `damage`.
    pub picture: Vec<picture::Item>,
    /// Lies over frames that come before it, as a box over a pane does: it is
    /// drawn again whenever one of those under it is.
    pub floats: bool,
    cols: u16,
    rows: Vec<Row>,
}

// So that the renderer takes frames as they are, and whatever holds one.
impl AsRef<PaneFrame> for PaneFrame {
    fn as_ref(&self) -> &PaneFrame {
        self
    }
}

impl AsMut<PaneFrame> for PaneFrame {
    fn as_mut(&mut self) -> &mut PaneFrame {
        self
    }
}

/// The visible frames of one window, in the order they are drawn, taken where
/// they lie: the renderer needs no copy and no list of references. Every index
/// below `len` names a frame.
pub trait Frames {
    fn len(&self) -> usize;

    fn frame(&self, index: usize) -> &PaneFrame;

    fn frame_mut(&mut self, index: usize) -> &mut PaneFrame;
}

impl<T: AsRef<PaneFrame> + AsMut<PaneFrame>> Frames for [T] {
    fn len(&self) -> usize {
        <[T]>::len(self)
    }

    fn frame(&self, index: usize) -> &PaneFrame {
        self[index].as_ref()
    }

    fn frame_mut(&mut self, index: usize) -> &mut PaneFrame {
        self[index].as_mut()
    }
}

impl<T: AsRef<PaneFrame> + AsMut<PaneFrame>> Frames for Vec<T> {
    fn len(&self) -> usize {
        Vec::len(self)
    }

    fn frame(&self, index: usize) -> &PaneFrame {
        self.as_slice().frame(index)
    }

    fn frame_mut(&mut self, index: usize) -> &mut PaneFrame {
        self.as_mut_slice().frame_mut(index)
    }
}

impl<T: AsRef<PaneFrame> + AsMut<PaneFrame>, const N: usize> Frames for [T; N] {
    fn len(&self) -> usize {
        N
    }

    fn frame(&self, index: usize) -> &PaneFrame {
        self.as_slice().frame(index)
    }

    fn frame_mut(&mut self, index: usize) -> &mut PaneFrame {
        self.as_mut_slice().frame_mut(index)
    }
}

impl PaneFrame {
    /// A blank, visible pane with everything damaged.
    pub fn new(rect: PixelRect, cols: u16, rows: u16, background: Rgb) -> Self {
        let fill = Cell::blank(background, background);
        let mut damage = RowSet::new(usize::from(rows));
        damage.mark_all();
        Self {
            rect,
            background,
            visible: true,
            cursor: Cursor::default(),
            damage,
            key: 0,
            picture: Vec::new(),
            floats: false,
            cols,
            rows: (0..rows).map(|_| Row::new(cols, fill)).collect(),
        }
    }

    pub fn cols(&self) -> u16 {
        self.cols
    }

    pub fn rows(&self) -> u16 {
        // Built from a u16 in `new`.
        self.rows.len() as u16
    }

    pub fn row(&self, row: u16) -> Option<&Row> {
        self.rows.get(usize::from(row))
    }

    /// The row to rewrite. The caller marks it in `damage`.
    pub fn row_mut(&mut self, row: u16) -> Option<&mut Row> {
        self.rows.get_mut(usize::from(row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_width_characters_stay_with_their_column() {
        let mut row = Row::new(4, Cell::blank(1, 2));
        row.push_zero_width(2, 'b');
        row.push_zero_width(0, 'a');
        row.push_zero_width(2, 'c');
        row.push_zero_width(9, 'x');
        assert_eq!(row.zero_width(0), [(0, 'a')]);
        assert_eq!(row.zero_width(1), []);
        assert_eq!(row.zero_width(2), [(2, 'b'), (2, 'c')]);
        assert_eq!(row.zero_width(9), []);
        row.clear(Cell::blank(1, 2));
        assert_eq!(row.zero_width(2), []);
    }

    #[test]
    fn zero_width_characters_are_bounded_per_cell() {
        let mut row = Row::new(2, Cell::blank(0, 0));
        for _ in 0..1000 {
            row.push_zero_width(1, '\u{301}');
        }
        assert_eq!(row.zero_width(1).len(), MAX_ZERO_WIDTH);
    }

    #[test]
    fn copying_a_row_reuses_its_buffers() {
        let mut source = Row::new(8, Cell::blank(1, 2));
        source.push_zero_width(3, '\u{301}');
        let mut target = Row::new(8, Cell::blank(0, 0));
        target.push_zero_width(1, '\u{302}');
        let cells = target.cells.as_ptr();
        target.clone_from(&source);
        assert_eq!(target, source);
        assert_eq!(target.cells.as_ptr(), cells);
    }

    #[test]
    fn a_new_pane_is_blank_and_fully_damaged() {
        let pane = PaneFrame::new(PixelRect::default(), 3, 2, 7);
        assert_eq!((pane.cols(), pane.rows()), (3, 2));
        assert!(pane.damage.is_all());
        assert_eq!(pane.row(1).map(|row| row.cells().len()), Some(3));
        assert!(pane.row(2).is_none());
    }

    #[test]
    fn flags_combine() {
        let flags = CellFlags::BOLD | CellFlags::DIM;
        assert!(flags.contains(CellFlags::BOLD) && flags.contains(CellFlags::DIM));
        assert!(!flags.contains(CellFlags::ITALIC));
        assert!(!flags.contains(CellFlags::BOLD | CellFlags::WIDE));
        assert_eq!(flags.without(CellFlags::DIM), CellFlags::BOLD);
    }
}
