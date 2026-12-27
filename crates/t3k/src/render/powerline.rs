//! The segment separators of shell prompts (U+E0B0 to U+E0BF), drawn from the
//! cell size like box drawing: they are private-use characters that most fonts
//! lack, and two segments must join without a seam. No Windows types: the result
//! is grey coverage written into an atlas slot, so a filled shape has no colour
//! fringe.

use super::boxdraw::{Canvas, diagonals, light_thickness};

/// The characters drawn here, whatever a font has for them.
pub fn covers(ch: char) -> bool {
    ('\u{E0B0}'..='\u{E0BF}').contains(&ch)
}

/// Heights at which the edge of a filled shape is taken in each row of pixels.
const SAMPLES: usize = 16;

/// Which way round a shape is drawn.
#[derive(Clone, Copy)]
struct Mirror {
    /// Left and right are swapped.
    x: bool,
    /// Top and bottom are swapped.
    y: bool,
}

const AS_IS: Mirror = Mirror { x: false, y: false };
const LEFT_RIGHT: Mirror = Mirror { x: true, y: false };
const UPSIDE_DOWN: Mirror = Mirror { x: false, y: true };
const BOTH: Mirror = Mirror { x: true, y: true };

/// Fills the shape that reaches from the left edge to `reach(y)` in the row at
/// height `y`, turned by `mirror`. The coverage across a pixel is exact, down it
/// is sampled.
fn fill(canvas: &mut Canvas<'_>, mirror: Mirror, reach: impl Fn(f32) -> f32) {
    let (width, height) = (canvas.width, canvas.height);
    for y in 0..height {
        let reaches: [f32; SAMPLES] =
            std::array::from_fn(|sample| reach(y as f32 + (sample as f32 + 0.5) / SAMPLES as f32));
        for x in 0..width {
            let covered: f32 = reaches
                .iter()
                .map(|reach| (reach - x as f32).clamp(0.0, 1.0))
                .sum();
            let coverage = (covered * 255.0 / SAMPLES as f32).round() as u8;
            canvas.set(
                if mirror.x { width - 1 - x } else { x },
                if mirror.y { height - 1 - y } else { y },
                coverage,
            );
        }
    }
}

/// A filled shape whose flat side is a whole column of pixels, so that it joins
/// the cell beside it; `bulge` is how far it goes on from there, from 0 to 1.
fn pointed(canvas: &mut Canvas<'_>, mirror: Mirror, bulge: impl Fn(f32) -> f32) {
    let height = canvas.height as f32;
    let beyond = canvas.width.saturating_sub(1) as f32;
    // From -1 at the top to 1 at the bottom.
    fill(canvas, mirror, |y| {
        1.0 + beyond * bulge((2.0 * y - height) / height)
    });
}

/// Half of the cell, cut from corner to corner; as it is, the lower left one.
/// The column and the row at its two straight sides are whole.
fn slant(canvas: &mut Canvas<'_>, mirror: Mirror) {
    let beyond = canvas.width.saturating_sub(1) as f32;
    let fall = canvas.height.saturating_sub(1).max(1) as f32;
    fill(canvas, mirror, |y| 1.0 + beyond * (y / fall).min(1.0));
}

/// The distance of `point` from the straight line between `from` and `to`.
fn to_segment(point: (f32, f32), from: (f32, f32), to: (f32, f32)) -> f32 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let (px, py) = (point.0 - from.0, point.1 - from.1);
    let share = ((px * dx + py * dy) / (dx * dx + dy * dy).max(f32::EPSILON)).clamp(0.0, 1.0);
    (px - share * dx).hypot(py - share * dy)
}

/// Two lines from the corners on one side to the middle of the other; as it is,
/// pointing right.
fn chevron(canvas: &mut Canvas<'_>, mirror: Mirror) {
    let thickness = light_thickness(canvas.width);
    let (width, height) = (canvas.width as f32, canvas.height as f32);
    // The point of the line lies inside the cell, not cut in half by its edge.
    let tip = (width - thickness as f32 / 2.0, height / 2.0);
    canvas.stroke(thickness, |x, y| {
        let point = (if mirror.x { width - x } else { x }, y);
        to_segment(point, (0.0, 0.0), tip).min(to_segment(point, tip, (0.0, height)))
    });
}

