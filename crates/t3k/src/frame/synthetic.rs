//! Made-up terminal content. All lines are generated up front; a change copies
//! one into a pane snapshot, as the terminal state will, and allocates nothing
//! once the snapshot has been filled.

use super::{Cell, CellFlags, Cursor, CursorShape, PaneFrame, Rgb, Row};

pub const DEFAULT_BG: Rgb = 0x10_10_14;
const DEFAULT_FG: Rgb = 0xD0_D0_D0;
const CURSOR: Rgb = 0xE6_E6_E6;

/// Where the cursor sits (screen coordinates).
const CURSOR_ROW: u16 = 4;
const CURSOR_COL: u16 = 5;

const POLISH: &str = "Zażółć gęślą jaźń ĄĆĘŁŃÓŚŹŻ";
const CJK: &str = "中文字符宽度测试日本語한글";
const EMOJI: &str = "😀🚀✅🔥🎉🐢";
/// Box drawing and the symbols Claude Code uses, several of them not in the
/// primary font.
const SYMBOLS: &str = "┌──┬──┐ │ └──┴──┘ ⏺ ⎿ ✻ ✽ ✔ ✘ ⚠ → ↳ … ▌▐ ░▒▓█";
/// Text and background pairs for judging subpixel rendering.
const SWATCHES: [(Rgb, Rgb); 6] = [
    (0x00_00_00, 0xFF_FF_FF),
    (0xFF_FF_FF, 0x00_00_00),
    (0xFF_FF_FF, 0xC0_20_20),
    (0x00_00_00, 0x30_C0_60),
    (0xFF_E0_60, 0x20_40_A0),
    (0x80_80_80, 0x40_40_40),
];

pub struct Synthetic {
    /// Twice the visible height, so changing rows keeps changing pixels.
    lines: Vec<Row>,
    /// The line shown on each screen row.
    shown: Vec<usize>,
}

impl Synthetic {
    pub fn new(cols: u16, rows: u16, pane: usize) -> Self {
        let count = usize::from(rows).max(8) * 2;
        let lines = (0..count).map(|index| line(index, cols, pane)).collect();
        Self {
            lines,
            shown: (0..usize::from(rows)).collect(),
        }
    }

    fn copy(&self, row: u16, frame: &mut PaneFrame) {
        let line = self.shown.get(usize::from(row));
        if let Some(line) = line.and_then(|&line| self.lines.get(line))
            && let Some(target) = frame.row_mut(row)
        {
            target.clone_from(line);
        }
    }

    /// Writes every row and the cursor of `pane` into a frame of the same size.
    pub fn fill(&self, frame: &mut PaneFrame, pane: usize) {
        for row in 0..frame.rows() {
            self.copy(row, frame);
        }
        const SHAPES: [CursorShape; 4] = [
            CursorShape::Block,
            CursorShape::Underline,
            CursorShape::Beam,
            CursorShape::HollowBlock,
        ];
        frame.cursor = Cursor {
            col: CURSOR_COL.min(frame.cols().saturating_sub(1)),
            row: CURSOR_ROW.min(frame.rows().saturating_sub(1)),
            shape: SHAPES[pane % SHAPES.len()],
            visible: true,
            color: CURSOR,
        };
        frame.damage.mark_all();
    }

    /// Scrolls up by one line: every row changes.
    pub fn scroll_one(&mut self, frame: &mut PaneFrame) {
        let count = self.lines.len().max(1);
        for line in &mut self.shown {
            *line = (*line + 1) % count;
        }
        for row in 0..frame.rows() {
            self.copy(row, frame);
        }
        frame.damage.mark_all();
    }

    /// Gives one row other content.
    pub fn change_row(&mut self, row: u16, frame: &mut PaneFrame) {
        let count = self.lines.len().max(1);
        if let Some(line) = self.shown.get_mut(usize::from(row)) {
            *line = (*line + 1) % count;
            self.copy(row, frame);
            frame.damage.mark(usize::from(row));
        }
    }
}

struct Writer {
    row: Row,
    used: usize,
}

impl Writer {
    fn room(&self) -> usize {
        self.row.cells().len() - self.used
    }

    fn put(&mut self, ch: char, fg: Rgb, bg: Rgb, flags: CellFlags) {
        if let Some(cell) = self.row.cells_mut().get_mut(self.used) {
            *cell = Cell { ch, fg, bg, flags };
            self.used += 1;
        }
    }

    fn narrow(&mut self, text: &str, fg: Rgb, bg: Rgb) {
        self.styled(text, fg, bg, CellFlags::default());
    }

    fn styled(&mut self, text: &str, fg: Rgb, bg: Rgb, flags: CellFlags) {
        for ch in text.chars() {
            self.put(ch, fg, bg, flags);
        }
    }

    fn wide(&mut self, ch: char, fg: Rgb, bg: Rgb) {
        if self.room() < 2 {
            return;
        }
        self.put(ch, fg, bg, CellFlags::WIDE);
        self.put(' ', fg, bg, CellFlags::WIDE_SPACER);
    }

    /// A character with a zero-width one on top.
    fn marked(&mut self, ch: char, mark: char) {
        if let Ok(col) = u16::try_from(self.used)
            && self.room() > 0
        {
            self.put(ch, DEFAULT_FG, DEFAULT_BG, CellFlags::default());
            self.row.push_zero_width(col, mark);
        }
    }
}

