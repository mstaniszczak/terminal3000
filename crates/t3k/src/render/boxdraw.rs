//! Box drawing and block elements (U+2500 to U+259F), drawn from the cell size
//! instead of a font, so that neighbouring cells join at every size. No Windows
//! types: the result is coverage written into an atlas slot.

/// The characters drawn here.
pub fn covers(ch: char) -> bool {
    ('\u{2500}'..='\u{259F}').contains(&ch)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Weight {
    None,
    Light,
    Heavy,
    Double,
}

/// A half-open range of pixels across or along a line.
type Span = (u32, u32);

/// The one or two strokes of a line of `weight` across `length` pixels, centred;
/// `light` is the thickness of a light line.
fn strokes(weight: Weight, length: u32, light: u32) -> [Option<Span>; 2] {
    let span = |start: u32, thickness: u32| Some((start, start + thickness));
    let centred = |thickness: u32| span(length.saturating_sub(thickness) / 2, thickness);
    match weight {
        Weight::None => [None, None],
        Weight::Light => [centred(light), None],
        // The same amount more on both sides of the light line.
        Weight::Heavy => [centred(light + 2 * (light / 2).max(1)), None],
        // Two light strokes with the place of a light line free between them.
        Weight::Double => {
            let middle = length.saturating_sub(light) / 2;
            [
                span(middle.saturating_sub(light), light),
                span(middle + light, light),
            ]
        }
    }
}

/// Thickness of a light line in a cell of this width.
pub(super) fn light_thickness(width: u32) -> u32 {
    ((width + 4) / 8).max(1)
}

pub(super) struct Canvas<'a> {
    /// BGRA, `width` x `height`.
    pub slot: &'a mut [u8],
    pub width: u32,
    pub height: u32,
}

impl Canvas<'_> {
    /// Raises the coverage of one pixel; all channels alike, as grey coverage.
    pub fn set(&mut self, x: u32, y: u32, coverage: u8) {
        if x >= self.width || y >= self.height {
            return;
        }
        let at = (y as usize * self.width as usize + x as usize) * 4;
        if let Some(pixel) = self.slot.get_mut(at..at + 4) {
            for channel in pixel {
                *channel = (*channel).max(coverage);
            }
        }
    }

    /// Raises the coverage of a rectangle of whole pixels.
    pub fn fill(&mut self, x: Span, y: Span, coverage: u8) {
        for row in y.0..y.1.min(self.height) {
            for col in x.0..x.1.min(self.width) {
                self.set(col, row, coverage);
            }
        }
    }

    /// Covers every pixel by how far its centre is from a shape of thickness
    /// `thickness`: `distance` is from the middle of the line.
    pub fn stroke(&mut self, thickness: u32, distance: impl Fn(f32, f32) -> f32) {
        let reach = thickness as f32 / 2.0 + 0.5;
        for y in 0..self.height {
            for x in 0..self.width {
                let covered = (reach - distance(x as f32 + 0.5, y as f32 + 0.5)).clamp(0.0, 1.0);
                if covered > 0.0 {
                    self.set(x, y, (covered * 255.0).round() as u8);
                }
            }
        }
    }
}

