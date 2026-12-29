//! Text and marks of the chrome, laid out in pixels. The font is given, so that
//! all of it is tested without one.

use std::iter::Peekable;
use std::str::CharIndices;

use unicode_width::UnicodeWidthChar;

use super::super::picture::{Cluster, Glyph, Item, LINE_UNITS, Measure, SUBPIXELS};
use super::super::{PaneFrame, PixelRect, Rgb};
use super::place::Scale;
use super::{BROADCAST_BG, BROADCAST_FG, EDIT_BG, EDIT_FG, SELECTED_BG};

/// Characters that are never drawn: controls, and the ones that reorder the
/// text around them. Labels come from programs, so they are not trusted.
pub(super) fn hidden(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Whether a character takes room of its own when drawn.
pub(super) fn shown(ch: char) -> bool {
    !hidden(ch) && ch.width().unwrap_or(0) > 0
}

/// The cells `text` takes in a grid, as those of a pane.
pub(super) fn cells(text: &str) -> usize {
    text.chars()
        .filter(|&ch| !hidden(ch))
        .map(|ch| ch.width().unwrap_or(0).min(2))
        .sum()
}

/// What is drawn of a text: its characters, each with the zero-width ones after
/// it and where it starts in the text. Zero-width characters before the first
/// other one are left out.
struct Clusters<'a>(Peekable<CharIndices<'a>>);

impl<'a> Clusters<'a> {
    fn of(text: &'a str) -> Self {
        Self(text.char_indices().peekable())
    }
}

impl Iterator for Clusters<'_> {
    type Item = (usize, Cluster);

    fn next(&mut self) -> Option<Self::Item> {
        let (at, base) = self.0.by_ref().find(|&(_, ch)| shown(ch))?;
        let mut cluster = Cluster::new(base);
        while let Some((_, ch)) = self.0.next_if(|&(_, ch)| !shown(ch)) {
            if !hidden(ch) {
                cluster.attach(ch);
            }
        }
        Some((at, cluster))
    }
}

/// How a text looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Style {
    pub color: Rgb,
    pub bold: bool,
}

impl Style {
    pub fn new(color: Rgb) -> Self {
        Self { color, bold: false }
    }
}

/// Where a text goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Room {
    pub left: u32,
    pub width: u32,
    pub baseline: i32,
}

/// The picture being composed, and what it says in words for the reports.
pub(super) struct Canvas<'a> {
    pub items: &'a mut Vec<Item>,
    pub font: &'a mut dyn Measure,
    pub scale: Scale,
    pub words: &'a mut String,
}

