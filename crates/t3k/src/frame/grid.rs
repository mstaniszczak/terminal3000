//! The fixed grid of panes: 1, 2, 4 or 8 of them, a line apart, and with more
//! than one a line around the whole grid as well, so that every pane has all
//! four of its sides to mark it with. All in physical pixels.

use super::PixelRect;
use super::geometry::{CellMetrics, pane_grid};

/// Width of the lines between and around the panes.
pub const LINE: u32 = 1;

/// Columns and rows of the grid that holds `count` panes, or `None` if there is
/// no grid for that many.
pub fn shape(count: usize) -> Option<(u32, u32)> {
    match count {
        1 => Some((1, 1)),
        2 => Some((2, 1)),
        4 => Some((2, 2)),
        8 => Some((4, 2)),
        _ => None,
    }
}

/// The rectangles of `count` panes in a window of this size, row by row. One
/// pane is the whole window. A window too small for the lines gives empty panes.
/// An unsupported count is treated as one pane.
pub fn pane_rects(window: (u32, u32), count: usize, rects: &mut Vec<PixelRect>) {
    let (across, down) = shape(count).unwrap_or((1, 1));
    if across * down == 1 {
        pane_grid(window, 1, 1, LINE, rects);
        return;
    }
    let inner = (
        window.0.saturating_sub(2 * LINE),
        window.1.saturating_sub(2 * LINE),
    );
    pane_grid(inner, across, down, LINE, rects);
    for rect in rects {
        rect.x += LINE;
        rect.y += LINE;
    }
}

/// The client size in which each pane of a grid of `columns` x `rows` holds
/// `cells` columns and rows.
pub fn window_size(
    cell: CellMetrics,
    (columns, rows): (u32, u32),
    cells: (u32, u32),
) -> (u32, u32) {
    let (width, height) = cell.client_size(cells.0, cells.1);
    if columns * rows <= 1 {
        return (width, height);
    }
    // Between the panes and around them: one line more than panes.
    (
        columns * width + (columns + 1) * LINE,
        rows * height + (rows + 1) * LINE,
    )
}

/// The index of the pane under a point of the client area; `None` on a line or
/// outside the window.
pub fn pane_at(rects: impl IntoIterator<Item = PixelRect>, x: i32, y: i32) -> Option<usize> {
    let (x, y) = (i64::from(x), i64::from(y));
    let within = |value: i64, start: u32, length: u32| {
        (i64::from(start)..i64::from(start) + i64::from(length)).contains(&value)
    };
    rects
        .into_iter()
        .position(|rect| within(x, rect.x, rect.width) && within(y, rect.y, rect.height))
}

/// The pane `step` places after `focus` among `count`, wrapping around both ways.
pub fn cycle(focus: usize, count: usize, step: i32) -> usize {
    let count = i64::try_from(count.max(1)).unwrap_or(1);
    let at = i64::try_from(focus).unwrap_or(0);
    usize::try_from((at + i64::from(step)).rem_euclid(count)).unwrap_or(0)
}

