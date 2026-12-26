//! What a frame of the chrome shows in place of cells: shapes and text of the
//! interface font at pixel positions, painted one over the other in the order of
//! the list. Everything is relative to the top left corner of the frame, and
//! what lies outside the frame is not drawn.
//!
//! A frame with a picture has neither columns nor rows. It is drawn as a whole
//! or not at all: whoever changes the picture marks all of the frame.

use super::{MAX_ZERO_WIDTH, PixelRect, Rgb};

/// Text starts at a quarter of a pixel: apart enough to be spaced evenly, and a
/// character has no more than this many looks in the atlas.
pub const SUBPIXELS: u32 = 4;

/// Parts of a pixel that the ends and the width of a [`Item::Line`] are given
/// in.
pub const LINE_UNITS: u32 = 16;

/// A character with the zero-width ones that go with it. Those past
/// [`MAX_ZERO_WIDTH`] are not kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cluster {
    pub ch: char,
    /// U+0000 from the first unused place on.
    marks: [char; MAX_ZERO_WIDTH],
}

impl Cluster {
    /// What a text that is cut ends with.
    pub const ELLIPSIS: Self = Self::new('…');

    pub const fn new(ch: char) -> Self {
        Self {
            ch,
            marks: ['\0'; MAX_ZERO_WIDTH],
        }
    }

    /// Adds a zero-width character.
    pub fn attach(&mut self, ch: char) {
        if let Some(free) = self.marks.iter_mut().find(|mark| **mark == '\0') {
            *free = ch;
        }
    }

    pub fn attached(&self) -> impl Iterator<Item = char> + '_ {
        self.marks.iter().copied().take_while(|&mark| mark != '\0')
    }
}

/// One character of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    pub cluster: Cluster,
    pub bold: bool,
    /// Where the pen is, in [`SUBPIXELS`] of a pixel from the left.
    pub pen: i32,
    /// The baseline, in pixels from the top.
    pub baseline: i32,
    /// The columns of pixels it may paint, from the first to before the second.
    pub clip: (u32, u32),
    pub color: Rgb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// A filled rectangle with rounded corners: the radii in pixels, from the
    /// top left one clockwise.
    Rect {
        rect: PixelRect,
        radii: [u8; 4],
        color: Rgb,
    },
    /// A straight line with round ends, its ends and its width in
    /// [`LINE_UNITS`] of a pixel.
    Line {
        from: (u32, u32),
        to: (u32, u32),
        width: u32,
        color: Rgb,
    },
    Glyph(Glyph),
}

/// The heights of the interface font, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextHeights {
    /// Of a capital letter, above the baseline.
    pub capital: f32,
    /// Of everything, above and below the baseline.
    pub ascent: f32,
    pub descent: f32,
}

/// What the layout of text has to know about the interface font at one DPI. The
/// renderer has it; tests bring their own.
pub trait Measure {
    fn text_heights(&mut self) -> TextHeights;

    /// How far the pen moves over a character, in pixels.
    fn text_advance(&mut self, cluster: &Cluster, bold: bool) -> f32;
}

/// Every character is 7 pixels wide at 96 DPI, a wide one 12, a bold one a
/// pixel more; capitals are 8 pixels high.
#[cfg(test)]
pub struct FakeFont(pub u32);

#[cfg(test)]
impl Measure for FakeFont {
    fn text_heights(&mut self) -> TextHeights {
        let scale = self.0 as f32 / 96.0;
        TextHeights {
            capital: 8.0 * scale,
            ascent: 13.0 * scale,
            descent: 3.0 * scale,
        }
    }

    fn text_advance(&mut self, cluster: &Cluster, bold: bool) -> f32 {
        use unicode_width::UnicodeWidthChar;
        let width = if cluster.ch.width() == Some(2) { 12 } else { 7 };
        (width + u32::from(bold)) as f32 * self.0 as f32 / 96.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cluster_keeps_a_bounded_number_of_marks_in_order() {
        let mut cluster = Cluster::new('e');
        assert_eq!(cluster.attached().count(), 0);
        cluster.attach('\u{301}');
        cluster.attach('\u{302}');
        assert_eq!(
            cluster.attached().collect::<Vec<_>>(),
            ['\u{301}', '\u{302}']
        );
        for _ in 0..100 {
            cluster.attach('\u{303}');
        }
        assert_eq!(cluster.attached().count(), MAX_ZERO_WIDTH);
    }
}
