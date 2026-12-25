//! The synthetic panes of `dev render`, laid out in a fixed grid.

use crate::cli::Load;
use crate::frame::geometry::{CellMetrics, pane_grid};
use crate::frame::synthetic::{DEFAULT_BG, Synthetic};
use crate::frame::{Cell, CellFlags, PaneFrame, PixelRect, Rgb, Row};

/// Width of the line between panes, in pixels.
pub const SEPARATOR_WIDTH: u32 = 1;

/// The first screen row of the glyph samples in the first pane.
const SAMPLES_AT: u16 = 8;
const SAMPLE_FG: Rgb = 0xE0_E0_E0;

/// Rows that exercise the glyph rendering. They stay below 50 columns, so that a
/// pane of the eight-pane grid shows them whole. Zero-width characters attach to
/// the character before them.
const SAMPLES: [&str; 14] = [
    // The symbols of Claude Code.
    "⏺ ⎿ ✻ ✽ ✢ ✳ ✶ · ❯ ⏵⏵ ⏸ ↑↓→← ✓✗✔✘ ⚠ ☐☒ ●○",
    // Frames: light, heavy, double, arcs, diagonals and mixed joints.
    "┌──┬──┐ ┏━━┳━━┓ ╔══╦══╗ ╭──╮ ╲╱ ╒═╤╕ ╓─╥╖",
    "│  │  │ ┃  ┃  ┃ ║  ║  ║ │  │ ╱╲ │ ││ ║ ║║",
    "├──┼──┤ ┣━━╋━━┫ ╠══╬══╣ │  │ ┄┄ ╞═╪╡ ╟─╫╢",
    "└──┴──┘ ┗━━┻━━┛ ╚══╩══╝ ╰──╯ ╌╌ ╘═╧╛ ╙─╨╜",
    // Block elements.
    "▀▁▂▃▄▅▆▇█▉▊▋▌▍▎▏▐▔▕ ▖▗▘▙▚▛▜▝▞▟ ░░▒▒▓▓██",
    " ▐▛███▜▌  ████  ▒▒▒▒  ┝┿┥ ┞╀┦ ╼╾╽╿",
    "▝▜█████▛▘ ████  ▒▒▒▒  ┠╂┨ ╷╵╶╴┅┋",
    "  ▘▘ ▝▝   braille ⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏ ⣿⣿⣿ ⡇⢸",
    // Combining marks: on the primary font, on fallback bases and from a
    // fallback font.
    "marks e\u{301} a\u{30A} n\u{303} e\u{302}\u{301} 中\u{301} か\u{3099} ✻\u{301} ב\u{5B4} ก\u{E34} x\u{5B4} e\u{20D7}",
    // Text against emoji presentation, in pairs.
    "☺ ☺\u{FE0F} ⚠ ⚠\u{FE0F} ❤ ❤\u{FE0F} ✳ ✳\u{FE0F} ⏺ ⏺\u{FE0F} ✅ ✅\u{FE0E} ⚡ ⚡\u{FE0E} 1\u{FE0F}\u{20E3}",
    "regular Iljg| ",
    "lines ",
    // Private use (Powerline), and keycaps on their bases and on a letter.
    "PL \u{E0A0} \u{E0B0}\u{E0B1}\u{E0B2}\u{E0B3} \u{E0B4}\u{E0B6} keys #\u{FE0F}\u{20E3} *\u{FE0F}\u{20E3} 9\u{FE0F}\u{20E3} a\u{20E3}",
];

/// The samples that are two cells wide.
fn is_wide(ch: char) -> bool {
    matches!(ch, '中' | 'か' | '✅' | '⚡')
}

fn is_zero_width(ch: char) -> bool {
    matches!(
        ch,
        '\u{300}'
            ..='\u{36F}'
                | '\u{5B4}'
                | '\u{E34}'
                | '\u{20D7}'
                | '\u{20E3}'
                | '\u{3099}'
                | '\u{FE0E}'
                | '\u{FE0F}'
    )
}

/// Writes `text` into `row` from column `col` on and returns the column after it.
/// What does not fit is left out.
fn put(row: &mut Row, mut col: u16, text: &str, flags: CellFlags) -> u16 {
    let cell = |ch, flags| Cell {
        ch,
        fg: SAMPLE_FG,
        bg: DEFAULT_BG,
        flags,
    };
    let mut base = col;
    for ch in text.chars() {
        let at = usize::from(col);
        if is_zero_width(ch) {
            row.push_zero_width(base, ch);
        } else if is_wide(ch) {
            if let Some([first, second]) = row.cells_mut().get_mut(at..at + 2) {
                *first = cell(ch, flags | CellFlags::WIDE);
                *second = cell(' ', flags | CellFlags::WIDE_SPACER);
                base = col;
                col += 2;
            }
        } else if let Some(one) = row.cells_mut().get_mut(at) {
            *one = cell(ch, flags);
            base = col;
            col += 1;
        }
    }
    col
}

/// Puts the glyph samples over some rows of the synthetic content.
fn write_samples(pane: &mut PaneFrame) {
    let plain = CellFlags::default();
    // Runs of one style, appended to the row with this index in `SAMPLES`.
    let styled = [
        (11, "bold Iljg| ", CellFlags::BOLD),
        (11, "italic Iljg| ", CellFlags::ITALIC),
        (11, "both Iljg|", CellFlags::BOLD | CellFlags::ITALIC),
        (12, "underline gjpqy", CellFlags::UNDERLINE),
        (12, " ", plain),
        (12, "strikeout ⎿中", CellFlags::STRIKEOUT),
        (12, " ", plain),
        (12, "⏺✻❯", CellFlags::BOLD),
    ];
    for (index, (text, row)) in SAMPLES.iter().zip(SAMPLES_AT..).enumerate() {
        let Some(row) = pane.row_mut(row) else {
            return;
        };
        row.clear(Cell::blank(SAMPLE_FG, DEFAULT_BG));
        let mut col = put(row, 0, text, plain);
        for &(_, text, flags) in styled.iter().filter(|&&(at, ..)| at == index) {
            col = put(row, col, text, flags);
        }
    }
}

