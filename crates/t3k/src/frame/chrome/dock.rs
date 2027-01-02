//! The dock at the left edge of a window, and what the mouse hits in it.
//!
//! From the top: the title with a plus, the field of the filter, the rows of the
//! tree and a status row; at the right edge of all of it the line that changes
//! the width. Only rows that are seen whole are drawn, as text is clipped by
//! columns of pixels alone, and the list scrolls by whole rows.
//!
//! The tree is not known here: the caller flattens it into rows.

use super::super::{ACCENT, PaneFrame, PixelRect, Rgb};
use super::hit::contains;
use super::place::Scale;
use super::tabs::middle;
use super::text::{self, Canvas, Room, Style};
use super::{
    ACTIVE_BG, ACTIVE_FG, BAR_FG, BAR_FG_OFF, Brush, EditLook, FAILED_FG, HOVER_BG, HOVER_FG,
    SELECTED_BG, SEPARATOR_FG,
};

/// The lengths of the dock at 96 DPI, in pixels. Its width when none is chosen,
/// and the limits of a chosen one.
const DOCK_WIDTH: u32 = 240;
const DOCK_LEAST_WIDTH: u32 = 140;
const DOCK_MOST_WIDTH: u32 = 600;
/// The height of its title, of its filter, of a row and of its status.
const DOCK_ROW: u32 = 22;
/// What keeps its text from the sides.
const DOCK_PAD: u32 = 6;
/// How much further a level of the tree starts than the one above it.
const DOCK_INDENT: u32 = 12;
/// The place of the arrow of a folder, the square of a colour and what keeps
/// them from what follows.
const DOCK_MARKER: u32 = 14;
const DOCK_MARK: u32 = 8;
const DOCK_GAP: u32 = 4;
/// What a deep row keeps for its name, whatever its level.
const DOCK_LEAST_NAME: u32 = 48;
/// How far from the right side of the dock its edge is grabbed.
const DOCK_GRAB: u32 = 4;

const TITLE: &str = "Sessions";
/// In the field of an empty filter that does not take what is typed.
const FILTER: &str = "Filter";
const NO_SESSIONS: &str = "No saved sessions yet.";
const NO_MATCHES: &str = "No matches";
const NEW_SESSION: &str = "New session";
const EDIT_FILE: &str = "Edit the file";

/// What a row of the tree is.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the application has no dock yet")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockKind {
    /// The heading of a top-level branch.
    Heading {
        open: bool,
    },
    Folder {
        open: bool,
    },
    Local,
    Ssh,
    Layout,
}

/// One row of the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockRow<'a> {
    /// How many folders and headings it is in.
    pub depth: u16,
    pub kind: DockKind,
    pub name: &'a str,
    pub color: Option<Rgb>,
    pub selected: bool,
    /// Cannot be opened.
    pub dimmed: bool,
}

/// What the dock shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DockLook<'a> {
    /// All rows of the open branches, from the first on, whether they fit or
    /// not. None at all is an empty tree, or a filter that matches nothing.
    pub rows: &'a [DockRow<'a>],
    /// The text of the filter and its caret.
    pub filter: EditLook<'a>,
    /// All of the filter is selected.
    pub filter_selected: bool,
    /// Typing goes to the dock.
    pub has_keys: bool,
    /// What the status row says.
    pub status: &'a str,
    /// The status is an error.
    pub failed: bool,
    /// What is under the pointer. It changes how things look, never where they
    /// are.
    pub hover: Option<DockHit>,
}

/// What is at a point of the dock. Rows are named by their place in
/// [`DockLook::rows`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockHit {
    Row(usize),
    /// The arrow that opens and closes a folder or a heading.
    Marker(usize),
    /// The field of the filter.
    Filter,
    /// The button of the title row that makes a new session.
    Plus,
    /// The links of an empty tree.
    NewLink,
    EditLink,
    /// The edge that changes the width.
    Edge,
    /// Whatever else is in the dock.
    Empty,
}

/// Where the things of one dock are, as [`draw_dock`] put them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DockLayout {
    /// Where the dock is.
    pub rect: PixelRect,
    pub scale: Scale,
    /// The first row shown; see [`draw_dock`].
    pub first: usize,
    /// How many rows the list has room for.
    pub fits: usize,
    /// What the dock says, in words and signs.
    pub text: String,
    /// What can be hit, from the corner of the dock; a later one lies over an
    /// earlier one.
    areas: Vec<(PixelRect, DockHit)>,
}

impl DockLayout {
    /// What is at a point of the client area; nothing outside of the dock.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "the application has no dock yet")
    )]
    pub fn at(&self, x: i32, y: i32) -> Option<DockHit> {
        let (x, y) = (i64::from(x), i64::from(y));
        // An area may reach past the sides of a very narrow dock.
        if !contains(self.rect, x, y) {
            return None;
        }
        let (x, y) = (x - i64::from(self.rect.x), y - i64::from(self.rect.y));
        self.areas
            .iter()
            .rev()
            .find(|&&(area, _)| contains(area, x, y))
            .map(|&(_, hit)| hit)
    }
}

