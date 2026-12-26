//! The picture that stands in for the content of a pane while files are dragged
//! over it: a zone to copy them into the folder of the shell and a zone to paste
//! their paths, what a point of it means, and its drawing.
//!
//! Both zones stand side by side where the pane is wide and high enough for
//! that, one above the other where it is narrow but high, and a pane too small
//! for both offers pasting alone. A zone says what it does and, below, on what;
//! the reason why the other thing is not offered comes last and is the first
//! line to go where the zone is low.

use std::borrow::Cow;
use std::ops::Range;

use super::super::terminal::default_background;
use super::super::{ACCENT, PaneFrame, PixelRect, Rgb};
use super::place::Scale;
use super::text::{self, Canvas, Room, Style};
use super::{ACTIVE_BG, ACTIVE_FG, BAR_BG, BAR_FG, Brush, HOVER_FG, SEPARATOR_FG, TINT_FG};

// Lengths at 96 DPI, in pixels.

/// The least size of a pane for two zones side by side, and one above the other.
const SIDE_BY_SIDE: (u32, u32) = (320, 44);
const STACKED: (u32, u32) = (140, 88);
/// Around the zones and between them; less in a tiny pane.
const MARGIN: u32 = 4;
const GAP: u32 = 6;
/// The corners of a zone and its outline, thicker under the pointer.
const RADIUS: u32 = 6;
const BORDER: u32 = 1;
const HOT_BORDER: u32 = 2;
/// The room of one line of text, and what keeps text from the edges of a zone.
const LINE: u32 = 16;
const PAD_ACROSS: u32 = 8;
const PAD_DOWN: u32 = 2;

/// What dropping files on a part of the pane does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// The files are copied into the folder.
    Copy,
    /// Their paths are typed at the shell.
    Paste,
}

/// What can be done with files dragged over a pane, as far as the application
/// knows when the drag enters it. The texts come from outside and may hold
/// anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer<'a> {
    /// The full path of the folder files would be copied into, as shown to the
    /// user; `None` when copying is not offered.
    pub copy_to: Option<&'a str>,
    /// Why copying is not offered.
    pub no_copy: Option<&'a str>,
    /// Whether pasting the paths is offered.
    pub paste: bool,
    /// Why pasting is not offered.
    pub no_paste: Option<&'a str>,
}

/// Where the zones of one pane are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Zones {
    /// The content of the pane in the client area.
    area: PixelRect,
    scale: Scale,
    /// What is drawn of each zone, from the top left corner of `area`.
    copy: Option<PixelRect>,
    paste: Option<PixelRect>,
}

impl Zones {
    /// The zones of `offer` for a pane whose content is at `area`.
    #[cfg_attr(not(test), expect(dead_code, reason = "for dragging files over panes"))]
    pub fn layout(area: PixelRect, offer: &Offer<'_>, scale: Scale) -> Self {
        let (width, height) = (area.width, area.height);
        let margin = scale.px(MARGIN).min(width / 8).min(height / 8);
        let inner = PixelRect {
            x: margin,
            y: margin,
            width: width - 2 * margin,
            height: height - 2 * margin,
        };
        let fits = |(least_width, least_height): (u32, u32)| {
            width >= scale.px(least_width) && height >= scale.px(least_height)
        };
        let (copy, paste) = match (offer.copy_to.is_some(), offer.paste) {
            _ if width == 0 || height == 0 => (None, None),
            (false, false) => (None, None),
            (true, false) => (Some(inner), None),
            (false, true) => (None, Some(inner)),
            (true, true) if fits(SIDE_BY_SIDE) => {
                let gap = scale.px(GAP).min(inner.width);
                let first = (inner.width - gap) / 2;
                let left = PixelRect {
                    width: first,
                    ..inner
                };
                let right = PixelRect {
                    x: inner.x + first + gap,
                    width: inner.width - gap - first,
                    ..inner
                };
                (Some(left), Some(right))
            }
            (true, true) if fits(STACKED) => {
                let gap = scale.px(GAP).min(inner.height);
                let first = (inner.height - gap) / 2;
                let top = PixelRect {
                    height: first,
                    ..inner
                };
                let bottom = PixelRect {
                    y: inner.y + first + gap,
                    height: inner.height - gap - first,
                    ..inner
                };
                (Some(top), Some(bottom))
            }
            (true, true) => (None, Some(inner)),
        };
        Self {
            area,
            scale,
            copy,
            paste,
        }
    }

