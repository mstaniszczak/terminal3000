//! The tab bar.
//!
//! From the left: `‹` (only while the bar scrolls), the tabs, `›` (likewise),
//! the button for a new tab, the rest of the bar and, at its right end, the
//! menu button. A tab is one column of padding, which holds the mark for
//! attention or unseen output, the label, the zoom mark, the close mark and a
//! column of the bar that keeps it apart from the next one.

use std::ops::Range;

use super::super::{CellFlags, PaneFrame};
use super::text::{Canvas, Style, paint};
use super::{
    BAR_BG, BAR_FG, BAR_FG_OFF, EDIT_BG, EDIT_FG, TabBarLook, TabHit, TabLook, header_colors,
};

/// Tabs shrink no further than this; then the bar scrolls.
const MIN_TAB: usize = 8;
/// A tab is no wider than this.
const MAX_TAB: usize = 24;
/// Columns of each button.
const BUTTON: usize = 3;
/// Narrowest tab that has a close mark.
const CLOSE_FROM: usize = 6;

const MENU_GLYPH: char = '≡';
const LEFT_GLYPH: char = '‹';
const RIGHT_GLYPH: char = '›';
const CLOSE_GLYPH: char = '×';
const UNSEEN_GLYPH: char = '•';

/// Where the parts of a bar of some width lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Plan {
    /// Width of the button for a new tab, 0 when there is no room for it.
    new: usize,
    /// Width of the menu button, 0 without one.
    menu: usize,
    /// Width of each arrow, 0 when the bar does not scroll or has no room.
    arrow: usize,
    /// The first tab shown.
    first: usize,
    /// How many are shown.
    shown: usize,
    /// The columns they share.
    area: usize,
}

impl Plan {
    fn new(columns: usize, tabs: usize, menu_button: bool, first: usize) -> Self {
        let menu = if menu_button && columns >= BUTTON {
            BUTTON
        } else {
            0
        };
        let new = if columns - menu >= BUTTON { BUTTON } else { 0 };
        let room = columns - menu - new;
        // One tab needs no arrows however narrow the bar is.
        if tabs <= 1 || tabs.saturating_mul(MIN_TAB) <= room {
            let area = if tabs == 0 {
                0
            } else {
                room.min(tabs.saturating_mul(MAX_TAB))
            };
            return Self {
                new,
                menu,
                arrow: 0,
                first: 0,
                shown: tabs,
                area,
            };
        }
        // Arrows only where a tab of the least width fits between them.
        let arrow = if room >= 2 * BUTTON + MIN_TAB {
            BUTTON
        } else {
            0
        };
        let area = room - 2 * arrow;
        let shown = if area == 0 {
            0
        } else {
            (area / MIN_TAB).clamp(1, tabs)
        };
        Self {
            new,
            menu,
            arrow,
            first: first.min(tabs - shown.max(1)),
            shown,
            area,
        }
    }

    /// The width of the tab at `place` among the shown ones: even shares, the
    /// columns left over going to the first ones.
    fn width(&self, place: usize) -> usize {
        match self.shown {
            0 => 0,
            shown => self.area / shown + usize::from(place < self.area % shown),
        }
    }
}

/// How the columns of one tab are used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Parts {
    /// The padding with the status mark.
    pad: usize,
    label: usize,
    /// The zoom mark with the blank before it.
    zoom: usize,
    close: usize,
    /// The column of the bar after the tab.
    gap: usize,
}

impl Parts {
    fn new(width: usize, zoomed: bool) -> Self {
        let gap = usize::from(width >= 2);
        let close = if width >= CLOSE_FROM { 2 } else { 0 };
        let body = width - gap - close;
        let pad = usize::from(body >= 2);
        let room = body - pad;
        // `[Z]` where the label keeps something to read, `Z` otherwise.
        let zoom = match zoomed {
            true if room >= 7 => 4,
            true if room >= 4 => 2,
            _ => 0,
        };
        Self {
            pad,
            label: room - zoom,
            zoom,
            close,
            gap,
        }
    }
}

