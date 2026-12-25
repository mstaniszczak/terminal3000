//! How one cell looks: colours after inverse, dim and the block cursor, and the
//! decorations the shader draws.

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

/// Two thirds of each channel.
fn dimmed(rgb: Rgb) -> Rgb {
    let channel = |shift: u32| (((rgb >> shift) & 0xFF) * 2 / 3) << shift;
    channel(16) | channel(8) | channel(0)
}

/// The look of the cell at `(col, row)`, or `None` when the wide character to
/// the left covers it.
pub fn look(cells: &[Cell], col: usize, row: u16, cursor: &Cursor) -> Option<Look> {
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
        fg = dimmed(fg);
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
    use super::*;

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
        look(&[cell(flags)], 0, 0, &cursor).expect("drawn")
    }

    #[test]
    fn dim_applies_to_the_foreground_before_inverse() {
        let plain = one(CellFlags::default(), Cursor::default());
        assert_eq!((plain.fg, plain.bg), (0x90_60_30, 0x00_00_10));
        let both = one(CellFlags::DIM | CellFlags::INVERSE, Cursor::default());
        assert_eq!((both.fg, both.bg), (0x00_00_10, 0x60_40_20));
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
        let wide = look(&cells, 0, 0, &cursor).expect("drawn");
        assert!(wide.wide);
        assert_eq!(wide.bg, 0xEEEEEE);
        assert_eq!(look(&cells, 1, 0, &cursor), None);
    }

    #[test]
    fn a_lone_spacer_is_drawn_as_a_cell() {
        let cells = [cell(CellFlags::default()), cell(CellFlags::WIDE_SPACER)];
        assert!(look(&cells, 1, 0, &Cursor::default()).is_some());
        assert!(look(&cells, 2, 0, &Cursor::default()).is_none());
    }
}
