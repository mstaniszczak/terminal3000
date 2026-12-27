//! The box that says why files cannot be copied, for a pane under a drag that
//! has no room to say it itself.
//!
//! It is anchored to the pane, so that the pointer does not move it: below the
//! pane if it fits into the window there, else above it, else over its lower
//! edge, and never past an edge of the window. It may cover neighbouring panes.
//! It is as wide as the sentence, up to a limit and to the window, and breaks
//! between words. A window that does not take all of the sentence has no box.

use super::super::picture::Measure;
use super::super::{PaneFrame, PixelRect};
use super::place::Scale;
use super::text::{self, Canvas, Room, Style};
use super::{ACTIVE_BG, ACTIVE_FG, BAR_BG, Brush};

/// Lengths at 96 DPI, in pixels: the widest the text gets, a line, what keeps
/// the text from the edges, and the edge itself.
const WIDEST: u32 = 340;
const LINE: u32 = 16;
const PAD_ACROSS: u32 = 7;
const PAD_DOWN: u32 = 4;
const BORDER: u32 = 1;

/// The sentence that says why nothing is copied.
pub fn sentence(reason: &str) -> String {
    let reason: String = reason.chars().filter(|&ch| !text::hidden(ch)).collect();
    format!("No copying here: {reason}")
}

/// Where the box goes and how its text breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    /// In the client area.
    pub rect: PixelRect,
    lines: Vec<String>,
}

impl Hint {
    /// The box of `sentence` for the pane whose content is at `pane`, in a
    /// window whose client area is `client` wide and high.
    pub fn layout(
        sentence: &str,
        pane: PixelRect,
        client: (u32, u32),
        scale: Scale,
        font: &mut dyn Measure,
    ) -> Option<Self> {
        let across = scale.px(PAD_ACROSS) + scale.px(BORDER);
        let down = scale.px(PAD_DOWN) + scale.px(BORDER);
        let most = scale.px(WIDEST).min(client.0.checked_sub(2 * across)?);
        let (mut items, mut words) = (Vec::new(), String::new());
        let mut canvas = Canvas {
            items: &mut items,
            font,
            scale,
            words: &mut words,
        };
        let mut width_of = |text: &str| canvas.width(text, most as f32, false);
        let mut lines: Vec<String> = Vec::new();
        let mut widest: f32 = 0.0;
        for word in sentence.split_whitespace() {
            let joined = lines.last().map(|line| format!("{line} {word}"));
            let fitted = joined.and_then(|line| width_of(&line).map(|width| (line, width)));
            if let Some((line, width)) = fitted
                && let Some(last) = lines.last_mut()
            {
                *last = line;
                widest = widest.max(width);
            } else {
                // A word that is wider than a line cannot be shown whole.
                widest = widest.max(width_of(word)?);
                lines.push(word.to_owned());
            }
        }
        let rows = u32::try_from(lines.len()).ok().filter(|&rows| rows > 0)?;
        let width = (widest.ceil() as u32).min(most) + 2 * across;
        let height = rows.checked_mul(scale.px(LINE))?.checked_add(2 * down)?;
        if height > client.1 {
            return None;
        }
        let below = pane.y.saturating_add(pane.height);
        let y = if below.saturating_add(height) <= client.1 {
            below
        } else if let Some(above) = pane.y.checked_sub(height) {
            above
        } else {
            below.saturating_sub(height).min(client.1 - height)
        };
        let rect = PixelRect {
            x: pane.x.min(client.0.saturating_sub(width)),
            y,
            width,
            height,
        };
        Some(Self { rect, lines })
    }

    /// Makes the picture of the box in `frame`, whose rectangle is that of the
    /// box, and marks it if it differs from the one before. `words` is replaced
    /// with what it says.
    pub fn draw(
        &self,
        frame: &mut PaneFrame,
        scale: Scale,
        words: &mut String,
        brush: &mut Brush<'_>,
    ) {
        brush.scratch.clear();
        words.clear();
        let mut canvas = Canvas {
            items: brush.scratch,
            font: brush.font,
            scale,
            words,
        };
        let all = PixelRect {
            x: 0,
            y: 0,
            width: self.rect.width,
            height: self.rect.height,
        };
        // Opaque over all of it: what it covers has pictures of its own, which
        // are drawn over the backgrounds of all frames.
        let border = scale.px(BORDER);
        canvas.rect(all, (0, 0), ACTIVE_FG);
        let inner = PixelRect {
            x: border,
            y: border,
            width: all.width.saturating_sub(2 * border),
            height: all.height.saturating_sub(2 * border),
        };
        canvas.rect(inner, (0, 0), ACTIVE_BG);
        let across = border + scale.px(PAD_ACROSS);
        let mut top = border + scale.px(PAD_DOWN);
        for line in &self.lines {
            let room = Room {
                left: across,
                width: all.width.saturating_sub(2 * across),
                baseline: canvas.baseline(top, top + scale.px(LINE)),
            };
            canvas.label(line, room, Style::new(ACTIVE_FG));
            top += scale.px(LINE);
        }
        text::show(frame, brush.scratch);
    }