/// How wide the dock is in a client area `client` pixels wide, from the width
/// that is wanted, in pixels at 96 DPI; `None` for the default one. It is no
/// wider than half of the client area, and never narrower than the least width,
/// even where that is more than half. Whether the window has room for it at all
/// is for the caller to say.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the application has no dock yet")
)]
pub fn dock_width(wanted: Option<u32>, client: u32, scale: Scale) -> u32 {
    // Limited before it is scaled: it may come from a file.
    let wanted = wanted
        .unwrap_or(DOCK_WIDTH)
        .clamp(DOCK_LEAST_WIDTH, DOCK_MOST_WIDTH);
    scale
        .px(wanted)
        .min(client / 2)
        .max(scale.px(DOCK_LEAST_WIDTH))
}

/// Makes the picture of the dock in `frame`, whose rectangle is that of the
/// dock, and marks it if it differs from the one before. `layout` gives the dock
/// its scale and learns where each thing that can be clicked is and what the
/// dock says.
///
/// [`DockLayout::first`] is the index of the first row shown. The window owns
/// it: this function only limits it, so that there is no empty room at the end
/// while rows are hidden at the start, and never moves it to follow the
/// selection.
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the application has no dock yet")
)]
pub fn draw_dock(
    frame: &mut PaneFrame,
    look: &DockLook<'_>,
    layout: &mut DockLayout,
    brush: &mut Brush<'_>,
) {
    brush.scratch.clear();
    layout.text.clear();
    layout.areas.clear();
    layout.rect = frame.rect;
    let mut canvas = Canvas {
        items: brush.scratch,
        font: brush.font,
        scale: layout.scale,
        words: &mut layout.text,
    };
    let sizes = Sizes::new((frame.rect.width, frame.rect.height), layout.scale);
    let row = sizes.row;
    layout.fits = (sizes.list_end.saturating_sub(sizes.list_top) / row) as usize;
    layout.first = layout
        .first
        .min(look.rows.len().saturating_sub(layout.fits.max(1)));
    let areas = &mut layout.areas;
    areas.push((sizes.all(), DockHit::Empty));
    if sizes.height >= row {
        title(&mut canvas, &sizes, look, areas);
    }
    if sizes.height >= 2 * row {
        filter(&mut canvas, &sizes, look, areas);
    }
    if look.rows.is_empty() {
        empty(&mut canvas, &sizes, look, layout.fits, areas);
    }
    let shown = look.rows.iter().enumerate().skip(layout.first);
    let mut top = sizes.list_top;
    for (index, tree_row) in shown.take(layout.fits) {
        draw_row(&mut canvas, &sizes, look, (index, tree_row), top, areas);
        top += row;
    }
    if sizes.height >= 3 * row {
        status(&mut canvas, &sizes, look);
    }
    let line = layout.scale.line().min(sizes.width);
    let edge = PixelRect {
        x: sizes.width - line,
        y: 0,
        width: line,
        height: sizes.height,
    };
    canvas.rect(edge, (0, 0), SEPARATOR_FG);
    let grab = layout.scale.px(DOCK_GRAB).min(sizes.width);
    let grabbed = PixelRect {
        x: sizes.width - grab,
        width: grab,
        ..edge
    };
    areas.push((grabbed, DockHit::Edge));
    text::show(frame, brush.scratch);
}

/// The lengths of a dock, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sizes {
    width: u32,
    height: u32,
    /// The width left of the line at the edge.
    inner: u32,
    /// The height of the title, of the filter, of a row and of the status.
    row: u32,
    pad: u32,
    /// The rows of pixels of the list, from the first to before the second.
    list_top: u32,
    list_end: u32,
}

impl Sizes {
    fn new((width, height): (u32, u32), scale: Scale) -> Self {
        let row = scale.px(DOCK_ROW).max(1);
        Self {
            width,
            height,
            inner: width.saturating_sub(scale.line()),
            row,
            pad: scale.px(DOCK_PAD),
            list_top: 2 * row,
            list_end: height.saturating_sub(row),
        }
    }

    fn all(&self) -> PixelRect {
        PixelRect {
            x: 0,
            y: 0,
            width: self.width,
            height: self.height,
        }
    }

    /// The room for a text from `left` to the padding at the right edge, on the
    /// row that starts at `top`.
    fn room(&self, canvas: &mut Canvas<'_>, left: u32, top: u32) -> Room {
        Room {
            left,
            width: self.inner.saturating_sub(self.pad).saturating_sub(left),
            baseline: canvas.baseline(top, top + self.row),
        }
    }
}

fn title(
    canvas: &mut Canvas<'_>,
    sizes: &Sizes,
    look: &DockLook<'_>,
    areas: &mut Vec<(PixelRect, DockHit)>,
) {
    let scale = canvas.scale;
    let side = scale.px(20).min(sizes.row);
    // Left of where the edge is grabbed.
    let right = sizes.width.saturating_sub(scale.px(DOCK_GRAB));
    // A dock too narrow for the button has no title either.
    let Some(left) = right.checked_sub(side) else {
        return;
    };
    let plus = PixelRect {
        x: left,
        y: (sizes.row - side) / 2,
        width: side,
        height: side,
    };
    let mut room = sizes.room(canvas, sizes.pad, 0);
    room.width = plus.x.saturating_sub(room.left + scale.px(DOCK_GAP));
    let style = Style {
        color: HOVER_FG,
        bold: true,
    };
    canvas.label(TITLE, room, style);
    let hovered = look.hover == Some(DockHit::Plus);
    if hovered {
        let radius = scale.px(4);
        canvas.rect(plus, (radius, radius), HOVER_BG);
    }
    canvas.plus(plus, if hovered { HOVER_FG } else { BAR_FG });
    canvas.say("+");
    areas.push((plus, DockHit::Plus));
}

