//! The tab bar.
//!
//! From the left: an arrow (only while the bar scrolls), the tabs, the other
//! arrow (likewise), the button for a new tab, the rest of the bar and, at its
//! right end, the menu button.
//!
//! A tab reaches from a little below the top of the bar to its lower end, with
//! round corners above. The active one stands on a line of its own colour along
//! the lower edge of the bar, which joins it to what is below. A tab that is
//! neither active nor tinted nor under the pointer has no shape of its own; a
//! line keeps two of them apart. In a tab are the mark of what its alerts say or
//! of unseen output, the `ALL` mark of a tab that types into all its panes, the
//! label, the zoom mark and the mark that closes it.

use std::ops::Range;

use super::super::PixelRect;
use super::alert::{self, AlertMark};
use super::colors::{button_back, hover_colors, mark_color, marker_color};
use super::place::Scale;
use super::text::{Canvas, Room, Style};
use super::{
    BAR_FG, BAR_FG_OFF, HOVER_BG, HOVER_FG, SEPARATOR_FG, TabBarLook, TabHit, TabLook, UNSEEN_FG,
    header_colors,
};

/// The lengths of a bar, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sizes {
    /// The bar before the first tab.
    margin: u32,
    /// Tabs shrink no further than this; then the bar scrolls.
    least: u32,
    /// A tab is no wider than this.
    most: u32,
    /// The width of each button.
    button: u32,
    /// The bar after each tab, a part of its width.
    gap: u32,
    /// From the left of a tab to its label, with room for a mark.
    lead: u32,
    /// The part of a tab that closes it, with its mark in the middle.
    close: u32,
    /// After the label of a tab without that.
    tail: u32,
    /// The zoom mark and what keeps it from the label.
    zoom: u32,
    /// The `ALL` mark and what keeps the label from it.
    all: u32,
}

impl Sizes {
    fn new(scale: Scale) -> Self {
        Self {
            margin: scale.px(4),
            least: scale.px(72),
            most: scale.px(216),
            button: scale.px(32),
            gap: scale.px(2),
            lead: scale.px(16),
            close: scale.px(26),
            tail: scale.px(8),
            zoom: scale.px(18),
            all: scale.px(32),
        }
    }
}

/// Where the parts of a bar of some width lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Plan {
    sizes: Sizes,
    /// Width of the button for a new tab, 0 when there is no room for it.
    new: u32,
    /// Width of the menu button, 0 without one.
    menu: u32,
    /// Width of each arrow, 0 when the bar does not scroll or has no room.
    arrow: u32,
    /// The first tab shown.
    first: usize,
    /// How many are shown.
    shown: usize,
    /// The pixels they share.
    area: u32,
}

fn count(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

impl Plan {
    fn new(width: u32, tabs: usize, menu_button: bool, first: usize, scale: Scale) -> Self {
        let sizes = Sizes::new(scale);
        let button = sizes.button;
        let menu = if menu_button && width >= button {
            button
        } else {
            0
        };
        let new = if width - menu >= button { button } else { 0 };
        let room = (width - menu - new).saturating_sub(sizes.margin);
        let plan = Self {
            sizes,
            new,
            menu,
            arrow: 0,
            first: 0,
            shown: tabs,
            area: 0,
        };
        // One tab needs no arrows however narrow the bar is.
        if tabs <= 1 || count(tabs).saturating_mul(sizes.least) <= room {
            return Self {
                area: room.min(count(tabs).saturating_mul(sizes.most)),
                ..plan
            };
        }
        // Arrows only where a tab of the least width fits between them.
        let arrow = if room >= 2 * button + sizes.least {
            button
        } else {
            0
        };
        let area = room - 2 * arrow;
        let shown = if area == 0 {
            0
        } else {
            ((area / sizes.least) as usize).clamp(1, tabs)
        };
        Self {
            arrow,
            first: first.min(tabs - shown.max(1)),
            shown,
            area,
            ..plan
        }
    }

    /// The width of the tab at `place` among the shown ones: even shares, the
    /// pixels left over going to the first ones.
    fn width(&self, place: usize) -> u32 {
        match count(self.shown) {
            0 => 0,
            shown => self.area / shown + u32::from(count(place) < self.area % shown),
        }
    }
}

/// How the width of one tab is used, from the left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Parts {
    lead: u32,
    all: u32,
    label: u32,
    zoom: u32,
    tail: u32,
    close: u32,
    /// The bar after the tab.
    gap: u32,
}