/// The weights of the arms from the centre of U+2500 to U+257F: up, right,
/// down, left; `.` none, `l` light, `h` heavy, `d` double. Dashes, arcs and
/// diagonals have none and are drawn on their own. Derived from the character
/// names in the Unicode Character Database.
#[rustfmt::skip]
const ARMS: [&[u8; 4]; 128] = [
    b".l.l", b".h.h", b"l.l.", b"h.h.", b"....", b"....", b"....", b"....", // U+2500
    b"....", b"....", b"....", b"....", b".ll.", b".hl.", b".lh.", b".hh.", // U+2508
    b"..ll", b"..lh", b"..hl", b"..hh", b"ll..", b"lh..", b"hl..", b"hh..", // U+2510
    b"l..l", b"l..h", b"h..l", b"h..h", b"lll.", b"lhl.", b"hll.", b"llh.", // U+2518
    b"hlh.", b"hhl.", b"lhh.", b"hhh.", b"l.ll", b"l.lh", b"h.ll", b"l.hl", // U+2520
    b"h.hl", b"h.lh", b"l.hh", b"h.hh", b".lll", b".llh", b".hll", b".hlh", // U+2528
    b".lhl", b".lhh", b".hhl", b".hhh", b"ll.l", b"ll.h", b"lh.l", b"lh.h", // U+2530
    b"hl.l", b"hl.h", b"hh.l", b"hh.h", b"llll", b"lllh", b"lhll", b"lhlh", // U+2538
    b"hlll", b"llhl", b"hlhl", b"hllh", b"hhll", b"llhh", b"lhhl", b"hhlh", // U+2540
    b"lhhh", b"hlhh", b"hhhl", b"hhhh", b"....", b"....", b"....", b"....", // U+2548
    b".d.d", b"d.d.", b".dl.", b".ld.", b".dd.", b"..ld", b"..dl", b"..dd", // U+2550
    b"ld..", b"dl..", b"dd..", b"l..d", b"d..l", b"d..d", b"ldl.", b"dld.", // U+2558
    b"ddd.", b"l.ld", b"d.dl", b"d.dd", b".dld", b".ldl", b".ddd", b"ld.d", // U+2560
    b"dl.l", b"dd.d", b"ldld", b"dldl", b"dddd", b"....", b"....", b"....", // U+2568
    b"....", b"....", b"....", b"....", b"...l", b"l...", b".l..", b"..l.", // U+2570
    b"...h", b"h...", b".h..", b"..h.", b".h.l", b"l.h.", b".l.h", b"h.l.", // U+2578
];

fn weight(code: u8) -> Weight {
    match code {
        b'l' => Weight::Light,
        b'h' => Weight::Heavy,
        b'd' => Weight::Double,
        _ => Weight::None,
    }
}

/// One arm of a joint: from the centre of the cell to one of its edges.
struct Arm {
    vertical: bool,
    /// Towards the right or the bottom edge.
    forward: bool,
    weight: Weight,
    /// The arm that continues this one on the other side of the centre.
    opposite: Weight,
    /// The crossing arms: left and right of a vertical arm, up and down of a
    /// horizontal one.
    before: Weight,
    after: Weight,
}

/// Draws an arm, ending each of its strokes where the crossing lines are.
fn arm(canvas: &mut Canvas<'_>, arm: &Arm, light: u32) {
    let (along, across) = if arm.vertical {
        (canvas.height, canvas.width)
    } else {
        (canvas.width, canvas.height)
    };
    let widest = |a: Weight, b: Weight| {
        [Weight::Double, Weight::Heavy, Weight::Light]
            .into_iter()
            .find(|&weight| a == weight || b == weight)
            .unwrap_or(Weight::None)
    };
    for (index, stroke) in strokes(arm.weight, across, light).into_iter().enumerate() {
        let Some(stroke) = stroke else {
            continue;
        };
        let crossing = widest(arm.before, arm.after);
        let lines = strokes(crossing, along, light);
        // Of a double crossing line, the stroke this arm reaches first coming
        // from its edge, and the one behind it.
        let (near, far) = if arm.forward {
            (lines[1], lines[0])
        } else {
            (lines[0], lines[1])
        };
        let join = if arm.weight == Weight::Double {
            // The crossing arm on the side of this stroke, and the other one.
            let (same, other) = if index == 0 {
                (arm.before, arm.after)
            } else {
                (arm.after, arm.before)
            };
            if same == Weight::Double {
                near
            } else if other == Weight::Double {
                far
            } else {
                lines[0]
            }
        } else if arm.opposite != Weight::None {
            // A line that goes through meets its other half in the middle.
            None
        } else if crossing == Weight::Double {
            if arm.before == arm.after { near } else { far }
        } else {
            lines[0]
        };
        let span = if arm.forward {
            (join.map_or(along / 2, |line| line.0), along)
        } else {
            (0, join.map_or(along - along / 2, |line| line.1))
        };
        if arm.vertical {
            canvas.fill(stroke, span, 0xFF);
        } else {
            canvas.fill(span, stroke, 0xFF);
        }
    }
}

