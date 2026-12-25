//! The fake terminal content. All text is converted to UTF-16 up front, so
//! drawing a frame allocates nothing on our side.

/// 0xRRGGBB.
pub type Rgb = u32;

pub const DEFAULT_BG: Rgb = 0x10_10_14;
pub const CURSOR: Rgb = 0xE6_E6_E6;

/// Where the block cursor sits (screen coordinates).
pub const CURSOR_ROW: usize = 4;
pub const CURSOR_COL: usize = 9;

const POLISH: &str = "Zażółć gęślą jaźń ĄĆĘŁŃÓŚŹŻ";
const CJK: &str = "中文字符宽度测试日本語한글";
const EMOJI: &str = "😀🚀✅🔥🎉🐢";

/// A piece of one row with a single colour pair. It holds either narrow
/// characters (one BMP code unit per cell) or exactly one wide character.
#[derive(Debug)]
pub struct Run {
    pub col: usize,
    pub cells: usize,
    pub fg: Rgb,
    pub bg: Rgb,
    pub text: Vec<u16>,
    pub wide: bool,
}

#[derive(Debug, Default)]
pub struct Line {
    pub runs: Vec<Run>,
}

impl Line {
    /// The run and the text of the glyph covering `col`, with its first column.
    pub fn glyph_at(&self, col: usize) -> Option<(&Run, &[u16], usize)> {
        let run = self
            .runs
            .iter()
            .find(|run| (run.col..run.col + run.cells).contains(&col))?;
        if run.wide {
            Some((run, &run.text, run.col))
        } else {
            let index = col - run.col;
            Some((run, run.text.get(index..=index)?, col))
        }
    }
}

#[derive(Debug)]
pub struct Screen {
    pub cols: usize,
    pub rows: usize,
    lines: Vec<Line>,
    scroll: usize,
}

impl Screen {
    pub fn new(cols: usize, rows: usize) -> Self {
        // Twice the visible height, so scrolling keeps changing what is drawn.
        let count = rows.max(8) * 2;
        let lines = (0..count).map(|index| line(index, cols)).collect();
        Self {
            cols,
            rows,
            lines,
            scroll: 0,
        }
    }

    pub fn line(&self, row: usize) -> &Line {
        &self.lines[(self.scroll + row) % self.lines.len()]
    }

    pub fn scroll_one(&mut self) {
        self.scroll = (self.scroll + 1) % self.lines.len();
    }
}

struct Builder {
    cols: usize,
    used: usize,
    line: Line,
}

impl Builder {
    fn narrow(&mut self, text: &str, fg: Rgb, bg: Rgb) {
        let room = self.cols - self.used;
        let text: Vec<u16> = text.encode_utf16().take(room).collect();
        if text.is_empty() {
            return;
        }
        let cells = text.len();
        self.line.runs.push(Run {
            col: self.used,
            cells,
            fg,
            bg,
            text,
            wide: false,
        });
        self.used += cells;
    }

    fn wide(&mut self, ch: char, fg: Rgb, bg: Rgb) {
        if self.cols - self.used < 2 {
            return;
        }
        let mut units = [0; 2];
        self.line.runs.push(Run {
            col: self.used,
            cells: 2,
            fg,
            bg,
            text: ch.encode_utf16(&mut units).to_vec(),
            wide: true,
        });
        self.used += 2;
    }
}

fn line(index: usize, cols: usize) -> Line {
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

    let mut builder = Builder {
        cols,
        used: 0,
        line: Line::default(),
    };
    match index {
        1 => builder.narrow(POLISH, 0xFF_D7_5F, DEFAULT_BG),
        2 => {
            for (i, ch) in CJK.chars().enumerate() {
                builder.wide(ch, colour(i), DEFAULT_BG);
            }
            builder.narrow(" ", 0xFF_FF_FF, DEFAULT_BG);
            for ch in EMOJI.chars() {
                builder.wide(ch, 0xFF_FF_FF, 0x20_30_50);
            }
        }
        _ => {}
    }

    let mut n = index * 7 + 3;
    while builder.used < cols {
        n = n.wrapping_mul(31).wrapping_add(17) % 10_007;
        let fg = colour(n);
        // Every third run keeps the default background.
        let bg = if n % 3 == 0 {
            DEFAULT_BG
        } else {
            (colour(n / 3) >> 2) & 0x3F_3F_3F
        };
        builder.narrow(WORDS[n % WORDS.len()], fg, bg);
    }
    builder.line
}

/// A spread of readable 24-bit colours.
fn colour(n: usize) -> Rgb {
    let channel = |k: usize| 0x60 + (n.wrapping_mul(k) % 0xA0) as u32;
    (channel(37) << 16) | (channel(59) << 8) | channel(83)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_fills_the_grid_without_gaps() {
        for cols in [1, 2, 27, 80, 201] {
            let screen = Screen::new(cols, 10);
            for row in 0..screen.rows {
                let mut next = 0;
                for run in &screen.line(row).runs {
                    assert_eq!(run.col, next);
                    if run.wide {
                        assert_eq!(run.cells, 2);
                    } else {
                        assert_eq!(run.cells, run.text.len());
                    }
                    next += run.cells;
                }
                assert_eq!(next, cols);
            }
        }
    }

    #[test]
    fn first_screen_has_polish_and_wide_rows() {
        let screen = Screen::new(120, 30);
        let polish = String::from_utf16_lossy(&screen.line(1).runs[0].text);
        assert_eq!(polish, POLISH);
        let wide = screen.line(2).runs.iter().filter(|run| run.wide).count();
        assert_eq!(wide, CJK.chars().count() + EMOJI.chars().count());
    }

    #[test]
    fn glyph_at_handles_both_widths() {
        let screen = Screen::new(120, 30);
        let (_, text, col) = screen.line(1).glyph_at(2).expect("narrow glyph");
        assert_eq!((String::from_utf16_lossy(text).as_str(), col), ("ż", 2));
        let (_, text, col) = screen.line(2).glyph_at(3).expect("wide glyph");
        assert_eq!((String::from_utf16_lossy(text).as_str(), col), ("文", 2));
        assert!(screen.line(1).glyph_at(120).is_none());
    }

    #[test]
    fn scrolling_changes_the_top_row() {
        let mut screen = Screen::new(40, 10);
        let before = screen.line(1).runs[0].text.clone();
        screen.scroll_one();
        assert_eq!(screen.line(0).runs[0].text, before);
    }
}