impl Canvas<'_> {
    /// Adds to what the picture says.
    pub fn say(&mut self, word: &str) {
        if word.is_empty() {
            return;
        }
        if !self.words.is_empty() {
            self.words.push(' ');
        }
        self.words.push_str(word);
    }

    /// The baseline that puts capital letters in the middle of the rows from
    /// `top` to before `bottom`.
    pub fn baseline(&mut self, top: u32, bottom: u32) -> i32 {
        let middle = (top + bottom) as f32 / 2.0;
        (middle + self.font.text_heights().capital / 2.0).round() as i32
    }

    /// A rectangle with corners of `top` pixels above and `bottom` below; none
    /// if it is empty.
    pub fn rect(&mut self, rect: PixelRect, (top, bottom): (u32, u32), color: Rgb) {
        if rect.width == 0 || rect.height == 0 {
            return;
        }
        let most = rect.width.min(rect.height) / 2;
        let radius = |wanted: u32| u8::try_from(wanted.min(most)).unwrap_or(u8::MAX);
        let (top, bottom) = (radius(top), radius(bottom));
        self.items.push(Item::Rect {
            rect,
            radii: [top, top, bottom, bottom],
            color,
        });
    }

    /// A line between two points relative to the middle of `area`, in
    /// thirty-seconds of a pixel at 96 DPI.
    fn stroke(&mut self, area: PixelRect, from: (i32, i32), to: (i32, i32), color: Rgb) {
        let dpi = i64::from(self.scale.dpi());
        let units = i64::from(LINE_UNITS);
        let at = |start: u32, length: u32, offset: i32| {
            let middle = (i64::from(start) * 2 + i64::from(length)) * units / 2;
            let offset = i64::from(offset) * units * dpi / (32 * 96);
            u32::try_from(middle + offset).unwrap_or(0)
        };
        let point = |(x, y): (i32, i32)| (at(area.x, area.width, x), at(area.y, area.height, y));
        self.items.push(Item::Line {
            from: point(from),
            to: point(to),
            // One and a quarter pixels.
            width: LINE_UNITS * self.scale.dpi() * 5 / (4 * 96),
            color,
        });
    }

    /// The mark that closes a tab, in the middle of `area`.
    pub fn cross(&mut self, area: PixelRect, color: Rgb) {
        const REACH: i32 = 3 * 32 + 16;
        self.stroke(area, (-REACH, -REACH), (REACH, REACH), color);
        self.stroke(area, (-REACH, REACH), (REACH, -REACH), color);
    }

    /// An arrow in the middle of `area`: towards the start or the end.
    pub fn arrow(&mut self, area: PixelRect, back: bool, color: Rgb) {
        const ACROSS: i32 = 2 * 32;
        const DOWN: i32 = 4 * 32;
        let tip = if back { -ACROSS } else { ACROSS };
        self.stroke(area, (-tip, -DOWN), (tip, 0), color);
        self.stroke(area, (tip, 0), (-tip, DOWN), color);
    }

    /// An arrow in the middle of `area`: pointing up or down.
    pub fn chevron(&mut self, area: PixelRect, up: bool, color: Rgb) {
        const ACROSS: i32 = 4 * 32;
        const DOWN: i32 = 2 * 32;
        let tip = if up { -DOWN } else { DOWN };
        self.stroke(area, (-ACROSS, -tip), (0, tip), color);
        self.stroke(area, (0, tip), (ACROSS, -tip), color);
    }

    /// Bars of a pixel, `width` wide, `offset` from the middle of `area`; all at
    /// whole pixels, so that they are sharp.
    fn bar(&mut self, area: PixelRect, offset: i32, reach: u32, upright: bool, color: Rgb) {
        let line = self.scale.line();
        let long = 2 * reach + line;
        let (width, height) = if upright { (line, long) } else { (long, line) };
        let start = |start: u32, length: u32, size: u32| start + length.saturating_sub(size) / 2;
        let rect = PixelRect {
            x: start(area.x, area.width, width),
            y: start(area.y, area.height, height).saturating_add_signed(offset),
            width,
            height,
        };
        self.rect(rect, (0, 0), color);
    }

    /// The plus of the button for a new tab.
    pub fn plus(&mut self, area: PixelRect, color: Rgb) {
        let reach = self.scale.px(5);
        self.bar(area, 0, reach, false, color);
        self.bar(area, 0, reach, true, color);
    }

    /// The three lines of the menu button.
    pub fn menu(&mut self, area: PixelRect, color: Rgb) {
        let (reach, apart) = (self.scale.px(6), self.scale.px(4));
        let apart = i32::try_from(apart).unwrap_or(0);
        for offset in [-apart, 0, apart] {
            self.bar(area, offset, reach, false, color);
        }
    }

    fn put(&mut self, cluster: Cluster, at: f32, style: Style, room: Room, clip: (u32, u32)) {
        if cluster.ch == ' ' {
            return;
        }
        self.items.push(Item::Glyph(Glyph {
            cluster,
            bold: style.bold,
            pen: (at * SUBPIXELS as f32).round() as i32,
            baseline: room.baseline,
            clip,
            color: style.color,
        }));
    }

    /// The width of `text`, or `None` if it is wider than `most`; looks no
    /// further than needed.
    pub(super) fn width(&mut self, text: &str, most: f32, bold: bool) -> Option<f32> {
        let mut used = 0.0;
        for (_, cluster) in Clusters::of(text) {
            used += self.font.text_advance(&cluster, bold);
            if used > most {
                return None;
            }
        }
        Some(used)
    }

    /// Writes `text` into `room`, cut with an ellipsis when it is wider, and
    /// returns the width it took. Nothing is written where not even the ellipsis
    /// fits.
    pub fn label(&mut self, text: &str, room: Room, style: Style) -> u32 {
        const CUT: Cluster = Cluster::ELLIPSIS;
        let most = room.width as f32;
        // Room for what a glyph paints beside its advance.
        let fringe = self.scale.px(2);
        let clip = (
            room.left.saturating_sub(fringe),
            room.left + room.width + fringe,
        );
        let whole = self.width(text, most, style.bold);
        let ellipsis = self.font.text_advance(&CUT, style.bold);
        let end = match whole {
            Some(_) => most,
            None if ellipsis > most => return 0,
            None => most - ellipsis,
        };
        let mut word = String::new();
        let mut at = 0.0;
        for (_, cluster) in Clusters::of(text) {
            let advance = self.font.text_advance(&cluster, style.bold);
            if whole.is_none() && at + advance > end {
                break;
            }
            self.put(cluster, room.left as f32 + at, style, room, clip);
            word.push(cluster.ch);
            word.extend(cluster.attached());
            at += advance;
        }
        if whole.is_none() {
            self.put(CUT, room.left as f32 + at, style, room, clip);
            word.push(CUT.ch);
            at += ellipsis;
        }
        self.say(&word);
        at.ceil() as u32
    }

    /// A short text in the middle of `room`.
    pub fn centered(&mut self, text: &str, room: Room, style: Style) {
        self.centre(text, room, style);
        self.say(text);
    }

    /// [`Canvas::centered`] without the record of the text.
    fn centre(&mut self, text: &str, room: Room, style: Style) {
        let mut at = room.left as f32;
        if let Some(width) = self.width(text, room.width as f32, style.bold) {
            at += (room.width as f32 - width) / 2.0;
        }
        for (_, cluster) in Clusters::of(text) {
            self.put(
                cluster,
                at,
                style,
                room,
                (room.left, room.left + room.width),
            );
            at += self.font.text_advance(&cluster, style.bold);
        }
    }

    /// A small box with a character in it, `side` wide.
    pub fn badge(&mut self, text: &str, room: Room, side: u32, style: Style, back: Rgb) {
        let height = side.min(self.scale.px(14));
        let capital = self.font.text_heights().capital;
        let middle = room.baseline as f32 - capital / 2.0;
        let rect = PixelRect {
            x: room.left,
            y: (middle - height as f32 / 2.0).round().max(0.0) as u32,
            width: side,
            height,
        };
        let radius = self.scale.px(3);
        self.rect(rect, (radius, radius), back);
        self.centre(
            text,
            Room {
                width: side,
                ..room
            },
            style,
        );
    }

    /// The mark of a tab that types into all its panes, as wide as `room`:
    /// `ALL` in white on red, with an edge of `edge` so that it stands out on a
    /// red tint too. Where the letters do not fit there is the box alone.
    pub fn all_mark(&mut self, room: Room, edge: Rgb) {
        const WORD: &str = "ALL";
        let height = self.scale.px(14);
        let capital = self.font.text_heights().capital;
        let middle = room.baseline as f32 - capital / 2.0;
        let rect = PixelRect {
            x: room.left,
            y: (middle - height as f32 / 2.0).round().max(0.0) as u32,
            width: room.width,
            height,
        };
        let radius = self.scale.px(3);
        self.rect(rect, (radius, radius), edge);
        let line = self.scale.line();
        let inner = PixelRect {
            x: rect.x + line,
            y: rect.y + line,
            width: rect.width.saturating_sub(2 * line),
            height: rect.height.saturating_sub(2 * line),
        };
        let radius = radius.saturating_sub(line);
        self.rect(inner, (radius, radius), BROADCAST_BG);
        self.say("[ALL]");
        let Some(width) = self.width(WORD, inner.width as f32, true) else {
            return;
        };
        let style = Style {
            color: BROADCAST_FG,
            bold: true,
        };
        let mut at = inner.x as f32 + (inner.width as f32 - width) / 2.0;
        for (_, cluster) in Clusters::of(WORD) {
            self.put(cluster, at, style, room, (inner.x, inner.x + inner.width));
            at += self.font.text_advance(&cluster, style.bold);
        }
    }

    /// The field of a name being typed at `area`, with the caret `caret` bytes
    /// into `text`. The text is shifted left as far as it takes to keep the
    /// caret, and the character at it, inside of the field.
    pub fn field(&mut self, text: &str, caret: usize, area: PixelRect, baseline: i32) {
        self.field_marked(text, caret, area, baseline, (false, true));
    }

    /// [`Canvas::field`] with the text before the caret marked as `selected`,
    /// and with or without the caret.
    pub fn field_marked(
        &mut self,
        text: &str,
        caret: usize,
        area: PixelRect,
        baseline: i32,
        (selected, with_caret): (bool, bool),
    ) {
        let radius = self.scale.px(3);
        self.rect(area, (radius, radius), EDIT_BG);
        let line = self.scale.line();
        let pad = self.scale.px(4).min(area.width / 4);
        let (left, width) = (area.x + pad, area.width - 2 * pad);
        if width <= line {
            return;
        }
        // The pen at the caret, and the width of the character it stands on.
        let (mut before, mut under) = (0.0, line as f32);
        for (start, cluster) in Clusters::of(text) {
            let advance = self.font.text_advance(&cluster, false);
            if start >= caret {
                under = advance.max(under);
                break;
            }
            before += advance;
        }
        let shift = (before + under - width as f32).clamp(0.0, before);
        let inset = self.scale.px(3).min(area.height / 4);
        if selected {
            let marked = PixelRect {
                x: left,
                y: area.y + inset,
                width: ((before - shift).round() as u32).min(width),
                height: area.height - 2 * inset,
            };
            self.rect(marked, (0, 0), SELECTED_BG);
        }
        let style = Style::new(EDIT_FG);
        let room = Room {
            left,
            width,
            baseline,
        };
        let clip = (left, left + width);
        let mut word = String::new();
        let mut at = -shift;
        for (_, cluster) in Clusters::of(text) {
            if at >= width as f32 {
                break;
            }
            let end = at + self.font.text_advance(&cluster, false);
            if end > 0.0 {
                self.put(cluster, left as f32 + at, style, room, clip);
            }
            // Said if it is seen whole, but for a part of a pixel.
            if at > -0.5 && end < width as f32 + 0.5 {
                word.push(cluster.ch);
                word.extend(cluster.attached());
            }
            at = end;
        }
        self.say(&word);
        if !with_caret {
            return;
        }
        let x = (before - shift).round() as u32;
        let caret = PixelRect {
            x: left + x.min(width - line),
            y: area.y + inset,
            width: line,
            height: area.height - 2 * inset,
        };
        self.rect(caret, (0, 0), EDIT_FG);
    }
}

