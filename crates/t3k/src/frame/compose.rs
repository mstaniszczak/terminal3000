//! How one cell looks: colours after inverse, dim and the block cursor, and the
//! decorations the shader draws.

use super::chrome::black_or_white;
use super::{Cell, CellFlags, Cursor, CursorShape, Rgb};

// Flags of one quad; must match `shaders.hlsl`.
pub const DRAW_COLOR: u32 = 1;
pub const DRAW_BLANK: u32 = 2;
pub const DRAW_UNDERLINE: u32 = 4;
pub const DRAW_STRIKEOUT: u32 = 8;
pub const DRAW_CURSOR_UNDERLINE: u32 = 16;
pub const DRAW_CURSOR_BEAM: u32 = 32;
pub const DRAW_CURSOR_HOLLOW: u32 = 64;
/// The coverage of the glyph is shown as it is, without the correction for
/// text: shapes the renderer draws itself.
pub const DRAW_PLAIN: u32 = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
    /// `DRAW_*` flags, without the ones that depend on the glyph.
    pub flags: u32,
    pub wide: bool,
    /// Bit 0 bold, bit 1 italic.
    pub style: u8,
}

/// Whether a pane with this background is a light one: black text reads better
/// on it than white.
pub fn is_light(background: Rgb) -> bool {
    black_or_white(background) == 0x00_00_00
}

