//! What lies under a point of the client area. Called on every mouse move: it
//! only reads, and allocates nothing.

use t3k_core::model::{Axis, DividerPlace, Solved};

use super::super::PixelRect;
use super::{ChromeLayout, Hit, TabHit};

/// The point along one axis, relative to a stretch of `length` from `start`:
/// how far outside of it, 0 inside.
fn outside(at: i64, start: u32, length: u32) -> i64 {
    let start = i64::from(start);
    let last = start + i64::from(length) - 1;
    (start - at).max(at - last).max(0)
}

fn contains(rect: PixelRect, x: i64, y: i64) -> bool {
    rect.width > 0
        && rect.height > 0
        && outside(x, rect.x, rect.width) == 0
        && outside(y, rect.y, rect.height) == 0
}

/// Whether the point is in what a pane or header that ends at the line of
/// `divider` has left past its last whole cell. The cells start at the top left,
/// so that is on the right and at the bottom.
fn in_margin(
    chrome: &ChromeLayout,
    solved: &Solved,
    divider: &DividerPlace,
    x: i64,
    y: i64,
) -> bool {
    let line = divider.rect;
    let past = |at: i64, start: u32, length: u32, cell: u32| {
        let cell = cell.max(1);
        // A pane smaller than a cell shows one all the same.
        let covered = (length / cell).max(1).saturating_mul(cell);
        at >= i64::from(start) + i64::from(covered)
    };
    solved.panes.iter().any(|pane| match divider.axis {
        Axis::Row => [Some(pane.body), pane.header]
            .into_iter()
            .flatten()
            .any(|rect| {
                contains(rect, x, y)
                    && rect.x.saturating_add(rect.width) == line.x
                    && past(x, rect.x, rect.width, chrome.cell_width)
            }),
        Axis::Column => {
            let rect = pane.body;
            contains(rect, x, y)
                && rect.y.saturating_add(rect.height) == line.y
                && past(y, rect.y, rect.height, chrome.cell_height)
        }
    })
}

pub(super) fn test(chrome: &ChromeLayout, solved: &Solved, x: i32, y: i32, slack: u32) -> Hit {
    // A captured mouse reports points outside of the window.
    if x < 0 || y < 0 {
        return Hit::Nothing;
    }
    let (x, y) = (i64::from(x), i64::from(y));

    if contains(chrome.tab_bar, x, y) {
        let column = (x - i64::from(chrome.tab_bar.x)) / i64::from(chrome.cell_width.max(1));
        let hit = u16::try_from(column).ok().and_then(|column| {
            chrome
                .tabs
                .iter()
                .find(|(range, _)| range.contains(&column))
        });
        // What is left of the width of the window belongs to no column.
        return Hit::Tabs(hit.map_or(TabHit::Empty, |&(_, hit)| hit));
    }

    // The nearest divider within reach, the first of equally near ones.
    let slack = i64::from(slack);
    let divider = solved
        .dividers
        .iter()
        .filter_map(|divider| {
            let rect = divider.rect;
            let (across, along) = match divider.axis {
                Axis::Row => (
                    outside(x, rect.x, rect.width),
                    outside(y, rect.y, rect.height),
                ),
                Axis::Column => (
                    outside(y, rect.y, rect.height),
                    outside(x, rect.x, rect.width),
                ),
            };
            let drawn = rect.width > 0 && rect.height > 0;
            let near = || across <= slack || in_margin(chrome, solved, divider, x, y);
            (drawn && along == 0 && near()).then_some((across, divider))
        })
        .min_by_key(|&(distance, _)| distance);
    if let Some((_, divider)) = divider {
        return Hit::Divider {
            split: divider.split,
            index: divider.index,
            axis: divider.axis,
        };
    }

    for pane in &solved.panes {
        if pane.header.is_some_and(|header| contains(header, x, y)) {
            return Hit::Header(pane.id);
        }
        if contains(pane.body, x, y) {
            return Hit::Pane(pane.id);
        }
    }
    Hit::Nothing
}

#[cfg(test)]
mod tests {
    use t3k_core::model::{DividerPlace, PaneId, PanePlace, SplitId, TabId};

    use super::*;

    fn pane(number: u32) -> PaneId {
        PaneId::new(number).expect("not zero")
    }

    fn split(number: u32) -> SplitId {
        SplitId::new(number).expect("not zero")
    }