fn joint(canvas: &mut Canvas<'_>, arms: &[u8; 4], light: u32) {
    let [up, right, down, left] = arms.map(weight);
    let halves = [
        (true, false, up, down, left, right),
        (false, true, right, left, up, down),
        (true, true, down, up, left, right),
        (false, false, left, right, up, down),
    ];
    for (vertical, forward, weight, opposite, before, after) in halves {
        let half = Arm {
            vertical,
            forward,
            weight,
            opposite,
            before,
            after,
        };
        arm(canvas, &half, light);
    }
}

/// `count` dashes with equal gaps, so that the pattern goes on into the next cell.
fn dashes(canvas: &mut Canvas<'_>, vertical: bool, weight: Weight, count: u32, light: u32) {
    let (along, across) = if vertical {
        (canvas.height, canvas.width)
    } else {
        (canvas.width, canvas.height)
    };
    let [Some(stroke), _] = strokes(weight, across, light) else {
        return;
    };
    let gap = (along / (count * 3)).max(1);
    for index in 0..count {
        let start = index * along / count;
        let end = (index + 1) * along / count;
        let span = (start, end.saturating_sub(gap).max(start + 1));
        if vertical {
            canvas.fill(stroke, span, 0xFF);
        } else {
            canvas.fill(span, stroke, 0xFF);
        }
    }
}

/// A rounded corner between a horizontal line towards the side `right` and a
/// vertical one towards the side `down`.
fn arc(canvas: &mut Canvas<'_>, right: bool, down: bool, light: u32) {
    let (width, height) = (canvas.width, canvas.height);
    let [Some(column), _] = strokes(Weight::Light, width, light) else {
        return;
    };
    let [Some(row), _] = strokes(Weight::Light, height, light) else {
        return;
    };
    let middle = |span: Span| (span.0 + span.1) as f32 / 2.0;
    let (line_x, line_y) = (middle(column), middle(row));
    // The same for all four, and ending a pixel before the edges, where the
    // straight part must look like the line it joins.
    let radius = (line_x
        .min(width as f32 - line_x)
        .min(line_y)
        .min(height as f32 - line_y)
        - 0.5)
        .max(0.0);
    let sign = |forward: bool| if forward { 1.0 } else { -1.0 };
    let (sx, sy) = (sign(right), sign(down));
    let (centre_x, centre_y) = (line_x + sx * radius, line_y + sy * radius);
    canvas.stroke(light, |x, y| {
        // Negative towards the corner, seen from the centre of the circle.
        let (u, v) = ((x - centre_x) * sx, (y - centre_y) * sy);
        match (u < 0.0, v < 0.0) {
            (true, true) => (u.hypot(v) - radius).abs(),
            (false, true) => (y - line_y).abs(),
            (true, false) => (x - line_x).abs(),
            (false, false) => f32::INFINITY,
        }
    });
}

/// Lines from corner to corner: `rising` from bottom left, `falling` from top
/// left.
pub(super) fn diagonals(canvas: &mut Canvas<'_>, rising: bool, falling: bool, light: u32) {
    let (w, h) = (canvas.width as f32, canvas.height as f32);
    let length = w.hypot(h).max(1.0);
    canvas.stroke(light, |x, y| {
        let up = if rising {
            (h * x + w * y - w * h).abs() / length
        } else {
            f32::INFINITY
        };
        let down = if falling {
            (h * x - w * y).abs() / length
        } else {
            f32::INFINITY
        };
        up.min(down)
    });
}

/// `parts` eighths of `length`, rounded, at least one pixel.
fn eighths(length: u32, parts: u32) -> u32 {
    ((length * parts + 4) / 8).clamp(1, length.max(1))
}