    /// The zone at a point of the client area. Every point of the pane belongs to
    /// the nearest zone, so that there is none only outside of the pane or when
    /// nothing is offered.
    #[cfg_attr(not(test), expect(dead_code, reason = "for dragging files over panes"))]
    pub fn at(&self, x: i32, y: i32) -> Option<Zone> {
        let x = i64::from(x) - i64::from(self.area.x);
        let y = i64::from(y) - i64::from(self.area.y);
        let inside = |value: i64, length: u32| (0..i64::from(length)).contains(&value);
        if !inside(x, self.area.width) || !inside(y, self.area.height) {
            return None;
        }
        // The square of the distance to a zone.
        let away = |rect: PixelRect| {
            let beside = |value: i64, start: u32, length: u32| {
                let first = i64::from(start);
                let last = first + i64::from(length) - 1;
                (first - value).max(value - last).max(0)
            };
            let across = beside(x, rect.x, rect.width);
            let down = beside(y, rect.y, rect.height);
            across * across + down * down
        };
        match (self.copy, self.paste) {
            (Some(copy), Some(paste)) if away(paste) < away(copy) => Some(Zone::Paste),
            (Some(_), _) => Some(Zone::Copy),
            (None, Some(_)) => Some(Zone::Paste),
            (None, None) => None,
        }
    }

    /// Makes the picture of the zones in `frame`, whose rectangle is that of the
    /// pane, and marks it if it differs from the one before. `offer` is the one
    /// the zones were laid out for, `hot` the zone under the pointer. `words` is
    /// replaced with what the picture says.
    #[cfg_attr(not(test), expect(dead_code, reason = "for dragging files over panes"))]
    pub fn draw(
        &self,
        frame: &mut PaneFrame,
        offer: &Offer<'_>,
        hot: Option<Zone>,
        words: &mut String,
        brush: &mut Brush<'_>,
    ) {
        brush.scratch.clear();
        words.clear();
        let mut canvas = Canvas {
            items: brush.scratch,
            font: brush.font,
            scale: self.scale,
            words,
        };
        let all = PixelRect {
            x: 0,
            y: 0,
            width: self.area.width,
            height: self.area.height,
        };
        canvas.rect(all, (0, 0), default_background());
        if self.copy.is_none() && self.paste.is_none() {
            reasons(&mut canvas, all, offer);
        }
        if let Some(rect) = self.copy {
            copy_zone(&mut canvas, rect, offer, hot == Some(Zone::Copy));
        }
        if let Some(rect) = self.paste {
            paste_zone(&mut canvas, rect, offer, hot == Some(Zone::Paste));
        }
        text::show(frame, brush.scratch);
    }
}

/// One line of a zone. `from_the_end` keeps the end of a text that is too long.
struct Line<'a> {
    text: Cow<'a, str>,
    style: Style,
    from_the_end: bool,
}

/// `text` without what is never drawn: controls, and what reorders the text
/// around it.
fn clean(text: &str) -> Cow<'_, str> {
    if text.chars().any(text::hidden) {
        Cow::Owned(text.chars().filter(|&ch| !text::hidden(ch)).collect())
    } else {
        Cow::Borrowed(text)
    }
}

/// Where the last component of `path` is, or all of it for a root. A path of
/// Linux (`/...`, or `distro:/...` as one of WSL is shown) is split at `/`
/// only, as a backslash is part of a name there.
fn folder_name(path: &str) -> Range<usize> {
    let wsl = path.split_once(":/").is_some_and(|(distro, _)| {
        // One letter is a drive.
        distro.len() > 1 && !distro.contains(['/', '\\'])
    });
    let unix = wsl || path.starts_with('/');
    let separator = |ch: char| ch == '/' || (!unix && ch == '\\');
    let trimmed = path.trim_end_matches(separator);
    match trimmed.rsplit(separator).next() {
        // Nothing but separators, or nothing at all.
        None | Some("") => 0..path.len(),
        // A drive or a distribution.
        Some(name) if name.len() == trimmed.len() && name.ends_with(':') => 0..path.len(),
        Some(name) => trimmed.len() - name.len()..trimmed.len(),
    }
}

/// Whether anything of a name can be seen: a character that takes room and is
/// neither white space nor one of the letters that are drawn blank.
fn visible(name: &str) -> bool {
    name.chars().any(|ch| {
        let blank = matches!(
            ch,
            '\u{AD}' | '\u{115F}' | '\u{1160}' | '\u{2800}' | '\u{3164}' | '\u{FFA0}'
        );
        text::shown(ch) && !ch.is_whitespace() && !blank
    })
}

/// The title of the zone that copies into the folder at `path`, and the path to
/// show below it. A folder whose name cannot be seen must not read as the one it
/// is in: the title says so and U+FFFD stands for the name in the path.
fn folder_texts(path: &str) -> (Cow<'_, str>, Cow<'_, str>) {
    if path.is_empty() {
        return (Cow::Borrowed("Copy"), Cow::Borrowed(""));
    }
    let name = folder_name(path);
    if visible(&path[name.clone()]) {
        let heading = format!("Copy to {}", clean(&path[name]));
        (Cow::Owned(heading), clean(path))
    } else {
        let parent = clean(&path[..name.start]);
        (
            Cow::Borrowed("Copy to a folder with an unprintable name"),
            Cow::Owned(format!("{parent}\u{FFFD}")),
        )
    }
}