    fn rect(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    /// A window of 201 x 141 with a bar of 20 pixels and a line below it. Pane 1
    /// on the left; on the right pane 2 above panes 3 and 4 side by side.
    ///
    /// ```text
    /// y 21  | header 1 | header 2            |
    ///       |          |---------------------| y 80
    ///       | body 1   | header 3 | header 4 |
    ///       |          | body 3   | body 4   |
    /// x     0       100 101    150 151
    /// ```
    fn layout() -> (ChromeLayout, Solved) {
        let place = |id, x, y, width, height: u32| PanePlace {
            id: pane(id),
            header: Some(rect(x, y, width, 20)),
            body: rect(x, y + 20, width, height - 20),
        };
        let solved = Solved {
            panes: vec![
                place(1, 0, 21, 100, 120),
                place(2, 101, 21, 100, 59),
                place(3, 101, 81, 49, 60),
                place(4, 151, 81, 50, 60),
            ],
            dividers: vec![
                DividerPlace {
                    split: split(1),
                    index: 0,
                    axis: Axis::Row,
                    rect: rect(100, 21, 1, 120),
                },
                DividerPlace {
                    split: split(2),
                    index: 0,
                    axis: Axis::Column,
                    rect: rect(101, 80, 100, 1),
                },
                DividerPlace {
                    split: split(3),
                    index: 0,
                    axis: Axis::Row,
                    rect: rect(150, 81, 1, 60),
                },
            ],
            ..Solved::default()
        };
        let tab = TabId::new(7).expect("not zero");
        let chrome = ChromeLayout {
            tab_bar: rect(0, 0, 201, 20),
            cell_width: 10,
            // Every pixel of the panes here is taken for a cell's.
            cell_height: 1,
            tabs: vec![
                (0..8, TabHit::Tab(tab)),
                (8..10, TabHit::Close(tab)),
                (10..20, TabHit::Empty),
            ],
            first: 0,
        };
        (chrome, solved)
    }

    fn at(x: i32, y: i32, slack: u32) -> Hit {
        let (chrome, solved) = layout();
        test(&chrome, &solved, x, y, slack)
    }

    fn divider(number: u32, axis: Axis) -> Hit {
        Hit::Divider {
            split: split(number),
            index: 0,
            axis,
        }
    }

    #[test]
    fn the_bar_is_hit_by_column() {
        let tab = TabId::new(7).expect("not zero");
        assert_eq!(at(0, 0, 3), Hit::Tabs(TabHit::Tab(tab)));
        assert_eq!(at(79, 19, 3), Hit::Tabs(TabHit::Tab(tab)));
        assert_eq!(at(80, 0, 3), Hit::Tabs(TabHit::Close(tab)));
        assert_eq!(at(100, 0, 3), Hit::Tabs(TabHit::Empty));
        // Past the last whole column.
        assert_eq!(at(200, 10, 3), Hit::Tabs(TabHit::Empty));
        // The line below belongs to nothing.
        assert_eq!(at(10, 20, 3), Hit::Nothing);
        // No bar, and a bar without a cell width.
        let (mut chrome, solved) = layout();
        chrome.cell_width = 0;
        assert_eq!(test(&chrome, &solved, 5, 5, 3), Hit::Tabs(TabHit::Tab(tab)));
        chrome.tab_bar = PixelRect::default();
        assert_eq!(test(&chrome, &solved, 5, 5, 3), Hit::Nothing);
    }

    /// Cells of 10 x 20 in panes that are not a whole number of them.
    #[test]
    fn a_divider_is_grabbed_in_the_margin_but_no_further_into_a_cell() {
        let pane_at = |id, x, y, width, height| PanePlace {
            id: pane(id),
            header: Some(rect(x, y, width, 20)),
            body: rect(x, y + 20, width, height),
        };
        let chrome = ChromeLayout {
            cell_width: 10,
            cell_height: 20,
            ..ChromeLayout::default()
        };
        // Pane 1 above pane 2, and pane 3 right of both.
        let solved = Solved {
            panes: vec![
                pane_at(1, 0, 0, 105, 50),
                pane_at(2, 0, 71, 105, 40),
                pane_at(3, 106, 0, 95, 111),
            ],
            dividers: vec![
                DividerPlace {
                    split: split(1),
                    index: 0,
                    axis: Axis::Row,
                    rect: rect(105, 0, 1, 131),
                },
                DividerPlace {
                    split: split(2),
                    index: 0,
                    axis: Axis::Column,
                    rect: rect(0, 70, 105, 1),
                },
            ],
            ..Solved::default()
        };
        let hit = |x, y, slack| test(&chrome, &solved, x, y, slack);
        let (across, down) = (divider(1, Axis::Row), divider(2, Axis::Column));
        let body = |id| Hit::Pane(pane(id));
        for slack in [0, 1] {
            // Ten cells fit across pane 1 and leave five pixels.
            assert_eq!(hit(105, 30, slack), across);
            assert_eq!(hit(100, 30, slack), across);
            assert_eq!(hit(99, 30, slack), body(1), "{slack}");
            // The header has the same margin.
            assert_eq!(hit(102, 10, slack), across);
            assert_eq!(hit(99, 10, slack), Hit::Header(pane(1)));
            // Two rows fit and leave ten pixels above the line.
            assert_eq!(hit(5, 60, slack), down);
            assert_eq!(hit(5, 59, slack), body(1));
        }
        // Into the first cell, and into the header below a line, only by the
        // slack.
        assert_eq!(hit(106, 30, 1), across);
        assert_eq!(hit(107, 30, 1), body(3));
        assert_eq!(hit(106, 30, 0), body(3));
        assert_eq!(hit(5, 71, 1), down);
        assert_eq!(hit(5, 72, 1), Hit::Header(pane(2)));
        // The margin at the edge of the window has no divider behind it.
        assert_eq!(hit(199, 30, 1), body(3));
        assert_eq!(hit(5, 125, 1), body(2));
    }

    #[test]
    fn headers_and_bodies_are_hit() {
        assert_eq!(at(0, 21, 3), Hit::Header(pane(1)));
        assert_eq!(at(96, 40, 3), Hit::Header(pane(1)));
        assert_eq!(at(96, 41, 3), Hit::Pane(pane(1)));
        assert_eq!(at(140, 30, 3), Hit::Header(pane(2)));
        assert_eq!(at(140, 60, 3), Hit::Pane(pane(2)));
        assert_eq!(at(120, 90, 3), Hit::Header(pane(3)));
        assert_eq!(at(180, 140, 3), Hit::Pane(pane(4)));
    }

    #[test]
    fn a_divider_takes_the_edges_it_lies_on() {
        for x in [97, 100, 103] {
            assert_eq!(at(x, 60, 3), divider(1, Axis::Row), "{x}");
            // Also on the headers.
            assert_eq!(at(x, 25, 3), divider(1, Axis::Row), "{x}");
        }
        assert_eq!(at(96, 60, 3), Hit::Pane(pane(1)));
        assert_eq!(at(104, 60, 3), Hit::Pane(pane(2)));
        for y in [77, 80, 83] {
            assert_eq!(at(130, y, 3), divider(2, Axis::Column), "{y}");
        }
        assert_eq!(at(130, 76, 3), Hit::Pane(pane(2)));
        assert_eq!(at(130, 84, 3), Hit::Header(pane(3)));
        // Without slack only the line itself.
        assert_eq!(at(100, 60, 0), divider(1, Axis::Row));
        assert_eq!(at(99, 60, 0), Hit::Pane(pane(1)));
        assert_eq!(at(101, 60, 0), Hit::Pane(pane(2)));
    }

    #[test]
    fn nested_splits_meet_at_the_nearest_divider() {
        // The inner column divider ends at the outer one.
        assert_eq!(at(100, 80, 3), divider(1, Axis::Row));
        assert_eq!(at(101, 80, 3), divider(2, Axis::Column));
        // Equally near: the outer one, which comes first.
        assert_eq!(at(101, 81, 3), divider(1, Axis::Row));
        // Nearer to the horizontal line than to the vertical one below it.
        assert_eq!(at(148, 81, 3), divider(2, Axis::Column));
        assert_eq!(at(150, 83, 3), divider(3, Axis::Row));
        // A divider reaches to its sides only, not beyond its ends.
        assert_eq!(at(150, 77, 3), divider(2, Axis::Column));
    }

    #[test]
    fn outside_of_everything_is_nothing() {
        for (x, y) in [
            (-1, 5),
            (5, -1),
            (i32::MIN, i32::MIN),
            (201, 60),
            (60, 141),
            (i32::MAX, i32::MAX),
        ] {
            assert_eq!(at(x, y, 3), Hit::Nothing, "{x},{y}");
        }
        assert_eq!(
            test(&ChromeLayout::default(), &Solved::default(), 0, 0, u32::MAX),
            Hit::Nothing
        );
    }
}
