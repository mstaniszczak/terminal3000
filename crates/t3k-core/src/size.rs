//! Pane dimensions and their limits.

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::grid::Dimensions;

pub const MIN_COLUMNS: u16 = 2;
pub const MAX_COLUMNS: u16 = 1000;
pub const MIN_ROWS: u16 = 1;
pub const MAX_ROWS: u16 = 1000;

/// Size of a pane in cells, plus the pixel size of one cell (reported to
/// programs that ask for the text area size).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneSize {
    pub columns: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl Default for PaneSize {
    fn default() -> Self {
        Self {
            columns: 80,
            rows: 24,
            cell_width: 8,
            cell_height: 16,
        }
    }
}

impl PaneSize {
    /// A size in cells with the default cell size, already clamped.
    pub fn new(columns: u16, rows: u16) -> Self {
        Self {
            columns,
            rows,
            ..Self::default()
        }
        .clamped()
    }

    /// Brings every field into the range that `Term` and ConPTY accept.
    ///
    /// ConPTY casts the cell counts to `i16` and fails on zero, and the crate
    /// turns that failure into a panic.
    #[must_use]
    pub fn clamped(self) -> Self {
        Self {
            columns: self.columns.clamp(MIN_COLUMNS, MAX_COLUMNS),
            rows: self.rows.clamp(MIN_ROWS, MAX_ROWS),
            cell_width: self.cell_width.max(1),
            cell_height: self.cell_height.max(1),
        }
    }

    pub(crate) fn window_size(self) -> WindowSize {
        WindowSize {
            num_cols: self.columns,
            num_lines: self.rows,
            cell_width: self.cell_width,
            cell_height: self.cell_height,
        }
    }

    /// The size handed to the text-area-size formatter. The crate multiplies
    /// cells by cell size in `u16`, so the cell size is limited to keep the
    /// product representable.
    pub(crate) fn text_area_window_size(self) -> WindowSize {
        let size = self.clamped();
        WindowSize {
            cell_width: size.cell_width.min(u16::MAX / size.columns),
            cell_height: size.cell_height.min(u16::MAX / size.rows),
            ..size.window_size()
        }
    }
}

impl Dimensions for PaneSize {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.columns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_to_the_minimum() {
        let size = PaneSize {
            columns: 0,
            rows: 0,
            cell_width: 0,
            cell_height: 0,
        };
        assert_eq!(
            size.clamped(),
            PaneSize {
                columns: 2,
                rows: 1,
                cell_width: 1,
                cell_height: 1,
            }
        );
    }

    #[test]
    fn clamps_to_the_maximum() {
        let size = PaneSize::new(u16::MAX, u16::MAX);
        assert_eq!((size.columns, size.rows), (1000, 1000));
    }

    #[test]
    fn keeps_sizes_in_range() {
        let size = PaneSize::new(132, 40);
        assert_eq!((size.columns, size.rows), (132, 40));
        assert_eq!(size.clamped(), size);
    }

    #[test]
    fn text_area_size_cannot_overflow() {
        let size = PaneSize {
            columns: 1000,
            rows: 1000,
            cell_width: u16::MAX,
            cell_height: u16::MAX,
        };
        let window = size.text_area_window_size();
        assert!(window.num_cols.checked_mul(window.cell_width).is_some());
        assert!(window.num_lines.checked_mul(window.cell_height).is_some());
    }
}