impl Parts {
    /// The `ALL` mark comes before everything but the lead: a narrow tab gives
    /// up its label for it. The active tab can be closed as long as that leaves
    /// something of it to see. The mark of the others shows only under the
    /// pointer, but its place is kept, so that the label does not change under
    /// it; a tab that is short of room for its label goes without.
    fn new(width: u32, tab: &TabLook<'_>, sizes: &Sizes) -> Self {
        let gap = sizes.gap.min(width / 2);
        let body = width - gap;
        let roomy = body >= 2 * sizes.lead;
        let lead = if roomy { sizes.lead } else { body / 8 };
        let all = if tab.broadcast {
            sizes.all.min(body - lead)
        } else {
            0
        };
        let rest = body - all;
        let closes = rest
            >= if tab.active {
                2 * sizes.close
            } else {
                4 * sizes.close
            };
        let close = if closes { sizes.close } else { 0 };
        let tail = if roomy && !closes {
            sizes.tail.min(rest - lead)
        } else {
            0
        };
        let room = rest - close - lead - tail;
        // Only where the label keeps something to read.
        let zoom = if tab.zoomed && room >= 2 * sizes.zoom {
            sizes.zoom
        } else {
            0
        };
        Self {
            lead,
            all,
            label: room - zoom,
            zoom,
            tail,
            close,
            gap,
        }
    }

    /// What is drawn of the tab.
    fn body(&self) -> u32 {
        self.lead + self.all + self.label + self.zoom + self.tail + self.close
    }
}

/// The rows of a bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rows {
    /// The upper edge of the tabs.
    top: u32,
    /// The line at the lower edge.
    line: u32,
    bottom: u32,
}

impl Rows {
    fn new(height: u32, scale: Scale) -> Self {
        Self {
            top: scale.px(4).min(height / 4),
            line: height.saturating_sub(scale.line()),
            bottom: height,
        }
    }
}