/// The lines that surround `pane`, its corners included, as far as they lie in
/// the window.
pub fn highlight_lines(pane: PixelRect, window: (u32, u32)) -> [Option<PixelRect>; 4] {
    let left = pane.x.saturating_sub(LINE);
    let top = pane.y.saturating_sub(LINE);
    let right = pane.x.saturating_add(pane.width);
    let bottom = pane.y.saturating_add(pane.height);
    let clipped = |x: u32, y: u32, end_x: u32, end_y: u32| {
        let (end_x, end_y) = (end_x.min(window.0), end_y.min(window.1));
        (x < end_x && y < end_y).then(|| PixelRect {
            x,
            y,
            width: end_x - x,
            height: end_y - y,
        })
    };
    let outer_right = right.saturating_add(LINE);
    [
        // Above and below, over the corners.
        (pane.y >= LINE)
            .then(|| clipped(left, top, outer_right, pane.y))
            .flatten(),
        clipped(left, bottom, outer_right, bottom.saturating_add(LINE)),
        // Left and right, beside the pane only.
        (pane.x >= LINE)
            .then(|| clipped(left, pane.y, pane.x, bottom))
            .flatten(),
        clipped(right, pane.y, outer_right, bottom),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::geometry::{FontUnits, em_pixels};

    /// Cells of Cascadia Mono at 96 DPI: 9 x 18.
    fn cell() -> CellMetrics {
        let units = FontUnits {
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
        CellMetrics::new(units, em_pixels(11.0, 96), 96)
    }

    fn rects(window: (u32, u32), count: usize) -> Vec<PixelRect> {
        let mut rects = Vec::new();
        pane_rects(window, count, &mut rects);
        rects
    }

    fn pixels(rect: PixelRect) -> impl Iterator<Item = (u32, u32)> {
        (rect.y..rect.y + rect.height)
            .flat_map(move |y| (rect.x..rect.x + rect.width).map(move |x| (x, y)))
    }

    #[test]
    fn only_the_fixed_counts_have_a_grid() {
        for (count, expected) in [
            (0, None),
            (1, Some((1, 1))),
            (2, Some((2, 1))),
            (3, None),
            (4, Some((2, 2))),
            (8, Some((4, 2))),
            (16, None),
        ] {
            assert_eq!(shape(count), expected, "{count}");
        }
    }

    #[test]
    fn one_pane_is_the_whole_window() {
        assert_eq!(
            rects((101, 57), 1),
            [PixelRect {
                x: 0,
                y: 0,
                width: 101,
                height: 57
            }]
        );
    }

    /// Every pixel is in one pane or on a line, lines are one pixel wide, and
    /// the leftover pixels of a division go to the first panes.
    #[test]
    fn panes_and_lines_tile_the_window() {
        for count in [2, 4, 8] {
            for window in [(100, 61), (103, 64), (2161, 1083)] {
                let (across, down) = shape(count).expect("a grid");
                let rects = rects(window, count);
                assert_eq!(rects.len(), count);
                let inside: u64 = rects
                    .iter()
                    .map(|r| u64::from(r.width) * u64::from(r.height))
                    .sum();
                let width = u64::from(window.0 - (across + 1) * LINE);
                let height = u64::from(window.1 - (down + 1) * LINE);
                assert_eq!(inside, width * height, "{count} {window:?}");
                assert_eq!((rects[0].x, rects[0].y), (1, 1));
                let last = rects[count - 1];
                assert_eq!(
                    (last.x + last.width, last.y + last.height),
                    (window.0 - 1, window.1 - 1)
                );
                for row in rects.chunks(across as usize) {
                    assert!(row.windows(2).all(|p| p[0].x + p[0].width + 1 == p[1].x));
                    assert!(row.windows(2).all(|p| p[0].width >= p[1].width));
                    assert!(row.windows(2).all(|p| p[0].width - p[1].width <= 1));
                }
            }
        }
    }

    #[test]
    fn the_window_size_gives_every_pane_the_asked_cells() {
        let cell = cell();
        for count in [1, 2, 4, 8] {
            let size = window_size(cell, shape(count).expect("a grid"), (60, 30));
            for rect in rects(size, count) {
                assert_eq!((rect.width, rect.height), (540, 540), "{count}");
                assert_eq!(cell.grid(rect.width, rect.height), (60, 30));
            }
        }
        assert_eq!(window_size(cell, (4, 2), (60, 30)), (2165, 1083));
    }

    #[test]
    fn a_tiny_window_gives_empty_panes() {
        let sizes = |window| -> Vec<(u32, u32)> {
            rects(window, 8)
                .iter()
                .map(|rect| (rect.width, rect.height))
                .collect()
        };
        // No room beside the lines: nothing is left for any pane.
        for window in [(0, 0), (1, 1), (3, 2)] {
            assert_eq!(sizes(window), [(0, 0); 8], "{window:?}");
        }
        // Room in one direction only.
        assert_eq!(
            sizes((30, 3)),
            [(7, 0), (6, 0), (6, 0), (6, 0)].repeat(2),
            "{:?}",
            rects((30, 3), 8)
        );
        // The smallest panes: the leftover goes to the first ones.
        assert_eq!(sizes((11, 5)), [(2, 1), (2, 1), (1, 1), (1, 1)].repeat(2));
    }

    #[test]
    fn a_point_hits_the_pane_it_is_in() {
        let rects = rects((203, 103), 4);
        let at = |x, y| pane_at(rects.iter().copied(), x, y);
        assert_eq!(at(1, 1), Some(0));
        assert_eq!(at(100, 50), Some(0));
        // The lines between and around belong to no pane.
        assert_eq!(at(101, 10), None);
        assert_eq!(at(10, 51), None);
        assert_eq!(at(0, 10), None);
        assert_eq!(at(202, 10), None);
        assert_eq!(at(102, 1), Some(1));
        assert_eq!(at(1, 52), Some(2));
        assert_eq!(at(201, 101), Some(3));
        // Outside the window, as a captured mouse reports it.
        assert_eq!(at(-5, 10), None);
        assert_eq!(at(10, i32::MIN), None);
        assert_eq!(at(i32::MAX, i32::MAX), None);
    }

    #[test]
    fn focus_cycles_both_ways() {
        assert_eq!(cycle(0, 8, 1), 1);
        assert_eq!(cycle(7, 8, 1), 0);
        assert_eq!(cycle(0, 8, -1), 7);
        assert_eq!(cycle(3, 8, -11), 0);
        assert_eq!(cycle(0, 1, 1), 0);
        assert_eq!(cycle(0, 0, 5), 0);
        assert_eq!(cycle(1, 2, i32::MAX), 0);
    }

    /// The lines of a pane surround it completely, cover no pane and stay in the
    /// window.
    #[test]
    fn highlight_lines_surround_a_pane() {
        let window = (103, 63);
        for count in [2, 4, 8] {
            let rects = rects(window, count);
            for &pane in &rects {
                let lines: Vec<_> = highlight_lines(pane, window)
                    .into_iter()
                    .flatten()
                    .collect();
                let painted: Vec<_> = lines.iter().copied().flat_map(pixels).collect();
                let ring = 2 * (pane.width + 2) + 2 * pane.height;
                assert_eq!(painted.len() as u32, ring, "{count} {pane:?}");
                for &(x, y) in &painted {
                    assert!(x < window.0 && y < window.1);
                    let hit = pane_at(rects.iter().copied(), x as i32, y as i32);
                    assert_eq!(hit, None, "{count} {pane:?} at {x},{y}");
                }
            }
        }
        // Without a line around it, only what is inside the window is painted.
        let whole = PixelRect {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
        };
        assert!(highlight_lines(whole, (10, 10)).iter().all(Option::is_none));
    }
}