    /// The frame for it, before it is drawn.
    pub fn frame(&self) -> PaneFrame {
        PaneFrame::new(self.rect, 0, 0, BAR_BG)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::picture::{FakeFont, Item};
    use super::*;

    const SENTENCE: &str = "No copying here: a program is running here";

    fn rect(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    fn lay(text: &str, pane: PixelRect, client: (u32, u32)) -> Option<Hint> {
        Hint::layout(text, pane, client, Scale::new(96), &mut FakeFont(96))
    }

    #[test]
    fn the_sentence_names_the_reason() {
        assert_eq!(
            sentence("ssh is running here"),
            "No copying here: ssh is running here"
        );
        assert_eq!(sentence("a\u{202E}b\n"), "No copying here: ab");
    }

    #[test]
    fn it_goes_below_the_pane_else_above_else_over_its_lower_edge() {
        // Seven pixels a character: 42 of them, and 8 pixels on each side.
        let box_at = |pane| lay(SENTENCE, pane, (800, 600)).map(|hint| hint.rect);
        assert_eq!(box_at(rect(10, 30, 100, 100)), Some(rect(10, 130, 310, 26)));
        // No room below.
        assert_eq!(
            box_at(rect(10, 500, 100, 100)),
            Some(rect(10, 474, 310, 26))
        );
        // Nor above: the pane is as high as the window.
        assert_eq!(box_at(rect(10, 0, 100, 600)), Some(rect(10, 574, 310, 26)));
        // Never past the right edge.
        assert_eq!(
            box_at(rect(700, 30, 100, 100)),
            Some(rect(490, 130, 310, 26))
        );
    }

    #[test]
    fn a_narrow_window_breaks_the_sentence_between_words() {
        let hint = lay(SENTENCE, rect(0, 0, 100, 50), (120, 600)).expect("a box");
        assert_eq!(
            hint.lines,
            ["No copying", "here: a", "program is", "running here"]
        );
        assert_eq!(hint.rect, rect(0, 50, 100, 74));
        // A wide one keeps it in lines no wider than the limit.
        let long = sentence(&"word ".repeat(40));
        let hint = lay(&long, rect(0, 0, 100, 50), (2000, 600)).expect("a box");
        assert!(hint.rect.width <= WIDEST + 16, "{}", hint.rect.width);
        assert!(hint.lines.len() > 1);
    }

    #[test]
    fn a_window_too_small_for_all_of_it_has_no_box() {
        let pane = rect(0, 0, 10, 10);
        // The longest word, "copying" or "program" or "running", is 49 pixels.
        assert!(lay(SENTENCE, pane, (65, 600)).is_some());
        assert_eq!(lay(SENTENCE, pane, (64, 600)), None);
        // Four lines of 16 and 10 around them.
        assert!(lay(SENTENCE, pane, (120, 74)).is_some());
        assert_eq!(lay(SENTENCE, pane, (120, 73)), None);
        for client in [(0, 0), (0, 600), (800, 0), (15, 15)] {
            assert_eq!(lay(SENTENCE, pane, client), None, "{client:?}");
        }
        assert_eq!(lay("", pane, (800, 600)), None);
    }

    #[test]
    fn any_size_is_drawn_within_the_box_and_opaque() {
        for (client, dpi) in [((65, 400), 96), ((800, 600), 96), ((1600, 900), 192)] {
            let scale = Scale::new(dpi);
            let pane = rect(0, 0, client.0 / 2, client.1 / 2);
            let Some(hint) = Hint::layout(SENTENCE, pane, client, scale, &mut FakeFont(dpi)) else {
                assert_eq!(client, (65, 400));
                continue;
            };
            assert!(hint.rect.x + hint.rect.width <= client.0);
            assert!(hint.rect.y + hint.rect.height <= client.1);
            let (mut words, mut scratch) = (String::new(), Vec::new());
            let mut brush = Brush {
                font: &mut FakeFont(dpi),
                scratch: &mut scratch,
            };
            let mut frame = hint.frame();
            hint.draw(&mut frame, scale, &mut words, &mut brush);
            assert_eq!(words, SENTENCE);
            let all = rect(0, 0, hint.rect.width, hint.rect.height);
            assert!(matches!(
                frame.picture.first(),
                Some(&Item::Rect { rect, .. }) if rect == all
            ));
        }
    }
}