fn filter(
    canvas: &mut Canvas<'_>,
    sizes: &Sizes,
    look: &DockLook<'_>,
    areas: &mut Vec<(PixelRect, DockHit)>,
) {
    let scale = canvas.scale;
    let pad = sizes.pad.min(sizes.inner / 8);
    let inset = scale.px(2).min(sizes.row / 8);
    let field = PixelRect {
        x: pad,
        y: sizes.row + inset,
        width: sizes.inner.saturating_sub(2 * pad),
        height: sizes.row - 2 * inset,
    };
    let baseline = canvas.baseline(sizes.row, 2 * sizes.row);
    let edit = look.filter;
    canvas.field_marked(
        edit.text,
        edit.caret,
        field,
        baseline,
        (look.filter_selected, look.has_keys),
    );
    if edit.text.is_empty() && !look.has_keys {
        let inner = scale.px(4).min(field.width / 4);
        let room = Room {
            left: field.x + inner,
            width: field.width - 2 * inner,
            baseline,
        };
        canvas.label(FILTER, room, Style::new(BAR_FG_OFF));
    }
    areas.push((field, DockHit::Filter));
}

/// What stands in the list when it has no rows.
fn empty(
    canvas: &mut Canvas<'_>,
    sizes: &Sizes,
    look: &DockLook<'_>,
    fits: usize,
    areas: &mut Vec<(PixelRect, DockHit)>,
) {
    if fits == 0 {
        return;
    }
    let filtered = !look.filter.text.is_empty();
    let message = if filtered { NO_MATCHES } else { NO_SESSIONS };
    let mut top = sizes.list_top;
    let room = sizes.room(canvas, sizes.pad, top);
    canvas.label(message, room, Style::new(BAR_FG));
    if filtered {
        return;
    }
    let links = [
        (NEW_SESSION, DockHit::NewLink),
        (EDIT_FILE, DockHit::EditLink),
    ];
    for (words, hit) in links.into_iter().take(fits - 1) {
        top += sizes.row;
        let room = sizes.room(canvas, sizes.pad, top);
        let used = canvas
            .label(words, room, Style::new(ACCENT))
            .min(room.width);
        if used == 0 {
            continue;
        }
        if look.hover == Some(hit) {
            let scale = canvas.scale;
            let below = u32::try_from(room.baseline).unwrap_or(0) + scale.px(2);
            let underline = PixelRect {
                x: room.left,
                y: below.min(top + sizes.row - scale.line()),
                width: used,
                height: scale.line(),
            };
            canvas.rect(underline, (0, 0), ACCENT);
        }
        let area = PixelRect {
            x: room.left,
            y: top,
            width: used,
            height: sizes.row,
        };
        areas.push((area, hit));
    }
}

/// The small square in the colour of an entry, in the middle of `area`; none
/// where the dock is too narrow for it.
fn color_mark(canvas: &mut Canvas<'_>, sizes: &Sizes, area: PixelRect, color: Rgb) {
    let mark = middle(area, canvas.scale.px(DOCK_MARK));
    if mark.x + mark.width <= sizes.inner {
        let radius = canvas.scale.px(2);
        canvas.rect(mark, (radius, radius), color);
        canvas.say("■");
    }
}

