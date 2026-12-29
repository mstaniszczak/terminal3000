//! The search bar of a pane: a box over its upper right corner, or its lower one
//! where the upper one would hide what matters, with the text, what was found,
//! two buttons to move and one to close.

use std::ops::Range;

use super::super::{PaneFrame, PixelRect};
use super::place::Scale;
use super::text::{self, Canvas, Room, Style};
use super::{ACTIVE_FG, BAR_BG, BAR_FG, Brush, EditLook, FAILED_FG, SEPARATOR_FG};

/// The size of the bar at 96 DPI; a narrower pane narrows it.
const WIDTH: u32 = 360;
const HEIGHT: u32 = 30;
/// What it keeps from the sides of the pane.
const APART: u32 = 6;
const ABOVE: u32 = 2;
/// A button.
const BUTTON: u32 = 24;
/// The room for what was found, and the narrowest field that leaves it.
const STATUS: u32 = 104;
const FIELD: u32 = 60;

/// What the bar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FindLook<'a> {
    pub edit: EditLook<'a>,
    /// All of the text is selected.
    pub selected: bool,
    /// Typing goes to the bar.
    pub has_keys: bool,
    /// Which match of how many, or that there is none.
    pub status: &'a str,
    /// There is no match.
    pub none: bool,
}

/// What a click on the bar means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindHit {
    /// The field, where the pointer is the one of a text.
    Field,
    /// What was found, and whatever else is no button.
    Status,
    Older,
    Newer,
    Close,
}

/// Where the bar of a pane at `pane` goes, with cells `cell` pixels high.
/// `message` says that the last row of the pane shows a message, which the bar
/// is not to hide.
pub fn bar_rect(
    pane: PixelRect,
    scale: Scale,
    cell: u32,
    bottom: bool,
    message: bool,
) -> PixelRect {
    let apart = scale.px(APART).min(pane.width / 8);
    let width = scale.px(WIDTH).min(pane.width - 2 * apart);
    let height = scale.px(HEIGHT).min(pane.height);
    let above = scale.px(ABOVE).min(pane.height - height);
    let y = if bottom {
        // The rows are counted from the top: what is left over of the height
        // lies below the last one.
        let end = if message {
            (pane.height / cell.max(1)).saturating_sub(1) * cell
        } else {
            pane.height
        };
        pane.y + end.saturating_sub(height + above)
    } else {
        pane.y + above
    };
    PixelRect {
        x: pane.x + pane.width - apart - width,
        y,
        width,
        height,
    }
}

/// How many rows of a pane the bar lies over, at least in part.
pub fn covered_rows(scale: Scale, cell: u32) -> u16 {
    let height = scale.px(HEIGHT) + scale.px(ABOVE);
    u16::try_from(height.div_ceil(cell.max(1))).unwrap_or(u16::MAX)
}

/// The rows of a pane at `pane` that a bar at `bar` lies over, at least in
/// part.
pub fn rows_under(pane: PixelRect, bar: PixelRect, cell: u32) -> Range<u16> {
    let cell = cell.max(1);
    let row = |row: u32| u16::try_from(row).unwrap_or(u16::MAX);
    let top = bar.y.saturating_sub(pane.y);
    row(top / cell)..row(top.saturating_add(bar.height).div_ceil(cell))
}

/// Whether the bar stands better at the bottom of a pane of `rows` rows, of
/// which it covers `covered`: the current match, on the rows `current`, is kept
/// free first, then the row of the cursor.
pub fn stands_at_bottom(
    rows: u16,
    covered: u16,
    cursor: Option<u16>,
    current: Option<(u16, u16)>,
) -> bool {
    let lower = rows.saturating_sub(covered);
    let top_hides_match = current.is_some_and(|(first, _)| first < covered);
    let bottom_hides_match = current.is_some_and(|(_, last)| last >= lower);
    let top_hides_cursor = cursor.is_some_and(|row| row < covered);
    let bottom_hides_cursor = cursor.is_some_and(|row| row >= lower);
    !bottom_hides_match && (top_hides_match || top_hides_cursor && !bottom_hides_cursor)
}

/// Makes the picture of the bar in `frame` and marks it if it differs from the
/// one before. `hits` learns what the columns of pixels of the bar are, and
/// `words` what it says.
pub fn draw_find(
    frame: &mut PaneFrame,
    look: &FindLook<'_>,
    scale: Scale,
    hits: &mut Vec<(Range<u32>, FindHit)>,
    words: &mut String,
    brush: &mut Brush<'_>,
) {
    brush.scratch.clear();
    words.clear();
    hits.clear();
    let mut canvas = Canvas {
        items: brush.scratch,
        font: brush.font,
        scale,
        words,
    };
    draw(
        &mut canvas,
        (frame.rect.width, frame.rect.height),
        look,
        hits,
    );
    text::show(frame, brush.scratch);
}