/// The line that says why something is not offered, if there is something to
/// say.
fn reason(text: Option<&str>, color: Rgb) -> Option<Line<'_>> {
    let text = clean(text?);
    (!text.is_empty()).then_some(Line {
        text,
        style: Style::new(color),
        from_the_end: false,
    })
}

/// The background, the outline and its width, the colour of the title and that
/// of the lines below it.
fn zone_colors(hot: bool) -> (Rgb, Rgb, u32, Rgb, Rgb) {
    if hot {
        (ACTIVE_BG, ACCENT, HOT_BORDER, ACTIVE_FG, TINT_FG)
    } else {
        (BAR_BG, SEPARATOR_FG, BORDER, HOVER_FG, BAR_FG)
    }
}

fn copy_zone(canvas: &mut Canvas<'_>, rect: PixelRect, offer: &Offer<'_>, hot: bool) {
    let (.., title, dim) = zone_colors(hot);
    let (heading, path) = folder_texts(offer.copy_to.unwrap_or_default());
    let detail = (!path.is_empty()).then(|| Line {
        text: path,
        style: Style::new(dim),
        from_the_end: true,
    });
    let note = offer.no_paste.filter(|_| !offer.paste);
    let lines = [
        Some(Line {
            text: heading,
            style: Style {
                color: title,
                bold: true,
            },
            from_the_end: false,
        }),
        detail,
        reason(note, dim),
    ];
    zone(canvas, rect, hot, lines);
}

fn paste_zone(canvas: &mut Canvas<'_>, rect: PixelRect, offer: &Offer<'_>, hot: bool) {
    let (.., title, dim) = zone_colors(hot);
    let note = offer.no_copy.filter(|_| offer.copy_to.is_none());
    let line = |text, style| {
        Some(Line {
            text: Cow::Borrowed(text),
            style,
            from_the_end: false,
        })
    };
    let lines = [
        line(
            "Paste path",
            Style {
                color: title,
                bold: true,
            },
        ),
        line("nothing is run", Style::new(dim)),
        reason(note, dim),
    ];
    zone(canvas, rect, hot, lines);
}

/// The shape of a zone and as many of its `lines`, from the first one, as it has
/// room for; the first one in any case.
fn zone(canvas: &mut Canvas<'_>, rect: PixelRect, hot: bool, lines: [Option<Line<'_>>; 3]) {
    let scale = canvas.scale;
    let (background, outline, border, ..) = zone_colors(hot);
    let (radius, border) = (scale.px(RADIUS), scale.px(border));
    canvas.rect(rect, (radius, radius), outline);
    let inner = PixelRect {
        x: rect.x + border,
        y: rect.y + border,
        width: rect.width.saturating_sub(2 * border),
        height: rect.height.saturating_sub(2 * border),
    };
    let radius = radius.saturating_sub(border);
    canvas.rect(inner, (radius, radius), background);
    if hot {
        canvas.say("▎");
    }
    write(canvas, rect, lines);
}

/// What is shown when nothing is offered: why, in the middle of the pane.
fn reasons(canvas: &mut Canvas<'_>, all: PixelRect, offer: &Offer<'_>) {
    if all.width == 0 || all.height == 0 {
        return;
    }
    let lines = [
        reason(offer.no_copy, HOVER_FG),
        reason(offer.no_paste, HOVER_FG),
        None,
    ];
    write(canvas, all, lines);
}