/// Replaces the picture of `frame` with the one in `next` if they differ, and
/// marks the frame. What was shown is left in `next`, whose memory the picture
/// after it uses.
pub(super) fn show(frame: &mut PaneFrame, next: &mut Vec<Item>) {
    if frame.picture != *next {
        std::mem::swap(&mut frame.picture, next);
        frame.damage.mark_all();
    }
}

#[cfg(test)]
pub(super) mod tests {
    pub use super::super::super::picture::FakeFont;
    use super::*;

    /// The pens of the glyphs of a picture, in pixels, with their characters.
    pub fn glyphs(items: &[Item]) -> Vec<(char, f32)> {
        items
            .iter()
            .filter_map(|item| match item {
                Item::Glyph(glyph) => Some((glyph.cluster.ch, glyph.pen as f32 / 4.0)),
                _ => None,
            })
            .collect()
    }

    /// The caret: the last rectangle of the colour of the typed text.
    pub fn caret(items: &[Item]) -> Option<PixelRect> {
        items.iter().rev().find_map(|item| match *item {
            Item::Rect { rect, color, .. } if color == EDIT_FG && rect.width <= 2 => Some(rect),
            _ => None,
        })
    }

    const ROOM: Room = Room {
        left: 10,
        width: 70,
        baseline: 20,
    };