fn draw(
    canvas: &mut Canvas<'_>,
    (width, height): (u32, u32),
    look: &FindLook<'_>,
    hits: &mut Vec<(Range<u32>, FindHit)>,
) {
    let scale = canvas.scale;
    let whole = PixelRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    // An edge, so that the bar stands out of whatever the pane shows.
    let line = scale.line();
    canvas.rect(whole, (0, 0), SEPARATOR_FG);
    let inner = PixelRect {
        x: line,
        y: line,
        width: width.saturating_sub(2 * line),
        height: height.saturating_sub(2 * line),
    };
    canvas.rect(inner, (0, 0), BAR_BG);

    let pad = scale.px(4).min(width / 16);
    let button = scale.px(BUTTON).min(width.saturating_sub(2 * pad) / 4);
    let buttons = width.saturating_sub(pad + 3 * button);
    let room = buttons.saturating_sub(2 * pad);
    let status = if room >= scale.px(STATUS + FIELD) {
        scale.px(STATUS)
    } else {
        0
    };
    let field = PixelRect {
        x: pad,
        y: pad.min(height / 4),
        width: room.saturating_sub(status),
        height: height - 2 * pad.min(height / 4),
    };
    let baseline = canvas.baseline(0, height);
    let edit = look.edit;
    canvas.field_marked(
        edit.text,
        edit.caret,
        field,
        baseline,
        (look.selected, look.has_keys),
    );
    let color = if look.none { FAILED_FG } else { BAR_FG };
    let said = Room {
        left: field.x + field.width + pad,
        width: status.saturating_sub(pad),
        baseline,
    };
    if status > 0 {
        canvas.centered(look.status, said, Style::new(color));
    } else {
        canvas.say(look.status);
    }

    let field_end = field.x + field.width;
    hits.push((0..field_end, FindHit::Field));
    hits.push((field_end..buttons, FindHit::Status));
    let mut left = buttons;
    for hit in [FindHit::Older, FindHit::Newer, FindHit::Close] {
        let area = PixelRect {
            x: left,
            y: 0,
            width: button,
            height,
        };
        match hit {
            FindHit::Older => canvas.chevron(area, true, ACTIVE_FG),
            FindHit::Newer => canvas.chevron(area, false, ACTIVE_FG),
            _ => canvas.cross(area, ACTIVE_FG),
        }
        hits.push((left..left + button, hit));
        left += button;
    }
}

#[cfg(test)]
mod tests {
    use super::super::text::tests::{FakeFont, caret};
    use super::*;

    const PANE: PixelRect = PixelRect {
        x: 100,
        y: 52,
        width: 800,
        height: 400,
    };

    #[test]
    fn the_bar_stands_at_the_right_edge_of_its_pane() {
        let scale = Scale::new(96);
        let top = bar_rect(PANE, scale, 20, false, false);
        assert_eq!((top.x, top.y, top.width, top.height), (534, 54, 360, 30));
        assert_eq!(bar_rect(PANE, scale, 20, true, false).y, 420);
        // Above the message on the bottom row.
        assert_eq!(bar_rect(PANE, scale, 20, true, true).y, 400);
        // What is left over of the height lies below the last row, which the
        // message is on.
        let odd = PixelRect {
            height: 419,
            ..PANE
        };
        let above = bar_rect(odd, scale, 20, true, true);
        assert_eq!(above.y + above.height, PANE.y + 380 - 2);
        assert_eq!(bar_rect(odd, scale, 20, true, false).y, 439);
        assert_eq!(covered_rows(scale, 20), 2);
        assert_eq!(covered_rows(Scale::new(192), 20), 4);
        assert_eq!(covered_rows(scale, 0), 32);
        // Any pane, without a panic and inside of it.
        for width in [0, 1, 7, 40, 200] {
            for height in [0, 1, 20, 33] {
                let pane = PixelRect {
                    width,
                    height,
                    ..PANE
                };
                for bottom in [false, true] {
                    let bar = bar_rect(pane, scale, 20, bottom, true);
                    assert!(bar.x >= pane.x && bar.x + bar.width <= pane.x + width);
                    assert!(bar.y >= pane.y && bar.y + bar.height <= pane.y + height);
                }
            }
        }
    }

    #[test]
    fn the_bar_leaves_the_current_match_and_then_the_cursor_free() {
        let at = |cursor, current| stands_at_bottom(24, 2, cursor, current);
        assert!(!at(None, None));
        assert!(!at(Some(23), None));
        assert!(at(Some(0), None));
        assert!(at(Some(23), Some((1, 1))));
        assert!(!at(Some(0), Some((22, 22))));
        assert!(!at(Some(10), Some((10, 10))));
        // Too small for either place: the top one.
        assert!(!stands_at_bottom(2, 2, Some(0), Some((0, 0))));
    }

    fn drawn(width: u32, look: FindLook<'_>) -> (Vec<(Range<u32>, FindHit)>, String, PaneFrame) {
        let rect = PixelRect {
            width,
            height: 30,
            ..PANE
        };
        let mut frame = super::super::chrome_frame(rect);
        let (mut hits, mut words, mut scratch) = (Vec::new(), String::new(), Vec::new());
        let mut brush = Brush {
            font: &mut FakeFont(96),
            scratch: &mut scratch,
        };
        draw_find(
            &mut frame,
            &look,
            Scale::new(96),
            &mut hits,
            &mut words,
            &mut brush,
        );
        (hits, words, frame)
    }

    const LOOK: FindLook<'static> = FindLook {
        edit: EditLook {
            text: "error",
            caret: 5,
        },
        selected: false,
        has_keys: true,
        status: "3 of 17",
        none: false,
    };

    #[test]
    fn the_bar_shows_the_text_the_matches_and_its_buttons() {
        let (hits, words, frame) = drawn(360, LOOK);
        assert_eq!(words, "error 3 of 17");
        assert_eq!(
            hits,
            [
                (0..176, FindHit::Field),
                (176..284, FindHit::Status),
                (284..308, FindHit::Older),
                (308..332, FindHit::Newer),
                (332..356, FindHit::Close),
            ]
        );
        assert!(caret(&frame.picture).is_some());
        // Without the keys there is no caret.
        let quiet = FindLook {
            has_keys: false,
            ..LOOK
        };
        assert_eq!(caret(&drawn(360, quiet).2.picture), None);
    }

    #[test]
    fn a_narrow_bar_drops_what_was_found_and_keeps_the_buttons() {
        let (hits, words, _) = drawn(150, LOOK);
        assert_eq!(words, "error 3 of 17");
        assert_eq!(hits.len(), 5);
        for width in 0..40 {
            drawn(width, LOOK);
        }
    }
}