/// Writes lines in the middle of `rect`, each cut to its width.
fn write(canvas: &mut Canvas<'_>, rect: PixelRect, lines: [Option<Line<'_>>; 3]) {
    let scale = canvas.scale;
    let height = scale.px(LINE);
    let fit = (rect.height.saturating_sub(2 * scale.px(PAD_DOWN)) / height.max(1)).max(1);
    let wanted = lines.iter().flatten().count();
    let shown = wanted.min(usize::try_from(fit).unwrap_or(usize::MAX));
    let pad = scale.px(PAD_ACROSS).min(rect.width / 8);
    let (left, width) = (rect.x + pad, rect.width - 2 * pad);
    // At most three lines.
    let block = height * shown as u32;
    let mut top = rect.y + rect.height.saturating_sub(block) / 2;
    for line in lines.iter().flatten().take(shown) {
        let baseline = canvas.baseline(top, top + height);
        let most = width as f32;
        let text = if line.from_the_end {
            canvas.tail(&line.text, most, line.style.bold)
        } else {
            Cow::Borrowed(&*line.text)
        };
        // In the middle when all of it fits, else over all of the width.
        let used = canvas
            .width(&text, most, line.style.bold)
            .map_or(width, |used| (used.ceil() as u32).min(width));
        let room = Room {
            left: left + (width - used) / 2,
            width: used,
            baseline,
        };
        canvas.label(&text, room, line.style);
        top += height;
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::picture::{Cluster, Item, Measure};
    use super::super::text::tests::{FakeFont, glyphs};
    use super::super::{Offer, Zone, Zones, chrome_frame};
    use super::*;

    const FOLDER: &str = r"C:\work\project-a";

    const BOTH: Offer<'static> = Offer {
        copy_to: Some(FOLDER),
        no_copy: None,
        paste: true,
        no_paste: None,
    };
    const PASTE_ONLY: Offer<'static> = Offer {
        copy_to: None,
        no_copy: Some("ssh is running here"),
        paste: true,
        no_paste: None,
    };
    const COPY_ONLY: Offer<'static> = Offer {
        copy_to: Some(FOLDER),
        no_copy: None,
        paste: false,
        no_paste: Some("a full-screen program"),
    };
    const NOTHING: Offer<'static> = Offer {
        copy_to: None,
        no_copy: Some("ssh is running here"),
        paste: false,
        no_paste: Some("a full-screen program"),
    };

    fn rect(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    fn lay(width: u32, height: u32, offer: &Offer<'_>, dpi: u32) -> Zones {
        Zones::layout(rect(0, 0, width, height), offer, Scale::new(dpi))
    }

    /// Draws into a frame of the pane and checks that nothing reaches out of it.
    fn draw_in(
        frame: &mut PaneFrame,
        zones: &Zones,
        offer: &Offer<'_>,
        hot: Option<Zone>,
    ) -> String {
        let (mut words, mut scratch) = (String::new(), Vec::new());
        let mut brush = Brush {
            font: &mut FakeFont(zones.scale.dpi()),
            scratch: &mut scratch,
        };
        zones.draw(frame, offer, hot, &mut words, &mut brush);
        let (width, height) = (frame.rect.width, frame.rect.height);
        for item in &frame.picture {
            match *item {
                Item::Rect { rect, .. } => {
                    assert!(rect.x + rect.width <= width, "{rect:?}");
                    assert!(rect.y + rect.height <= height, "{rect:?}");
                }
                Item::Glyph(glyph) => {
                    assert!(!text::hidden(glyph.cluster.ch), "{:?}", glyph.cluster);
                    assert!(!glyph.cluster.attached().any(text::hidden));
                    let advance =
                        FakeFont(zones.scale.dpi()).text_advance(&glyph.cluster, glyph.bold);
                    let end = glyph.pen as f32 / 4.0 + advance;
                    assert!(glyph.pen >= 0, "{glyph:?}");
                    // A title that not even an ellipsis fits is not written.
                    assert!(end <= width as f32 + 0.5, "{glyph:?} in {width}");
                }
                Item::Line { .. } => panic!("no lines in this picture"),
            }
        }
        words
    }

    fn draw(zones: &Zones, offer: &Offer<'_>, hot: Option<Zone>) -> (PaneFrame, String) {
        let mut frame = chrome_frame(zones.area);
        let words = draw_in(&mut frame, zones, offer, hot);
        (frame, words)
    }

    fn said(width: u32, height: u32, offer: &Offer<'_>) -> String {
        draw(&lay(width, height, offer, 96), offer, None).1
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

    #[derive(Debug, PartialEq)]
    enum Shape {
        SideBySide,
        Stacked,
        PasteAlone,
    }

    fn shape(width: u32, height: u32, dpi: u32) -> Shape {
        let zones = lay(width, height, &BOTH, dpi);
        match (zones.copy, zones.paste) {
            (Some(copy), Some(paste)) if copy.y == paste.y => {
                assert!(copy.x + copy.width < paste.x);
                Shape::SideBySide
            }
            (Some(copy), Some(paste)) => {
                assert!(copy.x == paste.x && copy.y + copy.height < paste.y);
                Shape::Stacked
            }
            (None, Some(_)) => Shape::PasteAlone,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_size_of_the_pane_decides_the_arrangement() {
        for (dpi, side, stacked) in [
            (96, (320, 44), (140, 88)),
            (144, (480, 66), (210, 132)),
            (192, (640, 88), (280, 176)),
        ] {
            let at = |width, height| shape(width, height, dpi);
            assert_eq!(at(side.0, side.1), Shape::SideBySide, "{dpi}");
            assert_eq!(at(side.0 - 1, side.1), Shape::PasteAlone, "{dpi}");
            assert_eq!(at(side.0, side.1 - 1), Shape::PasteAlone, "{dpi}");
            assert_eq!(at(stacked.0, stacked.1), Shape::Stacked, "{dpi}");
            assert_eq!(at(stacked.0 - 1, stacked.1), Shape::PasteAlone, "{dpi}");
            assert_eq!(at(stacked.0, stacked.1 - 1), Shape::PasteAlone, "{dpi}");
            // Too narrow for side by side and high enough for the other way.
            assert_eq!(at(side.0 - 1, stacked.1), Shape::Stacked, "{dpi}");
            // Side by side comes first.
            assert_eq!(at(side.0, stacked.1), Shape::SideBySide, "{dpi}");
        }
    }

    #[test]
    fn the_zones_have_a_margin_and_a_gap() {
        let zones = lay(400, 100, &BOTH, 96);
        assert_eq!(zones.copy, Some(rect(4, 4, 193, 92)));
        assert_eq!(zones.paste, Some(rect(203, 4, 193, 92)));
        let zones = lay(200, 120, &BOTH, 96);
        assert_eq!(zones.copy, Some(rect(4, 4, 192, 53)));
        assert_eq!(zones.paste, Some(rect(4, 63, 192, 53)));
        let zones = lay(800, 200, &BOTH, 192);
        assert_eq!(zones.copy, Some(rect(8, 8, 386, 184)));
        assert_eq!(zones.paste, Some(rect(406, 8, 386, 184)));
    }

    #[test]
    fn what_alone_is_offered_takes_the_whole_pane() {
        for (width, height) in [(400, 100), (200, 120), (100, 40)] {
            let whole = Some(rect(4, 4, width - 8, height - 8));
            let zones = lay(width, height, &PASTE_ONLY, 96);
            assert_eq!((zones.copy, zones.paste), (None, whole));
            assert_eq!(zones.at(0, 0), Some(Zone::Paste));
            let zones = lay(width, height, &COPY_ONLY, 96);
            assert_eq!((zones.copy, zones.paste), (whole, None));
            assert_eq!(zones.at(0, 0), Some(Zone::Copy));
        }
        assert_eq!(
            said(400, 100, &PASTE_ONLY),
            "Paste path nothing is run ssh is running here"
        );
        assert_eq!(
            said(400, 100, &COPY_ONLY),
            r"Copy to project-a C:\work\project-a a full-screen program"
        );
        // The reason is the first line to go, then the second.
        assert_eq!(said(400, 44, &PASTE_ONLY), "Paste path nothing is run");
        assert_eq!(said(400, 30, &PASTE_ONLY), "Paste path");
        assert_eq!(
            said(400, 44, &COPY_ONLY),
            r"Copy to project-a C:\work\project-a"
        );
    }

    #[test]
    fn without_an_offer_there_are_only_the_reasons() {
        let zones = lay(400, 100, &NOTHING, 96);
        assert_eq!((zones.copy, zones.paste), (None, None));
        for y in -1..101 {
            for x in -1..401 {
                assert_eq!(zones.at(x, y), None);
            }
        }
        let (frame, words) = draw(&zones, &NOTHING, Some(Zone::Copy));
        assert_eq!(words, "ssh is running here a full-screen program");
        assert_eq!(
            rects(&frame),
            [(rect(0, 0, 400, 100), default_background())]
        );
        assert_eq!(said(400, 20, &NOTHING), "ssh is running here");
        let silent = Offer {
            no_copy: None,
            no_paste: Some(""),
            ..NOTHING
        };
        assert_eq!(said(400, 100, &silent), "");
    }

    #[test]
    fn a_pane_too_small_for_both_offers_pasting_without_a_note() {
        assert_eq!(said(139, 100, &BOTH), "Paste path nothing is run");
        let zones = lay(139, 100, &BOTH, 96);
        assert_eq!(zones.at(0, 0), Some(Zone::Paste));
    }

    #[test]
    fn what_is_offered_has_no_reason_against_it() {
        let offer = Offer {
            copy_to: Some(FOLDER),
            no_copy: Some("ssh is running here"),
            paste: true,
            no_paste: Some("a full-screen program"),
        };
        assert_eq!(
            said(400, 100, &offer),
            r"Copy to project-a C:\work\project-a Paste path nothing is run"
        );
        // Too small for the zone that copies, which is offered all the same.
        assert_eq!(said(139, 100, &offer), "Paste path nothing is run");
    }

    #[test]
    fn every_point_of_the_pane_belongs_to_a_zone() {
        for (width, height) in [
            (320, 44),
            (401, 101),
            (140, 88),
            (173, 131),
            (60, 20),
            (1, 1),
        ] {
            for offer in [BOTH, PASTE_ONLY, COPY_ONLY] {
                let area = rect(13, 7, width, height);
                let zones = Zones::layout(area, &offer, Scale::new(96));
                let (left, top) = (13, 7);
                let (right, bottom) = (left + width as i32, top + height as i32);
                for y in top - 2..bottom + 2 {
                    for x in left - 2..right + 2 {
                        let inside = (left..right).contains(&x) && (top..bottom).contains(&y);
                        let zone = zones.at(x, y);
                        assert_eq!(zone.is_some(), inside, "{width}x{height} at {x},{y}");
                        // What is drawn of a zone belongs to it.
                        let (px, py) = ((x - left) as u32, (y - top) as u32);
                        for (rect, own) in [(zones.copy, Zone::Copy), (zones.paste, Zone::Paste)] {
                            let drawn = rect.is_some_and(|r| {
                                (r.x..r.x + r.width).contains(&px)
                                    && (r.y..r.y + r.height).contains(&py)
                            });
                            assert!(!(inside && drawn) || zone == Some(own));
                        }
                    }
                }
                // Moving across, the zone changes at most once.
                for y in top..bottom {
                    let changes = (left + 1..right)
                        .filter(|&x| zones.at(x, y) != zones.at(x - 1, y))
                        .count();
                    assert!(changes <= 1);
                }
                for x in left..right {
                    let changes = (top + 1..bottom)
                        .filter(|&y| zones.at(x, y) != zones.at(x, y - 1))
                        .count();
                    assert!(changes <= 1);
                }
            }
        }
        let zones = lay(400, 100, &BOTH, 96);
        for (x, y) in [(i32::MIN, 0), (0, i32::MAX), (-1, 0), (0, -1), (400, 0)] {
            assert_eq!(zones.at(x, y), None);
        }
        // The gap is shared by its two sides.
        assert_eq!(zones.at(199, 50), Some(Zone::Copy));
        assert_eq!(zones.at(200, 50), Some(Zone::Paste));
    }

    #[test]
    fn side_by_side() {
        let zones = lay(400, 100, &BOTH, 96);
        let (frame, words) = draw(&zones, &BOTH, Some(Zone::Paste));
        assert_eq!(
            words,
            r"Copy to project-a C:\work\project-a ▎ Paste path nothing is run"
        );
        assert_eq!(
            rects(&frame),
            [
                (rect(0, 0, 400, 100), default_background()),
                (rect(4, 4, 193, 92), SEPARATOR_FG),
                (rect(5, 5, 191, 90), BAR_BG),
                (rect(203, 4, 193, 92), ACCENT),
                (rect(205, 6, 189, 88), ACTIVE_BG),
            ]
        );
        assert_eq!(
            lines(&frame),
            [
                // 17 bold characters of 8 pixels in the middle of 177.
                (46, 32.0, HOVER_FG, true),
                (62, 41.0, BAR_FG, false),
                (46, 259.0, ACTIVE_FG, true),
                (62, 250.0, TINT_FG, false),
            ]
        );
    }

    #[test]
    fn one_above_the_other() {
        let zones = lay(200, 120, &BOTH, 96);
        let (frame, words) = draw(&zones, &BOTH, Some(Zone::Copy));
        assert_eq!(
            words,
            r"▎ Copy to project-a C:\work\project-a Paste path nothing is run"
        );
        assert_eq!(
            rects(&frame),
            [
                (rect(0, 0, 200, 120), default_background()),
                (rect(4, 4, 192, 53), ACCENT),
                (rect(6, 6, 188, 49), ACTIVE_BG),
                (rect(4, 63, 192, 53), SEPARATOR_FG),
                (rect(5, 64, 190, 51), BAR_BG),
            ]
        );
        assert_eq!(
            lines(&frame),
            [
                (26, 32.0, ACTIVE_FG, true),
                (42, 40.0, TINT_FG, false),
                (85, 60.0, HOVER_FG, true),
                (101, 51.0, BAR_FG, false),
            ]
        );
    }

    /// The baseline, the first pen, the colour and the weight of each line.
    fn lines(frame: &PaneFrame) -> Vec<(i32, f32, Rgb, bool)> {
        let mut lines: Vec<(i32, f32, Rgb, bool)> = Vec::new();
        let mut last = None;
        for item in &frame.picture {
            if let Item::Glyph(glyph) = item {
                let line = (glyph.baseline, glyph.color);
                if last != Some(line) {
                    let pen = glyph.pen as f32 / 4.0;
                    lines.push((glyph.baseline, pen, glyph.color, glyph.bold));
                    last = Some(line);
                }
            }
        }
        lines
    }

    #[test]
    fn the_zone_under_the_pointer_looks_different() {
        let zones = lay(400, 100, &BOTH, 96);
        let plain = draw(&zones, &BOTH, None).0;
        let copy = draw(&zones, &BOTH, Some(Zone::Copy)).0;
        let paste = draw(&zones, &BOTH, Some(Zone::Paste)).0;
        assert_ne!(plain.picture, copy.picture);
        assert_ne!(plain.picture, paste.picture);
        assert_ne!(copy.picture, paste.picture);
        assert!(!rects(&plain).iter().any(|&(_, color)| color == ACCENT));
        // A zone that is not there cannot be pointed at.
        let alone = lay(400, 100, &PASTE_ONLY, 96);
        assert_eq!(
            draw(&alone, &PASTE_ONLY, Some(Zone::Copy)).0.picture,
            draw(&alone, &PASTE_ONLY, None).0.picture
        );
    }

    #[test]
    fn drawing_the_same_zones_again_damages_nothing() {
        let zones = lay(400, 100, &BOTH, 96);
        let mut frame = chrome_frame(zones.area);
        let mut again = |hot| {
            frame.damage.clear();
            draw_in(&mut frame, &zones, &BOTH, hot);
            !frame.damage.is_empty()
        };
        assert!(again(None));
        assert!(!again(None));
        assert!(again(Some(Zone::Copy)));
        assert!(!again(Some(Zone::Copy)));
        assert!(again(Some(Zone::Paste)));
        assert!(again(None));
    }

    #[test]
    fn a_long_path_keeps_its_end() {
        let path = r"C:\users\someone\documents\clients\2024\archive\project-a";
        let offer = Offer {
            copy_to: Some(path),
            ..BOTH
        };
        for width in 320..520 {
            let zones = lay(width, 100, &offer, 96);
            let (frame, words) = draw(&zones, &offer, None);
            let shown = words
                .strip_prefix("Copy to project-a ")
                .and_then(|rest| rest.strip_suffix(" Paste path nothing is run"))
                .expect(&words);
            let copy = zones.copy.expect("a zone");
            let room = copy.width - 16;
            if path.len() * 7 <= room as usize {
                assert_eq!(shown, path);
                continue;
            }
            let tail = shown.strip_prefix('…').expect(shown);
            assert!(path.ends_with(tail), "{shown}");
            // It fits, and one more character would not.
            let used = (tail.len() + 1) * 7;
            assert!(used <= room as usize, "{width}: {shown}");
            assert!(used + 8 > room as usize, "{width}: {shown}");
            let line: Vec<f32> = frame
                .picture
                .iter()
                .filter_map(|item| match item {
                    Item::Glyph(glyph)
                        if glyph.color == BAR_FG
                            && (glyph.pen as u32) < 4 * (copy.x + copy.width) =>
                    {
                        Some(glyph.pen as f32 / 4.0)
                    }
                    _ => None,
                })
                .collect();
            assert!(line[0] >= (copy.x + 8) as f32);
            assert!(line[line.len() - 1] + 7.0 <= (copy.x + copy.width - 8) as f32);
        }
    }

    #[test]
    fn the_folder_is_named_by_its_last_component() {
        for (path, name) in [
            (r"C:\work\project-a", "project-a"),
            (r"C:\work\project-a\", "project-a"),
            ("C:/work/project-a/", "project-a"),
            (r"C:\", r"C:\"),
            ("C:/", "C:/"),
            ("C:", "C:"),
            ("/", "/"),
            (r"\", r"\"),
            ("/home/someone/project-a", "project-a"),
            // A backslash is part of a name there.
            (r"/tmp/a\b", r"a\b"),
            (r"\\server\share", "share"),
            (r"\\server\share\", "share"),
            ("project-a", "project-a"),
            ("", ""),
            // As the folders of WSL are shown.
            ("Ubuntu:/home/x", "x"),
            ("Ubuntu:/", "Ubuntu:/"),
            (r"Ubuntu:/tmp/a\b", r"a\b"),
        ] {
            assert_eq!(&path[folder_name(path)], name, "{path}");
        }
        let root = Offer {
            copy_to: Some(r"C:\"),
            ..BOTH
        };
        assert!(said(400, 100, &root).starts_with(r"Copy to C:\ C:\ "));
        let root = Offer {
            copy_to: Some("/"),
            ..BOTH
        };
        assert!(said(400, 100, &root).starts_with("Copy to / / "));
    }

    #[test]
    fn characters_that_reorder_or_control_are_left_out() {
        let hostile = "C:\\work\\a\u{202E}gpj.\u{202D}\u{2066}\u{2067}\u{2068}\u{2069}\u{202A}\
                       \u{202B}\u{202C}\u{200E}\u{200F}\u{061C}\r\n\t\u{7}\u{1b}[31mexe";
        let offer = Offer {
            copy_to: Some(hostile),
            ..BOTH
        };
        let words = said(600, 100, &offer);
        assert!(words.starts_with(r"Copy to agpj.[31mexe C:\work\agpj.[31mexe "));
        assert!(!words.chars().any(text::hidden), "{words:?}");
        let offer = Offer {
            no_copy: Some("\u{202E}ssh\n is here\u{2069}"),
            ..PASTE_ONLY
        };
        assert_eq!(
            said(400, 100, &offer),
            "Paste path nothing is run ssh is here"
        );
        // Nothing but such characters is as good as nothing.
        let offer = Offer {
            copy_to: Some("\u{202E}\u{7}"),
            no_paste: Some("\u{200F}"),
            ..COPY_ONLY
        };
        assert_eq!(
            said(800, 100, &offer),
            "Copy to a folder with an unprintable name \u{FFFD}"
        );
        let offer = Offer {
            copy_to: Some(""),
            ..offer
        };
        assert_eq!(said(400, 100, &offer), "Copy");
    }

    #[test]
    fn a_folder_whose_name_cannot_be_seen_is_not_taken_for_its_parent() {
        for name in [
            "\u{200B}",
            "   ",
            "\u{3000}\u{A0}",
            "\u{FEFF}",
            // Spelt in tags.
            "\u{E0061}\u{E0062}\u{E007F}",
            "\u{200D}\u{FE0F}",
            // Letters that are drawn blank.
            "\u{3164}",
            "\u{2800}",
            // A mark alone would sit on the separator before it.
            "\u{301}",
            "\u{202E}",
        ] {
            for (parent, end) in [
                (r"C:\work\", ""),
                (r"C:\work\", r"\"),
                ("Ubuntu:/home/", ""),
            ] {
                let path = format!("{parent}{name}{end}");
                let offer = Offer {
                    copy_to: Some(&path),
                    ..BOTH
                };
                assert_eq!(
                    said(800, 100, &offer),
                    format!(
                        "Copy to a folder with an unprintable name {parent}\u{FFFD} \
                         Paste path nothing is run"
                    ),
                    "{path:?}"
                );
            }
        }
    }

    #[test]
    fn an_emoji_name_stays_as_it_is() {
        // A joined family, a heart with its selector and a flag spelt in tags.
        for name in [
            "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}",
            "\u{2764}\u{FE0F}",
            "\u{1F3F4}\u{E0067}\u{E0062}\u{E007F}",
        ] {
            let path = format!(r"C:\work\{name}");
            let offer = Offer {
                copy_to: Some(&path),
                ..BOTH
            };
            assert_eq!(
                said(800, 100, &offer),
                format!("Copy to {name} {path} Paste path nothing is run")
            );
        }
    }

    #[test]
    fn any_text_and_any_size_are_drawn_within_the_pane() {
        let long = "x".repeat(10_000);
        let deep = r"\folder".repeat(2_000);
        let marks = format!("C:\\e{}", "\u{301}".repeat(10_000));
        let texts = [
            "",
            long.as_str(),
            deep.as_str(),
            marks.as_str(),
            "C:\\中文中文中文中文中文中文\\한글한글한글한글한글한글",
            "C:\\a\u{301}\u{302}\u{303}\u{304}\u{305}\u{306}\\\u{301}",
            "C:\\\u{1F600}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\\1\u{FE0F}\u{20E3}",
            "C:\\שלום\\مرحبا",
            " ",
            r"\\\\",
        ];
        for text in texts {
            for offer in [
                Offer {
                    copy_to: Some(text),
                    no_copy: Some(text),
                    paste: true,
                    no_paste: Some(text),
                },
                Offer {
                    copy_to: None,
                    no_copy: Some(text),
                    paste: true,
                    no_paste: Some(text),
                },
                Offer {
                    copy_to: Some(text),
                    no_copy: Some(text),
                    paste: false,
                    no_paste: Some(text),
                },
                Offer {
                    copy_to: None,
                    no_copy: Some(text),
                    paste: false,
                    no_paste: Some(text),
                },
            ] {
                for (width, height) in [
                    (0, 0),
                    (0, 100),
                    (400, 0),
                    (1, 1),
                    (9, 9),
                    (30, 17),
                    (139, 43),
                    (140, 88),
                    (320, 44),
                    (800, 300),
                ] {
                    for dpi in [96, 192] {
                        let zones = lay(width, height, &offer, dpi);
                        for hot in [None, Some(Zone::Copy), Some(Zone::Paste)] {
                            let (frame, _) = draw(&zones, &offer, hot);
                            assert!(frame.picture.len() < 500);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn marks_stay_with_their_letter_in_a_cut_path() {
        let path = format!("C:\\{}", "e\u{301}".repeat(100));
        let offer = Offer {
            copy_to: Some(&path),
            no_paste: None,
            ..COPY_ONLY
        };
        let zones = lay(200, 100, &offer, 96);
        let (frame, _) = draw(&zones, &offer, None);
        let detail: Vec<char> = glyphs(&frame.picture).iter().map(|&(ch, _)| ch).collect();
        assert!(detail.contains(&'…'));
        for item in &frame.picture {
            if let Item::Glyph(glyph) = item
                && glyph.cluster.ch == 'e'
            {
                assert_eq!(glyph.cluster, {
                    let mut cluster = Cluster::new('e');
                    cluster.attach('\u{301}');
                    cluster
                });
            }
        }
    }
}
