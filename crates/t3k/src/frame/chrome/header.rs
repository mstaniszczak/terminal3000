//! The header of a pane: the quick jump slot, the label, `[Z]` and the
//! attention mark, on the colour of the pane.

use super::super::{CellFlags, PaneFrame};
use super::text::{Style, paint};
use super::{EDIT_BG, EDIT_FG, EditLook, HeaderLook, header_colors};

/// How the columns of a header are used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Parts {
    /// The blank at either end.
    pad: usize,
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
        let mut room = columns - 2 * pad;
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
        canvas.pad_to(parts.pad, style);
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
            canvas.label(" !", 2, style);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::super::ACCENT;
    use super::super::super::PixelRect;
    use super::super::IDLE_GRAY;
    use super::super::text::read;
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
        assert_eq!(shown(24, &look), " 3 project-a [Z] !      ");
        assert_eq!(shown(18, &look), " 3 project… [Z] ! ");
        assert_eq!(shown(12, &look), " 3 p… [Z] ! ");
        assert_eq!(shown(11, &look), " 3 pr… Z ! ");
        assert_eq!(shown(8, &look), " 3 p… ! ");
        assert_eq!(shown(6, &look), " p… ! ");
        assert_eq!(shown(5, &look), " pr… ");
        assert_eq!(shown(4, &look), " p… ");
        assert_eq!(shown(3, &look), "pr…");
        assert_eq!(shown(2, &look), "p…");
        assert_eq!(shown(1, &look), "…");
        assert_eq!(shown(0, &look), "");
        assert_eq!(shown(12, &header("zażółć")), " zażółć     ");
        assert_eq!(shown(9, &header("中文中文")), " 中文中… ");
        // A slot that does not exist is not shown.
        let look = HeaderLook {
            jump: Some(10),
            ..header("a")
        };
        assert_eq!(shown(6, &look), " a    ");
    }

    #[test]
    fn focus_and_colour_decide_the_colours() {
        let colours = |color, focused| {
            let mut frame = frame(8);
            draw(
                &mut frame,
                &HeaderLook {
                    color,
                    focused,
                    ..header("a")
                },
                None,
            );
            let cell = frame.row(0).expect("a row").cells()[7];
            // The margin of the frame has the colour of the header.
            assert_eq!(frame.background, cell.bg);
            (cell.bg, cell.fg)
        };
        assert_eq!(colours(None, true).0, ACCENT);
        assert_eq!(colours(None, false).0, IDLE_GRAY);
        for color in [Some(0xD1_34_38), None] {
            for focused in [true, false] {
                assert_eq!(colours(color, focused), header_colors(color, focused));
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
        assert_eq!(read(&frame), " 1 new          ");
        let cursor = frame.cursor;
        assert_eq!((cursor.visible, cursor.col), (true, 6));
        let cells = frame.row(0).expect("a row").cells();
        assert!(cells[3..15].iter().all(|cell| cell.bg == EDIT_BG));
        assert_ne!(cells[15].bg, EDIT_BG);

        let edit = EditLook {
            text: "a longer name than fits",
            caret: 23,
        };
        draw(&mut frame, &look, Some(&edit));
        assert_eq!(read(&frame), " 1 e than fits  ");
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
