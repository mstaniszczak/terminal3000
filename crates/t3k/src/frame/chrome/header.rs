//! The header of a pane: the marker of the focus, the quick jump slot, the
//! label, `[Z]` and the attention mark, on the colour of the pane.

use super::super::{CellFlags, PaneFrame};
use super::colors::{mark_color, marker_color};
use super::text::{Style, paint};
use super::{ATTENTION_FG, EDIT_BG, EDIT_FG, EditLook, HeaderLook, MARKER_GLYPH, header_colors};

/// Narrowest header with a blank after the marker.
const INDENT_FROM: usize = 8;

/// How the columns of a header are used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Parts {
    /// The column at either end; the left one holds the marker of the focus.
    pad: usize,
    /// The blank between the marker and what follows it.
    indent: usize,
    /// The slot with the blank after it.
    jump: usize,
    label: usize,
    /// The marks with the blanks before them.
    zoom: usize,
    attention: usize,
}

impl Parts {
    fn new(columns: usize, look: &HeaderLook<'_>, editing: bool) -> Self {
        let pad = usize::from(columns >= 4);
        let indent = usize::from(columns >= INDENT_FROM);
        let mut room = columns - 2 * pad - indent;
        // Each mark only where the label keeps two columns; when there is not
        // room for all, attention comes before the slot, and that before zoom.
        let mut take = |width: usize| {
            if room >= width + 2 {
                room -= width;
                width
            } else {
                0
            }
        };
        let attention = if look.attention && !editing {
            take(2)
        } else {
            0
        };
        let jump = match look.jump {
            Some(1..=9) => take(2),
            _ => 0,
        };
        let mut zoom = 0;
        if look.zoomed && !editing {
            zoom = take(4);
            if zoom == 0 {
                zoom = take(2);
            }
        }
        Self {
            pad,
            indent,
            jump,
            label: room,
            zoom,
            attention,
        }
    }
}