fn attributes(writer: &mut Writer) {
    let samples = [
        ("bold", CellFlags::BOLD),
        ("italic", CellFlags::ITALIC),
        ("bold-italic", CellFlags::BOLD | CellFlags::ITALIC),
        ("underline", CellFlags::UNDERLINE),
        ("strikeout", CellFlags::STRIKEOUT),
        ("inverse", CellFlags::INVERSE),
        ("dim", CellFlags::DIM),
    ];
    for (text, flags) in samples {
        writer.styled(text, DEFAULT_FG, DEFAULT_BG, flags);
        writer.narrow(" ", DEFAULT_FG, DEFAULT_BG);
    }
    for (ch, mark) in [
        ('e', '\u{301}'),
        ('a', '\u{30A}'),
        ('n', '\u{303}'),
        ('o', '\u{308}'),
    ] {
        writer.marked(ch, mark);
    }
}

fn line(index: usize, cols: u16, pane: usize) -> Row {
    const WORDS: [&str; 12] = [
        "cargo build ",
        "--release ",
        "Compiling t3k v0.0.0 ",
        "src/main.rs:42 ",
        "warning: ",
        "0x7ffd_1234 ",
        "=> { ok } ",
        "git status ",
        "running 9 tests ",
        "test result: ok. ",
        "PS C:\\work> ",
        "[####----] 50% ",
    ];

    let mut writer = Writer {
        row: Row::new(cols, Cell::blank(DEFAULT_FG, DEFAULT_BG)),
        used: 0,
    };
    match index {
        1 => writer.narrow(POLISH, 0xFF_D7_5F, DEFAULT_BG),
        2 => {
            for (i, ch) in CJK.chars().enumerate() {
                writer.wide(ch, colour(i), DEFAULT_BG);
            }
            writer.narrow(" ", DEFAULT_FG, DEFAULT_BG);
            for ch in EMOJI.chars() {
                writer.wide(ch, 0xFF_FF_FF, 0x20_30_50);
            }
        }
        3 => {
            for (fg, bg) in SWATCHES {
                writer.narrow(" Zażółć ĄĘŹŻ Illj|_ ", fg, bg);
            }
        }
        5 => writer.narrow(SYMBOLS, DEFAULT_FG, DEFAULT_BG),
        6 => attributes(&mut writer),
        _ => {}
    }

    let mut n = (index + pane * 11) * 7 + 3;
    while writer.room() > 0 {
        n = n.wrapping_mul(31).wrapping_add(17) % 10_007;
        let fg = colour(n);
        // Every third run keeps the default background.
        let bg = if n.is_multiple_of(3) {
            DEFAULT_BG
        } else {
            (colour(n / 3) >> 2) & 0x3F_3F_3F
        };
        writer.narrow(WORDS[n % WORDS.len()], fg, bg);
    }
    writer.row
}

/// A spread of readable 24-bit colours.
fn colour(n: usize) -> Rgb {
    let channel = |k: usize| 0x60 + (n.wrapping_mul(k) % 0xA0) as u32;
    (channel(37) << 16) | (channel(59) << 8) | channel(83)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::PixelRect;

    fn text(row: &Row) -> String {
        row.cells()
            .iter()
            .filter(|cell| !cell.flags.contains(CellFlags::WIDE_SPACER))
            .map(|cell| cell.ch)
            .collect()
    }

    fn filled(cols: u16, rows: u16) -> (Synthetic, PaneFrame) {
        let source = Synthetic::new(cols, rows, 0);
        let mut frame = PaneFrame::new(PixelRect::default(), cols, rows, DEFAULT_BG);
        source.fill(&mut frame, 0);
        (source, frame)
    }

    fn screen(frame: &PaneFrame) -> Vec<String> {
        (0..frame.rows())
            .filter_map(|row| frame.row(row))
            .map(text)
            .collect()
    }

    #[test]
    fn every_wide_cell_has_its_spacer() {
        for cols in [1, 2, 3, 27, 80, 201] {
            let (_, frame) = filled(cols, 10);
            for row in (0..frame.rows()).filter_map(|row| frame.row(row)) {
                let cells = row.cells();
                assert_eq!(cells.len(), usize::from(cols));
                for (col, cell) in cells.iter().enumerate() {
                    let after_wide = col > 0 && cells[col - 1].flags.contains(CellFlags::WIDE);
                    assert_eq!(cell.flags.contains(CellFlags::WIDE_SPACER), after_wide);
                }
                assert!(!cells[cells.len() - 1].flags.contains(CellFlags::WIDE));
            }
        }
    }

    #[test]
    fn the_first_screen_has_the_sample_lines() {
        let (_, frame) = filled(120, 30);
        let screen = screen(&frame);
        assert!(screen[1].starts_with(POLISH));
        assert!(screen[2].starts_with(CJK) && screen[2].contains(EMOJI));
        assert!(screen[5].starts_with(SYMBOLS));
        assert!(screen[6].starts_with("bold italic"));
        let row = frame.row(6).expect("row");
        assert!((0..120).any(|col| !row.zero_width(col).is_empty()));
        assert!(frame.cursor.visible && frame.damage.is_all());
    }

    #[test]
    fn changes_damage_what_they_change() {
        let (mut source, mut frame) = filled(40, 10);
        let before = screen(&frame);
        frame.damage.clear();
        source.change_row(3, &mut frame);
        source.change_row(99, &mut frame);
        for (row, old) in screen(&frame).iter().zip(&before).enumerate() {
            assert_eq!(old.0 != old.1, row == 3, "row {row}");
            assert_eq!(frame.damage.contains(row), row == 3, "row {row}");
        }
        source.scroll_one(&mut frame);
        assert!(frame.damage.is_all());
        assert_eq!(screen(&frame)[0], before[1]);
    }

    #[test]
    fn degenerate_sizes_do_not_panic() {
        let (mut source, mut frame) = filled(0, 0);
        source.scroll_one(&mut frame);
        source.change_row(0, &mut frame);
        assert_eq!((frame.cursor.col, frame.cursor.row), (0, 0));
    }
}