fn zoom_mark(canvas: &mut Canvas<'_>, width: usize, style: Style) {
    let mark: &str = match width {
        4 => " [Z]",
        2 => " Z",
        _ => return,
    };
    canvas.label(mark, width, style);
}

fn draw_tab(canvas: &mut Canvas<'_>, look: &TabBarLook<'_>, tab: &TabLook<'_>, width: usize) {
    let start = canvas.col();
    let edit = look.edit.filter(|_| tab.active);
    let parts = Parts::new(width, tab.zoomed && edit.is_none());
    let (bg, fg) = header_colors(tab.color, tab.active);
    let mut style = Style::new(fg, bg);
    if tab.attention {
        style.flags = CellFlags::BOLD;
    }
    if parts.pad > 0 {
        let mark = if tab.attention {
            '!'
        } else if tab.unseen {
            UNSEEN_GLYPH
        } else {
            ' '
        };
        canvas.put(mark, 1, style);
    }
    match edit {
        Some(edit) => canvas.field(
            edit.text,
            edit.caret,
            parts.label,
            Style::new(EDIT_FG, EDIT_BG),
        ),
        None => {
            canvas.label(tab.label, parts.label, style);
            zoom_mark(canvas, parts.zoom, style);
        }
    }
    canvas.pad_to(start + width - parts.gap - parts.close, style);
    if parts.close > 0 {
        canvas.put(' ', 1, style);
        canvas.put(CLOSE_GLYPH, 1, style);
    }
    canvas.pad_to(start + width, Style::new(BAR_FG, BAR_BG));
}

fn button(canvas: &mut Canvas<'_>, glyph: char, style: Style) {
    canvas.put(' ', 1, style);
    canvas.put(glyph, 1, style);
    canvas.put(' ', 1, style);
}

/// Appends a stretch of `width` columns, joined to the one before it when both
/// are the same thing.
fn push(hits: &mut Vec<(Range<u16>, TabHit)>, at: &mut usize, width: usize, hit: TabHit) {
    if width == 0 {
        return;
    }
    let column = |value: usize| u16::try_from(value).unwrap_or(u16::MAX);
    let start = column(*at);
    *at += width;
    let end = column(*at);
    match hits.last_mut() {
        Some((range, last)) if *last == hit => range.end = end,
        _ => hits.push((start..end, hit)),
    }
}

pub(super) fn draw(
    frame: &mut PaneFrame,
    look: &TabBarLook<'_>,
    first: &mut usize,
    hits: &mut Vec<(Range<u16>, TabHit)>,
) {
    let columns = usize::from(frame.cols());
    let plan = Plan::new(columns, look.tabs.len(), look.menu_button, *first);
    *first = plan.first;
    let shown = || {
        look.tabs
            .iter()
            .skip(plan.first)
            .take(plan.shown)
            .enumerate()
    };

    hits.clear();
    let mut at = 0;
    push(hits, &mut at, plan.arrow, TabHit::ScrollLeft);
    for (place, tab) in shown() {
        let parts = Parts::new(plan.width(place), tab.zoomed);
        let body = parts.pad + parts.label + parts.zoom;
        push(hits, &mut at, body, TabHit::Tab(tab.id));
        push(hits, &mut at, parts.close, TabHit::Close(tab.id));
        push(hits, &mut at, parts.gap, TabHit::Empty);
    }
    push(hits, &mut at, plan.arrow, TabHit::ScrollRight);
    push(hits, &mut at, plan.new, TabHit::New);
    let rest = columns.saturating_sub(at + plan.menu);
    push(hits, &mut at, rest, TabHit::Empty);
    push(hits, &mut at, plan.menu, TabHit::Menu);

    let bar = Style::new(BAR_FG, BAR_BG);
    let arrow = |enabled: bool| Style::new(if enabled { BAR_FG } else { BAR_FG_OFF }, BAR_BG);
    paint(frame, BAR_BG, bar, |canvas| {
        if plan.arrow > 0 {
            button(canvas, LEFT_GLYPH, arrow(plan.first > 0));
        }
        for (place, tab) in shown() {
            draw_tab(canvas, look, tab, plan.width(place));
        }
        if plan.arrow > 0 {
            let more = plan.first + plan.shown < look.tabs.len();
            button(canvas, RIGHT_GLYPH, arrow(more));
        }
        if plan.new > 0 {
            button(canvas, '+', bar);
        }
        canvas.pad_to(columns - plan.menu, bar);
        if plan.menu > 0 {
            button(canvas, MENU_GLYPH, bar);
        }
    });
}