/// The outline of half an ellipse that is as high as the cell; as it is, bulging
/// to the right.
fn bow(canvas: &mut Canvas<'_>, mirror: Mirror) {
    let thickness = light_thickness(canvas.width);
    let half = thickness as f32 / 2.0;
    let (width, height) = (canvas.width as f32, canvas.height as f32);
    let rx = (width - half).max(0.5);
    let ry = (height / 2.0 - half).max(0.5);
    canvas.stroke(thickness, |x, y| {
        let u = if mirror.x { width - x } else { x };
        let v = y - height / 2.0;
        // A first-order distance from the ellipse, exact enough near it.
        let radial = (u / rx).hypot(v / ry);
        let slope = (u / (rx * rx)).hypot(v / (ry * ry));
        if slope > 0.0 {
            (radial * (radial - 1.0) / slope).abs()
        } else {
            rx.min(ry)
        }
    });
}

/// Draws `ch` into `slot`, a BGRA buffer of one cell of `width` x `height`
/// pixels. Characters that [`covers`] does not name leave it as it is.
pub fn draw(ch: char, slot: &mut [u8], width: u32, height: u32) {
    let canvas = &mut Canvas {
        slot,
        width,
        height,
    };
    let triangle = |t: f32| 1.0 - t.abs();
    let circle = |t: f32| (1.0 - t * t).max(0.0).sqrt();
    let light = light_thickness(width);
    match ch {
        '\u{E0B0}' => pointed(canvas, AS_IS, triangle),
        '\u{E0B1}' => chevron(canvas, AS_IS),
        '\u{E0B2}' => pointed(canvas, LEFT_RIGHT, triangle),
        '\u{E0B3}' => chevron(canvas, LEFT_RIGHT),
        '\u{E0B4}' => pointed(canvas, AS_IS, circle),
        '\u{E0B5}' => bow(canvas, AS_IS),
        '\u{E0B6}' => pointed(canvas, LEFT_RIGHT, circle),
        '\u{E0B7}' => bow(canvas, LEFT_RIGHT),
        '\u{E0B8}' => slant(canvas, AS_IS),
        '\u{E0BA}' => slant(canvas, LEFT_RIGHT),
        '\u{E0BC}' => slant(canvas, UPSIDE_DOWN),
        '\u{E0BE}' => slant(canvas, BOTH),
        // The thin ones between the slants are the diagonals of box drawing.
        '\u{E0B9}' | '\u{E0BF}' => diagonals(canvas, false, true, light),
        '\u{E0BB}' | '\u{E0BD}' => diagonals(canvas, true, false, light),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cells of Cascadia Mono at 100, 125, 150, 200 and 300 %, and odd shapes.
    const SIZES: [(u32, u32); 9] = [
        (9, 18),
        (11, 22),
        (13, 27),
        (17, 35),
        (26, 52),
        (8, 17),
        (10, 21),
        (5, 9),
        (7, 19),
    ];

    /// The coverage of a character, one byte per pixel.
    struct Cell {
        pixels: Vec<u8>,
        width: u32,
        height: u32,
    }

    impl Cell {
        fn new(ch: char, (width, height): (u32, u32)) -> Self {
            let mut slot = vec![0; (width * height * 4) as usize];
            draw(ch, &mut slot, width, height);
            // Grey coverage: no channel differs, so no colour can fringe.
            assert!(
                slot.chunks(4)
                    .all(|pixel| pixel.iter().all(|&value| value == pixel[0]))
            );
            Self {
                pixels: slot.chunks(4).map(|pixel| pixel[3]).collect(),
                width,
                height,
            }
        }

        fn at(&self, x: u32, y: u32) -> u8 {
            self.pixels[(y * self.width + x) as usize]
        }

        fn column(&self, x: u32) -> Vec<u8> {
            (0..self.height).map(|y| self.at(x, y)).collect()
        }

        fn row(&self, y: u32) -> Vec<u8> {
            (0..self.width).map(|x| self.at(x, y)).collect()
        }

        /// The pixels with left and right swapped, then top and bottom.
        fn mirrored(&self, x: bool, y: bool) -> Vec<u8> {
            (0..self.height)
                .flat_map(|row| (0..self.width).map(move |col| (col, row)))
                .map(|(col, row)| {
                    self.at(
                        if x { self.width - 1 - col } else { col },
                        if y { self.height - 1 - row } else { row },
                    )
                })
                .collect()
        }
    }

    fn full(line: &[u8]) -> bool {
        line.iter().all(|&value| value == 0xFF)
    }

    #[test]
    fn the_triangle_covers_its_flat_side_and_ends_in_one_point() {
        for size @ (width, height) in SIZES {
            let cell = Cell::new('\u{E0B0}', size);
            assert!(full(&cell.column(0)), "{size:?}");
            // One run of pixels around the middle, none of them whole.
            let tip = cell.column(width - 1);
            let inked: Vec<u32> = (0..height).filter(|&y| tip[y as usize] > 0).collect();
            let (first, last) = (inked[0], inked[inked.len() - 1]);
            assert_eq!(last - first + 1, inked.len() as u32, "{size:?}");
            assert_eq!(first, height - 1 - last, "{size:?}");
            assert!(first <= (height - 1) / 2 && last >= height / 2, "{size:?}");
            assert!(inked.len() as u32 <= height / (width - 1) + 2, "{size:?}");
            assert!(tip.iter().all(|&value| value < 0xFF), "{size:?}");
            // Narrower from column to column.
            let ink = |x| cell.column(x).iter().map(|&v| u32::from(v)).sum::<u32>();
            assert!((1..width).all(|x| ink(x) < ink(x - 1)), "{size:?}");
        }
    }

    /// The edge is where the straight line says, not a pixel beside it.
    #[test]
    fn the_triangle_and_the_slant_have_their_edges_in_place() {
        // 9 x 18: the edge runs from (1, 0) to (9, 9), so in row 4 it goes from
        // inside column 4 to inside column 5, at 5 in the middle.
        let cell = Cell::new('\u{E0B0}', (9, 18));
        assert_eq!(cell.row(4), [255, 255, 255, 255, 227, 28, 0, 0, 0]);
        let row = cell.row(8);
        assert!(row[..8].iter().all(|&value| value == 0xFF), "{row:?}");
        assert!((64..192).contains(&row[8]), "{row:?}");
        // The slant runs from (1, 0) to (9, 17), so in row 8 it crosses from
        // column 4 into column 5.
        let cell = Cell::new('\u{E0B8}', (9, 18));
        assert_eq!(cell.row(8), [255, 255, 255, 255, 240, 15, 0, 0, 0]);
    }

    #[test]
    fn the_shapes_mirror_each_other() {
        // Left and right, then top and bottom.
        let pairs = [
            ('\u{E0B0}', '\u{E0B2}', true, false),
            ('\u{E0B0}', '\u{E0B0}', false, true),
            ('\u{E0B1}', '\u{E0B3}', true, false),
            ('\u{E0B1}', '\u{E0B1}', false, true),
            ('\u{E0B4}', '\u{E0B6}', true, false),
            ('\u{E0B4}', '\u{E0B4}', false, true),
            ('\u{E0B5}', '\u{E0B7}', true, false),
            ('\u{E0B5}', '\u{E0B5}', false, true),
            ('\u{E0B8}', '\u{E0BA}', true, false),
            ('\u{E0B8}', '\u{E0BC}', false, true),
            ('\u{E0B8}', '\u{E0BE}', true, true),
            ('\u{E0B9}', '\u{E0BB}', true, false),
            // The same line under two numbers.
            ('\u{E0B9}', '\u{E0BF}', false, false),
            ('\u{E0BB}', '\u{E0BD}', false, false),
        ];
        for size in SIZES {
            for (one, other, x, y) in pairs {
                assert_eq!(
                    Cell::new(one, size).mirrored(x, y),
                    Cell::new(other, size).pixels,
                    "{one:?} and {other:?} at {size:?}"
                );
            }
        }
    }

    #[test]
    fn the_half_circle_touches_top_bottom_and_its_flat_side() {
        for size @ (width, height) in SIZES {
            let cell = Cell::new('\u{E0B4}', size);
            assert!(full(&cell.column(0)), "{size:?}");
            assert!(cell.at(1, 0) > 0 && cell.at(1, height - 1) > 0, "{size:?}");
            // Round: the corners away from the flat side stay empty, the middle
            // reaches the other edge.
            assert_eq!(cell.at(width - 1, 0), 0, "{size:?}");
            assert_eq!(cell.at(width - 1, height - 1), 0, "{size:?}");
            assert!(cell.at(width - 1, height / 2) > 192, "{size:?}");
            // Fuller than the triangle.
            let ink = |cell: &Cell| cell.pixels.iter().map(|&v| u32::from(v)).sum::<u32>();
            assert!(ink(&cell) > ink(&Cell::new('\u{E0B0}', size)), "{size:?}");
        }
    }

    #[test]
    fn the_outlines_are_lines_that_reach_the_edges() {
        for size @ (width, height) in SIZES {
            for ch in ['\u{E0B1}', '\u{E0B5}'] {
                let cell = Cell::new(ch, size);
                let inked = |line: Vec<u8>| line.iter().any(|&value| value > 0);
                assert!(inked(cell.row(0)), "{ch:?} {size:?}");
                assert!(inked(cell.row(height - 1)), "{ch:?} {size:?}");
                assert!(cell.at(width - 1, height / 2) > 128, "{ch:?} {size:?}");
                // Hollow.
                assert_eq!(cell.at(0, height / 2), 0, "{ch:?} {size:?}");
            }
        }
    }

    /// As thick as the light lines of box drawing: one pixel in a narrow cell,
    /// two in a wider one.
    #[test]
    fn the_outlines_are_as_thick_as_light_lines() {
        for (size, expected) in [((9, 18), 1.0), ((17, 35), 2.0), ((26, 52), 3.0)] {
            let cell = Cell::new('\u{E0B5}', size);
            // Across the point of the bow, where the line runs upright.
            let ink: u32 = cell.row(size.1 / 2).iter().map(|&v| u32::from(v)).sum();
            let pixels = ink as f32 / 255.0;
            assert!((pixels - expected).abs() < 0.2, "{pixels} at {size:?}");
        }
    }

    /// The chevron is a light line too: its row is as wide as the slope makes
    /// a line of that thickness, not a pixel more.
    #[test]
    fn the_chevron_is_as_thick_as_a_light_line() {
        let cell = Cell::new('\u{E0B1}', (9, 18));
        assert_eq!(cell.row(4), [0, 0, 0, 116, 209, 23, 0, 0, 0]);
        let cell = Cell::new('\u{E0B1}', (17, 35));
        assert_eq!(cell.row(4)[..7], [0, 0, 79, 255, 255, 122, 0]);
    }

    /// U+E0B9 and U+E0BF fall from the left to the right, U+E0BB and U+E0BD
    /// rise.
    #[test]
    fn the_thin_slants_run_the_way_of_their_filled_ones() {
        for size @ (width, height) in SIZES {
            let (right, bottom) = (width - 1, height - 1);
            for (ch, inked, empty) in [
                (
                    '\u{E0B9}',
                    [(0, 0), (right, bottom)],
                    [(right, 0), (0, bottom)],
                ),
                (
                    '\u{E0BF}',
                    [(0, 0), (right, bottom)],
                    [(right, 0), (0, bottom)],
                ),
                (
                    '\u{E0BB}',
                    [(right, 0), (0, bottom)],
                    [(0, 0), (right, bottom)],
                ),
                (
                    '\u{E0BD}',
                    [(right, 0), (0, bottom)],
                    [(0, 0), (right, bottom)],
                ),
            ] {
                let cell = Cell::new(ch, size);
                for (x, y) in inked {
                    assert!(cell.at(x, y) > 0, "{ch:?} {size:?} at {x}, {y}");
                }
                for (x, y) in empty {
                    assert_eq!(cell.at(x, y), 0, "{ch:?} {size:?} at {x}, {y}");
                }
            }
        }
    }

    #[test]
    fn the_slants_fill_their_two_straight_sides() {
        for size @ (width, height) in SIZES {
            let (right, bottom) = (width - 1, height - 1);
            // The column and the row that are whole, and the corner left empty.
            for (ch, x, y, empty) in [
                ('\u{E0B8}', 0, bottom, (right, 0)),
                ('\u{E0BA}', right, bottom, (0, 0)),
                ('\u{E0BC}', 0, 0, (right, bottom)),
                ('\u{E0BE}', right, 0, (0, bottom)),
            ] {
                let cell = Cell::new(ch, size);
                assert!(full(&cell.column(x)), "{ch:?} {size:?}");
                assert!(full(&cell.row(y)), "{ch:?} {size:?}");
                assert_eq!(cell.at(empty.0, empty.1), 0, "{ch:?} {size:?}");
            }
        }
    }

    #[test]
    fn every_character_draws_inside_its_cell_and_degenerate_cells_do_not_panic() {
        for code in 0xE0B0..=0xE0BF {
            let ch = char::from_u32(code).expect("a character");
            assert!(covers(ch));
            for (width, height) in SIZES.into_iter().chain([(1, 1), (2, 3), (1, 20), (20, 1)]) {
                let end = (width * height * 4) as usize;
                let mut slot = vec![0; end + 64];
                draw(ch, &mut slot, width, height);
                assert!(slot[..end].iter().any(|&value| value > 0), "{code:#X}");
                assert!(slot[end..].iter().all(|&value| value == 0), "{code:#X}");
            }
            draw(ch, &mut [], 0, 0);
            draw(ch, &mut [0; 3], 9, 18);
        }
        // The branch and padlock symbols before them and the icons after them
        // are left to the fonts.
        assert!(!covers('\u{E0A0}') && !covers('\u{E0AF}') && !covers('\u{E0C0}'));
        let mut slot = [0; 4];
        draw('a', &mut slot, 1, 1);
        assert_eq!(slot, [0; 4]);
    }
}
