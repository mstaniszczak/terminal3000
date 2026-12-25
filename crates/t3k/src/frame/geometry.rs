//! Pixel geometry: font design units to whole-pixel cells, grid to client area
//! and the fixed pane grid.

use super::PixelRect;

/// The parts of the font metrics that decide the cell, in design units.
#[derive(Debug, Clone, Copy)]
pub struct FontUnits {
    pub units_per_em: u16,
    pub advance: u32,
    pub ascent: u16,
    pub descent: u16,
    pub line_gap: i16,
    /// Relative to the baseline, positive upwards.
    pub underline_position: i16,
    pub underline_thickness: u16,
    pub strikeout_position: i16,
    pub strikeout_thickness: u16,
}

/// A horizontal line inside a cell, in pixels from its top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub top: u32,
    pub thickness: u32,
}

/// Size of one cell and what is drawn where inside it, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellMetrics {
    pub width: u32,
    pub height: u32,
    pub baseline: u32,
    pub underline: Line,
    pub strikeout: Line,
    /// Thickness of cursor outlines and bars.
    pub line_width: u32,
}

/// The em size in pixels of a size in points.
pub fn em_pixels(points: f32, dpi: u32) -> f32 {
    points * dpi as f32 / 72.0
}

impl CellMetrics {
    pub fn new(units: FontUnits, em: f32, dpi: u32) -> Self {
        let scale = em / f32::from(units.units_per_em.max(1));
        let gap = f32::from(units.line_gap.max(0));
        let line = (f32::from(units.ascent) + f32::from(units.descent) + gap) * scale;
        let height = line.ceil().max(1.0);
        let baseline = ((f32::from(units.ascent) + gap / 2.0) * scale + (height - line) / 2.0)
            .round()
            .max(0.0);
        let decoration = |position: i16, thickness: u16| {
            let thickness = (f32::from(thickness) * scale).round().clamp(1.0, height);
            let top = (baseline - f32::from(position) * scale)
                .round()
                .clamp(0.0, height - thickness);
            Line {
                top: top as u32,
                thickness: thickness as u32,
            }
        };
        Self {
            width: (units.advance as f32 * scale).round().max(1.0) as u32,
            height: height as u32,
            baseline: baseline as u32,
            underline: decoration(units.underline_position, units.underline_thickness),
            strikeout: decoration(units.strikeout_position, units.strikeout_thickness),
            line_width: (dpi / 96).max(1),
        }
    }

    /// The client size that holds `cols` x `rows` cells.
    pub fn client_size(&self, cols: u32, rows: u32) -> (u32, u32) {
        (cols * self.width, rows * self.height)
    }

    /// How many whole cells fit into an area, at least one and at most
    /// [`MAX_CELLS`] each way.
    pub fn grid(&self, width: u32, height: u32) -> (u16, u16) {
        let fit = |space: u32, cell: u32| (space / cell.max(1)).clamp(1, MAX_CELLS) as u16;
        (fit(width, self.width), fit(height, self.height))
    }
}

/// The part of a pane that its grid of `grid` columns and rows covers: the
/// whole cells, cut where the pane is smaller.
fn grid_extent(cell: &CellMetrics, pane: PixelRect, grid: (u16, u16)) -> (u32, u32) {
    let (cols, rows) = (u32::from(grid.0), u32::from(grid.1));
    (
        cols.saturating_mul(cell.width).min(pane.width),
        rows.saturating_mul(cell.height).min(pane.height),
    )
}

/// Where the cell at `(col, row)` is drawn, two columns wide if `wide`. Cut to
/// the grid as well as to the pane, so that nothing is painted into the margin,
/// which a partial redraw does not repaint. `None` if nothing of it is visible.
pub fn cell_rect(
    cell: &CellMetrics,
    pane: PixelRect,
    grid: (u16, u16),
    col: u16,
    row: u16,
    wide: bool,
) -> Option<PixelRect> {
    let (right, bottom) = grid_extent(cell, pane, grid);
    let left = u32::from(col).saturating_mul(cell.width);
    let top = u32::from(row).saturating_mul(cell.height);
    if left >= right || top >= bottom {
        return None;
    }
    let width = cell.width.saturating_mul(if wide { 2 } else { 1 });
    Some(PixelRect {
        x: pane.x.saturating_add(left),
        y: pane.y.saturating_add(top),
        width: width.min(right - left),
        height: cell.height.min(bottom - top),
    })
}

