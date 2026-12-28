//! The header of a pane: the marker of the focus, the quick jump slot, the
//! `ALL` mark of a tab that types into all its panes, the label, the zoom mark
//! and the mark of what its alerts say, on the colour of the pane.

use super::super::PixelRect;
use super::alert::{self, AlertMark};
use super::colors::{button_back, marker_color};
use super::text::{Canvas, Room, Style};
use super::{EditLook, HeaderLook, header_colors};
use crate::frame::chrome::place::Scale;

/// How the width of a header is used, from the left; all but the label with the
/// room that keeps it from what comes next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Parts {
    /// The marker of the focus.
    pad: u32,
    jump: u32,
    all: u32,
    label: u32,
    zoom: u32,
    alert: u32,
}

impl Parts {
    fn new(width: u32, look: &HeaderLook<'_>, editing: bool, scale: Scale) -> Self {
        let least = scale.px(24);
        let roomy = width >= scale.px(60);
        let pad = scale.px(if roomy { 10 } else { 4 }).min(width / 4);
        let end = scale.px(if roomy { 8 } else { 2 }).min(width / 4);
        let mut room = width - pad - end;
        // Before everything else: it says where typing goes.
        let all = if look.broadcast {
            scale.px(32).min(room)
        } else {
            0
        };
        room -= all;
        // Each mark only where the label keeps something to read; when there is
        // not room for all, the alert mark comes before the slot, and that before
        // zoom.
        let mut take = |wanted: bool, size: u32| {
            if wanted && room >= size + least {
                room -= size;
                size
            } else {
                0
            }
        };
        let alert = take(look.alert != AlertMark::None && !editing, scale.px(12));
        let jump = take(matches!(look.jump, Some(1..=9)), scale.px(20));
        let zoom = take(look.zoomed && !editing, scale.px(20));
        Self {
            pad,
            jump,
            all,
            label: room,
            zoom,
            alert,
        }
    }
}

pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    (width, height): (u32, u32),
    look: &HeaderLook<'_>,
    edit: Option<&EditLook<'_>>,
) {
    let scale = canvas.scale;
    let parts = Parts::new(width, look, edit.is_some(), scale);
    let (bg, fg) = header_colors(look.color, look.focused);
    let all = PixelRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    canvas.rect(all, (0, 0), bg);
    if look.focused {
        let marker = PixelRect {
            width: scale.px(3).min(parts.pad),
            ..all
        };
        canvas.rect(marker, (0, 0), marker_color(look.color, bg, fg));
        canvas.say("▎");
    }
    let style = Style {
        color: fg,
        bold: look.alert.wants_user(),
    };
    let baseline = canvas.baseline(0, height);
    let room = |left: u32, width: u32| Room {
        left,
        width,
        baseline,
    };
    let side = scale.px(14);
    let back = button_back(bg, fg);
    let mut at = parts.pad;
    if parts.jump > 0
        && let Some(slot) = look.jump
    {
        let digit = char::from(b'0' + slot).to_string();
        canvas.badge(&digit, room(at, side), side, Style::new(fg), back);
        canvas.say(&digit);
        at += parts.jump;
    }
    if parts.all > 0 {
        let space = scale.px(4);
        let wide = parts.all.checked_sub(space).filter(|&wide| wide > 0);
        canvas.all_mark(room(at, wide.unwrap_or(parts.all)), fg);
        at += parts.all;
    }
    if let Some(edit) = edit {
        let inset = scale.px(2);
        // A little to the left, so that the text stays where the label was.
        let left = scale.px(4).min(at);
        let field = PixelRect {
            x: at - left,
            y: inset,
            width: parts.label + left,
            height: height.saturating_sub(2 * inset),
        };
        canvas.field(edit.text, edit.caret, field, baseline);
        return;
    }
    at += canvas.label(look.label, room(at, parts.label), style);
    if parts.zoom > 0 {
        let left = at + (parts.zoom - side);
        canvas.badge("Z", room(left, side), side, Style::new(fg), back);
        canvas.say("[Z]");
        at += parts.zoom;
    }
    if parts.alert > 0 {
        if look.alert.wants_user() {
            let place = room(at + scale.px(2), 0);
            alert::draw_box(canvas, look.alert, place, look.color, fg, true);
        } else {
            let side = scale.px(alert::DOT);
            let dot = PixelRect {
                x: at + scale.px(4),
                y: height.saturating_sub(side) / 2,
                width: side,
                height: side,
            };
            alert::draw_dot(canvas, dot, look.color, fg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::picture::Item;
    use super::super::super::{ACCENT, PaneFrame, Rgb};
    use super::super::text::tests::{FakeFont, caret, glyphs};
    use super::super::{
        ACTIVE_BG, ACTIVE_FG, ATTENTION_FG, BAR_BG, BAR_FG, BROADCAST_BG, Brush, DONE_FG, EDIT_BG,
        FAILED_FG, draw_header,
    };
    use super::*;

    fn header(label: &str) -> HeaderLook<'_> {
        HeaderLook {
            label,
            color: None,
            focused: true,
            jump: None,
            alert: AlertMark::None,
            zoomed: false,
            broadcast: false,
        }
    }

    fn frame(width: u32) -> PaneFrame {
        let rect = PixelRect {
            x: 0,
            y: 0,
            width,
            height: 22,
        };
        PaneFrame::new(rect, 0, 0, BAR_BG)
    }

    fn write(frame: &mut PaneFrame, look: &HeaderLook<'_>, edit: Option<&EditLook<'_>>) -> String {
        let (mut words, mut scratch) = (String::new(), Vec::new());
        let mut brush = Brush {
            font: &mut FakeFont(96),
            scratch: &mut scratch,
        };
        draw_header(frame, look, edit, Scale::new(96), &mut words, &mut brush);
        for item in &frame.picture {
            if let Item::Rect { rect, .. } = item {
                assert!(rect.x + rect.width <= frame.rect.width, "{rect:?}");
                assert!(rect.y + rect.height <= frame.rect.height, "{rect:?}");
            }
        }
        words
    }

    fn shown(width: u32, look: &HeaderLook<'_>) -> String {
        write(&mut frame(width), look, None)
    }

    #[test]
    fn a_header_shows_slot_label_and_marks() {
        let look = HeaderLook {
            jump: Some(3),
            zoomed: true,
            alert: AlertMark::Waiting,
            ..header("project-a")
        };
        // 18 of padding, 12 for the alert mark, 20 for each of the others.
        assert_eq!(shown(200, &look), "▎ 3 project-a [Z] !");
        assert_eq!(shown(130, &look), "▎ 3 projec… [Z] !");
        // Without room for all marks zoom goes first, then the slot.
        assert_eq!(shown(93, &look), "▎ 3 proj… !");
        assert_eq!(shown(73, &look), "▎ proj… !");
        assert_eq!(shown(41, &look), "▎ pro…");
        assert_eq!(shown(4, &look), "▎");
        assert_eq!(shown(0, &look), "▎");
        // A slot that does not exist is not shown.
        let look = HeaderLook {
            jump: Some(10),
            ..header("a")
        };
        assert_eq!(shown(100, &look), "▎ a");
        let look = HeaderLook {
            focused: false,
            ..header("zażółć 中文")
        };
        assert_eq!(shown(200, &look), "zażółć 中文");
    }

    #[test]
    fn a_header_marks_what_its_alerts_say() {
        for (alert, color, size, text) in [
            (AlertMark::Waiting, ATTENTION_FG, (10, 14), "▎ a !"),
            (AlertMark::Failed, FAILED_FG, (10, 14), "▎ a !"),
            (AlertMark::Done, DONE_FG, (6, 6), "▎ a ◦"),
        ] {
            for width in 0..120 {
                let look = HeaderLook {
                    alert,
                    ..header("a")
                };
                let mut frame = frame(width);
                let shown = write(&mut frame, &look, None);
                let rects = rects(&frame);
                let mark = rects.iter().find(|&&(_, found)| found == color);
                if width >= 60 {
                    assert_eq!(shown, text);
                    let (rect, _) = mark.expect("the mark");
                    assert_eq!((rect.width, rect.height), size, "{alert:?}");
                }
            }
        }
    }

    #[test]
    fn a_header_that_takes_what_is_typed_elsewhere_says_so() {
        let look = HeaderLook {
            jump: Some(3),
            zoomed: true,
            alert: AlertMark::Waiting,
            broadcast: true,
            ..header("project-a")
        };
        assert_eq!(shown(200, &look), "▎ 3 [ALL] project-a [Z] !");
        // Everything else gives way to the mark.
        assert_eq!(shown(100, &look), "▎ [ALL] pro… !");
        assert_eq!(shown(50, &look), "▎ [ALL] …");
        assert_eq!(shown(20, &look), "▎ [ALL]");
        assert_eq!(shown(0, &look), "▎");
        // Its box has a colour no header has, in an edge of the text colour.
        for color in [None, Some(0xD1_34_38)] {
            for focused in [true, false] {
                let mut frame = frame(200);
                let look = HeaderLook {
                    color,
                    focused,
                    ..look
                };
                write(&mut frame, &look, None);
                let (bg, fg) = header_colors(color, focused);
                let rects = rects(&frame);
                let inner = rects.iter().position(|&(_, color)| color == BROADCAST_BG);
                let inner = inner.expect("the box");
                assert_ne!(bg, BROADCAST_BG);
                assert_eq!(rects[inner - 1].1, fg);
                assert!(rects[inner].0.width < rects[inner - 1].0.width);
            }
        }
    }

    fn rects(frame: &PaneFrame) -> Vec<(PixelRect, Rgb)> {
        frame
            .picture
            .iter()
            .filter_map(|item| match *item {
                Item::Rect { rect, color, .. } => Some((rect, color)),
                _ => None,
            })
            .collect()
    }

    fn text_color(frame: &PaneFrame) -> Rgb {
        frame
            .picture
            .iter()
            .find_map(|item| match item {
                Item::Glyph(glyph) => Some(glyph.color),
                _ => None,
            })
            .expect("a text")
    }

    #[test]
    fn focus_and_tint_decide_the_colours() {
        for color in [None, Some(0xD1_34_38)] {
            for focused in [true, false] {
                let mut frame = frame(200);
                let look = HeaderLook {
                    color,
                    focused,
                    ..header("a")
                };
                write(&mut frame, &look, None);
                let (bg, fg) = header_colors(color, focused);
                let rects = rects(&frame);
                // All of the header has its colour, whatever the frame has.
                assert_eq!(rects[0], (frame.rect, bg));
                assert_eq!(text_color(&frame), fg);
                assert_eq!(rects.len(), 1 + usize::from(focused));
                if focused {
                    assert_eq!(rects[1].1, marker_color(color, bg, fg));
                    assert_eq!((rects[1].0.width, rects[1].0.height), (3, 22));
                }
                // The label does not move with the focus.
                assert_eq!(glyphs(&frame.picture), [('a', 10.0)]);
            }
        }
        assert_eq!(header_colors(None, true), (ACTIVE_BG, ACTIVE_FG));
        assert_eq!(marker_color(None, ACTIVE_BG, ACTIVE_FG), ACCENT);
        assert_eq!(header_colors(None, false), (BAR_BG, BAR_FG));
    }

    #[test]
    fn a_name_being_typed_replaces_the_label() {
        let mut frame = frame(160);
        let look = HeaderLook {
            jump: Some(1),
            zoomed: true,
            alert: AlertMark::Waiting,
            ..header("old")
        };
        let edit = EditLook {
            text: "new",
            caret: 3,
        };
        assert_eq!(write(&mut frame, &look, Some(&edit)), "▎ 1 new");
        let (field, _) = *rects(&frame)
            .iter()
            .find(|(_, color)| *color == EDIT_BG)
            .expect("a field");
        assert_eq!((field.x, field.width), (26, 126));
        // The text starts where the label would.
        assert_eq!(glyphs(&frame.picture)[1], ('n', 30.0));
        assert_eq!(caret(&frame.picture).map(|rect| rect.x), Some(51));
        // The same field again changes nothing.
        frame.damage.clear();
        write(&mut frame, &look, Some(&edit));
        assert!(frame.damage.is_empty());
        assert_eq!(write(&mut frame, &look, None), "▎ 1 old [Z] !");

        // Any width, without a panic and with the caret inside.
        for width in 0..200 {
            let mut frame = self::frame(width);
            let edit = EditLook {
                text: "a longer name than fits",
                caret: 23,
            };
            write(&mut frame, &look, Some(&edit));
            if let Some(caret) = caret(&frame.picture) {
                assert!(caret.x + caret.width <= width);
            }
        }
    }

    #[test]
    fn drawing_the_same_header_again_damages_nothing() {
        let mut frame = frame(200);
        let mut again = |look: &HeaderLook<'_>| {
            frame.damage.clear();
            write(&mut frame, look, None);
            !frame.damage.is_empty()
        };
        let look = header("zażó\u{301}łć 中");
        assert!(again(&look));
        assert!(!again(&look));
        let blink = HeaderLook {
            alert: AlertMark::Waiting,
            ..look
        };
        assert!(again(&blink));
        assert!(!again(&blink));
        let unfocused = HeaderLook {
            focused: false,
            ..look
        };
        assert!(again(&unfocused));
    }
}