/// Draws the row at `index` of the tree with its upper edge at `top`.
fn draw_row(
    canvas: &mut Canvas<'_>,
    sizes: &Sizes,
    look: &DockLook<'_>,
    (index, row): (usize, &DockRow<'_>),
    top: u32,
    areas: &mut Vec<(PixelRect, DockHit)>,
) {
    let scale = canvas.scale;
    let whole = PixelRect {
        x: 0,
        y: top,
        width: sizes.inner,
        height: sizes.row,
    };
    let hovered = matches!(
        look.hover,
        Some(DockHit::Row(at) | DockHit::Marker(at)) if at == index
    );
    let back = if row.selected {
        // Stands out more while typing goes here.
        Some(if look.has_keys {
            SELECTED_BG
        } else {
            ACTIVE_BG
        })
    } else {
        hovered.then_some(HOVER_BG)
    };
    if let Some(back) = back {
        canvas.rect(whole, (0, 0), back);
    }
    if row.selected {
        canvas.say("▎");
    }
    areas.push((whole, DockHit::Row(index)));

    let (marker, gap) = (scale.px(DOCK_MARKER), scale.px(DOCK_GAP));
    let open = match row.kind {
        DockKind::Heading { open } | DockKind::Folder { open } => Some(open),
        DockKind::Local | DockKind::Ssh | DockKind::Layout => None,
    };
    // The arrow has the place of the mark, which comes after it.
    let side = scale.px(DOCK_MARK);
    let after_arrow = row.color.filter(|_| open.is_some());
    let taken = after_arrow.map_or(0, |_| side + gap);
    // A deep row keeps room for something of its name.
    let deepest = sizes
        .inner
        .saturating_sub(2 * sizes.pad + marker + gap + taken + scale.px(DOCK_LEAST_NAME));
    let indent = u32::from(row.depth)
        .saturating_mul(scale.px(DOCK_INDENT))
        .min(deepest);
    let slot = PixelRect {
        x: sizes.pad + indent,
        width: marker,
        ..whole
    };
    let color = if row.dimmed && row.selected {
        BAR_FG
    } else if row.dimmed {
        BAR_FG_OFF
    } else if row.selected {
        ACTIVE_FG
    } else if matches!(row.kind, DockKind::Heading { .. }) {
        BAR_FG
    } else {
        HOVER_FG
    };
    let mut at = slot.x + marker + gap;
    if let Some(open) = open {
        if open {
            canvas.chevron(slot, false, color);
            canvas.say("▾");
        } else {
            canvas.arrow(slot, false, color);
            canvas.say("▸");
        }
        let hit = PixelRect {
            width: marker + gap,
            ..slot
        };
        areas.push((hit, DockHit::Marker(index)));
        if let Some(tint) = after_arrow {
            let after = PixelRect {
                x: at,
                width: side,
                ..slot
            };
            color_mark(canvas, sizes, after, tint);
            at += side + gap;
        }
    } else if let Some(tint) = row.color {
        color_mark(canvas, sizes, slot, tint);
    }
    let style = Style {
        color,
        bold: matches!(row.kind, DockKind::Heading { .. }),
    };
    let room = sizes.room(canvas, at, top);
    canvas.label(row.name, room, style);
}

/// The status row, under a line.
fn status(canvas: &mut Canvas<'_>, sizes: &Sizes, look: &DockLook<'_>) {
    let top = sizes.height - sizes.row;
    let line = PixelRect {
        x: 0,
        y: top,
        width: sizes.inner,
        height: canvas.scale.line(),
    };
    canvas.rect(line, (0, 0), SEPARATOR_FG);
    let color = if look.failed { FAILED_FG } else { BAR_FG };
    let room = sizes.room(canvas, sizes.pad, top);
    canvas.label(look.status, room, Style::new(color));
}

#[cfg(test)]
mod tests {
    use super::super::super::picture::{Glyph, Item};
    use super::super::text::tests::{FakeFont, caret, glyphs};
    use super::super::{EDIT_BG, chrome_frame};
    use super::*;

    fn row(depth: u16, kind: DockKind, name: &str) -> DockRow<'_> {
        DockRow {
            depth,
            kind,
            name,
            color: None,
            selected: false,
            dimmed: false,
        }
    }

    fn tree() -> [DockRow<'static>; 7] {
        [
            row(0, DockKind::Heading { open: true }, "Sessions"),
            row(1, DockKind::Folder { open: true }, "Work"),
            row(2, DockKind::Local, "project-a"),
            row(2, DockKind::Ssh, "web1"),
            row(0, DockKind::Heading { open: false }, "SSH config"),
            row(0, DockKind::Heading { open: true }, "Layouts"),
            row(1, DockKind::Layout, "review"),
        ]
    }

    fn look<'a>(rows: &'a [DockRow<'a>]) -> DockLook<'a> {
        DockLook {
            rows,
            filter: EditLook { text: "", caret: 0 },
            filter_selected: false,
            has_keys: false,
            status: "",
            failed: false,
            hover: None,
        }
    }

    struct Dock {
        dpi: u32,
        frame: PaneFrame,
        layout: DockLayout,
        scratch: Vec<Item>,
    }

    impl Dock {
        /// A dock below a tab bar, `width` and `height` pixels.
        fn new(width: u32, height: u32, dpi: u32) -> Self {
            let scale = Scale::new(dpi);
            let rect = PixelRect {
                x: 0,
                y: scale.tab_bar(),
                width,
                height,
            };
            Self {
                dpi,
                frame: chrome_frame(rect),
                layout: DockLayout {
                    scale,
                    ..DockLayout::default()
                },
                scratch: Vec::new(),
            }
        }

        fn draw(&mut self, look: &DockLook<'_>) -> &str {
            self.frame.damage.clear();
            draw_dock(
                &mut self.frame,
                look,
                &mut self.layout,
                &mut Brush {
                    font: &mut FakeFont(self.dpi),
                    scratch: &mut self.scratch,
                },
            );
            self.check();
            &self.layout.text
        }

        /// Every shape is inside of the dock, no text reaches the line at its
        /// edge, and nothing outside of it is hit.
        fn check(&self) {
            let dock = self.frame.rect;
            let inside = |rect: &PixelRect| {
                assert!(rect.x + rect.width <= dock.width, "{rect:?} in {dock:?}");
                assert!(rect.y + rect.height <= dock.height, "{rect:?} in {dock:?}");
            };
            let inner = dock.width.saturating_sub(self.layout.scale.line());
            for item in &self.frame.picture {
                match item {
                    Item::Rect { rect, .. } => inside(rect),
                    Item::Glyph(glyph) => assert!(glyph.clip.1 <= inner, "{glyph:?}"),
                    Item::Line { .. } => {}
                }
            }
            let miss = |x: i64, y: i64| {
                let to = |at: i64| i32::try_from(at).expect("small");
                assert_eq!(self.layout.at(to(x), to(y)), None, "{x} {y} of {dock:?}");
            };
            let (left, top) = (i64::from(dock.x), i64::from(dock.y));
            let right = left + i64::from(dock.width);
            let bottom = top + i64::from(dock.height);
            for y in (top - 20..bottom + 20).step_by(3) {
                for x in [left - 20, left - 1, right, right + 1, right + 20] {
                    miss(x, y);
                }
            }
            for x in (left - 20..right + 20).step_by(3) {
                for y in [top - 20, top - 1, bottom, bottom + 1, bottom + 20] {
                    miss(x, y);
                }
            }
        }

        /// The hit at a point given from the corner of the dock.
        fn at(&self, x: u32, y: u32) -> Option<DockHit> {
            let from = |start: u32, offset: u32| i32::try_from(start + offset).expect("small");
            self.layout
                .at(from(self.frame.rect.x, x), from(self.frame.rect.y, y))
        }

        fn rects(&self, wanted: Rgb) -> Vec<PixelRect> {
            self.frame
                .picture
                .iter()
                .filter_map(|item| match *item {
                    Item::Rect { rect, color, .. } if color == wanted => Some(rect),
                    _ => None,
                })
                .collect()
        }

        /// The glyph that starts a text, by its first character and baseline.
        fn glyph(&self, ch: char, baseline: i32) -> Glyph {
            self.frame
                .picture
                .iter()
                .find_map(|item| match *item {
                    Item::Glyph(glyph) if glyph.cluster.ch == ch && glyph.baseline == baseline => {
                        Some(glyph)
                    }
                    _ => None,
                })
                .expect("a glyph")
        }

        /// The pen of that glyph, in pixels.
        fn pen(&self, ch: char, baseline: i32) -> i32 {
            self.glyph(ch, baseline).pen / 4
        }
    }

    #[test]
    fn title_filter_rows_and_status_are_one_under_the_other() {
        let rows = tree();
        let mut dock = Dock::new(240, 220, 96);
        let text = dock.draw(&DockLook {
            status: "deploy@web1.example.com:2222",
            ..look(&rows)
        });
        assert_eq!(
            text,
            "Sessions + Filter ▾ Sessions ▾ Work project-a web1 ▸ SSH config ▾ Layouts review \
             deploy@web1.example.com:2222"
        );
        assert_eq!((dock.layout.fits, dock.layout.first), (7, 0));
        // Rows of 22 pixels from 44 on, their text in the middle.
        let mut top = 44;
        let mut baseline = 59;
        for (index, tree_row) in rows.iter().enumerate() {
            assert_eq!(dock.at(100, top), Some(DockHit::Row(index)));
            assert_eq!(dock.at(100, top + 21), Some(DockHit::Row(index)));
            dock.glyph(tree_row.name.chars().next().expect("a name"), baseline);
            top += 22;
            baseline += 22;
        }
        // The status under its line, and the edge over all of it.
        assert!(dock.rects(SEPARATOR_FG).contains(&PixelRect {
            x: 0,
            y: 198,
            width: 239,
            height: 1,
        }));
        assert!(dock.rects(SEPARATOR_FG).contains(&PixelRect {
            x: 239,
            y: 0,
            width: 1,
            height: 220,
        }));
        assert_eq!(dock.pen('d', 213), 6);
    }

    #[test]
    fn rows_grow_with_the_dpi() {
        let rows = tree();
        let mut dock = Dock::new(360, 330, 144);
        dock.draw(&look(&rows));
        // Rows of 33 pixels from 66 on; capitals 12 high.
        assert_eq!(dock.layout.fits, 7);
        let mut top = 66;
        for index in 0..rows.len() {
            assert_eq!(dock.at(100, top), Some(DockHit::Row(index)));
            assert_eq!(dock.at(100, top + 32), Some(DockHit::Row(index)));
            top += 33;
        }
        assert_eq!(dock.at(100, 65), Some(DockHit::Empty));
        // Pad 9, indent 18 a level, the arrow 21 and 6 after it.
        assert_eq!(dock.pen('W', 122), 9 + 18 + 27);
        assert_eq!(dock.pen('p', 155), 9 + 2 * 18 + 27);
        // The edge is grabbed 6 pixels wide.
        assert_eq!(dock.at(353, 80), Some(DockHit::Row(0)));
        assert_eq!(dock.at(354, 80), Some(DockHit::Edge));
    }

    #[test]
    fn each_level_is_indented_and_a_deep_one_keeps_room_for_its_name() {
        let mut rows: Vec<_> = [0, 1, 2, 16, u16::MAX]
            .into_iter()
            .map(|depth| row(depth, DockKind::Local, "abcdef"))
            .collect();
        let mut dock = Dock::new(140, 220, 96);
        dock.draw(&look(&rows));
        // 139 - 12 - 14 - 4 - 48 = 61 pixels of indent at most.
        assert_eq!(
            [59, 81, 103, 125, 147].map(|baseline| dock.pen('a', baseline)),
            [24, 36, 48, 85, 85]
        );
        assert_eq!(dock.glyph('a', 125).clip, (83, 135));
        // A deep folder with a colour starts further left by the room of its
        // square, so that its name keeps as much as any other.
        rows[3].kind = DockKind::Folder { open: true };
        rows[3].color = Some(1);
        dock.draw(&look(&rows));
        assert_eq!(dock.glyph('a', 125).clip, (83, 135));
        assert_eq!(dock.at(55, 120), Some(DockHit::Marker(3)));
        assert_eq!(dock.at(54, 120), Some(DockHit::Row(3)));
    }

    #[test]
    fn a_long_name_is_cut_before_the_edge() {
        let rows = [row(
            0,
            DockKind::Local,
            "abcdefghijklmnopqrstuvwxyz0123456789",
        )];
        let mut dock = Dock::new(140, 200, 96);
        // 139 - 6 - 24 = 109 pixels: fourteen characters and the ellipsis.
        assert!(dock.draw(&look(&rows)).contains("abcdefghijklmn…"));
        assert!(!dock.layout.text.contains("abcdefghijklmno"));
        // The ellipsis ends before the padding, and nothing may paint further
        // than a little into that.
        assert_eq!(dock.pen('…', 59), 24 + 14 * 7);
        assert_eq!(dock.glyph('…', 59).clip, (22, 135));
        // Controls and direction marks of a name are not drawn.
        let rows = [row(0, DockKind::Local, "a\u{202E}b\nc")];
        assert!(dock.draw(&look(&rows)).ends_with("abc"));
    }

    #[test]
    fn the_selected_row_and_the_one_under_the_pointer_stand_out() {
        let mut rows = tree();
        rows[2].selected = true;
        let mut dock = Dock::new(240, 220, 96);
        let second = PixelRect {
            x: 0,
            y: 88,
            width: 239,
            height: 22,
        };
        let third = PixelRect { y: 110, ..second };
        dock.draw(&DockLook {
            hover: Some(DockHit::Row(3)),
            ..look(&rows)
        });
        assert!(dock.layout.text.contains("▎ project-a"));
        assert_eq!(dock.rects(ACTIVE_BG), [second]);
        assert_eq!(dock.rects(HOVER_BG), [third]);
        assert_eq!(dock.glyph('p', 103).color, ACTIVE_FG);
        assert_eq!(dock.glyph('w', 125).color, HOVER_FG);
        // With the keys the selection is brighter; on it the pointer shows
        // nothing of its own.
        dock.draw(&DockLook {
            has_keys: true,
            hover: Some(DockHit::Marker(2)),
            ..look(&rows)
        });
        assert_eq!(dock.rects(SELECTED_BG), [second]);
        assert!(dock.rects(ACTIVE_BG).is_empty());
        assert!(dock.rects(HOVER_BG).is_empty());
    }

    #[test]
    fn headings_are_bold_and_what_cannot_be_opened_is_dim() {
        let mut rows = tree();
        rows[2].dimmed = true;
        let mut dock = Dock::new(240, 220, 96);
        dock.draw(&look(&rows));
        assert_eq!(dock.glyph('S', 59).color, BAR_FG);
        assert!(dock.glyph('S', 59).bold);
        assert!(!dock.glyph('W', 81).bold);
        assert_eq!(dock.glyph('p', 103).color, BAR_FG_OFF);
        rows[2].selected = true;
        dock.draw(&look(&rows));
        assert_eq!(dock.glyph('p', 103).color, BAR_FG);
    }

    #[test]
    fn a_colour_is_a_square_in_the_place_of_the_arrow_or_after_it() {
        const TINT: Rgb = 0x12_34_56;
        let mut rows = tree();
        rows[1].color = Some(TINT);
        rows[3].color = Some(TINT);
        let mut dock = Dock::new(240, 220, 96);
        assert!(
            dock.draw(&look(&rows))
                .contains("▾ ■ Work project-a ■ web1")
        );
        let square = |x, y| PixelRect {
            x,
            y,
            width: 8,
            height: 8,
        };
        // The folder: after its arrow at 18 to 32 and the gap.
        assert_eq!(dock.rects(TINT), [square(36, 73), square(33, 117)]);
        assert_eq!(dock.pen('W', 81), 48);
        // The session keeps the column of its neighbour.
        assert_eq!(dock.pen('w', 125), dock.pen('p', 103));
    }

    #[test]
    fn the_filter_has_a_caret_only_with_the_keys() {
        let rows = tree();
        let mut dock = Dock::new(240, 220, 96);
        let typed = DockLook {
            filter: EditLook {
                text: "web",
                caret: 3,
            },
            has_keys: true,
            ..look(&rows)
        };
        assert!(dock.draw(&typed).starts_with("Sessions + web "));
        assert_eq!(
            dock.rects(EDIT_BG),
            [PixelRect {
                x: 6,
                y: 24,
                width: 227,
                height: 18,
            }]
        );
        // After three characters, 4 pixels into the field.
        assert_eq!(caret(&dock.frame.picture).map(|rect| rect.x), Some(31));
        dock.draw(&DockLook {
            filter_selected: true,
            ..typed
        });
        assert_eq!(dock.rects(SELECTED_BG).len(), 1);
        dock.draw(&DockLook {
            has_keys: false,
            ..typed
        });
        assert_eq!(caret(&dock.frame.picture), None);
        assert!(!dock.layout.text.contains(FILTER));
        // An empty one says what it is for until it takes what is typed.
        assert!(dock.draw(&look(&rows)).contains(FILTER));
        let focused = DockLook {
            has_keys: true,
            ..look(&rows)
        };
        assert!(!dock.draw(&focused).contains(FILTER));
        assert!(caret(&dock.frame.picture).is_some());
    }

    #[test]
    fn the_list_scrolls_by_whole_rows() {
        let names: Vec<String> = (0..10).map(|number| format!("s{number}")).collect();
        let rows: Vec<_> = names
            .iter()
            .map(|name| row(0, DockKind::Local, name))
            .collect();
        // Room for three rows and a part of a fourth, which is not drawn.
        let mut dock = Dock::new(240, 66 + 3 * 22 + 21, 96);
        assert_eq!(dock.draw(&look(&rows)), "Sessions + Filter s0 s1 s2");
        assert_eq!(dock.layout.fits, 3);
        assert_eq!(dock.at(100, 44 + 2 * 22 + 21), Some(DockHit::Row(2)));
        assert_eq!(dock.at(100, 44 + 3 * 22), Some(DockHit::Empty));
        dock.layout.first = 4;
        assert_eq!(dock.draw(&look(&rows)), "Sessions + Filter s4 s5 s6");
        assert_eq!(dock.at(100, 44), Some(DockHit::Row(4)));
        // No empty room at the end.
        dock.layout.first = 99;
        assert_eq!(dock.draw(&look(&rows)), "Sessions + Filter s7 s8 s9");
        assert_eq!(dock.layout.first, 7);
        // Rows that all fit are not scrolled.
        assert_eq!(dock.draw(&look(&rows[..2])), "Sessions + Filter s0 s1");
        assert_eq!(dock.layout.first, 0);
        // An arrow names the row of the tree, not the one on the screen.
        let folders = [row(0, DockKind::Folder { open: false }, "project-a"); 10];
        dock.layout.first = 3;
        dock.draw(&look(&folders));
        assert_eq!(dock.at(6, 44), Some(DockHit::Marker(3)));
        assert_eq!(dock.at(6, 66), Some(DockHit::Marker(4)));
        // No row fits: the place is kept, within the tree.
        let mut low = Dock::new(240, 66 + 21, 96);
        low.layout.first = 4;
        assert_eq!(low.draw(&look(&rows)), "Sessions + Filter");
        assert_eq!((low.layout.fits, low.layout.first), (0, 4));
        assert_eq!(low.at(100, 44), Some(DockHit::Empty));
        low.layout.first = 99;
        low.draw(&look(&rows));
        assert_eq!(low.layout.first, 9);
    }

    #[test]
    fn the_pointer_changes_no_place() {
        let mut rows = tree();
        rows[1].color = Some(1);
        rows[2].selected = true;
        for rows in [&rows[..], &[]] {
            let mut dock = Dock::new(240, 220, 96);
            dock.draw(&look(rows));
            let areas = dock.layout.areas.clone();
            let words = glyphs(&dock.frame.picture);
            for &(_, hit) in &areas {
                dock.draw(&DockLook {
                    hover: Some(hit),
                    ..look(rows)
                });
                assert_eq!(dock.layout.areas, areas, "{hit:?}");
                assert_eq!(glyphs(&dock.frame.picture), words, "{hit:?}");
            }
        }
    }

    #[test]
    fn a_long_tree_is_drawn_no_further_than_it_is_seen() {
        let rows = vec![row(1, DockKind::Folder { open: false }, "project-a"); 500];
        let mut dock = Dock::new(240, 600, 96);
        dock.draw(&look(&rows));
        assert_eq!(dock.layout.fits, 24);
        let (items, areas) = (dock.frame.picture.len(), dock.layout.areas.len());
        let mut short = Dock::new(240, 600, 96);
        short.draw(&look(&rows[..24]));
        assert_eq!(items, short.frame.picture.len());
        assert_eq!(areas, short.layout.areas.len());
        assert_eq!(
            glyphs(&dock.frame.picture).len(),
            glyphs(&short.frame.picture).len()
        );
        // The same picture again is not marked.
        dock.draw(&look(&rows));
        assert!(!dock.frame.damage.is_all());
        dock.draw(&DockLook {
            hover: Some(DockHit::Row(3)),
            ..look(&rows)
        });
        assert!(dock.frame.damage.is_all());
    }

    #[test]
    fn every_part_is_hit_where_it_is_drawn() {
        let rows = tree();
        let mut dock = Dock::new(240, 220, 96);
        dock.draw(&look(&rows));
        // The plus, 20 pixels left of where the edge is grabbed.
        assert_eq!(dock.at(216, 1), Some(DockHit::Plus));
        assert_eq!(dock.at(235, 20), Some(DockHit::Plus));
        assert_eq!(dock.at(215, 1), Some(DockHit::Empty));
        assert_eq!(dock.at(216, 0), Some(DockHit::Empty));
        assert_eq!(dock.at(216, 21), Some(DockHit::Empty));
        // The field.
        assert_eq!(dock.at(6, 24), Some(DockHit::Filter));
        assert_eq!(dock.at(232, 41), Some(DockHit::Filter));
        assert_eq!(dock.at(5, 24), Some(DockHit::Empty));
        assert_eq!(dock.at(233, 24), Some(DockHit::Empty));
        assert_eq!(dock.at(6, 23), Some(DockHit::Empty));
        assert_eq!(dock.at(6, 42), Some(DockHit::Empty));
        // The arrow of the folder, at 18, with the gap after it; not that of a
        // session.
        assert_eq!(dock.at(17, 66), Some(DockHit::Row(1)));
        assert_eq!(dock.at(18, 66), Some(DockHit::Marker(1)));
        assert_eq!(dock.at(35, 87), Some(DockHit::Marker(1)));
        assert_eq!(dock.at(36, 66), Some(DockHit::Row(1)));
        assert_eq!(dock.at(31, 88), Some(DockHit::Row(2)));
        // Below the rows and on the status.
        assert_eq!(dock.at(100, 197), Some(DockHit::Row(6)));
        assert_eq!(dock.at(100, 198), Some(DockHit::Empty));
        assert_eq!(dock.at(100, 219), Some(DockHit::Empty));
        // The edge, all the way down.
        for y in [0, 30, 100, 219] {
            assert_eq!(dock.at(236, y), Some(DockHit::Edge), "{y}");
            assert_eq!(dock.at(239, y), Some(DockHit::Edge), "{y}");
        }
        assert_eq!(dock.at(235, 100), Some(DockHit::Row(2)));
        // Outside of the dock.
        assert_eq!(dock.at(240, 100), None);
        assert_eq!(dock.at(100, 220), None);
        assert_eq!(dock.layout.at(100, 29), None);
        assert_eq!(dock.layout.at(-1, 100), None);
        assert_eq!(dock.layout.at(i32::MIN, i32::MAX), None);
    }

    #[test]
    fn an_empty_tree_says_so_and_offers_two_links() {
        let mut dock = Dock::new(240, 220, 96);
        assert_eq!(
            dock.draw(&look(&[])),
            "Sessions + Filter No saved sessions yet. New session Edit the file"
        );
        // Each link as wide as its words.
        assert_eq!(dock.at(6, 66), Some(DockHit::NewLink));
        assert_eq!(dock.at(82, 87), Some(DockHit::NewLink));
        assert_eq!(dock.at(83, 66), Some(DockHit::Empty));
        assert_eq!(dock.at(6, 88), Some(DockHit::EditLink));
        assert_eq!(dock.at(96, 109), Some(DockHit::EditLink));
        assert_eq!(dock.at(97, 88), Some(DockHit::Empty));
        assert_eq!(dock.at(6, 44), Some(DockHit::Empty));
        let plain = dock.rects(ACCENT);
        assert!(plain.is_empty());
        dock.draw(&DockLook {
            hover: Some(DockHit::EditLink),
            ..look(&[])
        });
        assert_eq!(
            dock.rects(ACCENT),
            [PixelRect {
                x: 6,
                y: 105,
                width: 91,
                height: 1,
            }]
        );
        // A filter that matches nothing is another matter.
        let filtered = DockLook {
            filter: EditLook {
                text: "x",
                caret: 1,
            },
            ..look(&[])
        };
        assert_eq!(dock.draw(&filtered), "Sessions + x No matches");
        assert_eq!(dock.at(6, 66), Some(DockHit::Empty));
        // No room for the second link.
        let mut low = Dock::new(240, 66 + 2 * 22, 96);
        assert!(low.draw(&look(&[])).ends_with("New session"));
    }

    #[test]
    fn an_error_stands_out_on_the_status_row() {
        let mut dock = Dock::new(240, 220, 96);
        let rows = tree();
        let said = DockLook {
            status: "cannot be read",
            ..look(&rows)
        };
        dock.draw(&said);
        assert_eq!(dock.glyph('c', 213).color, BAR_FG);
        dock.draw(&DockLook {
            failed: true,
            ..said
        });
        assert_eq!(dock.glyph('c', 213).color, FAILED_FG);
    }

    #[test]
    fn any_size_is_drawn_within_the_dock() {
        let mut rows = tree();
        rows[1].color = Some(1);
        rows[2].color = Some(1);
        rows[2].selected = true;
        for dpi in [96, 120, 144, 192] {
            for width in [0, 1, 3, 12, 30, 60, 140] {
                for height in [0, 1, 21, 22, 44, 65, 66, 100, 300] {
                    let mut dock = Dock::new(width, height, dpi);
                    dock.draw(&look(&rows));
                    dock.draw(&DockLook {
                        hover: Some(DockHit::NewLink),
                        ..look(&[])
                    });
                }
            }
        }
    }

    #[test]
    fn the_width_stays_between_its_limits() {
        let scale = Scale::new(96);
        assert_eq!(dock_width(None, 1200, scale), 240);
        assert_eq!(dock_width(Some(300), 1200, scale), 300);
        assert_eq!(dock_width(Some(1), 1200, scale), 140);
        assert_eq!(dock_width(Some(u32::MAX), 4000, scale), 600);
        assert_eq!(dock_width(Some(500), 801, scale), 400);
        assert_eq!(dock_width(None, 200, scale), 140);
        assert_eq!(dock_width(None, 2400, Scale::new(144)), 360);
        assert_eq!(dock_width(Some(u32::MAX), u32::MAX, Scale::new(192)), 1200);
    }
}