/// Dim text. In a dark pane, two thirds of each channel. In a light one that
/// would make the text stand out more, so it goes a third of the way to the
/// background of its cell instead.
fn dimmed(fg: Rgb, bg: Rgb, light: bool) -> Rgb {
    let toward = if light { bg } else { 0 };
    let channel = |shift: u32| {
        let (fg, toward) = ((fg >> shift) & 0xFF, (toward >> shift) & 0xFF);
        ((fg * 2 + toward) / 3) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// The look of the cell at `(col, row)`, or `None` when the wide character to
/// the left covers it. `light` says that the pane is one, see [`is_light`].
pub fn look(cells: &[Cell], col: usize, row: u16, cursor: &Cursor, light: bool) -> Option<Look> {
    let cell = cells.get(col)?;
    let covered = |col: usize| {
        col > 0
            && cells
                .get(col - 1)
                .is_some_and(|left| left.flags.contains(CellFlags::WIDE))
            && cells
                .get(col)
                .is_some_and(|cell| cell.flags.contains(CellFlags::WIDE_SPACER))
    };
    // A spacer with no wide character before it is an ordinary blank cell.
    if covered(col) {
        return None;
    }
    let flags = cell.flags;
    let wide = flags.contains(CellFlags::WIDE);
    let mut fg = cell.fg;
    let mut bg = cell.bg;
    if flags.contains(CellFlags::DIM) {
        fg = dimmed(fg, bg, light);
    }
    if flags.contains(CellFlags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }

    let mut draw = 0;
    if flags.contains(CellFlags::UNDERLINE) {
        draw |= DRAW_UNDERLINE;
    }
    if flags.contains(CellFlags::STRIKEOUT) {
        draw |= DRAW_STRIKEOUT;
    }
    let at = usize::from(cursor.col);
    let under_cursor =
        cursor.visible && cursor.row == row && (at == col || (wide && at == col + 1));
    if under_cursor {
        match cursor.shape {
            CursorShape::Block => {
                fg = bg;
                bg = cursor.color;
            }
            CursorShape::Underline => draw |= DRAW_CURSOR_UNDERLINE,
            CursorShape::Beam => draw |= DRAW_CURSOR_BEAM,
            CursorShape::HollowBlock => draw |= DRAW_CURSOR_HOLLOW,
        }
    }

    Some(Look {
        fg,
        bg,
        cursor: cursor.color,
        flags: draw,
        wide,
        style: u8::from(flags.contains(CellFlags::BOLD))
            | (u8::from(flags.contains(CellFlags::ITALIC)) << 1),
    })
}

#[cfg(test)]
mod tests {
    use t3k_core::default_color;

    use super::*;
    use crate::frame::chrome::tinted_paper;
    use crate::frame::terminal::{default_background, packed};

    fn cell(flags: CellFlags) -> Cell {
        Cell {
            ch: 'a',
            fg: 0x90_60_30,
            bg: 0x00_00_10,
            flags,
        }
    }

    fn cursor(shape: CursorShape, col: u16) -> Cursor {
        Cursor {
            col,
            row: 0,
            shape,
            visible: true,
            color: 0xEEEEEE,
        }
    }

    fn one(flags: CellFlags, cursor: Cursor) -> Look {
        look(&[cell(flags)], 0, 0, &cursor, false).expect("drawn")
    }

    #[test]
    fn dim_applies_to_the_foreground_before_inverse() {
        let plain = one(CellFlags::default(), Cursor::default());
        assert_eq!((plain.fg, plain.bg), (0x90_60_30, 0x00_00_10));
        let both = one(CellFlags::DIM | CellFlags::INVERSE, Cursor::default());
        assert_eq!((both.fg, both.bg), (0x00_00_10, 0x60_40_20));
    }

    fn channels(color: Rgb) -> [u32; 3] {
        [color >> 16 & 0xFF, color >> 8 & 0xFF, color & 0xFF]
    }

    /// The colours of a dim cell of these two, in a pane of `paper`.
    fn dim(fg: Rgb, bg: Rgb, paper: Rgb) -> Look {
        let cells = [Cell {
            ch: 'a',
            fg,
            bg,
            flags: CellFlags::DIM,
        }];
        let cursor = Cursor::default();
        look(&cells, 0, 0, &cursor, is_light(paper)).expect("drawn")
    }

    /// Every text colour of the built-in palette on every background of it.
    #[test]
    fn dim_text_of_the_built_in_colours_is_two_thirds_of_each_channel() {
        // The entries up to the cursor and its followers.
        let colours: Vec<Rgb> = (0..269).map(|i| packed(default_color(i))).collect();
        let paper = default_background();
        assert!(!is_light(paper));
        // A tint, even a white one, leaves the pane dark.
        assert!(!is_light(tinted_paper(paper, 0xFF_FF_FF)));
        for &fg in &colours {
            let [r, g, b] = channels(fg).map(|channel| channel * 2 / 3);
            let expected = r << 16 | g << 8 | b;
            for &bg in &colours {
                let look = dim(fg, bg, paper);
                assert_eq!((look.fg, look.bg), (expected, bg), "#{fg:06X} #{bg:06X}");
            }
        }
    }

    #[test]
    fn dim_text_of_a_light_pane_goes_towards_its_background() {
        let paper = 0xFD_F6_E3;
        assert!(is_light(paper));
        for (fg, expected) in [
            (0x58_6E_75, 0x8F_9B_99),
            // Black, which two thirds would leave as it is.
            (0x00_00_00, 0x54_52_4B),
            (paper, paper),
        ] {
            let look = dim(fg, paper, paper);
            assert_eq!((look.fg, look.bg), (expected, paper), "#{fg:06X}");
        }
        // Every channel ends between the two, whatever the cell's are, and a
        // dark cell of a light pane fades towards its own background.
        for (fg, bg) in [(0x10_20_30, 0xF0_E0_D0), (0xF0_F0_F0, 0x20_20_40)] {
            let look = dim(fg, bg, paper);
            for ((dimmed, fg), bg) in channels(look.fg)
                .into_iter()
                .zip(channels(fg))
                .zip(channels(bg))
            {
                assert!(dimmed >= fg.min(bg) && dimmed <= fg.max(bg), "{look:?}");
                assert!(dimmed.abs_diff(bg) < fg.abs_diff(bg), "{look:?}");
            }
        }
    }

    #[test]
    fn styles_and_decorations_map_to_flags() {
        let look = one(
            CellFlags::BOLD | CellFlags::ITALIC | CellFlags::UNDERLINE | CellFlags::STRIKEOUT,
            Cursor::default(),
        );
        assert_eq!(look.style, 3);
        assert_eq!(look.flags, DRAW_UNDERLINE | DRAW_STRIKEOUT);
        assert_eq!(one(CellFlags::ITALIC, Cursor::default()).style, 2);
    }

    #[test]
    fn a_block_cursor_recolours_and_the_others_draw_lines() {
        let block = one(CellFlags::default(), cursor(CursorShape::Block, 0));
        assert_eq!((block.fg, block.bg, block.flags), (0x00_00_10, 0xEEEEEE, 0));
        for (shape, flag) in [
            (CursorShape::Underline, DRAW_CURSOR_UNDERLINE),
            (CursorShape::Beam, DRAW_CURSOR_BEAM),
            (CursorShape::HollowBlock, DRAW_CURSOR_HOLLOW),
        ] {
            let look = one(CellFlags::default(), cursor(shape, 0));
            assert_eq!((look.bg, look.flags), (0x00_00_10, flag));
        }
        let mut hidden = cursor(CursorShape::Block, 0);
        hidden.visible = false;
        assert_eq!(one(CellFlags::default(), hidden).bg, 0x00_00_10);
    }

    #[test]
    fn a_wide_character_takes_the_cursor_of_its_spacer() {
        let cells = [cell(CellFlags::WIDE), cell(CellFlags::WIDE_SPACER)];
        let cursor = cursor(CursorShape::Block, 1);
        let wide = look(&cells, 0, 0, &cursor, false).expect("drawn");
        assert!(wide.wide);
        assert_eq!(wide.bg, 0xEEEEEE);
        assert_eq!(look(&cells, 1, 0, &cursor, false), None);
    }

    #[test]
    fn a_lone_spacer_is_drawn_as_a_cell() {
        let cells = [cell(CellFlags::default()), cell(CellFlags::WIDE_SPACER)];
        assert!(look(&cells, 1, 0, &Cursor::default(), false).is_some());
        assert!(look(&cells, 2, 0, &Cursor::default(), false).is_none());
    }
}
