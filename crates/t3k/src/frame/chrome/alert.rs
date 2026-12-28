//! The mark in a tab or header of what the alerts of Claude Code say: a box with
//! `!` for a pane that needs the user, a small dot for an answer that has not
//! been looked at. A tinted tab or header gets an edge of its text colour around
//! either, as the mark could vanish on the tint.

use super::super::{PixelRect, Rgb};
use super::text::{Canvas, Room, Style};
use super::{ATTENTION_FG, BAR_BG, DONE_FG, FAILED_FG};

/// What a tab or header shows of the alerts of its panes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AlertMark {
    #[default]
    None,
    /// A turn ended and its result has not been looked at.
    Done,
    /// A pane waits for the user.
    Waiting,
    /// A turn ended in an error.
    Failed,
}

impl AlertMark {
    /// Whether the user is wanted: such a title is bold, and may blink.
    pub fn wants_user(self) -> bool {
        matches!(self, Self::Waiting | Self::Failed)
    }

    /// The colour of the mark.
    pub(super) fn color(self) -> Rgb {
        match self {
            Self::None => BAR_BG,
            Self::Done => DONE_FG,
            Self::Waiting => ATTENTION_FG,
            Self::Failed => FAILED_FG,
        }
    }
}

/// The width of the box.
pub(super) const BOX_WIDTH: u32 = 10;
/// The height of the box.
const BOX_HEIGHT: u32 = 14;
/// The side of the dot.
pub(super) const DOT: u32 = 6;

/// Draws the box of a pane that needs the user, its left edge at `room.left`
/// and in the middle of the capital letters of its line. With `filled` false, in
/// the other phase of a blinking tab, it is the `!` alone.
pub(super) fn draw_box(
    canvas: &mut Canvas<'_>,
    mark: AlertMark,
    room: Room,
    tint: Option<Rgb>,
    text: Rgb,
    filled: bool,
) {
    let width = canvas.scale.px(BOX_WIDTH);
    let room = Room { width, ..room };
    // A tint could swallow the colour, the text colour cannot vanish on it.
    let bare = if tint.is_some() { text } else { mark.color() };
    let ink = if filled {
        let height = canvas.scale.px(BOX_HEIGHT);
        let capital = canvas.font.text_heights().capital;
        let middle = room.baseline as f32 - capital / 2.0;
        let area = PixelRect {
            x: room.left,
            y: (middle - height as f32 / 2.0).round().max(0.0) as u32,
            width,
            height,
        };
        let radius = canvas.scale.px(3);
        let line = canvas.scale.line();
        if tint.is_some() {
            canvas.rect(area, (radius, radius), text);
            let inner = PixelRect {
                x: area.x + line,
                y: area.y + line,
                width: area.width.saturating_sub(2 * line),
                height: area.height.saturating_sub(2 * line),
            };
            let radius = radius.saturating_sub(line);
            canvas.rect(inner, (radius, radius), mark.color());
        } else {
            canvas.rect(area, (radius, radius), mark.color());
        }
        // Dark on either colour.
        BAR_BG
    } else {
        bare
    };
    let style = Style {
        color: ink,
        bold: true,
    };
    canvas.centered("!", room, style);
}

/// Draws the dot of an answer that has not been looked at into the square `area`.
pub(super) fn draw_dot(canvas: &mut Canvas<'_>, area: PixelRect, tint: Option<Rgb>, text: Rgb) {
    let color = AlertMark::Done.color();
    if tint.is_some() {
        let line = canvas.scale.line();
        let edge = PixelRect {
            x: area.x.saturating_sub(line),
            y: area.y.saturating_sub(line),
            width: area.width + 2 * line,
            height: area.height + 2 * line,
        };
        canvas.rect(edge, (edge.width, edge.width), text);
    }
    canvas.rect(area, (area.width, area.width), color);
    canvas.say("◦");
}