/// U+2580 to U+259F.
fn block(canvas: &mut Canvas<'_>, code: u32) {
    let (width, height) = (canvas.width, canvas.height);
    let (all_x, all_y) = ((0, width), (0, height));
    // Where the halves meet, the same for every half and quadrant.
    let middle_x = eighths(width, 4);
    let middle_y = height.saturating_sub(eighths(height, 4));
    match code {
        0x2580 => canvas.fill(all_x, (0, middle_y), 0xFF),
        0x2581..=0x2588 => {
            let rows = eighths(height, code - 0x2580);
            canvas.fill(all_x, (height.saturating_sub(rows), height), 0xFF);
        }
        0x2589..=0x258F => canvas.fill((0, eighths(width, 0x2590 - code)), all_y, 0xFF),
        0x2590 => canvas.fill((middle_x, width), all_y, 0xFF),
        // Shades as even coverage: a dot pattern would break between cells.
        0x2591 => canvas.fill(all_x, all_y, 0x40),
        0x2592 => canvas.fill(all_x, all_y, 0x80),
        0x2593 => canvas.fill(all_x, all_y, 0xBF),
        0x2594 => canvas.fill(all_x, (0, eighths(height, 1)), 0xFF),
        0x2595 => canvas.fill(
            (width.saturating_sub(eighths(width, 1)), width),
            all_y,
            0xFF,
        ),
        _ => {
            // Which of upper left, upper right, lower left, lower right.
            let quadrants: u8 = match code {
                0x2596 => 0b0010,
                0x2597 => 0b0001,
                0x2598 => 0b1000,
                0x2599 => 0b1011,
                0x259A => 0b1001,
                0x259B => 0b1110,
                0x259C => 0b1101,
                0x259D => 0b0100,
                0x259E => 0b0110,
                0x259F => 0b0111,
                _ => 0,
            };
            let (left, right) = ((0, middle_x), (middle_x, width));
            let (upper, lower) = ((0, middle_y), (middle_y, height));
            for (bit, x, y) in [
                (0b1000, left, upper),
                (0b0100, right, upper),
                (0b0010, left, lower),
                (0b0001, right, lower),
            ] {
                if quadrants & bit != 0 {
                    canvas.fill(x, y, 0xFF);
                }
            }
        }
    }
}