    fn canvas(act: impl FnOnce(&mut Canvas<'_>)) -> (Vec<Item>, String) {
        let (mut items, mut words) = (Vec::new(), String::new());
        act(&mut Canvas {
            items: &mut items,
            font: &mut FakeFont(96),
            scale: Scale::new(96),
            words: &mut words,
        });
        (items, words)
    }

    fn label(text: &str, width: u32) -> (Vec<Item>, String, u32) {
        let mut used = 0;
        let (items, words) = canvas(|canvas| {
            let room = Room { width, ..ROOM };
            used = canvas.label(text, room, Style::new(1));
        });
        (items, words, used)
    }

    #[test]
    fn a_label_is_cut_by_its_width() {
        // Ten characters fit exactly.
        let (items, words, used) = label("abcdefghij", 70);
        assert_eq!((words.as_str(), used), ("abcdefghij", 70));
        assert_eq!(glyphs(&items)[9], ('j', 73.0));
        let (_, words, used) = label("abcdefghijk", 70);
        assert_eq!((words.as_str(), used), ("abcdefghi…", 70));
        let (_, words, used) = label("abcdefghij", 69);
        assert_eq!((words.as_str(), used), ("abcdefgh…", 63));
        // A wide character is never split.
        assert_eq!(label("中文中文", 40).1, "中文…");
        assert_eq!(label("ab", 13).1, "…");
        assert_eq!(label("ab", 6).1, "");
        assert_eq!(label("", 6).2, 0);
    }

    #[test]
    fn marks_go_with_their_letter_and_controls_are_left_out() {
        let (items, words, used) = label("\u{301}e\u{301}\u{202E}\u{7}x", 70);
        assert_eq!((words.as_str(), used), ("e\u{301}x", 14));
        assert_eq!(glyphs(&items), [('e', 10.0), ('x', 17.0)]);
        // A blank moves the pen and is not drawn.
        assert_eq!(glyphs(&label("a b", 70).0), [('a', 10.0), ('b', 24.0)]);
        assert_eq!(cells("e\u{301}中\u{202E}"), 3);
    }

    fn field(text: &str, caret: usize, width: u32) -> (Vec<Item>, String) {
        canvas(|canvas| {
            let area = PixelRect {
                x: 10,
                y: 4,
                width,
                height: 18,
            };
            canvas.field(text, caret, area, 17);
        })
    }

    #[test]
    fn the_caret_stands_before_the_character_it_is_at() {
        let text = "aż中e\u{301}b";
        // The bytes before the caret and the pixels: the field pads by 4.
        for (bytes, x) in [(0, 0), (1, 7), (3, 14), (6, 26), (9, 33), (10, 40)] {
            let (items, words) = field(text, bytes, 100);
            let caret = caret(&items).expect("a caret");
            assert_eq!((caret.x, caret.width), (14 + x, 1), "{bytes}");
            assert!(caret.y > 4 && caret.y + caret.height < 22);
            assert_eq!(words, text);
        }
        assert_eq!(caret(&field("", 0, 100).0).map(|rect| rect.x), Some(14));
    }

    #[test]
    fn a_long_name_is_shifted_to_keep_the_caret_in_the_field() {
        let text = "abcdefghijklmnopqrstuvwxyz";
        // 50 pixels of text. At the end the caret is at the right edge.
        let (items, words) = field(text, text.len(), 58);
        assert_eq!(caret(&items).map(|rect| rect.x), Some(14 + 49));
        assert_eq!(words, "tuvwxyz");
        // Every glyph is cut to the field.
        for item in &items {
            if let Item::Glyph(glyph) = item {
                assert_eq!(glyph.clip, (14, 64));
            }
        }
        // In the text the character at the caret is seen whole.
        let (items, _) = field(text, 20, 58);
        assert_eq!(caret(&items).map(|rect| rect.x), Some(14 + 43));
        let (items, words) = field(text, 0, 58);
        assert_eq!(caret(&items).map(|rect| rect.x), Some(14));
        assert_eq!(words, "abcdefg");
        // Any width, without a panic and with the caret inside.
        for width in 0..40 {
            for at in [0, 13, 26] {
                if let Some(caret) = caret(&field(text, at, width).0) {
                    assert!(caret.x >= 10 && caret.x + caret.width <= 10 + width);
                }
            }
        }
    }
}