pub(super) fn draw(frame: &mut PaneFrame, look: &HeaderLook<'_>, edit: Option<&EditLook<'_>>) {
    let columns = usize::from(frame.cols());
    let parts = Parts::new(columns, look, edit.is_some());
    let (bg, fg) = header_colors(look.color, look.focused);
    let mut style = Style::new(fg, bg);
    if look.attention {
        style.flags = CellFlags::BOLD;
    }
    paint(frame, bg, style, |canvas| {
        if parts.pad > 0 {
            let marker = if look.focused { MARKER_GLYPH } else { ' ' };
            let fg = marker_color(look.color, bg, fg);
            canvas.put(marker, 1, Style::new(fg, bg));
        }
        canvas.pad_to(parts.pad + parts.indent, style);
        if parts.jump > 0
            && let Some(slot) = look.jump
        {
            canvas.put(char::from(b'0' + slot), 1, style);
            canvas.put(' ', 1, style);
        }
        if let Some(edit) = edit {
            let field = Style::new(EDIT_FG, EDIT_BG);
            canvas.field(edit.text, edit.caret, parts.label, field);
            return;
        }
        canvas.label(look.label, parts.label, style);
        match parts.zoom {
            4 => canvas.label(" [Z]", 4, style),
            2 => canvas.label(" Z", 2, style),
            _ => {}
        }
        if parts.attention > 0 {
            let mut mark = style;
            mark.fg = mark_color(look.color, ATTENTION_FG, fg);
            canvas.label(" !", 2, mark);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::super::{ACCENT, PixelRect};
    use super::super::text::read;
    use super::super::{ACTIVE_BG, ACTIVE_FG, BAR_BG, BAR_FG};
    use super::*;

    fn header(label: &str) -> HeaderLook<'_> {
        HeaderLook {
            label,
            color: None,
            focused: true,
            jump: None,
            attention: false,
            zoomed: false,
        }
    }

    fn frame(columns: u16) -> PaneFrame {
        PaneFrame::new(PixelRect::default(), columns, 1, 0)
    }

    fn shown(columns: u16, look: &HeaderLook<'_>) -> String {
        let mut frame = frame(columns);
        draw(&mut frame, look, None);
        read(&frame)
    }

    #[test]
    fn a_header_shows_slot_label_and_marks() {
        let look = HeaderLook {
            jump: Some(3),
            zoomed: true,
            attention: true,
            ..header("project-a")
        };
        assert_eq!(shown(24, &look), "▎ 3 project-a [Z] !     ");
        assert_eq!(shown(18, &look), "▎ 3 projec… [Z] ! ");
        assert_eq!(shown(13, &look), "▎ 3 p… [Z] ! ");
        assert_eq!(shown(12, &look), "▎ 3 pr… Z ! ");
        assert_eq!(shown(9, &look), "▎ 3 p… ! ");
        assert_eq!(shown(8, &look), "▎ pr… ! ");
        assert_eq!(shown(7, &look), "▎pr… ! ");
        assert_eq!(shown(6, &look), "▎p… ! ");
        assert_eq!(shown(5, &look), "▎pr… ");
        assert_eq!(shown(4, &look), "▎p… ");
        assert_eq!(shown(3, &look), "pr…");
        assert_eq!(shown(2, &look), "p…");
        assert_eq!(shown(1, &look), "…");
        assert_eq!(shown(0, &look), "");
        assert_eq!(shown(12, &header("zażółć")), "▎ zażółć    ");
        assert_eq!(shown(9, &header("中文中文")), "▎ 中文…  ");
        // A slot that does not exist is not shown.
        let look = HeaderLook {
            jump: Some(10),
            ..header("a")
        };
        assert_eq!(shown(6, &look), "▎a    ");
        // Without the focus the marker is a blank and nothing moves.
        let look = HeaderLook {
            focused: false,
            ..header("a")
        };
        assert_eq!(shown(10, &look), "  a       ");
    }

    /// The colours of the marker, the label and the attention mark.
    fn painted(color: Option<u32>, focused: bool) -> [(u32, u32); 3] {
        let mut frame = frame(10);
        let look = HeaderLook {
            color,
            focused,
            attention: true,
            ..header("a")
        };
        draw(&mut frame, &look, None);
        assert_eq!(read(&frame).chars().nth(4), Some('!'));
        let cells = frame.row(0).expect("a row").cells();
        // The margin of the frame has the colour of the header.
        assert!(cells.iter().all(|cell| cell.bg == frame.background));
        [0, 2, 4].map(|col: usize| (cells[col].bg, cells[col].fg))
    }

    #[test]
    fn focus_decides_the_colours() {
        assert_eq!(
            painted(None, true),
            [
                (ACTIVE_BG, ACCENT),
                (ACTIVE_BG, ACTIVE_FG),
                (ACTIVE_BG, ATTENTION_FG)
            ]
        );
        let idle = painted(None, false);
        assert_eq!(idle[1..], [(BAR_BG, BAR_FG), (BAR_BG, ATTENTION_FG)]);
    }

    #[test]
    fn a_tinted_header_has_its_colour_with_and_without_the_focus() {
        for focused in [true, false] {
            let (bg, fg) = header_colors(Some(0xD1_34_38), focused);
            assert_ne!(bg, header_colors(None, focused).0);
            let [marker, label, attention] = painted(Some(0xD1_34_38), focused);
            assert_eq!([label, attention], [(bg, fg), (bg, fg)]);
            assert_eq!(marker.0, bg);
            if focused {
                assert_eq!(marker.1, marker_color(Some(0xD1_34_38), bg, fg));
            }
        }
    }

    #[test]
    fn a_name_being_typed_replaces_the_label() {
        let mut frame = frame(16);
        let look = HeaderLook {
            jump: Some(1),
            zoomed: true,
            attention: true,
            ..header("old")
        };
        let edit = EditLook {
            text: "new",
            caret: 3,
        };
        draw(&mut frame, &look, Some(&edit));
        assert_eq!(read(&frame), "▎ 1 new         ");
        let cursor = frame.cursor;
        assert_eq!((cursor.visible, cursor.col), (true, 7));
        let cells = frame.row(0).expect("a row").cells();
        assert!(cells[4..15].iter().all(|cell| cell.bg == EDIT_BG));
        assert_ne!(cells[15].bg, EDIT_BG);

        let edit = EditLook {
            text: "a longer name than fits",
            caret: 23,
        };
        draw(&mut frame, &look, Some(&edit));
        assert_eq!(read(&frame), "▎ 1  than fits  ");
        assert_eq!(frame.cursor.col, 14);
        // The same field again changes nothing.
        frame.damage.clear();
        draw(&mut frame, &look, Some(&edit));
        assert!(frame.damage.is_empty());
        draw(&mut frame, &look, None);
        assert!(!frame.cursor.visible);

        // Any width, without a panic and with the caret inside.
        for columns in 0..20 {
            let mut frame = self::frame(columns);
            draw(&mut frame, &look, Some(&edit));
            assert!(!frame.cursor.visible || frame.cursor.col < columns);
        }
    }

    #[test]
    fn a_name_being_typed_fits_a_narrow_header() {
        let edit = EditLook {
            text: "abcdefghij",
            caret: 10,
        };
        // The columns, the slot, then the start and width of the field.
        for (columns, jump, start, width) in [
            // Below 8 the field follows the marker directly.
            (7, None, 1, 5),
            (7, Some(1), 3, 3),
            (4, None, 1, 2),
            (4, Some(1), 1, 2),
            // Below 4 there is no marker either.
            (3, None, 0, 3),
            (1, None, 0, 1),
        ] {
            let mut frame = frame(columns);
            let look = HeaderLook {
                jump,
                zoomed: true,
                attention: true,
                ..header("old")
            };
            draw(&mut frame, &look, Some(&edit));
            let cells = frame.row(0).expect("a row").cells();
            let field: Vec<u16> = (0..columns)
                .filter(|&at| cells[usize::from(at)].bg == EDIT_BG)
                .collect();
            let expected: Vec<u16> = (start..start + width).collect();
            assert_eq!(field, expected, "{columns} {jump:?}");
            let cursor = frame.cursor;
            assert_eq!(
                (cursor.visible, cursor.col),
                (true, start + width - 1),
                "{columns} {jump:?}"
            );
        }
    }

    #[test]
    fn drawing_the_same_header_again_damages_nothing() {
        let mut frame = frame(20);
        let mut again = |look: &HeaderLook<'_>| {
            frame.damage.clear();
            draw(&mut frame, look, None);
            (!frame.damage.is_empty(), frame.damage.is_all())
        };
        let look = header("zażó\u{301}łć 中");
        // A new colour redraws the margin too.
        assert_eq!(again(&look), (true, true));
        assert_eq!(again(&look), (false, false));
        // A blink changes the row only.
        let blink = HeaderLook {
            attention: true,
            ..look
        };
        assert_eq!(again(&blink), (true, false));
        assert_eq!(again(&blink), (false, false));
        assert_eq!(again(&look), (true, false));
        let unfocused = HeaderLook {
            focused: false,
            ..look
        };
        assert_eq!(again(&unfocused), (true, true));
    }
}
