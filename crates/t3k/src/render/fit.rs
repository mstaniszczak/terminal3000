//! Where a glyph from a fallback font goes in the box of its cells. No Windows
//! types.

/// The box around what a glyph paints, in pixels at its natural size: `left` and
/// `right` from the origin, `top` and `bottom` upwards from the baseline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ink {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Factor on the natural size, at most 1.
    pub scale: f32,
    /// The pen position, from the left and the top edge of the box.
    pub origin_x: f32,
    pub baseline: f32,
}

/// Moves a baseline by as little as needed for ink reaching `top` above and
/// `bottom` above it (negative: below) to lie within `height`. Ink taller than
/// the box keeps its top.
pub fn keep_inside(baseline: f32, top: f32, bottom: f32, height: f32) -> f32 {
    if baseline - top < 0.0 {
        top.ceil()
    } else if baseline - bottom > height {
        (height + bottom).floor().max(top.ceil())
    } else {
        baseline
    }
}

/// Places a glyph in a box of `width` x `height` pixels whose text baseline is
/// `baseline`. A glyph that fits stays as the font meant it, centred by its
/// advance. One that sticks out is shrunk as far as its ink needs, not its
/// advance, centred by its ink, and keeps the height of its middle.
pub fn place(advance: f32, ink: Ink, width: f32, height: f32, baseline: f32) -> Placement {
    let origin_x = ((width - advance) / 2.0).round();
    if origin_x + ink.left >= 0.0
        && origin_x + ink.right <= width
        && baseline - ink.top >= 0.0
        && baseline - ink.bottom <= height
    {
        return Placement {
            scale: 1.0,
            origin_x,
            baseline,
        };
    }
    let ratio = |room: f32, size: f32| if size > room { room / size } else { 1.0 };
    let scale = ratio(width, ink.right - ink.left).min(ratio(height, ink.top - ink.bottom));
    let middle = (ink.top + ink.bottom) / 2.0;
    let kept = (baseline - middle * (1.0 - scale)).round();
    Placement {
        scale,
        origin_x: (width - (ink.left + ink.right) * scale) / 2.0,
        baseline: keep_inside(kept, ink.top * scale, ink.bottom * scale, height),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: f32 = 9.0;
    const HEIGHT: f32 = 18.0;
    const BASELINE: f32 = 14.0;

    fn placed(advance: f32, left: f32, right: f32, top: f32, bottom: f32) -> Placement {
        let ink = Ink {
            left,
            right,
            top,
            bottom,
        };
        place(advance, ink, WIDTH, HEIGHT, BASELINE)
    }

    #[test]
    fn a_glyph_that_fits_is_centred_by_its_advance() {
        let at = placed(7.0, 0.5, 4.0, 10.0, 0.0);
        assert_eq!((at.scale, at.origin_x, at.baseline), (1.0, 1.0, BASELINE));
    }

    #[test]
    fn a_wide_advance_alone_does_not_shrink_the_glyph() {
        // The advance is wider than the cell, the ink is not.
        let at = placed(12.0, 5.0, 12.0, 10.0, 0.0);
        assert_eq!(at.scale, 1.0);
        assert_eq!(at.origin_x + (5.0 + 12.0) / 2.0, WIDTH / 2.0);
    }

    #[test]
    fn wide_ink_shrinks_to_the_width_around_its_middle() {
        let at = placed(13.0, 0.0, 12.0, 11.0, -1.0);
        assert_eq!(at.scale, 0.75);
        assert_eq!(at.origin_x, 0.0);
        // The middle was 5 above the baseline and stays there, to the pixel.
        assert!((at.baseline - 5.0 * 0.75 - (BASELINE - 5.0)).abs() <= 0.5);
    }

    #[test]
    fn ink_above_or_below_the_box_is_moved_into_it() {
        let above = placed(8.0, 0.0, 8.0, 16.0, 6.0);
        assert!(above.baseline - 16.0 >= 0.0 && above.scale == 1.0);
        let below = placed(8.0, 0.0, 8.0, 2.0, -8.0);
        assert!(below.baseline + 8.0 <= HEIGHT);
        let tall = placed(8.0, 0.0, 8.0, 30.0, -6.0);
        assert_eq!(tall.scale, 0.5);
        assert!(tall.baseline - 15.0 >= 0.0 && tall.baseline + 3.0 <= HEIGHT);
    }

    #[test]
    fn empty_ink_keeps_the_natural_size() {
        assert_eq!(placed(20.0, 0.0, 0.0, 0.0, 0.0).scale, 1.0);
        assert_eq!(keep_inside(14.0, 40.0, 0.0, HEIGHT), 40.0);
    }
}