/// The strips of a pane that no cell covers: right of the grid, over the whole
/// height, and below it. With the cells they tile the pane.
pub fn grid_margins(
    cell: &CellMetrics,
    pane: PixelRect,
    grid: (u16, u16),
) -> [Option<PixelRect>; 2] {
    let (right, bottom) = grid_extent(cell, pane, grid);
    let strip = |x: u32, y: u32, width: u32, height: u32| {
        (width > 0 && height > 0).then_some(PixelRect {
            x: pane.x.saturating_add(x),
            y: pane.y.saturating_add(y),
            width,
            height,
        })
    };
    [
        strip(right, 0, pane.width - right, pane.height),
        strip(0, bottom, right, pane.height - bottom),
    ]
}

/// The cell a point of the window belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellHit {
    /// Always inside the grid: a point outside is moved to its edge.
    pub col: u16,
    pub row: u16,
    /// The point is in the left half of the cell, which decides where a
    /// selection starts and ends.
    pub left_half: bool,
    /// Pixels the point lies above the pane, and below it.
    pub above: u32,
    pub below: u32,
}

/// The cell of a grid of `grid` columns and rows under the point `(x, y)` of the
/// client area. A point beside the grid counts as the outer half of the nearest
/// cell.
pub fn cell_at(cell: &CellMetrics, pane: PixelRect, grid: (u16, u16), x: i32, y: i32) -> CellHit {
    let (width, height) = (cell.width.max(1), cell.height.max(1));
    let inside = |value: i32, start: u32| i64::from(value) - i64::from(start);
    let (x, y) = (inside(x, pane.x), inside(y, pane.y));
    let clamped = |value: i64| u32::try_from(value.max(0)).unwrap_or(u32::MAX);
    let last = |count: u16| u32::from(count.max(1)) - 1;

    let col = clamped(x) / width;
    let left_half = if col > last(grid.0) {
        false
    } else {
        x < 0 || clamped(x) % width < width.div_ceil(2)
    };
    let row = (clamped(y) / height).min(last(grid.1));
    CellHit {
        // Both fit: they are at most the last index of a `u16` count.
        col: col.min(last(grid.0)) as u16,
        row: row as u16,
        left_half,
        above: clamped(-y),
        below: clamped(y - i64::from(pane.height) + 1),
    }
}

/// Upper bound of columns and of rows of one pane.
pub const MAX_CELLS: u32 = 1000;

/// How much a glyph with this advance must shrink to fit into `room` pixels.
pub fn fit_scale(advance: f32, room: f32) -> f32 {
    if advance > room && advance > 0.0 {
        room / advance
    } else {
        1.0
    }
}