pub struct Scene {
    across: u32,
    down: u32,
    pub panes: Vec<PaneFrame>,
    sources: Vec<Synthetic>,
    rects: Vec<PixelRect>,
}

impl Scene {
    /// One pane, or four across and two down.
    pub fn new(count: u8) -> Self {
        let (across, down) = if count > 1 { (4, 2) } else { (1, 1) };
        Self {
            across,
            down,
            panes: Vec::new(),
            sources: Vec::new(),
            rects: Vec::new(),
        }
    }

    /// Fills a window of this size with fresh content.
    pub fn layout(&mut self, window: (u32, u32), cell: CellMetrics) {
        pane_grid(
            window,
            self.across,
            self.down,
            SEPARATOR_WIDTH,
            &mut self.rects,
        );
        self.panes.clear();
        self.sources.clear();
        for (index, &rect) in self.rects.iter().enumerate() {
            let (cols, rows) = cell.grid(rect.width, rect.height);
            let source = Synthetic::new(cols, rows, index);
            let mut pane = PaneFrame::new(rect, cols, rows, DEFAULT_BG);
            source.fill(&mut pane, index);
            if index == 0 {
                write_samples(&mut pane);
            }
            self.sources.push(source);
            self.panes.push(pane);
        }
    }

    pub fn change_row(&mut self, pane: usize, row: u16) {
        if let (Some(source), Some(frame)) = (self.sources.get_mut(pane), self.panes.get_mut(pane))
        {
            source.change_row(row, frame);
        }
    }

    /// Makes the change before frame number `frame`: every pane scrolls, or one
    /// row of one pane changes.
    pub fn advance(&mut self, load: Load, frame: u64) {
        match load {
            Load::Full => {
                for (source, pane) in self.sources.iter_mut().zip(&mut self.panes) {
                    source.scroll_one(pane);
                }
            }
            Load::Row => {
                let panes = self.panes.len().max(1) as u64;
                let index = (frame % panes) as usize;
                if let Some(pane) = self.panes.get(index) {
                    let row = (frame / panes) % u64::from(pane.rows().max(1));
                    // Below the row count, which is a u16.
                    self.change_row(index, row as u16);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::geometry::{FontUnits, em_pixels};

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

    fn damaged_rows(scene: &Scene) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for (index, pane) in scene.panes.iter().enumerate() {
            for row in 0..usize::from(pane.rows()) {
                if pane.damage.contains(row) {
                    out.push((index, row));
                }
            }
        }
        out
    }

    #[test]
    fn the_glyph_samples_fit_a_pane_of_the_grid() {
        let mut pane = PaneFrame::new(PixelRect::default(), 200, 30, DEFAULT_BG);
        write_samples(&mut pane);
        for row in (SAMPLES_AT..).take(SAMPLES.len()) {
            let cells = pane.row(row).expect("a row").cells();
            assert!(cells[..49].iter().any(|cell| cell.ch != ' '), "row {row}");
            assert!(cells[49..].iter().all(|cell| cell.ch == ' '), "row {row}");
        }
        // A pane with no room for them must not panic.
        write_samples(&mut PaneFrame::new(PixelRect::default(), 1, 9, DEFAULT_BG));
    }

    #[test]
    fn a_sample_mark_belongs_to_the_character_before_it() {
        let mut row = Row::new(8, Cell::blank(SAMPLE_FG, DEFAULT_BG));
        let after = put(&mut row, 0, "e\u{301}中\u{302}", CellFlags::default());
        assert_eq!(after, 3);
        assert_eq!(row.zero_width(0), [(0, '\u{301}')]);
        assert_eq!(row.zero_width(1), [(1, '\u{302}')]);
        assert!(row.cells()[1].flags.contains(CellFlags::WIDE));
    }

    #[test]
    fn one_pane_fills_the_window_and_eight_are_separated() {
        let mut scene = Scene::new(1);
        scene.layout((1800, 1080), cell());
        assert_eq!(scene.panes.len(), 1);
        assert_eq!((scene.panes[0].cols(), scene.panes[0].rows()), (200, 60));
        let mut scene = Scene::new(8);
        scene.layout((1800, 1080), cell());
        assert_eq!(scene.panes.len(), 8);
        // The first pane of each row and column gets the leftover pixel.
        assert_eq!((scene.panes[0].cols(), scene.panes[0].rows()), (50, 30));
        assert_eq!((scene.panes[7].cols(), scene.panes[7].rows()), (49, 29));
    }

    #[test]
    fn a_row_load_changes_one_row_of_one_pane() {
        let mut scene = Scene::new(8);
        scene.layout((1800, 1080), cell());
        for pane in &mut scene.panes {
            pane.damage.clear();
        }
        scene.advance(Load::Row, 17);
        assert_eq!(damaged_rows(&scene), [(1, 2)]);
        scene.advance(Load::Full, 18);
        assert!(scene.panes.iter().all(|pane| pane.damage.is_all()));
    }
}