/// Draws `ch` into `slot`, a BGRA buffer of one cell of `width` x `height`
/// pixels. Characters that [`covers`] does not name leave it as it is.
pub fn draw(ch: char, slot: &mut [u8], width: u32, height: u32) {
    if !covers(ch) {
        return;
    }
    let canvas = &mut Canvas {
        slot,
        width,
        height,
    };
    let light = light_thickness(width);
    let code = u32::from(ch);
    let heavy_if_odd = if code & 1 == 0 {
        Weight::Light
    } else {
        Weight::Heavy
    };
    match code {
        // Horizontal and vertical ones take turns, light before heavy.
        0x2504..=0x250B => {
            let count = if code < 0x2508 { 3 } else { 4 };
            dashes(canvas, code & 2 != 0, heavy_if_odd, count, light);
        }
        0x254C..=0x254F => dashes(canvas, code & 2 != 0, heavy_if_odd, 2, light),
        0x256D => arc(canvas, true, true, light),
        0x256E => arc(canvas, false, true, light),
        0x256F => arc(canvas, false, false, light),
        0x2570 => arc(canvas, true, false, light),
        0x2571 => diagonals(canvas, true, false, light),
        0x2572 => diagonals(canvas, false, true, light),
        0x2573 => diagonals(canvas, true, true, light),
        0x2500..=0x257F => {
            if let Some(arms) = ARMS.get((code - 0x2500) as usize) {
                joint(canvas, arms, light);
            }
        }
        _ => block(canvas, code),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cells of Cascadia Mono at 100, 125, 150, 200 and 300 %, and odd shapes.
    const SIZES: [(u32, u32); 8] = [
        (9, 18),
        (11, 22),
        (13, 27),
        (17, 35),
        (26, 52),
        (8, 17),
        (10, 21),
        (5, 9),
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
            Self {
                pixels: slot.chunks(4).map(|pixel| pixel[3]).collect(),
                width,
                height,
            }
        }

        fn at(&self, x: u32, y: u32) -> u8 {
            self.pixels[(y * self.width + x) as usize]
        }

        /// The pixels of one edge: up, right, down, left.
        fn edge(&self, side: usize) -> Vec<u8> {
            let (w, h) = (self.width, self.height);
            match side {
                0 => (0..w).map(|x| self.at(x, 0)).collect(),
                1 => (0..h).map(|y| self.at(w - 1, y)).collect(),
                2 => (0..w).map(|x| self.at(x, h - 1)).collect(),
                _ => (0..h).map(|y| self.at(0, y)).collect(),
            }
        }

        fn drawn(&self) -> Vec<bool> {
            self.pixels.iter().map(|&value| value != 0).collect()
        }
    }

    /// Every arm of every character ends at its edge exactly as the straight
    /// line of its weight does, so any two that belong together join; an edge
    /// without an arm stays empty.
    #[test]
    fn edges_match_the_straight_lines_at_every_size() {
        for size in SIZES {
            let straight = [
                ('\u{2502}', '\u{2500}'),
                ('\u{2503}', '\u{2501}'),
                ('\u{2551}', '\u{2550}'),
            ]
            .map(|(vertical, horizontal)| (Cell::new(vertical, size), Cell::new(horizontal, size)));
            let mut checked = 0;
            for (code, arms) in (0x2500..).zip(ARMS) {
                if arms == b"...." {
                    continue;
                }
                let ch = char::from_u32(code).expect("a character");
                let cell = Cell::new(ch, size);
                for (side, &arm) in arms.iter().enumerate() {
                    let index = match arm {
                        b'l' => 0,
                        b'h' => 1,
                        b'd' => 2,
                        _ => {
                            // Too small a cell has no room to keep lines apart.
                            if size.0 >= 8 {
                                assert!(
                                    cell.edge(side).iter().all(|&value| value == 0),
                                    "{ch} side {side} at {size:?}"
                                );
                            }
                            continue;
                        }
                    };
                    let (vertical, horizontal) = &straight[index];
                    let line = if side % 2 == 0 { vertical } else { horizontal };
                    assert_eq!(
                        cell.edge(side),
                        line.edge(side),
                        "{ch} side {side} at {size:?}"
                    );
                    checked += 1;
                }
            }
            assert!(checked > 250);
        }
    }

    #[test]
    fn arcs_join_the_light_lines() {
        for size in SIZES {
            let lines = [Cell::new('\u{2502}', size), Cell::new('\u{2500}', size)];
            for (ch, sides) in [('╭', [1, 2]), ('╮', [3, 2]), ('╯', [3, 0]), ('╰', [1, 0])]
            {
                let cell = Cell::new(ch, size);
                for side in sides {
                    assert_eq!(
                        cell.edge(side),
                        lines[side % 2].edge(side),
                        "{ch} side {side} at {size:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_light_line_is_thin_and_centred_and_a_heavy_one_thicker() {
        let count = |ch, size| {
            let cell = Cell::new(ch, size);
            cell.edge(3).iter().filter(|&&value| value == 0xFF).count()
        };
        assert_eq!(count('─', (9, 18)), 1);
        assert_eq!(count('━', (9, 18)), 3);
        assert_eq!(count('═', (9, 18)), 2);
        assert_eq!(count('─', (17, 35)), 2);
        assert_eq!(count('━', (17, 35)), 4);
        let cell = Cell::new('│', (9, 18));
        assert!((0..18).all(|y| cell.at(4, y) == 0xFF && cell.at(3, y) == 0 && cell.at(5, y) == 0));
    }

    /// Cells are 9 x 18: the strokes of double lines are in columns 3 and 5 and
    /// in rows 7 and 9.
    #[test]
    fn double_joints_keep_the_gap_open() {
        let size = (9, 18);
        let corner = Cell::new('╔', size);
        assert_eq!((corner.at(3, 7), corner.at(5, 9)), (0xFF, 0xFF));
        assert_eq!(
            (corner.at(4, 8), corner.at(4, 17), corner.at(8, 8)),
            (0, 0, 0)
        );
        // The outer corner is closed, the inner one does not cross the gap.
        assert_eq!(
            (corner.at(4, 7), corner.at(3, 8), corner.at(5, 7)),
            (0xFF, 0xFF, 0xFF)
        );
        assert_eq!((corner.at(3, 6), corner.at(2, 7)), (0, 0));
        let cross = Cell::new('╬', size);
        assert!((0..9).all(|x| cross.at(x, 8) == 0));
        assert!((0..18).all(|y| cross.at(4, y) == 0));
        let tee = Cell::new('╠', size);
        assert!((0..18).all(|y| tee.at(3, y) == 0xFF));
        assert_eq!((tee.at(5, 8), tee.at(8, 8), tee.at(5, 6)), (0, 0, 0xFF));
        // A single line stops at the first stroke it meets from a corner, and
        // goes to the second one from a tee of a double line.
        let mixed = Cell::new('╒', size);
        assert_eq!(
            (mixed.at(4, 7), mixed.at(4, 8), mixed.at(4, 17)),
            (0xFF, 0xFF, 0xFF)
        );
        let tee = Cell::new('╤', size);
        assert_eq!((tee.at(4, 8), tee.at(4, 9), tee.at(4, 17)), (0, 0xFF, 0xFF));
    }

    #[test]
    fn halves_and_quadrants_complete_each_other() {
        for size in SIZES {
            let full = Cell::new('█', size);
            assert!(full.pixels.iter().all(|&value| value == 0xFF));
            for parts in [
                &['▀', '▄'][..],
                &['▌', '▐'],
                &['▘', '▝', '▖', '▗'],
                &['▛', '▗'],
                &['▚', '▞'],
            ] {
                let mut times = vec![0u32; (size.0 * size.1) as usize];
                for &part in parts {
                    for (sum, drawn) in times.iter_mut().zip(Cell::new(part, size).drawn()) {
                        *sum += u32::from(drawn);
                    }
                }
                assert!(times.iter().all(|&n| n == 1), "{parts:?} at {size:?}");
            }
        }
    }

    #[test]
    fn eighth_blocks_grow() {
        let ink = |ch| {
            Cell::new(ch, (13, 27))
                .drawn()
                .iter()
                .filter(|&&drawn| drawn)
                .count()
        };
        for (from, to) in [(0x2581, 0x2588), (0x258F, 0x2588)] {
            let step: i32 = if from < to { 1 } else { -1 };
            let mut code: u32 = from;
            let mut last = 0;
            while code != to {
                let now = ink(char::from_u32(code).expect("a character"));
                assert!(now > last, "{code:#X}");
                last = now;
                code = code.saturating_add_signed(step);
            }
        }
    }

    #[test]
    fn shades_are_even() {
        for (ch, value) in [('░', 0x40), ('▒', 0x80), ('▓', 0xBF)] {
            assert!(Cell::new(ch, (9, 18)).pixels.iter().all(|&at| at == value));
        }
    }

    #[test]
    fn dashes_have_gaps_and_the_same_pattern_in_every_cell() {
        let row = |ch| {
            let cell = Cell::new(ch, (9, 18));
            (0..9)
                .map(|x| u8::from(cell.at(x, 8) != 0))
                .collect::<Vec<_>>()
        };
        assert_eq!(row('┄'), [1, 1, 0, 1, 1, 0, 1, 1, 0]);
        assert_eq!(row('╌'), [1, 1, 1, 0, 1, 1, 1, 1, 0]);
        assert_eq!(row('┈'), [1, 0, 1, 0, 1, 0, 1, 1, 0]);
    }

    /// Where ink is and is not, in a cell of 9 x 18: the halves meet between
    /// columns 4 and 5 and between rows 8 and 9, and a light line runs along
    /// column 4 or row 8.
    #[test]
    fn blocks_diagonals_and_dashes_are_where_their_names_say() {
        type Pixels = &'static [(u32, u32)];
        // The corners of the four quadrants that touch the middle, and the
        // corners of the cell.
        const UL: Pixels = &[(0, 0), (4, 8)];
        const UR: Pixels = &[(8, 0), (5, 8)];
        const LL: Pixels = &[(0, 17), (4, 9)];
        const LR: Pixels = &[(8, 17), (5, 9)];
        let quadrants: [(char, &[Pixels], &[Pixels]); 10] = [
            ('▖', &[LL], &[UL, UR, LR]),
            ('▗', &[LR], &[UL, UR, LL]),
            ('▘', &[UL], &[UR, LL, LR]),
            ('▙', &[UL, LL, LR], &[UR]),
            ('▚', &[UL, LR], &[UR, LL]),
            ('▛', &[UL, UR, LL], &[LR]),
            ('▜', &[UL, UR, LR], &[LL]),
            ('▝', &[UR], &[UL, LL, LR]),
            ('▞', &[UR, LL], &[UL, LR]),
            ('▟', &[UR, LL, LR], &[UL]),
        ];
        for (ch, inked, empty) in quadrants {
            let cell = Cell::new(ch, (9, 18));
            for &(x, y) in inked.iter().copied().flatten() {
                assert_eq!(cell.at(x, y), 0xFF, "{ch} inked at {x},{y}");
            }
            for &(x, y) in empty.iter().copied().flatten() {
                assert_eq!(cell.at(x, y), 0, "{ch} empty at {x},{y}");
            }
        }

        let table: [(char, Pixels, Pixels); 10] = [
            // Rising from the bottom left, and falling from the top left.
            ('╱', &[(0, 17), (8, 0), (4, 9)], &[(0, 0), (8, 17)]),
            ('╲', &[(0, 0), (8, 17), (4, 8)], &[(8, 0), (0, 17)]),
            // The eighth blocks at the left and the right edge.
            ('▏', &[(0, 0), (0, 17)], &[(1, 0), (4, 8), (8, 17)]),
            ('▕', &[(8, 0), (8, 17)], &[(7, 0), (4, 8), (0, 17)]),
            ('▀', &[(0, 0), (8, 8)], &[(0, 9), (8, 17)]),
            ('▄', &[(0, 9), (8, 17)], &[(0, 0), (8, 8)]),
            // Triple dashes along row 8 with gaps in columns 2, 5 and 8, and
            // along column 4 with gaps in rows 4, 5, 10, 11, 16 and 17.
            ('┄', &[(0, 8), (3, 8), (7, 8)], &[(2, 8), (8, 8), (4, 0)]),
            (
                '┆',
                &[(4, 0), (4, 6), (4, 15)],
                &[(4, 4), (4, 11), (4, 17), (0, 8)],
            ),
            ('╌', &[(0, 8), (5, 8)], &[(3, 8), (8, 8), (4, 0)]),
            ('╎', &[(4, 0), (4, 9)], &[(4, 8), (4, 17), (0, 8)]),
        ];
        for (ch, inked, empty) in table {
            let cell = Cell::new(ch, (9, 18));
            for &(x, y) in inked {
                assert_ne!(cell.at(x, y), 0, "{ch} inked at {x},{y}");
            }
            for &(x, y) in empty {
                assert_eq!(cell.at(x, y), 0, "{ch} empty at {x},{y}");
            }
        }
    }

    #[test]
    fn every_character_draws_something_and_degenerate_cells_do_not_panic() {
        for code in 0x2500..=0x259F {
            let ch = char::from_u32(code).expect("a character");
            assert!(covers(ch));
            assert!(
                Cell::new(ch, (9, 18)).drawn().contains(&true),
                "{code:#X} is empty"
            );
            for size in [(1, 1), (2, 3), (1, 20), (20, 1)] {
                Cell::new(ch, size);
            }
            draw(ch, &mut [], 0, 0);
            draw(ch, &mut [0; 3], 9, 18);
        }
        assert!(!covers('\u{24FF}') && !covers('\u{25A0}') && !covers('a'));
        let mut slot = [0; 4];
        draw('a', &mut slot, 1, 1);
        assert_eq!(slot, [0; 4]);
    }
}
