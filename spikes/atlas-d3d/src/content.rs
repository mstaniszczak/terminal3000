//! The fake terminal grid. All lines are generated up front; changing what is on
//! screen only changes which line a row points at, so it allocates nothing.

/// 0xRRGGBB.
pub type Rgb = u32;

pub const DEFAULT_BG: Rgb = 0x10_10_14;
pub const CURSOR: Rgb = 0xE6_E6_E6;

/// Where the block cursor sits (screen coordinates).
pub const CURSOR_ROW: usize = 4;
pub const CURSOR_COL: usize = 5;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    Narrow,
    Wide,
    /// The second column of the wide character to the left.
    Spacer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub width: Width,
}

pub struct Screen {
    pub cols: usize,
    pub rows: usize,
    /// `lines` x `cols` cells.
    pool: Vec<Cell>,
    lines: usize,
    /// The line shown on each screen row.
    shown: Vec<usize>,
}

impl Screen {
    pub fn new(cols: usize, rows: usize) -> Self {
        // Twice the visible height, so changing rows keeps changing pixels.
        let lines = rows.max(8) * 2;
        let mut pool = Vec::with_capacity(lines * cols);
        for index in 0..lines {
            push_line(&mut pool, index, cols);
        }
        Self {
            cols,
            rows,
            pool,
            lines,
            shown: (0..rows).collect(),
        }
    }

    pub fn row(&self, row: usize) -> &[Cell] {
        let start = self.shown[row] * self.cols;
        &self.pool[start..start + self.cols]
    }

    /// Scrolls up by one line: every row changes.
    pub fn scroll_one(&mut self) {
        for line in &mut self.shown {
            *line = (*line + 1) % self.lines;
        }
    }

    /// Gives one row other content.
    pub fn change_row(&mut self, row: usize) {
        if let Some(line) = self.shown.get_mut(row) {
            *line = (*line + 1) % self.lines;
        }
    }
}

struct Line<'a> {
    pool: &'a mut Vec<Cell>,
    cols: usize,
    used: usize,
}

impl Line<'_> {
    fn narrow(&mut self, text: &str, fg: Rgb, bg: Rgb) {
        for ch in text.chars().take(self.cols - self.used) {
            self.pool.push(Cell {
                ch,
                fg,
                bg,
                width: Width::Narrow,
            });
            self.used += 1;
        }
    }

    fn wide(&mut self, ch: char, fg: Rgb, bg: Rgb) {
        if self.cols - self.used < 2 {
            return;
        }
        for (ch, width) in [(ch, Width::Wide), (' ', Width::Spacer)] {
            self.pool.push(Cell { ch, fg, bg, width });
        }
        self.used += 2;
    }
}

fn push_line(pool: &mut Vec<Cell>, index: usize, cols: usize) {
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

    let mut line = Line {
        pool,
        cols,
        used: 0,
    };
    match index {
        1 => line.narrow(POLISH, 0xFF_D7_5F, DEFAULT_BG),
        2 => {
            for (i, ch) in CJK.chars().enumerate() {
                line.wide(ch, colour(i), DEFAULT_BG);
            }
            line.narrow(" ", 0xFF_FF_FF, DEFAULT_BG);
            for ch in EMOJI.chars() {
                line.wide(ch, 0xFF_FF_FF, 0x20_30_50);
            }
        }
        3 => {
            for (fg, bg) in SWATCHES {
                line.narrow(" Zażółć ĄĘŹŻ Illj|_ ", fg, bg);
            }
        }
        5 => line.narrow(SYMBOLS, 0xD0_D0_D0, DEFAULT_BG),
        _ => {}
    }

    let mut n = index * 7 + 3;
    while line.used < cols {
        n = n.wrapping_mul(31).wrapping_add(17) % 10_007;
        let fg = colour(n);
        // Every third run keeps the default background.
        let bg = if n % 3 == 0 {
            DEFAULT_BG
        } else {
            (colour(n / 3) >> 2) & 0x3F_3F_3F
        };
        line.narrow(WORDS[n % WORDS.len()], fg, bg);
    }
}

/// A spread of readable 24-bit colours.
fn colour(n: usize) -> Rgb {
    let channel = |k: usize| 0x60 + (n.wrapping_mul(k) % 0xA0) as u32;
    (channel(37) << 16) | (channel(59) << 8) | channel(83)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(cells: &[Cell]) -> String {
        cells
            .iter()
            .filter(|cell| cell.width != Width::Spacer)
            .map(|cell| cell.ch)
            .collect()
    }

    #[test]
    fn every_row_fills_the_grid_and_wide_cells_have_a_spacer() {
        for cols in [1, 2, 3, 27, 80, 201] {
            let screen = Screen::new(cols, 10);
            for row in 0..screen.rows {
                let cells = screen.row(row);
                assert_eq!(cells.len(), cols);
                for (col, cell) in cells.iter().enumerate() {
                    let after_wide = col > 0 && cells[col - 1].width == Width::Wide;
                    assert_eq!(cell.width == Width::Spacer, after_wide);
                }
                assert_ne!(cells[cols - 1].width, Width::Wide);
            }
        }
    }

    #[test]
    fn first_screen_has_the_sample_lines() {
        let screen = Screen::new(120, 30);
        assert!(text(screen.row(1)).starts_with(POLISH));
        assert!(text(screen.row(2)).starts_with(CJK));
        assert!(text(screen.row(2)).contains(EMOJI));
        assert!(text(screen.row(5)).starts_with(SYMBOLS));
    }

    #[test]
    fn changing_a_row_leaves_the_others() {
        let mut screen = Screen::new(40, 10);
        let before: Vec<String> = (0..10).map(|row| text(screen.row(row))).collect();
        screen.change_row(3);
        screen.change_row(99);
        for (row, old) in before.iter().enumerate() {
            assert_eq!(text(screen.row(row)) != *old, row == 3, "row {row}");
        }
        screen.scroll_one();
        assert_eq!(text(screen.row(0)), before[1]);
    }
}