/// Splits a window into `across` x `down` panes, `gap` pixels apart, row by
/// row. Leftover pixels go to the first panes; a window too small for its
/// gaps yields empty panes.
pub fn pane_grid(window: (u32, u32), across: u32, down: u32, gap: u32, panes: &mut Vec<PixelRect>) {
    panes.clear();
    let split = |space: u32, parts: u32, index: u32| {
        let parts = parts.max(1);
        let usable = space.saturating_sub((parts - 1).saturating_mul(gap));
        let (size, extra) = (usable / parts, usable % parts);
        let start = index * (size + gap) + index.min(extra);
        (start.min(space), size + u32::from(index < extra))
    };
    for row in 0..down.max(1) {
        let (y, height) = split(window.1, down, row);
        for col in 0..across.max(1) {
            let (x, width) = split(window.0, across, col);
            panes.push(PixelRect {
                x,
                y,
                width,
                height,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The metrics of Cascadia Mono.
    const UNITS: FontUnits = FontUnits {
        units_per_em: 2048,
        advance: 1200,
        ascent: 1900,
        descent: 480,
        line_gap: 0,
        underline_position: -200,
        underline_thickness: 100,
        strikeout_position: 600,
        strikeout_thickness: 100,
    };

    #[test]
    fn cell_is_whole_pixels() {
        let cell = CellMetrics::new(UNITS, em_pixels(11.0, 96), 96);
        assert_eq!((cell.width, cell.height), (9, 18));
        assert!(cell.baseline < cell.height);
        assert_eq!(cell.line_width, 1);
        let doubled = CellMetrics::new(UNITS, em_pixels(11.0, 192), 192);
        assert_eq!((doubled.width, doubled.line_width), (17, 2));
    }

    #[test]
    fn decorations_stay_inside_the_cell() {
        let cell = CellMetrics::new(UNITS, em_pixels(11.0, 96), 96);
        assert!(cell.underline.top > cell.baseline - 1);
        assert!(cell.strikeout.top < cell.baseline);
        for line in [cell.underline, cell.strikeout] {
            assert!(line.thickness >= 1 && line.top + line.thickness <= cell.height);
        }
        let wild = FontUnits {
            underline_position: i16::MIN,
            strikeout_position: i16::MAX,
            underline_thickness: u16::MAX,
            ..UNITS
        };
        let cell = CellMetrics::new(wild, 14.0, 96);
        for line in [cell.underline, cell.strikeout] {
            assert!(line.top + line.thickness <= cell.height);
        }
    }

    #[test]
    fn grid_and_client_size_round_trip() {
        let cell = CellMetrics::new(UNITS, em_pixels(11.0, 96), 96);
        assert_eq!(cell.client_size(200, 60), (1800, 1080));
        assert_eq!(cell.grid(1800, 1080), (200, 60));
        assert_eq!(cell.grid(1808, 1097), (200, 60));
        assert_eq!(cell.grid(0, 5), (1, 1));
        assert_eq!(cell.grid(u32::MAX, u32::MAX), (1000, 1000));
    }

    /// Paints every cell and margin of a pane, counting the times each pixel of
    /// a surface somewhat larger than the pane is painted.
    fn coverage(pane: PixelRect, grid: (u16, u16), wide_every: u16) -> Vec<u8> {
        let cell = CellMetrics::new(UNITS, em_pixels(11.0, 96), 96);
        let surface = (80u32, 80u32);
        let mut painted = vec![0u8; (surface.0 * surface.1) as usize];
        let mut paint = |rect: PixelRect| {
            for y in rect.y..rect.y + rect.height {
                for x in rect.x..rect.x + rect.width {
                    painted[(y * surface.0 + x) as usize] += 1;
                }
            }
        };
        for row in 0..grid.1 {
            let mut col = 0;
            while col < grid.0 {
                let wide = wide_every != 0 && col % wide_every == 0;
                if let Some(rect) = cell_rect(&cell, pane, grid, col, row, wide) {
                    paint(rect);
                }
                col += if wide { 2 } else { 1 };
            }
        }
        grid_margins(&cell, pane, grid)
            .into_iter()
            .flatten()
            .for_each(paint);
        painted
    }

    /// Cells are 9 x 18 here. Also the regression test for a wide character in
    /// the last column, which painted into the margin.
    #[test]
    fn cells_and_margins_paint_every_pixel_of_a_pane_once() {
        let pane = PixelRect {
            x: 3,
            y: 5,
            width: 50,
            height: 60,
        };
        for grid in [(5, 3), (3, 1), (0, 0), (9, 9), (5, 0), (1, 1)] {
            for wide_every in [0, 1, 2, 3, 4] {
                for (index, &times) in coverage(pane, grid, wide_every).iter().enumerate() {
                    let (x, y) = (index as u32 % 80, index as u32 / 80);
                    let inside = (pane.x..pane.x + pane.width).contains(&x)
                        && (pane.y..pane.y + pane.height).contains(&y);
                    assert_eq!(
                        times,
                        u8::from(inside),
                        "{grid:?} wide {wide_every} at {x},{y}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_wide_cell_in_the_last_column_stops_at_the_grid() {
        let cell = CellMetrics::new(UNITS, em_pixels(11.0, 96), 96);
        let pane = PixelRect {
            x: 0,
            y: 0,
            width: 50,
            height: 60,
        };
        let last = cell_rect(&cell, pane, (5, 3), 4, 0, true).expect("visible");
        assert_eq!((last.x, last.width), (36, 9));
        assert_eq!(cell_rect(&cell, pane, (5, 3), 5, 0, false), None);
        assert_eq!(cell_rect(&cell, pane, (5, 3), 0, 3, false), None);
        assert_eq!(cell_rect(&cell, pane, (9, 9), 7, 0, false), None);
    }

    /// Cells are 9 x 18.
    #[test]
    fn a_point_is_mapped_to_a_cell_of_the_grid() {
        let cell = CellMetrics::new(UNITS, em_pixels(11.0, 96), 96);
        let pane = PixelRect {
            x: 10,
            y: 20,
            width: 100,
            height: 60,
        };
        let at = |x, y| {
            let hit = cell_at(&cell, pane, (5, 3), x, y);
            (hit.col, hit.row, hit.left_half, hit.above, hit.below)
        };
        assert_eq!(at(10, 20), (0, 0, true, 0, 0));
        assert_eq!(at(14, 37), (0, 0, true, 0, 0));
        assert_eq!(at(15, 38), (0, 1, false, 0, 0));
        assert_eq!(at(19, 20), (1, 0, true, 0, 0));
        // Right of the grid, inside the pane: the far side of the last cell.
        assert_eq!(at(56, 20), (4, 0, false, 0, 0));
        assert_eq!(at(5000, 20), (4, 0, false, 0, 0));
        // Left of and above the pane, as a captured mouse reports it.
        assert_eq!(at(-30, 19), (0, 0, true, 1, 0));
        assert_eq!(at(10, -20), (0, 0, true, 40, 0));
        // Below the grid but inside the pane, then below the pane.
        assert_eq!(at(10, 79), (0, 2, true, 0, 0));
        assert_eq!(at(10, 80), (0, 2, true, 0, 1));
        assert_eq!(at(10, 99), (0, 2, true, 0, 20));
        // Nothing overflows, and an empty grid has one cell.
        assert_eq!(at(i32::MIN, i32::MIN).0, 0);
        assert_eq!(at(i32::MAX, i32::MAX).1, 2);
        let hit = cell_at(&cell, pane, (0, 0), 500, 500);
        assert_eq!((hit.col, hit.row), (0, 0));
    }

    #[test]
    fn oversized_glyphs_shrink() {
        assert_eq!(fit_scale(9.0, 18.0), 1.0);
        assert_eq!(fit_scale(36.0, 18.0), 0.5);
        assert_eq!(fit_scale(0.0, 0.0), 1.0);
    }

    #[test]
    fn a_single_pane_is_the_window() {
        let mut panes = Vec::new();
        pane_grid((1800, 1080), 1, 1, 1, &mut panes);
        assert_eq!(
            panes,
            [PixelRect {
                x: 0,
                y: 0,
                width: 1800,
                height: 1080
            }]
        );
    }

    #[test]
    fn eight_panes_tile_the_window_with_separators() {
        let mut panes = Vec::new();
        pane_grid((1800, 1080), 4, 2, 1, &mut panes);
        assert_eq!(panes.len(), 8);
        for row in panes.chunks(4) {
            assert_eq!(row[0].x, 0);
            assert!(row.windows(2).all(|p| p[0].x + p[0].width + 1 == p[1].x));
            assert_eq!(row[3].x + row[3].width, 1800);
        }
        assert_eq!(panes[0].y + panes[0].height + 1, panes[4].y);
        assert_eq!(panes[4].y + panes[4].height, 1080);
    }

    #[test]
    fn a_tiny_window_does_not_underflow() {
        let mut panes = Vec::new();
        pane_grid((2, 0), 4, 2, 1, &mut panes);
        assert_eq!(panes.len(), 8);
        assert!(panes.iter().all(|p| p.x <= 2 && p.width <= 2));
    }
}