/// A box of `side` pixels in the middle of `area`.
pub(super) fn middle(area: PixelRect, side: u32) -> PixelRect {
    let (width, height) = (side.min(area.width), side.min(area.height));
    PixelRect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

fn is_plain(tab: &TabLook<'_>, look: &TabBarLook<'_>) -> bool {
    !tab.active && tab.color.is_none() && !is_hovered(tab, look)
}

fn is_hovered(tab: &TabLook<'_>, look: &TabBarLook<'_>) -> bool {
    matches!(look.hover, Some(TabHit::Tab(id) | TabHit::Close(id)) if id == tab.id)
}

/// Draws one tab at `left`.
fn draw_tab(
    canvas: &mut Canvas<'_>,
    look: &TabBarLook<'_>,
    tab: &TabLook<'_>,
    left: u32,
    parts: Parts,
    rows: Rows,
) {
    let scale = canvas.scale;
    let edit = look.edit.filter(|_| tab.active);
    let hovered = is_hovered(tab, look);
    let (bg, fg) = if hovered && !tab.active {
        hover_colors(tab.color)
    } else {
        header_colors(tab.color, tab.active)
    };
    let body = PixelRect {
        x: left,
        y: rows.top,
        width: parts.body(),
        height: if tab.active { rows.bottom } else { rows.line } - rows.top,
    };
    if !is_plain(tab, look) {
        canvas.rect(body, (scale.px(6), 0), bg);
    }
    if tab.active {
        canvas.say("▎");
        let inset = scale.px(6).min(body.width / 4);
        let accent = PixelRect {
            x: body.x + inset,
            width: body.width - 2 * inset,
            height: scale.px(2),
            ..body
        };
        canvas.rect(accent, (0, 0), marker_color(tab.color, bg, fg));
    }
    let wants_user = tab.alert.wants_user();
    // Never in a colour that could vanish on a tint, nor gone in either phase.
    let title = Style {
        color: if wants_user && !tab.dimmed {
            mark_color(tab.color, tab.alert.color(), fg)
        } else {
            fg
        },
        bold: wants_user,
    };
    let style = Style {
        color: fg,
        bold: wants_user,
    };
    let baseline = canvas.baseline(rows.top, rows.line);
    let room = |left: u32, width: u32| Room {
        left,
        width,
        baseline,
    };
    let lead = PixelRect {
        x: left,
        width: parts.lead,
        ..body
    };
    if parts.lead >= scale.px(12) {
        let side = scale.px(alert::DOT);
        let mut dot = middle(lead, side);
        // In line with the small letters, a little to the left of the middle.
        dot.x = left + scale.px(5);
        dot.y = (dot.y + scale.line()).min(rows.line - dot.height);
        if wants_user {
            let place = room(left + scale.px(4), 0);
            alert::draw_box(canvas, tab.alert, place, tab.color, fg, !tab.dimmed);
        } else if tab.alert == AlertMark::Done {
            alert::draw_dot(canvas, dot, tab.color, fg);
        } else if tab.unseen {
            canvas.rect(dot, (side, side), mark_color(tab.color, UNSEEN_FG, fg));
            canvas.say("•");
        }
    }
    let mut at = left + parts.lead;
    if parts.all > 0 {
        let space = scale.px(4);
        let width = parts.all.checked_sub(space).filter(|&width| width > 0);
        canvas.all_mark(room(at, width.unwrap_or(parts.all)), fg);
        at += parts.all;
    }
    if let Some(edit) = edit {
        let inset = scale.px(4);
        // A little into the lead, so that the text stays where the label was.
        let back = scale.px(4).min(parts.lead);
        let field = PixelRect {
            x: at - back,
            y: body.y + inset,
            width: parts.label + parts.zoom + back,
            height: rows.line.saturating_sub(body.y + 2 * inset),
        };
        canvas.field(edit.text, edit.caret, field, baseline);
    } else {
        let used = canvas.label(tab.label, room(at, parts.label), title);
        if parts.zoom > 0 {
            // Right after the label, wherever that ends.
            let side = scale.px(14);
            let place = room(at + used + (parts.zoom - side), side);
            canvas.badge("Z", place, side, style, button_back(bg, fg));
            canvas.say("[Z]");
        }
    }
    at += parts.label + parts.zoom + parts.tail;
    if parts.close > 0 && (tab.active || hovered) {
        let area = PixelRect {
            x: at,
            width: parts.close,
            ..body
        };
        let place = middle(area, scale.px(18));
        if look.hover == Some(TabHit::Close(tab.id)) {
            let radius = scale.px(4);
            canvas.rect(place, (radius, radius), button_back(bg, fg));
        }
        canvas.cross(place, fg);
        canvas.say("×");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Button {
    /// The arrows, with what they say of the tabs beyond them.
    Left(AlertMark),
    Right(AlertMark),
    New,
    Menu,
}

/// Draws a button over `width` pixels from `left`.
fn button(
    canvas: &mut Canvas<'_>,
    button: Button,
    (left, width): (u32, u32),
    rows: Rows,
    enabled: bool,
    hovered: bool,
) {
    let scale = canvas.scale;
    let area = PixelRect {
        x: left,
        y: rows.top,
        width,
        height: rows.line - rows.top,
    };
    let hovered = hovered && enabled;
    if hovered {
        let radius = scale.px(4);
        canvas.rect(middle(area, scale.px(22)), (radius, radius), HOVER_BG);
    }
    let color = match (button, enabled, hovered) {
        (Button::Left(mark) | Button::Right(mark), ..) if mark.wants_user() => mark.color(),
        (_, false, _) => BAR_FG_OFF,
        (_, true, false) => BAR_FG,
        (_, true, true) => HOVER_FG,
    };
    match button {
        Button::Left(_) => canvas.arrow(area, true, color),
        Button::Right(_) => canvas.arrow(area, false, color),
        Button::New => canvas.plus(area, color),
        Button::Menu => canvas.menu(area, color),
    }
    canvas.say(match button {
        // With the `!` of a tab beyond it that wants the user.
        Button::Left(mark) if mark.wants_user() => "‹!",
        Button::Right(mark) if mark.wants_user() => "›!",
        Button::Left(_) => "‹",
        Button::Right(_) => "›",
        Button::New => "+",
        Button::Menu => "≡",
    });
}

/// Appends a stretch of `width` pixels, joined to the one before it when both
/// are the same thing.
fn push(hits: &mut Vec<(Range<u32>, TabHit)>, at: &mut u32, width: u32, hit: TabHit) {
    if width == 0 {
        return;
    }
    let start = *at;
    *at += width;
    match hits.last_mut() {
        Some((range, last)) if *last == hit => range.end = *at,
        _ => hits.push((start..*at, hit)),
    }
}

/// What the arrow before `hidden`, the tabs out of view on its side, says of
/// them: that one waits for the user, or else that one has failed.
fn beyond(hidden: Option<&[TabLook<'_>]>) -> AlertMark {
    let hidden = hidden.unwrap_or_default();
    [AlertMark::Waiting, AlertMark::Failed]
        .into_iter()
        .find(|&mark| hidden.iter().any(|tab| tab.alert == mark))
        .unwrap_or(AlertMark::None)
}

pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    (width, height): (u32, u32),
    look: &TabBarLook<'_>,
    first: &mut usize,
    hits: &mut Vec<(Range<u32>, TabHit)>,
) {
    let scale = canvas.scale;
    let plan = Plan::new(width, look.tabs.len(), look.menu_button, *first, scale);
    let rows = Rows::new(height, scale);
    *first = plan.first;
    hits.clear();
    if rows.line <= rows.top {
        return;
    }

    // Below the tabs, which stand on it: in the colour of the active one while
    // that is in view.
    let end = plan.first + plan.shown;
    let shown = look.tabs.get(plan.first..end).unwrap_or_default();
    let active = shown.iter().find(|tab| tab.active);
    let line = PixelRect {
        x: 0,
        y: rows.line,
        width,
        height: rows.bottom - rows.line,
    };
    canvas.rect(
        line,
        (0, 0),
        header_colors(active.and_then(|tab| tab.color), true).0,
    );

    let hovered = |hit| look.hover == Some(hit);
    let mut at = 0;
    if plan.arrow > 0 {
        let place = (at, plan.arrow);
        let hover = hovered(TabHit::ScrollLeft);
        let beyond = Button::Left(beyond(look.tabs.get(..plan.first)));
        button(canvas, beyond, place, rows, plan.first > 0, hover);
        push(hits, &mut at, plan.arrow, TabHit::ScrollLeft);
    }
    // The bar before the first tab belongs to that: it is easy to hit there.
    if let Some(tab) = shown.first() {
        let margin = plan.sizes.margin.min(width - plan.menu - plan.new);
        push(hits, &mut at, margin, TabHit::Tab(tab.id));
    }
    for (place, tab) in shown.iter().enumerate() {
        let width = plan.width(place);
        let parts = Parts::new(width, tab, &plan.sizes);
        let next = shown.get(place + 1);
        draw_tab(canvas, look, tab, at, parts, rows);
        if next.is_some_and(|next| is_plain(next, look)) && is_plain(tab, look) {
            let tall = scale.px(14).min(rows.line - rows.top);
            let separator = PixelRect {
                x: at + parts.body() + parts.gap.saturating_sub(scale.line()) / 2,
                y: (rows.top + rows.line - tall) / 2,
                width: scale.line().min(parts.gap),
                height: tall,
            };
            canvas.rect(separator, (0, 0), SEPARATOR_FG);
            canvas.say("│");
        }
        push(
            hits,
            &mut at,
            parts.body() - parts.close,
            TabHit::Tab(tab.id),
        );
        push(hits, &mut at, parts.close, TabHit::Close(tab.id));
        push(hits, &mut at, parts.gap, TabHit::Empty);
    }
    if plan.arrow > 0 {
        let place = (at, plan.arrow);
        let hover = hovered(TabHit::ScrollRight);
        let more = end < look.tabs.len();
        let beyond = Button::Right(beyond(look.tabs.get(end..)));
        button(canvas, beyond, place, rows, more, hover);
        push(hits, &mut at, plan.arrow, TabHit::ScrollRight);
    }
    if plan.new > 0 {
        let hover = hovered(TabHit::New);
        button(canvas, Button::New, (at, plan.new), rows, true, hover);
        push(hits, &mut at, plan.new, TabHit::New);
    }
    let rest = width.saturating_sub(at + plan.menu);
    push(hits, &mut at, rest, TabHit::Empty);
    if plan.menu > 0 {
        let hover = hovered(TabHit::Menu);
        button(canvas, Button::Menu, (at, plan.menu), rows, true, hover);
        push(hits, &mut at, plan.menu, TabHit::Menu);
    }
}

pub(super) fn reveal(look: &TabBarLook<'_>, width: u32, scale: Scale, first: &mut usize) {
    let tabs = look.tabs.len();
    let plan = Plan::new(width, tabs, look.menu_button, *first, scale);
    let mut at = plan.first;
    if plan.shown < tabs
        && let Some(active) = look.tabs.iter().position(|tab| tab.active)
    {
        let room = plan.shown.max(1);
        // Only as far as needed: to the near edge of the view.
        at = at.clamp((active + 1).saturating_sub(room), active);
        at = at.min(tabs - room);
    }
    *first = at;
}

#[cfg(test)]
mod tests {
    use t3k_core::model::TabId;

    use super::super::super::picture::Item;
    use super::super::super::{PaneFrame, Rgb};
    use super::super::text::tests::{FakeFont, caret, glyphs};
    use super::super::{
        ACTIVE_BG, ACTIVE_FG, ATTENTION_FG, BAR_BG, BAR_FG, BROADCAST_BG, Brush, ChromeLayout,
        DONE_FG, EDIT_BG, EditLook, FAILED_FG, draw_tabs, reveal_tab,
    };
    use super::*;

    fn id(number: u32) -> TabId {
        TabId::new(number).expect("not zero")
    }

    fn tab(number: u32, label: &str) -> TabLook<'_> {
        TabLook {
            id: id(number),
            label,
            color: None,
            active: false,
            unseen: false,
            alert: AlertMark::None,
            dimmed: false,
            zoomed: false,
            broadcast: false,
        }
    }

    fn many(count: u32, active: u32) -> Vec<TabLook<'static>> {
        (1..=count)
            .map(|number| TabLook {
                active: number == active,
                ..tab(number, "shell")
            })
            .collect()
    }

    fn look<'a>(tabs: &'a [TabLook<'a>]) -> TabBarLook<'a> {
        TabBarLook {
            tabs,
            edit: None,
            menu_button: false,
            hover: None,
        }
    }

    struct Bar {
        dpi: u32,
        frame: PaneFrame,
        layout: ChromeLayout,
        scratch: Vec<Item>,
    }

    impl Bar {
        fn new(width: u32, dpi: u32) -> Self {
            let scale = Scale::new(dpi);
            let rect = PixelRect {
                x: 0,
                y: 0,
                width,
                height: scale.tab_bar(),
            };
            Self {
                dpi,
                frame: PaneFrame::new(rect, 0, 0, BAR_BG),
                layout: ChromeLayout {
                    tab_bar: rect,
                    scale,
                    ..ChromeLayout::default()
                },
                scratch: Vec::new(),
            }
        }

        fn draw(&mut self, look: &TabBarLook<'_>) -> &str {
            self.frame.damage.clear();
            draw_tabs(
                &mut self.frame,
                look,
                &mut self.layout,
                &mut Brush {
                    font: &mut FakeFont(self.dpi),
                    scratch: &mut self.scratch,
                },
            );
            self.check();
            &self.layout.bar_text
        }

        /// The hits cover the bar in order, without gaps or overlaps, and every
        /// shape and glyph is inside of it.
        fn check(&self) {
            let mut at = 0;
            for (range, hit) in &self.layout.tabs {
                assert_eq!(range.start, at, "{:?}", self.layout.tabs);
                assert!(range.end > range.start, "{hit:?}");
                at = range.end;
            }
            let bar = self.frame.rect;
            assert_eq!(at, bar.width, "{:?}", self.layout.tabs);
            for item in &self.frame.picture {
                if let Item::Rect { rect, .. } = item {
                    assert!(rect.x + rect.width <= bar.width, "{rect:?}");
                    assert!(rect.y + rect.height <= bar.height, "{rect:?}");
                }
            }
        }

        fn range(&self, wanted: TabHit) -> Option<Range<u32>> {
            self.layout
                .tabs
                .iter()
                .find(|(_, hit)| *hit == wanted)
                .map(|(range, _)| range.clone())
        }

        fn shown(&self) -> Vec<u32> {
            self.layout
                .tabs
                .iter()
                .filter_map(|(_, hit)| match hit {
                    TabHit::Tab(id) => Some(id.get()),
                    _ => None,
                })
                .collect()
        }

        fn has(&self, color: Rgb) -> bool {
            self.rect(color).is_some()
        }

        fn rect(&self, wanted: Rgb) -> Option<PixelRect> {
            self.frame.picture.iter().find_map(|item| match *item {
                Item::Rect { rect, color, .. } if color == wanted => Some(rect),
                _ => None,
            })
        }

        fn lines(&self) -> usize {
            let lines = self.frame.picture.iter();
            lines
                .filter(|item| matches!(item, Item::Line { .. }))
                .count()
        }
    }

    #[test]
    fn tabs_show_labels_marks_and_buttons() {
        let tabs = [
            TabLook {
                active: true,
                ..tab(1, "project-a")
            },
            TabLook {
                unseen: true,
                ..tab(2, "build")
            },
            TabLook {
                alert: AlertMark::Waiting,
                zoomed: true,
                unseen: true,
                ..tab(3, "zażółć gęślą jaźń i jeszcze")
            },
            tab(4, "logs"),
        ];
        let mut bar = Bar::new(668, 96);
        let text = bar.draw(&TabBarLook {
            menu_button: true,
            ..look(&tabs)
        });
        assert_eq!(text, "▎ project-a × • build │ ! zażółć gęś… [Z] │ logs + ≡");
        // 668 - 4 - 32 - 32 = 600 pixels for four tabs, 2 of each the gap.
        assert_eq!(
            bar.layout.tabs,
            [
                (0..128, TabHit::Tab(id(1))),
                (128..152, TabHit::Close(id(1))),
                (152..154, TabHit::Empty),
                (154..278, TabHit::Tab(id(2))),
                (278..302, TabHit::Close(id(2))),
                (302..304, TabHit::Empty),
                (304..428, TabHit::Tab(id(3))),
                (428..452, TabHit::Close(id(3))),
                (452..454, TabHit::Empty),
                (454..578, TabHit::Tab(id(4))),
                (578..602, TabHit::Close(id(4))),
                (602..604, TabHit::Empty),
                (604..636, TabHit::New),
                (636..668, TabHit::Menu),
            ]
            .map(|(range, hit)| {
                // The part that closes a tab is 26 pixels wide.
                match hit {
                    TabHit::Tab(_) => (range.start..range.end - 2, hit),
                    TabHit::Close(_) => (range.start - 2..range.end, hit),
                    _ => (range, hit),
                }
            })
        );
        // The active tab reaches the lower edge, on a line of its colour.
        let active = bar.rect(ACTIVE_BG).expect("the line");
        assert_eq!((active.x, active.y, active.width), (0, 29, 668));
        let body = bar.frame.picture.iter().find_map(|item| match *item {
            Item::Rect { rect, radii, color } if color == ACTIVE_BG && rect.y < 29 => {
                Some((rect, radii))
            }
            _ => None,
        });
        let (rect, radii) = body.expect("the active tab");
        assert_eq!((rect.x, rect.y, rect.width, rect.height), (4, 4, 148, 26));
        assert_eq!(radii, [6, 6, 0, 0]);
        // Its label starts where that of every tab does; one cross is shown.
        assert_eq!(glyphs(&bar.frame.picture)[0], ('p', 20.0));
        assert_eq!(bar.lines(), 2);
        // The dot is round and a little below the middle of the tab.
        let dot = bar
            .frame
            .picture
            .iter()
            .find_map(|item| match *item {
                Item::Rect { rect, radii, .. } if radii == [3; 4] && rect.width == 6 => Some(rect),
                _ => None,
            })
            .expect("a dot");
        assert_eq!((dot.x, dot.y), (159, 14));
    }

    impl Bar {
        /// Every glyph: its character, its colour, whether it is bold and where
        /// its pen is.
        fn letters(&self) -> Vec<(char, Rgb, bool, i32)> {
            self.frame
                .picture
                .iter()
                .filter_map(|item| match item {
                    Item::Glyph(glyph) => {
                        Some((glyph.cluster.ch, glyph.color, glyph.bold, glyph.pen))
                    }
                    _ => None,
                })
                .collect()
        }

        fn letter(&self, wanted: char) -> (Rgb, bool) {
            let found = self.letters().into_iter().find(|&(ch, ..)| ch == wanted);
            let (_, color, bold, _) = found.expect("the letter");
            (color, bold)
        }
    }

    #[test]
    fn a_tab_that_wants_the_user_is_bold_and_coloured_in_both_phases() {
        for (alert, color) in [
            (AlertMark::Waiting, ATTENTION_FG),
            (AlertMark::Failed, FAILED_FG),
        ] {
            let wanting = |dimmed| {
                [
                    TabLook {
                        active: true,
                        ..tab(1, "one")
                    },
                    TabLook {
                        alert,
                        dimmed,
                        unseen: true,
                        ..tab(2, "xyz")
                    },
                ]
            };
            let mut bar = Bar::new(400, 96);
            assert_eq!(bar.draw(&look(&wanting(false))), "▎ one × ! xyz +");
            assert_eq!(bar.letter('x'), (color, true));
            assert_eq!(bar.letter('o'), (ACTIVE_FG, false));
            // Dark in its box.
            assert_eq!(bar.letter('!'), (BAR_BG, true));
            let area = bar.rect(color).expect("the box");
            assert_eq!((area.width, area.height), (10, 14));
            let lit: Vec<i32> = bar.letters().iter().map(|&(.., pen)| pen).collect();

            assert_eq!(bar.draw(&look(&wanting(true))), "▎ one × ! xyz +");
            assert_eq!(bar.letter('x'), (BAR_FG, true));
            assert_eq!(bar.letter('!'), (color, true));
            assert_eq!(bar.rect(color), None);
            // Nothing moves from one phase to the other.
            let dim: Vec<i32> = bar.letters().iter().map(|&(.., pen)| pen).collect();
            assert_eq!(lit, dim);
        }
    }

    #[test]
    fn an_answer_not_looked_at_is_a_dot_and_nothing_else() {
        let tabs = [
            tab(1, "one"),
            TabLook {
                alert: AlertMark::Done,
                unseen: true,
                ..tab(2, "xyz")
            },
        ];
        let mut bar = Bar::new(400, 96);
        assert_eq!(bar.draw(&look(&tabs)), "one │ ◦ xyz +");
        assert_eq!(bar.letter('x'), (BAR_FG, false));
        let dot = bar.rect(DONE_FG).expect("the dot");
        assert_eq!((dot.width, dot.height), (6, 6));
        assert!(!bar.has(UNSEEN_FG));
    }

    /// The mark of an alert must not vanish on a tint of its own colour.
    #[test]
    fn on_a_tint_the_marks_have_an_edge_and_the_title_keeps_the_text_colour() {
        for (alert, color) in [
            (AlertMark::Waiting, ATTENTION_FG),
            (AlertMark::Failed, FAILED_FG),
            (AlertMark::Done, DONE_FG),
        ] {
            let tabs = [TabLook {
                alert,
                color: Some(color),
                ..tab(1, "xyz")
            }];
            let mut bar = Bar::new(400, 96);
            bar.draw(&look(&tabs));
            let (_, text) = header_colors(Some(color), false);
            assert_eq!(bar.letter('x').0, text);
            let rects: Vec<(PixelRect, Rgb)> = bar
                .frame
                .picture
                .iter()
                .filter_map(|item| match *item {
                    Item::Rect { rect, color, .. } => Some((rect, color)),
                    _ => None,
                })
                .collect();
            let edged = rects.windows(2).any(|pair| {
                pair[0].1 == text && pair[1].1 == color && pair[0].0.width > pair[1].0.width
            });
            assert!(edged, "{alert:?}: {rects:?}");
        }
    }

    #[test]
    fn a_tab_that_broadcasts_says_so_however_narrow_it_is() {
        let broadcasting = |number, active| TabLook {
            active,
            broadcast: true,
            zoomed: true,
            unseen: !active,
            ..tab(number, "project-a")
        };
        let tabs = [broadcasting(1, true), broadcasting(2, false)];
        let mut bar = Bar::new(500, 96);
        let text = bar.draw(&look(&tabs));
        assert_eq!(text, "▎ [ALL] project-a [Z] × • [ALL] project-a [Z] +");
        let box_ = bar.rect(BROADCAST_BG).expect("the box");
        assert_eq!((box_.width, box_.height), (26, 12));
        // At the least width a tab has, on the active tab and on another one.
        for count in [10, 30] {
            let mut tabs = many(count, 1);
            tabs.iter_mut().for_each(|tab| tab.broadcast = true);
            let mut bar = Bar::new(800, 96);
            let text = bar.draw(&look(&tabs)).to_owned();
            assert_eq!(text.matches("[ALL]").count(), bar.shown().len(), "{text}");
        }
    }

    #[test]
    fn tabs_share_the_bar_and_are_neither_too_wide_nor_too_narrow() {
        let mut bar = Bar::new(800, 96);
        bar.draw(&look(&many(1, 1)));
        assert_eq!(bar.range(TabHit::Close(id(1))), Some(192..218));
        assert_eq!(bar.range(TabHit::New), Some(220..252));
        // 800 - 36 = 764 pixels: ten tabs of 72 fit, eleven do not.
        bar.draw(&look(&many(10, 1)));
        assert_eq!(bar.shown().len(), 10);
        assert_eq!(bar.range(TabHit::ScrollLeft), None);
        // Four pixels are left over and go to the first ones.
        assert_eq!(bar.range(TabHit::New), Some(768..800));
        bar.draw(&look(&many(11, 1)));
        assert_eq!(bar.range(TabHit::ScrollLeft), Some(0..32));
        assert_eq!(bar.shown(), [1, 2, 3, 4, 5, 6, 7, 8, 9]);
        assert_eq!(bar.range(TabHit::ScrollRight), Some(736..768));
        // Only the active one of narrow tabs can be closed by its mark.
        assert!(bar.range(TabHit::Close(id(1))).is_some());
        assert!(bar.range(TabHit::Close(id(2))).is_none());
        // The same at twice the DPI.
        let mut bar = Bar::new(1600, 192);
        bar.draw(&look(&many(11, 1)));
        assert_eq!(bar.shown().len(), 9);
        assert_eq!(bar.range(TabHit::New), Some(1536..1600));
    }

    #[test]
    fn a_bar_of_any_width_is_covered_and_nothing_leaves_it() {
        for dpi in [96, 120, 144, 192] {
            for width in (0..420).chain([1000, 5000]) {
                for count in [0, 1, 2, 5, 30] {
                    let mut tabs = many(count, 1);
                    for (index, tab) in tabs.iter_mut().enumerate() {
                        tab.zoomed = index % 2 == 0;
                        tab.unseen = index % 3 == 0;
                        tab.alert = if index % 4 == 1 {
                            AlertMark::Failed
                        } else {
                            AlertMark::None
                        };
                        tab.dimmed = index % 8 == 1;
                        tab.broadcast = index % 5 < 2;
                    }
                    let mut bar = Bar::new(width, dpi);
                    let edit = EditLook {
                        text: "abcdef",
                        caret: 6,
                    };
                    for edit in [None, Some(edit)] {
                        bar.draw(&TabBarLook {
                            tabs: &tabs,
                            edit,
                            menu_button: count == 2,
                            hover: Some(TabHit::Close(id(1))),
                        });
                    }
                }
            }
        }
    }

    #[test]
    fn a_label_is_cut_by_pixels() {
        let mut bar = Bar::new(260, 96);
        let tabs = [
            TabLook {
                active: true,
                ..tab(1, "a long name of a tab")
            },
            tab(2, "中文中文中文中文中文"),
        ];
        // 224 pixels for two tabs: 112 - 2 - 16 - 26 = 68 for each label.
        let text = bar.draw(&look(&tabs));
        assert_eq!(text, "▎ a long n… × 中文中文中… +");
    }

    #[test]
    fn what_is_under_the_pointer_is_highlighted() {
        let tabs = many(3, 1);
        let mut bar = Bar::new(800, 96);
        let mut with = |hover| {
            let text = bar
                .draw(&TabBarLook {
                    hover,
                    menu_button: true,
                    ..look(&tabs)
                })
                .to_owned();
            let changed = !bar.frame.damage.is_empty();
            (text, changed, bar.has(HOVER_BG), bar.lines())
        };
        let plain = "▎ shell × shell │ shell + ≡".to_owned();
        assert_eq!(with(None), (plain.clone(), true, false, 2));
        assert_eq!(with(None), (plain.clone(), false, false, 2));
        // The mark of a tab comes with the pointer, the line beside it goes.
        let hovered = "▎ shell × shell × shell + ≡".to_owned();
        let on_tab = with(Some(TabHit::Tab(id(2))));
        assert_eq!(on_tab, (hovered.clone(), true, true, 4));
        // Its mark is highlighted by a box of its own.
        assert_eq!(
            with(Some(TabHit::Close(id(2)))),
            (hovered.clone(), true, true, 4)
        );
        assert!(!with(Some(TabHit::Close(id(2)))).1);
        // The active tab stays as it is but for its mark.
        assert_eq!(
            with(Some(TabHit::Tab(id(1)))),
            (plain.clone(), true, false, 2)
        );
        assert!(!with(None).1);
        assert!(with(Some(TabHit::Close(id(1)))).1);
        for button in [TabHit::New, TabHit::Menu] {
            assert_eq!(with(Some(button)), (plain.clone(), true, true, 2));
        }
    }

    /// Nothing moves when the pointer comes: what is hit stays where it is.
    #[test]
    fn the_pointer_changes_no_place() {
        let tabs = many(12, 3);
        let mut bar = Bar::new(700, 96);
        bar.draw(&look(&tabs));
        let hits = bar.layout.tabs.clone();
        let labels = glyphs(&bar.frame.picture);
        for (_, hit) in &hits {
            bar.draw(&TabBarLook {
                hover: Some(*hit),
                ..look(&tabs)
            });
            assert_eq!(bar.layout.tabs, hits);
            assert_eq!(glyphs(&bar.frame.picture), labels);
        }
    }

    #[test]
    fn an_arrow_with_nothing_to_scroll_to_is_dim_and_stays_so() {
        let tabs = many(20, 1);
        let mut bar = Bar::new(400, 96);
        bar.draw(&TabBarLook {
            hover: Some(TabHit::ScrollLeft),
            ..look(&tabs)
        });
        let arrow = |bar: &Bar, at: usize| match bar.frame.picture[at] {
            Item::Line { color, .. } => color,
            ref other => panic!("{other:?}"),
        };
        // After the line along the bar.
        assert_eq!(arrow(&bar, 1), BAR_FG_OFF);
        assert!(!bar.has(HOVER_BG));
        bar.layout.first = 3;
        bar.draw(&look(&tabs));
        assert_eq!(arrow(&bar, 1), BAR_FG);
    }

    #[test]
    fn an_arrow_says_that_a_tab_beyond_it_wants_the_user() {
        let lines = |bar: &Bar, wanted: Rgb| {
            let items = bar.frame.picture.iter();
            items
                .filter(|item| matches!(item, Item::Line { color, .. } if *color == wanted))
                .count()
        };
        let mut tabs = many(20, 10);
        tabs[0].alert = AlertMark::Failed;
        tabs[18].alert = AlertMark::Failed;
        tabs[19].alert = AlertMark::Waiting;
        let mut bar = Bar::new(400, 96);
        bar.layout.first = 5;
        let text = bar.draw(&look(&tabs)).to_owned();
        assert!(text.starts_with("‹! ") && text.contains(" ›! "), "{text}");
        // Only failed ones before, a waiting one after.
        assert!(lines(&bar, FAILED_FG) > 0 && lines(&bar, ATTENTION_FG) > 0);
        // A dot is no reason, and neither is a tab in view.
        tabs[0].alert = AlertMark::Done;
        tabs[18].alert = AlertMark::None;
        tabs[19].alert = AlertMark::None;
        tabs[6].alert = AlertMark::Waiting;
        let text = bar.draw(&look(&tabs)).to_owned();
        assert!(!text.contains("‹!") && !text.contains("›!"), "{text}");
    }

    #[test]
    fn scrolling_stops_at_the_ends_and_follows_the_active_tab_on_request() {
        let mut bar = Bar::new(400, 96);
        let tabs = many(20, 12);
        bar.layout.first = 100;
        bar.draw(&look(&tabs));
        // 400 - 36 - 64 = 300 pixels: four tabs.
        assert_eq!(bar.shown(), [17, 18, 19, 20]);
        assert_eq!(bar.layout.first, 16);
        let reveal = |first: usize, tabs: &[TabLook<'_>]| {
            let mut first = first;
            reveal_tab(&look(tabs), 400, Scale::new(96), &mut first);
            first
        };
        assert_eq!(reveal(16, &tabs), 11);
        assert_eq!(reveal(0, &tabs), 8);
        assert_eq!(reveal(10, &tabs), 10);
        assert_eq!(reveal(5, &many(3, 1)), 0);
    }

    #[test]
    fn a_tint_gives_a_tab_its_shape() {
        let red = 0xD1_34_38;
        let mut tabs = many(3, 1);
        tabs[1].color = Some(red);
        let mut bar = Bar::new(800, 96);
        let text = bar.draw(&look(&tabs)).to_owned();
        assert_eq!(text, "▎ shell × shell shell +");
        assert!(bar.has(header_colors(Some(red), false).0));
        // The line below the bar has the colour of the active tab.
        tabs[0].color = Some(red);
        bar.draw(&look(&tabs));
        assert_eq!(
            bar.rect(header_colors(Some(red), true).0)
                .map(|rect| rect.y),
            Some(29)
        );
    }

    #[test]
    fn a_name_is_typed_where_the_label_was() {
        let tabs = many(2, 2);
        let mut bar = Bar::new(400, 96);
        bar.draw(&look(&tabs));
        let label = glyphs(&bar.frame.picture)[5];
        let edit = |text, caret| TabBarLook {
            edit: Some(EditLook { text, caret }),
            ..look(&tabs)
        };
        let text = bar.draw(&edit("shell", 5)).to_owned();
        assert_eq!(text, "shell ▎ shell × +");
        assert_eq!(glyphs(&bar.frame.picture)[5], label);
        let field = bar.rect(EDIT_BG).expect("a field");
        let caret_at = caret(&bar.frame.picture).expect("a caret");
        assert_eq!(caret_at.x, label.1 as u32 + 35);
        assert!(caret_at.x < field.x + field.width);
        // The same again draws nothing, a move of the caret does.
        bar.draw(&edit("shell", 5));
        assert!(bar.frame.damage.is_empty());
        bar.draw(&edit("shell", 4));
        assert!(bar.frame.damage.is_all());
        // Of a long name the end is seen.
        let long = "a name that is longer than the tab by far, żółć";
        let text = bar.draw(&edit(long, long.len())).to_owned();
        assert!(text.ends_with("żółć × +"), "{text}");
        let caret = caret(&bar.frame.picture).expect("a caret");
        assert!(caret.x > field.x && caret.x < field.x + field.width);
    }
}