pub(super) fn reveal(look: &TabBarLook<'_>, columns: u16, first: &mut usize) {
    let tabs = look.tabs.len();
    let plan = Plan::new(usize::from(columns), tabs, look.menu_button, *first);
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
    use unicode_width::UnicodeWidthChar;

    use super::super::super::{ACCENT, PixelRect};
    use super::super::text::read;
    use super::super::{EditLook, IDLE_GRAY};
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
            attention: false,
            zoomed: false,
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

    struct Bar {
        frame: PaneFrame,
        first: usize,
        hits: Vec<(Range<u16>, TabHit)>,
    }

    impl Bar {
        fn new(columns: u16) -> Self {
            Self {
                frame: PaneFrame::new(PixelRect::default(), columns, 1, 0),
                first: 0,
                hits: Vec::new(),
            }
        }

        fn draw_look(&mut self, look: &TabBarLook<'_>) -> String {
            self.frame.damage.clear();
            draw(&mut self.frame, look, &mut self.first, &mut self.hits);
            self.covered();
            read(&self.frame)
        }

        fn draw(&mut self, tabs: &[TabLook<'_>]) -> String {
            self.draw_look(&look(tabs))
        }

        /// The hits cover the bar in order, without gaps or overlaps.
        fn covered(&self) {
            let mut at = 0;
            for (range, hit) in &self.hits {
                assert_eq!(range.start, at, "{:?}", self.hits);
                assert!(range.end > range.start, "{hit:?}");
                at = range.end;
            }
            assert_eq!(at, self.frame.cols(), "{:?}", self.hits);
        }

        fn hit(&self, column: u16) -> TabHit {
            self.hits
                .iter()
                .find(|(range, _)| range.contains(&column))
                .map(|&(_, hit)| hit)
                .expect("a column of the bar")
        }

        fn shown(&self) -> Vec<u32> {
            self.hits
                .iter()
                .filter_map(|(_, hit)| match hit {
                    TabHit::Close(id) => Some(id.get()),
                    _ => None,
                })
                .collect()
        }

        fn bg(&self, column: u16) -> u32 {
            self.frame.row(0).expect("a row").cells()[usize::from(column)].bg
        }
    }

    fn look<'a>(tabs: &'a [TabLook<'a>]) -> TabBarLook<'a> {
        TabBarLook {
            tabs,
            edit: None,
            menu_button: false,
        }
    }

    #[test]
    fn the_glyphs_of_the_bar_are_one_cell_wide() {
        for glyph in [
            MENU_GLYPH,
            LEFT_GLYPH,
            RIGHT_GLYPH,
            CLOSE_GLYPH,
            UNSEEN_GLYPH,
            '…',
        ] {
            assert_eq!(glyph.width(), Some(1), "{glyph:?}");
        }
        // Why the menu button is not the trigram of the design.
        assert_eq!('☰'.width(), Some(2));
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
                attention: true,
                zoomed: true,
                unseen: true,
                ..tab(3, "zażółć gęślą jaźń i jeszcze")
            },
        ];
        let mut bar = Bar::new(70);
        let text = bar.draw_look(&TabBarLook {
            menu_button: true,
            ..look(&tabs)
        });
        assert_eq!(
            text,
            " project-a          × •build             × !zażółć gęślą… [Z] ×  +  ≡ "
        );
        // 70 - 3 - 3 = 64 columns shared as 22, 21 and 21.
        assert_eq!(bar.hit(0), TabHit::Tab(id(1)));
        assert_eq!(bar.hit(19), TabHit::Close(id(1)));
        assert_eq!(bar.hit(20), TabHit::Close(id(1)));
        assert_eq!(bar.hit(21), TabHit::Empty);
        assert_eq!(bar.hit(22), TabHit::Tab(id(2)));
        assert_eq!(bar.hit(64), TabHit::New);
        assert_eq!(bar.hit(69), TabHit::Menu);
        // What is drawn is where it is hit.
        let symbols: Vec<char> = text.chars().collect();
        for (column, &symbol) in (0u16..).zip(&symbols) {
            match symbol {
                '×' => assert!(matches!(bar.hit(column), TabHit::Close(_))),
                '+' => assert_eq!(bar.hit(column), TabHit::New),
                '≡' => assert_eq!(bar.hit(column), TabHit::Menu),
                _ => {}
            }
        }
        // Colours: active, idle, and the column of the bar between them.
        assert_eq!(bar.bg(0), ACCENT);
        assert_eq!(bar.bg(21), BAR_BG);
        assert_eq!(bar.bg(22), IDLE_GRAY);
        assert_eq!(bar.frame.background, BAR_BG);
        // Attention makes the whole tab bold.
        let cells = bar.frame.row(0).expect("a row").cells();
        assert!(cells[43..63].iter().all(|c| c.flags == CellFlags::BOLD));
        assert!(cells[..43].iter().all(|c| c.flags == CellFlags::default()));
    }

    #[test]
    fn a_colour_fills_the_tab() {
        let tabs = [
            TabLook {
                color: Some(0xD1_34_38),
                active: true,
                ..tab(1, "a")
            },
            TabLook {
                color: Some(0x2E_9E_4F),
                ..tab(2, "b")
            },
        ];
        let mut bar = Bar::new(51);
        bar.draw(&tabs);
        assert_eq!(bar.bg(0), 0xD1_34_38);
        assert_eq!(bar.bg(24), header_colors(Some(0x2E_9E_4F), false).0);
    }

    #[test]
    fn tabs_share_the_room_and_have_a_largest_width() {
        let mut bar = Bar::new(100);
        bar.draw(&many(2, 1));
        assert_eq!(bar.hit(22), TabHit::Close(id(1)));
        assert_eq!(bar.hit(24), TabHit::Tab(id(2)));
        assert_eq!(bar.hit(48), TabHit::New);
        assert_eq!(bar.hit(99), TabHit::Empty);
        // 8 columns each, exactly: no arrows yet.
        let mut bar = Bar::new(35);
        assert_eq!(bar.draw(&many(4, 1)), " she… ×  she… ×  she… ×  she… ×  + ");
    }

    #[test]
    fn narrow_tabs_keep_something_of_the_label_and_the_marks() {
        let tabs = [TabLook {
            zoomed: true,
            unseen: true,
            active: true,
            ..tab(1, "project-a")
        }];
        for (columns, expected) in [
            (0, ""),
            (1, "…"),
            (2, "… "),
            (3, " + "),
            (4, "… + "),
            (5, "…  + "),
            (6, "•…  + "),
            (7, "•p…  + "),
            (8, "•pr…  + "),
            (9, "•p… ×  + "),
            (10, "•pr… ×  + "),
            (11, "•p… Z ×  + "),
            (12, "•pr… Z ×  + "),
            (13, "•pro… Z ×  + "),
            (14, "•pr… [Z] ×  + "),
            (20, "•project-a [Z] ×  + "),
        ] {
            let mut bar = Bar::new(columns);
            let text = bar.draw(&tabs);
            assert_eq!(text.chars().count(), usize::from(columns), "{columns}");
            assert_eq!(text.trim_end(), expected.trim_end(), "{columns}");
        }
        // Every width, with wide characters, draws and covers the bar.
        for columns in 0..80 {
            let tabs = [
                TabLook {
                    active: true,
                    zoomed: true,
                    ..tab(1, "中文中文中文")
                },
                tab(2, "😀e\u{301}"),
                tab(3, ""),
            ];
            for menu_button in [false, true] {
                let mut bar = Bar::new(columns);
                bar.draw_look(&TabBarLook {
                    menu_button,
                    ..look(&tabs)
                });
                let row = bar.frame.row(0).expect("a row").cells();
                for (col, cell) in row.iter().enumerate() {
                    if cell.flags.contains(CellFlags::WIDE) {
                        assert!(row[col + 1].flags.contains(CellFlags::WIDE_SPACER));
                    }
                }
            }
        }
    }

    #[test]
    fn a_full_bar_scrolls_both_ways() {
        let tabs = many(10, 1);
        // 40 - 3 for the new tab button - 6 for the arrows: three tabs.
        let mut bar = Bar::new(40);
        let text = bar.draw(&tabs);
        assert_eq!(text, " ‹  shell   ×  shell  ×  shell  ×  ›  + ");
        assert_eq!(bar.shown(), [1, 2, 3]);
        assert_eq!(bar.hit(0), TabHit::ScrollLeft);
        assert_eq!(bar.hit(34), TabHit::ScrollRight);
        assert_eq!(bar.hit(37), TabHit::New);
        let cells = |bar: &Bar, col: usize| bar.frame.row(0).expect("a row").cells()[col].fg;
        assert_eq!((cells(&bar, 1), cells(&bar, 35)), (BAR_FG_OFF, BAR_FG));

        // The same scrolled bar again changes nothing.
        bar.draw(&tabs);
        assert!(bar.frame.damage.is_empty());

        bar.first += 1;
        bar.draw(&tabs);
        assert_eq!((bar.first, bar.shown()), (1, vec![2, 3, 4]));
        assert_eq!(cells(&bar, 1), BAR_FG);
        assert!(!bar.frame.damage.is_empty());
        bar.draw(&tabs);
        assert!(bar.frame.damage.is_empty());
        // No empty room at the end.
        bar.first = 100;
        bar.draw(&tabs);
        assert_eq!((bar.first, bar.shown()), (7, vec![8, 9, 10]));
        assert_eq!((cells(&bar, 1), cells(&bar, 35)), (BAR_FG, BAR_FG_OFF));
        // With room for all of them the first one is shown again.
        let mut wide = Bar::new(200);
        wide.first = 7;
        wide.draw(&tabs);
        assert_eq!(wide.first, 0);
        assert_eq!(wide.shown().len(), 10);
    }

    #[test]
    fn revealing_moves_no_further_than_needed() {
        let mut first = 0;
        let mut show = |active: u32| {
            reveal(&look(&many(10, active)), 40, &mut first);
            first
        };
        // Three are shown.
        assert_eq!(show(1), 0);
        assert_eq!(show(3), 0);
        assert_eq!(show(4), 1);
        assert_eq!(show(10), 7);
        assert_eq!(show(9), 7);
        assert_eq!(show(8), 7);
        assert_eq!(show(7), 6);
        assert_eq!(show(2), 1);
        // Drawing does not follow the active tab.
        let mut bar = Bar::new(40);
        bar.draw(&many(10, 10));
        assert_eq!(bar.first, 0);
        // All fit, or nothing is active.
        let mut first = 5;
        reveal(&look(&many(10, 10)), 200, &mut first);
        assert_eq!(first, 0);
        let mut first = 99;
        reveal(&look(&many(10, 0)), 40, &mut first);
        assert_eq!(first, 7);
    }

    #[test]
    fn the_revealed_tab_is_shown_whole_at_every_width() {
        for columns in 0..120u16 {
            for menu_button in [false, true] {
                for (count, start, active) in [(1, 9, 1), (12, 0, 12), (12, 11, 1), (12, 3, 6)] {
                    let tabs = many(count, active);
                    let look = TabBarLook {
                        menu_button,
                        ..look(&tabs)
                    };
                    let mut bar = Bar::new(columns);
                    bar.first = start;
                    reveal(&look, columns, &mut bar.first);
                    let revealed = bar.first;
                    bar.draw_look(&look);
                    assert_eq!(bar.first, revealed, "{columns} {count} {active}");
                    // Wide enough for a tab of its least width.
                    if columns >= 20 {
                        assert!(bar.shown().contains(&active), "{columns}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_very_narrow_bar_drops_buttons_and_arrows() {
        let tabs = many(3, 2);
        // 14 columns beside the button: arrows around one tab of 8.
        let mut bar = Bar::new(17);
        reveal(&look(&tabs), 17, &mut bar.first);
        assert_eq!(bar.draw(&tabs), " ‹  she… ×  ›  + ");
        assert_eq!(bar.first, 1);
        // One less and there is no room for them: the active tab alone.
        let mut bar = Bar::new(16);
        reveal(&look(&tabs), 16, &mut bar.first);
        assert_eq!(bar.draw(&tabs), " shell     ×  + ");
        assert_eq!(bar.first, 1);
        // No tabs at all.
        let mut bar = Bar::new(10);
        assert_eq!(bar.draw(&[]), " +        ");
    }

    #[test]
    fn a_name_being_typed_replaces_the_label_of_the_active_tab() {
        let tabs = [
            tab(1, "one"),
            TabLook {
                active: true,
                zoomed: true,
                unseen: true,
                ..tab(2, "two")
            },
        ];
        let mut bar = Bar::new(27);
        let typed = |text, caret| TabBarLook {
            edit: Some(EditLook { text, caret }),
            ..look(&tabs)
        };
        // Two tabs of 12 columns: 8 for the field, no zoom mark meanwhile.
        assert_eq!(
            bar.draw_look(&typed("ab", 1)),
            " one      × •ab       ×  + "
        );
        let cursor = bar.frame.cursor;
        assert_eq!((cursor.visible, cursor.col, cursor.row), (true, 14, 0));
        assert_eq!(bar.bg(13), EDIT_BG);
        assert_eq!(bar.bg(20), EDIT_BG);
        assert_eq!(bar.bg(21), ACCENT);
        // Longer than the field: it scrolls and the caret stays inside.
        assert_eq!(
            bar.draw_look(&typed("0123456789", 10)),
            " one      × •3456789  ×  + "
        );
        assert_eq!(bar.frame.cursor.col, 20);
        // Moving the caret alone marks no row: the renderer sees the cursor.
        bar.draw_look(&typed("ab", 1));
        bar.draw_look(&typed("ab", 2));
        assert!(bar.frame.damage.is_empty());
        assert_eq!(bar.frame.cursor.col, 15);
        bar.draw(&tabs);
        assert!(!bar.frame.cursor.visible);
    }

    #[test]
    fn drawing_the_same_bar_again_damages_nothing() {
        let tabs = [
            TabLook {
                active: true,
                ..tab(1, "zażó\u{301}łć 中 and a long tail of text")
            },
            TabLook {
                unseen: true,
                ..tab(2, "b")
            },
        ];
        let mut bar = Bar::new(40);
        bar.draw(&tabs);
        assert!(bar.frame.damage.contains(0));
        bar.draw(&tabs);
        assert!(bar.frame.damage.is_empty());
        // One mark more: that row again.
        let mut changed = tabs;
        changed[1].attention = true;
        bar.draw(&changed);
        assert!(bar.frame.damage.contains(0));
        bar.draw(&changed);
        assert!(bar.frame.damage.is_empty());
        // A change that cannot be seen is none.
        changed[0].label = "zażó\u{301}łć 中 and a long tail of another text";
        bar.draw(&changed);
        assert!(bar.frame.damage.is_empty());
    }
}
