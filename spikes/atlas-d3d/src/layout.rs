//! Cell geometry: font design units to whole pixels, grid to client area.

/// The parts of the font metrics that decide the cell size, in design units.
#[derive(Debug, Clone, Copy)]
pub struct FontUnits {
    pub units_per_em: u16,
    pub advance: u32,
    pub ascent: u16,
    pub descent: u16,
    pub line_gap: i16,
}

/// Size of one cell and the baseline inside it, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub width: u32,
    pub height: u32,
    pub baseline: u32,
}

/// The em size in pixels of a size in points.
pub fn em_pixels(points: f32, dpi: u32) -> f32 {
    points * dpi as f32 / 72.0
}

impl Cell {
    pub fn new(units: FontUnits, em: f32) -> Self {
        let scale = em / f32::from(units.units_per_em.max(1));
        let gap = f32::from(units.line_gap.max(0));
        let line = (f32::from(units.ascent) + f32::from(units.descent) + gap) * scale;
        let height = line.ceil().max(1.0);
        let baseline =
            ((f32::from(units.ascent) + gap / 2.0) * scale + (height - line) / 2.0).round();
        Self {
            width: (units.advance as f32 * scale).round().max(1.0) as u32,
            height: height as u32,
            baseline: baseline.max(0.0) as u32,
        }
    }

    /// The client size that holds `cols` x `rows` cells.
    pub fn client_size(&self, cols: u32, rows: u32) -> (u32, u32) {
        (cols * self.width, rows * self.height)
    }

    /// How many whole cells fit into a client area, at least one each way and
    /// at most what a 16-bit cell index can address.
    pub fn grid(&self, width: u32, height: u32) -> (u32, u32) {
        let limit = u32::from(u16::MAX);
        (
            (width / self.width).clamp(1, limit),
            (height / self.height).clamp(1, limit),
        )
    }
}

/// How much a glyph with this advance must shrink to fit into `room` pixels.
pub fn fit_scale(advance: f32, room: f32) -> f32 {
    if advance > room && advance > 0.0 {
        room / advance
    } else {
        1.0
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
    };

    #[test]
    fn cell_is_whole_pixels() {
        let cell = Cell::new(UNITS, em_pixels(11.0, 96));
        assert_eq!((cell.width, cell.height), (9, 18));
        assert!(cell.baseline < cell.height);
        let doubled = Cell::new(UNITS, em_pixels(11.0, 192));
        assert_eq!(doubled.width, 17);
    }

    #[test]
    fn grid_and_client_size_round_trip() {
        let cell = Cell {
            width: 9,
            height: 18,
            baseline: 14,
        };
        assert_eq!(cell.client_size(200, 60), (1800, 1080));
        assert_eq!(cell.grid(1800, 1080), (200, 60));
        assert_eq!(cell.grid(1808, 1097), (200, 60));
        assert_eq!(cell.grid(0, 5), (1, 1));
    }

    #[test]
    fn oversized_glyphs_shrink() {
        assert_eq!(fit_scale(9.0, 18.0), 1.0);
        assert_eq!(fit_scale(36.0, 18.0), 0.5);
        assert_eq!(fit_scale(0.0, 0.0), 1.0);
    }
}
