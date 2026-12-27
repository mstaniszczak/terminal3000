use t3k_core::input::Mods;
use t3k_core::model::{Effects, Metrics, PaneId, Rect, Side, Solved, TabId, Tree, WindowId, solve};

use super::*;
use crate::app::event::{KeyStroke, MouseInput};
use crate::app::route::focus_press;

const CELL: (u32, u32) = (10, 20);
const LEFT: MouseButton = MouseButton::Left;
const MIDDLE: MouseButton = MouseButton::Middle;
const RIGHT: MouseButton = MouseButton::Right;

fn pane(number: u32) -> PaneId {
    PaneId::new(number).expect("not zero")
}

fn tab(number: u32) -> TabId {
    TabId::new(number).expect("not zero")
}

/// Pane 1 on the left, panes 2 above 3 on the right, each with a header.
///
/// 401 x 302 pixels below a bar of 20: pane 1 is at x 1, 190 wide, the column
/// of 2 and 3 at x 202.
fn layout() -> Solved {
    let mut tree = Tree::new(pane(1));
    tree.split(pane(1), Side::Right, pane(2)).expect("split");
    tree.split(pane(2), Side::Down, pane(3)).expect("split");
    let metrics = Metrics {
        cell: CELL,
        line: 1,
        header: CELL.1,
        min_cells: (10, 3),
    };
    let area = Rect {
        x: 0,
        y: 20,
        width: 401,
        height: 302,
    };
    let mut solved = Solved::default();
    solve(&tree, area, &metrics, None, &mut solved);
    solved
}

fn shown(solved: &Solved) -> Shown<'_> {
    Shown {
        solved,
        tab: tab(1),
        cell: CELL,
        drag: (4, 4),
    }
}

fn spot(x: i32, y: i32, hit: Hit) -> Spot {
    Spot {
        x,
        y,
        hit,
        over: Over::Home,
    }
}

fn on_bar(hit: TabHit) -> Spot {
    spot(5, 5, Hit::Tabs(hit))
}

fn header_of(solved: &Solved, id: u32) -> Spot {
    let rect = place(solved, id).header.expect("a header");
    let (x, y) = centre(rect);
    spot(x, y, Hit::Header(pane(id)))
}

fn place(solved: &Solved, id: u32) -> PanePlace {
    *solved
        .panes
        .iter()
        .find(|place| place.id == pane(id))
        .expect("placed")
}

fn centre(rect: PixelRect) -> (i32, i32) {
    let middle = |start: u32, length: u32| i32::try_from(start + length / 2).expect("small");
    (middle(rect.x, rect.width), middle(rect.y, rect.height))
}

/// A point of a pane, header included, at these hundredths of its size.
fn within(solved: &Solved, id: u32, x: u32, y: u32) -> Spot {
    let rect = outer(&place(solved, id));
    let at = |start: u32, length: u32, share: u32| {
        i32::try_from(start + (length - 1) * share / 100).expect("small")
    };
    spot(
        at(rect.x, rect.width, x),
        at(rect.y, rect.height, y),
        Hit::Pane(pane(id)),
    )
}

/// The divider number `number` of the layout with a point on its middle.
fn on_divider(solved: &Solved, number: usize) -> Spot {
    let line = solved.dividers[number];
    let (x, y) = centre(line.rect);
    let hit = Hit::Divider {
        split: line.split,
        index: line.index,
        axis: line.axis,
    };
    spot(x, y, hit)
}

#[test]
fn a_press_on_a_tab_shows_it_and_the_arrows_scroll() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    for (hit, act) in [
        (TabHit::Tab(tab(2)), Act::ShowTab(tab(2))),
        (TabHit::ScrollLeft, Act::Scroll(-1)),
        (TabHit::ScrollRight, Act::Scroll(1)),
        (TabHit::Empty, Act::Nothing),
    ] {
        assert_eq!(
            mouse.press(LEFT, on_bar(hit), shown(&solved)),
            Some(act),
            "{hit:?}"
        );
        // Nothing more follows from it.
        assert_eq!(mouse.release(LEFT, on_bar(hit), shown(&solved)), None);
    }
    // Other buttons do nothing on a button, and nothing is passed on.
    for hit in [TabHit::New, TabHit::ScrollLeft, TabHit::Menu] {
        let act = mouse.press(RIGHT, on_bar(hit), shown(&solved));
        assert_eq!(act, Some(Act::Nothing), "{hit:?}");
    }
    let act = mouse.press(MIDDLE, on_bar(TabHit::New), shown(&solved));
    assert_eq!(act, Some(Act::Nothing));
}

#[test]
fn a_pane_and_the_lines_between_are_not_the_chromes() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    for hit in [Hit::Pane(pane(1)), Hit::Nothing] {
        assert_eq!(mouse.press(LEFT, spot(5, 50, hit), shown(&solved)), None);
        assert_eq!(mouse.motion(spot(5, 50, hit), true, shown(&solved)), None);
        assert_eq!(mouse.motion(spot(5, 50, hit), false, shown(&solved)), None);
        assert_eq!(mouse.release(LEFT, spot(5, 50, hit), shown(&solved)), None);
    }
}

#[test]
fn closing_and_opening_happen_on_release_over_the_same_thing() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    let mut click = |button, on: TabHit, over: TabHit| {
        let press = mouse.press(button, on_bar(on), shown(&solved));
        assert_eq!(press, Some(Act::Nothing));
        assert_eq!(
            mouse.motion(on_bar(over), true, shown(&solved)),
            Some(Act::Nothing)
        );
        mouse.release(button, on_bar(over), shown(&solved))
    };
    let close = TabHit::Close(tab(2));
    let body = TabHit::Tab(tab(2));
    assert_eq!(click(LEFT, close, close), Some(Act::CloseTab(tab(2))));
    assert_eq!(click(LEFT, TabHit::New, TabHit::New), Some(Act::NewTab));
    // The middle button closes from anywhere on the tab.
    for (on, over) in [(body, body), (body, close), (close, body)] {
        assert_eq!(click(MIDDLE, on, over), Some(Act::CloseTab(tab(2))));
    }
    // Let go elsewhere, nothing happens.
    for (button, on, over) in [
        (LEFT, close, body),
        (LEFT, close, TabHit::Close(tab(3))),
        (LEFT, close, TabHit::Empty),
        (LEFT, TabHit::New, TabHit::Empty),
        (MIDDLE, body, TabHit::Tab(tab(3))),
        (MIDDLE, body, TabHit::New),
    ] {
        assert_eq!(
            click(button, on, over),
            Some(Act::Nothing),
            "{on:?} {over:?}"
        );
    }
    // A second button neither ends the click nor does anything.
    mouse.press(LEFT, on_bar(close), shown(&solved));
    assert_eq!(
        mouse.release(RIGHT, on_bar(close), shown(&solved)),
        Some(Act::Nothing)
    );
    assert_eq!(
        mouse.release(LEFT, on_bar(close), shown(&solved)),
        Some(Act::CloseTab(tab(2)))
    );
    // A click that lost the mouse does nothing.
    mouse.press(LEFT, on_bar(close), shown(&solved));
    mouse.cancel();
    assert_eq!(mouse.release(LEFT, on_bar(close), shown(&solved)), None);
}

#[test]
fn the_wheel_scrolls_the_bar_by_whole_notches() {
    let mut mouse = ChromeMouse::default();
    assert_eq!(mouse.wheel(120), Act::Scroll(-1));
    assert_eq!(mouse.wheel(-240), Act::Scroll(2));
    // Small steps of a touch pad add up; turning back starts over.
    assert_eq!(mouse.wheel(-60), Act::Nothing);
    assert_eq!(mouse.wheel(-60), Act::Scroll(1));
    assert_eq!(mouse.wheel(-90), Act::Nothing);
    assert_eq!(mouse.wheel(40), Act::Nothing);
    assert_eq!(mouse.wheel(80), Act::Scroll(-1));
    assert_eq!(mouse.wheel(i16::MIN), Act::Scroll(273));
}

#[test]
fn a_press_on_a_header_focuses_its_pane() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    for button in [LEFT, MIDDLE, RIGHT] {
        let at = header_of(&solved, 2);
        assert_eq!(
            mouse.press(button, at, shown(&solved)),
            Some(Act::Focus(pane(2))),
            "{button:?}"
        );
        // Only the left button drags. The right one stays with the chrome, as
        // its menu is yet to open.
        let over = within(&solved, 1, 50, 50);
        let moved = mouse.motion(over, true, shown(&solved));
        assert_eq!(moved.is_some(), button != MIDDLE, "{button:?}");
        let drags = matches!(moved, Some(Act::Aim(..)));
        assert_eq!(drags, button == LEFT, "{button:?}");
        mouse.cancel();
    }
}

#[test]
fn a_header_is_dropped_on_the_middle_or_an_edge_of_another_pane() {
    let solved = layout();
    for (x, y, onto) in [
        (50, 50, DropTarget::Swap(pane(1))),
        (26, 26, DropTarget::Swap(pane(1))),
        (74, 74, DropTarget::Swap(pane(1))),
        (10, 50, DropTarget::Beside(pane(1), Side::Left)),
        (90, 50, DropTarget::Beside(pane(1), Side::Right)),
        (50, 10, DropTarget::Beside(pane(1), Side::Up)),
        (50, 90, DropTarget::Beside(pane(1), Side::Down)),
        // In a corner the edge that is nearer for the size of the pane.
        (5, 10, DropTarget::Beside(pane(1), Side::Left)),
        (10, 5, DropTarget::Beside(pane(1), Side::Up)),
        (100, 0, DropTarget::Beside(pane(1), Side::Right)),
    ] {
        let mut mouse = ChromeMouse::default();
        mouse.press(LEFT, header_of(&solved, 2), shown(&solved));
        let at = within(&solved, 1, x, y);
        assert_eq!(
            mouse.release(LEFT, at, shown(&solved)),
            Some(Act::Drop {
                pane: pane(2),
                onto
            }),
            "{x} {y}"
        );
    }
}

#[test]
fn the_aim_is_told_only_when_it_changes() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    let start = header_of(&solved, 2);
    mouse.press(LEFT, start, shown(&solved));
    let mut aim = |at| {
        mouse
            .motion(at, true, shown(&solved))
            .expect("the chrome's")
    };
    // Over its own pane there is nothing to aim at.
    assert_eq!(aim(start), Act::Nothing);
    assert_eq!(aim(within(&solved, 2, 50, 70)), Act::Nothing);
    let swap = Act::Aim(pane(2), Some(DropTarget::Swap(pane(1))));
    assert_eq!(aim(within(&solved, 1, 50, 50)), swap);
    assert_eq!(aim(within(&solved, 1, 55, 55)), Act::Nothing);
    assert_eq!(
        aim(within(&solved, 1, 5, 50)),
        Act::Aim(pane(2), Some(DropTarget::Beside(pane(1), Side::Left)))
    );
    assert_eq!(aim(spot(-20, -20, Hit::Nothing)), Act::Aim(pane(2), None));
    let tab_drop = Act::Aim(pane(2), Some(DropTarget::Tab(tab(2))));
    assert_eq!(aim(on_bar(TabHit::Tab(tab(2)))), tab_drop);
    assert_eq!(aim(on_bar(TabHit::Close(tab(2)))), Act::Nothing);
    // Its own tab is no target, nor is the rest of the bar.
    assert_eq!(aim(on_bar(TabHit::Tab(tab(1)))), Act::Aim(pane(2), None));
    assert_eq!(aim(on_bar(TabHit::New)), Act::Nothing);
    // After the screen was laid out anew the same target is told again.
    let below = within(&solved, 3, 50, 50);
    let swap_below = Act::Aim(pane(2), Some(DropTarget::Swap(pane(3))));
    assert_eq!(aim(below), swap_below);
    mouse.forget_aim();
    assert_eq!(mouse.motion(below, true, shown(&solved)), Some(swap_below));
    // Gone and not yet said again: a release does not drop on what nothing
    // shows.
    mouse.forget_aim();
    assert_eq!(
        mouse.release(LEFT, below, shown(&solved)),
        Some(Act::Nothing)
    );
    mouse.press(LEFT, start, shown(&solved));
    let mut aim = |at| {
        mouse
            .motion(at, true, shown(&solved))
            .expect("the chrome's")
    };
    assert_eq!(aim(below), swap_below);
    // Let go over nothing: what was shown goes.
    assert_eq!(
        mouse.release(LEFT, start, shown(&solved)),
        Some(Act::Aim(pane(2), None))
    );
    assert_eq!(mouse.motion(start, false, shown(&solved)), None);
}

#[test]
fn a_header_of_another_tab_or_a_lost_mouse_drops_nothing() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    let target = within(&solved, 1, 50, 50);
    // Another tab became active during the drag.
    mouse.press(LEFT, header_of(&solved, 2), shown(&solved));
    let other = Shown {
        tab: tab(2),
        ..shown(&solved)
    };
    assert_eq!(mouse.release(LEFT, target, other), Some(Act::Nothing));
    // The pane that is dragged is gone.
    mouse.press(LEFT, header_of(&solved, 2), shown(&solved));
    let mut without = layout();
    without.panes.retain(|place| place.id != pane(2));
    assert_eq!(
        mouse.release(LEFT, target, shown(&without)),
        Some(Act::Nothing)
    );
    // The mouse was taken away.
    mouse.press(LEFT, header_of(&solved, 2), shown(&solved));
    mouse.cancel();
    assert_eq!(mouse.release(LEFT, target, shown(&solved)), None);
}

#[test]
fn a_divider_is_asked_to_move_in_whole_cells_and_once() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    let start = on_divider(&solved, 0);
    let line = solved.dividers[0];
    assert_eq!(line.axis, Axis::Row);
    assert_eq!(mouse.press(LEFT, start, shown(&solved)), Some(Act::Nothing));
    let at = |dx: i32| Spot {
        x: start.x + dx,
        hit: Hit::Nothing,
        ..start
    };
    let drag_to = |cells: i32| Act::Drag {
        tab: tab(1),
        split: line.split,
        index: line.index,
        to: line.rect.x.saturating_add_signed(cells * 10),
    };
    let mut moved = |dx| mouse.motion(at(dx), true, shown(&solved)).expect("a drag");
    // Less than half a cell is no move.
    assert_eq!(moved(0), Act::Nothing);
    assert_eq!(moved(4), Act::Nothing);
    assert_eq!(moved(5), drag_to(1));
    assert_eq!(moved(9), Act::Nothing);
    // The layout did not follow (a minimum): the same is not asked again.
    assert_eq!(moved(14), Act::Nothing);
    assert_eq!(moved(-6), drag_to(-1));
    assert_eq!(moved(-4), Act::Nothing);
    // Far outside of the window it is clamped to its edge.
    assert!(matches!(moved(-100_000), Act::Drag { to: 0..=9, .. }));
    // The release says the last position, and ends the drag.
    assert_eq!(
        mouse.release(LEFT, at(30), shown(&solved)),
        Some(drag_to(3))
    );
    assert_eq!(mouse.motion(at(50), true, shown(&solved)), None);
}

#[test]
fn a_divider_keeps_where_it_was_taken() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    let line = solved.dividers[1];
    assert_eq!(line.axis, Axis::Column);
    // Taken 3 pixels below the line: moving by nothing asks for nothing.
    let mut start = on_divider(&solved, 1);
    start.y += 3;
    mouse.press(LEFT, start, shown(&solved));
    assert_eq!(
        mouse.motion(start, true, shown(&solved)),
        Some(Act::Nothing)
    );
    let down = Spot {
        y: start.y + 20,
        ..start
    };
    let Some(Act::Drag { to, .. }) = mouse.motion(down, true, shown(&solved)) else {
        panic!("a drag");
    };
    assert_eq!(to, line.rect.y + 20);
}

#[test]
fn a_divider_drag_ends_with_the_divider() {
    let solved = layout();
    let start = on_divider(&solved, 0);
    let moved = Spot {
        x: start.x + 40,
        ..start
    };
    let elsewhere = Shown {
        tab: tab(2),
        ..shown(&solved)
    };
    let zoomed = Solved::default();
    for now in [elsewhere, shown(&zoomed)] {
        let mut mouse = ChromeMouse::default();
        mouse.press(LEFT, start, shown(&solved));
        assert_eq!(mouse.motion(moved, true, now), Some(Act::Nothing));
        assert_eq!(mouse.motion(moved, true, shown(&solved)), None);
    }
    // Only the left button drags; a lost mouse ends the drag.
    let mut mouse = ChromeMouse::default();
    mouse.press(RIGHT, start, shown(&solved));
    assert_eq!(mouse.motion(moved, true, shown(&solved)), None);
    mouse.press(LEFT, start, shown(&solved));
    mouse.cancel();
    assert_eq!(mouse.motion(moved, true, shown(&solved)), None);
}

#[test]
fn the_resize_pointer_shows_over_a_divider_and_during_its_drag() {
    let solved = layout();
    let (row, column) = (on_divider(&solved, 0), on_divider(&solved, 1));
    let body = Hit::Pane(pane(1));
    let mut mouse = ChromeMouse::default();
    assert_eq!(mouse.resize_axis(Some(row.hit), false), Some(Axis::Row));
    assert_eq!(
        mouse.resize_axis(Some(column.hit), false),
        Some(Axis::Column)
    );
    assert_eq!(mouse.resize_axis(Some(body), false), None);
    assert_eq!(mouse.resize_axis(None, false), None);
    // A selection dragged over a line keeps the arrow.
    assert_eq!(mouse.resize_axis(Some(row.hit), true), None);
    // The pointer over a divider with no button down reaches no pane.
    assert_eq!(mouse.motion(row, false, shown(&solved)), Some(Act::Nothing));
    assert_eq!(mouse.motion(row, true, shown(&solved)), None);
    mouse.press(LEFT, column, shown(&solved));
    for hit in [Some(body), Some(row.hit), None] {
        assert_eq!(mouse.resize_axis(hit, true), Some(Axis::Column));
    }
    mouse.release(LEFT, column, shown(&solved));
    assert_eq!(mouse.resize_axis(Some(body), false), None);
}

#[test]
fn a_drop_lands_on_the_half_or_the_whole() {
    let rect = PixelRect {
        x: 10,
        y: 20,
        width: 101,
        height: 51,
    };
    let part = |side| {
        let part = landing(rect, side);
        (part.x, part.y, part.width, part.height)
    };
    assert_eq!(part(None), (10, 20, 101, 51));
    assert_eq!(part(Some(Side::Left)), (10, 20, 50, 51));
    assert_eq!(part(Some(Side::Right)), (61, 20, 50, 51));
    assert_eq!(part(Some(Side::Up)), (10, 20, 101, 25));
    assert_eq!(part(Some(Side::Down)), (10, 46, 101, 25));
    // A pane of no size has a middle only.
    assert_eq!(zone(PixelRect::default(), 0, 0), None);
}

/// Which pane each point of a window is, with a tab bar and headers.
#[test]
fn the_bar_the_headers_and_the_lines_belong_to_no_pane() {
    let solved = layout();
    let bodies = || solved.panes.iter().map(|place| place.body);
    let under = |hit, x, y| pane_under(hit, true, bodies(), x, y);
    let (x, y) = centre(solved.panes[2].body);
    assert_eq!(under(Hit::Pane(pane(3)), x, y), Some(2));
    // Within reach of a divider a point of a body is still of its pane.
    let line = solved.dividers[0].rect;
    let beside = i32::try_from(line.x).expect("small") - 1;
    assert_eq!(under(on_divider(&solved, 0).hit, beside, 100), Some(0));
    let on_line = i32::try_from(line.x).expect("small");
    assert_eq!(under(on_divider(&solved, 0).hit, on_line, 100), None);
    assert_eq!(under(Hit::Tabs(TabHit::Empty), 5, 5), None);
    assert_eq!(under(header_of(&solved, 2).hit, x, y), None);
}

#[test]
fn a_pane_alone_takes_every_point_but_the_bar_and_the_line_below_it() {
    let body = PixelRect {
        x: 0,
        y: 21,
        width: 100,
        height: 80,
    };
    let under = |hit, bar, y| pane_under(hit, bar, [body].into_iter(), 5, y);
    let alone = Hit::Pane(pane(1));
    assert_eq!(under(alone, true, 21), Some(0));
    assert_eq!(under(Hit::Tabs(TabHit::Empty), true, 0), None);
    // Regression: the line under the tab bar was part of the pane.
    assert_eq!(under(Hit::Nothing, true, 20), None);
    // The title bar, and anywhere outside, as before.
    assert_eq!(under(Hit::Nothing, true, -10), Some(0));
    assert_eq!(under(Hit::Nothing, true, 500), Some(0));
    // Without a tab bar the pane starts at the top.
    assert_eq!(under(Hit::Nothing, false, 20), Some(0));
    // No pane at all.
    assert_eq!(
        pane_under(Hit::Nothing, false, std::iter::empty(), 5, 5),
        None
    );
}

#[test]
fn a_click_on_a_header_that_shakes_is_no_drag() {
    let solved = layout();
    // The pointer is pressed near the edge of pane 2, so that a few pixels
    // take it onto pane 1 or the line between them.
    let rect = place(&solved, 2).header.expect("a header");
    let start = spot(
        i32::try_from(rect.x).expect("small") + 1,
        centre(rect).1,
        Hit::Header(pane(2)),
    );
    let moved = |dx: i32, dy: i32| Spot {
        x: start.x + dx,
        y: start.y + dy,
        hit: Hit::Nothing,
        over: Over::Home,
    };
    for (dx, dy) in [(-4, 0), (0, 4), (4, -4)] {
        let mut mouse = ChromeMouse::default();
        mouse.press(LEFT, start, shown(&solved));
        assert_eq!(
            mouse.motion(moved(dx, dy), true, shown(&solved)),
            Some(Act::Nothing)
        );
        assert_eq!(
            mouse.release(LEFT, moved(dx, dy), shown(&solved)),
            Some(Act::Nothing)
        );
    }
    let onto = DropTarget::Beside(pane(1), Side::Right);
    let drop = Some(Act::Drop {
        pane: pane(2),
        onto,
    });
    // One pixel more is a drag.
    let mut mouse = ChromeMouse::default();
    mouse.press(LEFT, start, shown(&solved));
    assert_eq!(
        mouse.motion(moved(-5, 0), true, shown(&solved)),
        Some(Act::Aim(pane(2), Some(onto)))
    );
    assert_eq!(mouse.release(LEFT, moved(-5, 0), shown(&solved)), drop);
    // Once a drag it stays one, however near the start it goes again.
    mouse.press(LEFT, start, shown(&solved));
    mouse.motion(moved(0, 200), true, shown(&solved));
    assert_eq!(mouse.release(LEFT, moved(-3, 0), shown(&solved)), drop);
    // A further limit of the system is kept to.
    let wide = Shown {
        drag: (20, 20),
        ..shown(&solved)
    };
    mouse.press(LEFT, start, wide);
    assert_eq!(mouse.release(LEFT, moved(-20, 0), wide), Some(Act::Nothing));
}

/// Regression: the press on the header of another pane gives it the focus,
/// which lays the window out anew, and the drag that followed dropped nothing.
#[test]
fn laying_out_right_after_the_press_does_not_spoil_the_drag() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    mouse.press(LEFT, header_of(&solved, 2), shown(&solved));
    mouse.forget_aim();
    assert_eq!(
        mouse.release(LEFT, within(&solved, 1, 50, 50), shown(&solved)),
        Some(Act::Drop {
            pane: pane(2),
            onto: DropTarget::Swap(pane(1)),
        })
    );
}

#[test]
fn a_click_on_a_divider_asks_for_nothing_and_only_the_left_button_takes_it() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    for number in [0, 1] {
        let at = on_divider(&solved, number);
        assert_eq!(mouse.press(LEFT, at, shown(&solved)), Some(Act::Nothing));
        assert_eq!(mouse.release(LEFT, at, shown(&solved)), Some(Act::Nothing));
        for button in [MIDDLE, RIGHT] {
            assert_eq!(mouse.press(button, at, shown(&solved)), None);
            assert_eq!(mouse.release(button, at, shown(&solved)), None);
        }
    }
}

#[test]
fn the_bar_is_highlighted_unless_something_is_dragged() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    let over = TabHit::Close(tab(2));
    let hit = Some(Hit::Tabs(over));
    assert_eq!(mouse.hover(hit, false), Some(over));
    assert_eq!(mouse.hover(None, false), None);
    assert_eq!(mouse.hover(Some(Hit::Pane(pane(1))), false), None);
    // A selection drawn out of a pane.
    assert_eq!(mouse.hover(hit, true), None);
    // The press on a mark, until it is let go.
    mouse.press(LEFT, on_bar(over), shown(&solved));
    assert_eq!(mouse.hover(hit, true), Some(over));
    mouse.cancel();
    mouse.press(LEFT, header_of(&solved, 2), shown(&solved));
    assert_eq!(mouse.hover(hit, true), None);
}

/// One window: the chrome and the router, as the messages go through them.
#[derive(Default)]
struct Pointing {
    chrome: ChromeMouse,
    router: MouseRouter,
}

impl Pointing {
    fn send(&mut self, kind: MouseKind, at: Spot, under: Option<u32>) -> Routed {
        let solved = layout();
        message(
            &mut self.chrome,
            &mut self.router,
            kind,
            at,
            Some(shown(&solved)),
            under.map(pane),
        )
    }
}

const WHEEL: MouseKind = MouseKind::Wheel {
    delta: 120,
    lines: 3,
};

fn routed(act: Option<Act>, target: Option<u32>, focus: Option<u32>) -> Routed {
    Routed {
        act,
        route: Route {
            target: target.map(pane),
            focus: focus.map(pane),
        },
    }
}

#[test]
fn what_the_chrome_takes_reaches_no_pane() {
    let solved = layout();
    // A point of a pane that is within reach of a divider.
    let beside = Spot {
        x: on_divider(&solved, 0).x - 1,
        ..on_divider(&solved, 0)
    };
    for kind in [MouseKind::Move, MouseKind::Down(LEFT)] {
        let mut pointing = Pointing::default();
        assert_eq!(
            pointing.send(kind, beside, Some(1)),
            routed(Some(Act::Nothing), None, None),
            "{kind:?}"
        );
    }
    // With another button the pane has it.
    for button in [MIDDLE, RIGHT] {
        let mut pointing = Pointing::default();
        assert_eq!(
            pointing.send(MouseKind::Down(button), beside, Some(1)),
            routed(None, Some(1), Some(1))
        );
    }
    // The wheel turned over the bar scrolls it and nothing else.
    let mut pointing = Pointing::default();
    assert_eq!(
        pointing.send(WHEEL, on_bar(TabHit::Empty), Some(1)),
        routed(Some(Act::Scroll(-1)), None, None)
    );
    assert_eq!(
        pointing.send(WHEEL, within(&solved, 1, 50, 50), Some(1)),
        routed(None, Some(1), None)
    );
    // Without a tab nothing is the chrome's.
    let at = on_bar(TabHit::New);
    let mut pointing = Pointing::default();
    let kind = MouseKind::Down(LEFT);
    assert_eq!(
        message(
            &mut pointing.chrome,
            &mut pointing.router,
            kind,
            at,
            None,
            None
        ),
        Routed::default()
    );
}

#[test]
fn a_drag_in_a_pane_keeps_the_mouse_over_the_chrome() {
    let solved = layout();
    let mut pointing = Pointing::default();
    let inside = within(&solved, 1, 50, 50);
    assert_eq!(
        pointing.send(MouseKind::Down(LEFT), inside, Some(1)),
        routed(None, Some(1), Some(1))
    );
    for at in [
        on_bar(TabHit::Close(tab(2))),
        header_of(&solved, 2),
        on_divider(&solved, 0),
    ] {
        // Neither a move, nor the wheel, nor another button is the chrome's.
        for kind in [
            MouseKind::Move,
            WHEEL,
            MouseKind::Down(MIDDLE),
            MouseKind::Up(MIDDLE),
        ] {
            assert_eq!(
                pointing.send(kind, at, None),
                routed(None, Some(1), None),
                "{kind:?} {at:?}"
            );
        }
    }
    let at = on_bar(TabHit::New);
    assert_eq!(
        pointing.send(MouseKind::Up(LEFT), at, None),
        routed(None, Some(1), None)
    );
}

#[test]
fn a_drag_on_the_chrome_keeps_the_mouse_over_the_panes() {
    let solved = layout();
    let mut pointing = Pointing::default();
    let over = within(&solved, 1, 50, 50);
    pointing.send(MouseKind::Down(LEFT), header_of(&solved, 2), None);
    assert!(matches!(
        pointing.send(MouseKind::Move, over, Some(1)),
        Routed {
            act: Some(Act::Aim(..)),
            ..
        }
    ));
    for kind in [MouseKind::Down(RIGHT), WHEEL, MouseKind::Up(RIGHT)] {
        assert_eq!(pointing.send(kind, over, Some(1)).route, Route::default());
    }
    assert!(matches!(
        pointing.send(MouseKind::Up(LEFT), over, Some(1)).act,
        Some(Act::Drop { .. })
    ));
    assert!(pointing.router.is_idle());
}

#[test]
fn a_lost_mouse_or_focus_ends_the_gesture_with_nothing_dropped() {
    let solved = layout();
    let over = within(&solved, 1, 50, 50);
    for (event, buttons_gone) in [
        (InputEvent::CaptureLost, true),
        (InputEvent::FocusLost, false),
    ] {
        let mut pointing = Pointing::default();
        pointing.send(MouseKind::Down(LEFT), header_of(&solved, 2), None);
        pointing.send(MouseKind::Move, over, Some(1));
        assert!(interrupted(
            &mut pointing.chrome,
            &mut pointing.router,
            &event
        ));
        assert_eq!(pointing.router.is_idle(), buttons_gone, "{event:?}");
        assert_eq!(pointing.send(MouseKind::Up(LEFT), over, Some(1)).act, None);
    }
    // A key leaves the drag as it is.
    let mut pointing = Pointing::default();
    pointing.send(MouseKind::Down(LEFT), header_of(&solved, 2), None);
    let key = InputEvent::Key(KeyStroke::default());
    assert!(!interrupted(
        &mut pointing.chrome,
        &mut pointing.router,
        &key
    ));
    assert!(matches!(
        pointing.send(MouseKind::Up(LEFT), over, Some(1)).act,
        Some(Act::Drop { .. })
    ));
}

#[test]
fn whatever_lays_the_window_out_anew_ends_a_gesture() {
    let window = WindowId::new(1).expect("not zero");
    assert!(!ends_gesture(&Effects::default(), &[]));
    let focus = Effects {
        focus: Some((window, pane(1))),
        ..Effects::default()
    };
    assert!(!ends_gesture(&focus, &[]));
    // A zoom, a swap, equal sizes, another tab.
    let relayout = Effects {
        relayout: vec![window],
        ..Effects::default()
    };
    assert!(ends_gesture(&relayout, &[]));
    let closed = Effects {
        closed_panes: vec![pane(2)],
        ..Effects::default()
    };
    assert!(ends_gesture(&closed, &[]));
    assert!(ends_gesture(&Effects::default(), &[pane(4)]));
}

#[test]
fn a_press_focuses_the_pane_of_what_it_is_on() {
    let solved = layout();
    let (header, divider) = (header_of(&solved, 2).hit, on_divider(&solved, 0).hit);
    let under = Some(pane(1));
    let left = MouseKind::Down(LEFT);
    let focus = |hit, kind, under| focus_target(hit, kind, under);
    assert_eq!(focus(header, left, None), Some(pane(2)));
    assert_eq!(focus(Hit::Tabs(TabHit::New), left, under), None);
    assert_eq!(focus(divider, left, under), None);
    for button in [MIDDLE, RIGHT] {
        assert_eq!(focus(divider, MouseKind::Down(button), under), under);
    }
    assert_eq!(focus(Hit::Pane(pane(1)), left, under), under);
    assert_eq!(focus(Hit::Nothing, left, None), None);
}

/// The press that activates the window is routed before the window knows that
/// it has the focus: the same answer is needed there.
#[test]
fn the_press_that_activates_the_window_focuses_the_same_pane() {
    let solved = layout();
    let at = header_of(&solved, 3);
    let events = [
        InputEvent::Mouse(MouseInput {
            kind: MouseKind::Down(LEFT),
            x: at.x,
            y: at.y,
            mods: Mods::default(),
            time: 0,
        }),
        InputEvent::Key(KeyStroke::default()),
    ];
    let found = focus_press(&MouseRouter::default(), &events, |mouse| {
        focus_target(at.hit, mouse.kind, None)
    });
    assert_eq!(found, Some(pane(3)));
}

#[test]
fn the_menu_button_opens_on_a_left_click() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    let button = on_bar(TabHit::Menu);
    assert_eq!(
        mouse.press(LEFT, button, shown(&solved)),
        Some(Act::Nothing)
    );
    assert_eq!(
        mouse.release(LEFT, button, shown(&solved)),
        Some(Act::MenuButton)
    );
    // Let go somewhere else, it does nothing.
    mouse.press(LEFT, button, shown(&solved));
    assert_eq!(
        mouse.release(LEFT, on_bar(TabHit::Empty), shown(&solved)),
        Some(Act::Nothing)
    );
}

#[test]
fn a_right_click_on_a_tab_or_header_asks_for_its_menu() {
    let solved = layout();
    let mut mouse = ChromeMouse::default();
    for hit in [TabHit::Tab(tab(2)), TabHit::Close(tab(2))] {
        let at = on_bar(hit);
        assert_eq!(mouse.press(RIGHT, at, shown(&solved)), Some(Act::Nothing));
        // Nothing opens before the button is let go.
        assert_eq!(
            mouse.release(RIGHT, at, shown(&solved)),
            Some(Act::Menu(Popup::Tab(tab(2)))),
            "{hit:?}"
        );
    }
    let at = header_of(&solved, 2);
    assert_eq!(
        mouse.press(RIGHT, at, shown(&solved)),
        Some(Act::Focus(pane(2)))
    );
    assert_eq!(
        mouse.release(RIGHT, at, shown(&solved)),
        Some(Act::Menu(Popup::Pane(pane(2))))
    );
    mouse.press(RIGHT, at, shown(&solved));
    assert_eq!(
        mouse.release(RIGHT, header_of(&solved, 3), shown(&solved)),
        Some(Act::Nothing)
    );
}

/// A program that reads the mouse gets nothing of a right click on the bar or
/// on a header, and all of one in the body of its pane.
#[test]
fn the_right_button_in_a_pane_body_stays_with_the_pane() {
    let solved = layout();
    let body = within(&solved, 2, 50, 60);
    for at in [on_bar(TabHit::Tab(tab(2))), header_of(&solved, 2), body] {
        let (mut chrome, mut router) = (ChromeMouse::default(), MouseRouter::default());
        let on_chrome = at.hit != body.hit;
        let under = (!on_chrome).then(|| pane(2));
        for kind in [MouseKind::Down(RIGHT), MouseKind::Up(RIGHT)] {
            let routed = message(
                &mut chrome,
                &mut router,
                kind,
                at,
                Some(shown(&solved)),
                under,
            );
            assert_eq!(routed.act.is_some(), on_chrome, "{at:?}");
            assert_eq!(routed.route.target, under, "{at:?}");
        }
        assert!(router.is_idle());
    }
}

/// The loop of a menu takes the releases. The window tells the mouse so before
/// a menu opens and after it closes, as a loss of the capture, and that forgets
/// what was held.
#[test]
fn nothing_stays_held_over_a_menu() {
    let solved = layout();
    let (mut chrome, mut router) = (ChromeMouse::default(), MouseRouter::default());
    let header = header_of(&solved, 1);
    let kind = MouseKind::Down(LEFT);
    message(
        &mut chrome,
        &mut router,
        kind,
        header,
        Some(shown(&solved)),
        None,
    );
    assert!(!router.is_idle());
    assert!(interrupted(
        &mut chrome,
        &mut router,
        &InputEvent::CaptureLost
    ));
    assert!(router.is_idle());
    // A move far from the press drags nothing, and its release ends nothing.
    let far = within(&solved, 3, 50, 50);
    assert_eq!(chrome.motion(far, false, shown(&solved)), None);
    assert_eq!(chrome.release(LEFT, far, shown(&solved)), None);
}

const DOUBLE: ClickRules = ClickRules {
    time_ms: 500,
    width: 4,
    height: 4,
};

/// Showing a tab puts its close mark where the pointer may be: a double click
/// there shows the tab and names it, and closes nothing.
#[test]
fn a_double_click_does_not_reach_the_close_mark_it_brought() {
    let close = Hit::Tabs(TabHit::Close(tab(2)));
    let label = Hit::Tabs(TabHit::Tab(tab(2)));
    let on_label = |double| Pressed { hit: label, double };
    let mut presses = Presses::default();
    let mut press = |hit, time| presses.press(DOUBLE, LEFT, hit, (time, 100, 5));
    assert_eq!(press(label, 1_000), on_label(None));
    let named = Some(Target::Tab(tab(2)));
    assert_eq!(press(close, 1_500), on_label(named));
    // Neither does a third press, nor one after it.
    assert_eq!(press(close, 1_600), on_label(None));
    assert_eq!(press(close, 1_700), on_label(named));
    // The time of a message wraps around.
    assert_eq!(press(label, u32::MAX - 100), on_label(None));
    assert_eq!(press(close, 300), on_label(named));
}

#[test]
fn a_close_mark_pressed_later_or_elsewhere_closes() {
    let close = Hit::Tabs(TabHit::Close(tab(2)));
    let label = Hit::Tabs(TabHit::Tab(tab(2)));
    let other = Hit::Tabs(TabHit::Close(tab(1)));
    let closes = |hit| Pressed { hit, double: None };
    let after = |button, hit, at| {
        let mut presses = Presses::default();
        presses.press(DOUBLE, button, label, (1_000, 100, 5));
        presses.press(DOUBLE, LEFT, hit, at)
    };
    let near = (1_200, 100, 5);
    for at in [(1_501, 100, 5), (1_200, 103, 5), (1_200, 100, 8)] {
        assert_eq!(after(LEFT, close, at), closes(close), "{at:?}");
    }
    // Only the mark of the tab that was pressed.
    assert_eq!(after(LEFT, other, near), closes(other));
    // Another button ends the pair.
    assert_eq!(after(MouseButton::Right, close, near), closes(close));
    // A hand that slips from the label onto the mark still makes a double click.
    assert_eq!(
        after(LEFT, close, near),
        Pressed {
            hit: label,
            double: Some(Target::Tab(tab(2)))
        }
    );
}

#[test]
fn a_double_click_names_the_tab_or_the_header() {
    let pane = pane(1);
    for (hit, target) in [
        (Hit::Tabs(TabHit::Tab(tab(2))), Target::Tab(tab(2))),
        (Hit::Header(pane), Target::Pane(pane)),
    ] {
        let mut presses = Presses::default();
        let mut double =
            |button, hit, time, x| presses.press(DOUBLE, button, hit, (time, x, 8)).double;
        assert_eq!(double(LEFT, hit, 100, 10), None);
        assert_eq!(double(LEFT, hit, 600, 12), Some(target));
        // The third press is a first one again.
        assert_eq!(double(LEFT, hit, 700, 12), None);
        // Too late, too far, or with another press between.
        assert_eq!(double(LEFT, hit, 1_201, 12), None);
        assert_eq!(double(LEFT, hit, 1_300, 20), None);
        assert_eq!(double(MouseButton::Middle, hit, 1_350, 20), None);
        assert_eq!(double(LEFT, hit, 1_400, 20), None);
        assert_eq!(double(LEFT, Hit::Pane(pane), 1_450, 20), None);
        assert_eq!(double(LEFT, hit, 1_500, 20), None);
    }
    // Two presses on different things are no double click, and the close mark
    // and the button for a new tab name nothing.
    let mut presses = Presses::default();
    for hit in [
        Hit::Tabs(TabHit::Tab(tab(1))),
        Hit::Header(pane),
        Hit::Tabs(TabHit::New),
        Hit::Tabs(TabHit::New),
        Hit::Tabs(TabHit::Close(tab(1))),
        Hit::Tabs(TabHit::Close(tab(1))),
    ] {
        let pressed = presses.press(DOUBLE, LEFT, hit, (0, 0, 0));
        assert_eq!(pressed, Pressed { hit, double: None });
    }
}

/// A drag over another window drops what that window says, whatever the layout
/// of its own has at those coordinates.
#[test]
fn a_header_over_another_window_is_dropped_as_that_window_says() {
    let solved = layout();
    let there = DropTarget::Beside(pane(9), Side::Left);
    // Over pane 2 of this window by the numbers, over another window by sight.
    let mut away = within(&solved, 2, 10, 50);
    away.over = Over::Away(Some(there));
    let mut mouse = ChromeMouse::default();
    mouse.press(LEFT, header_of(&solved, 1), shown(&solved));
    assert!(mouse.holds_header() && !mouse.drags_header());
    let aim = Some(Act::Aim(pane(1), Some(there)));
    assert_eq!(mouse.motion(away, true, shown(&solved)), aim);
    assert!(mouse.drags_header());
    // The same target: nothing to draw.
    assert_eq!(mouse.motion(away, true, shown(&solved)), Some(Act::Nothing));
    let act = mouse.release(LEFT, away, shown(&solved));
    assert_eq!(
        act,
        Some(Act::Drop {
            pane: pane(1),
            onto: there,
        })
    );

    // Over nothing there, or over another program: the outline goes, and a
    // release drops nothing.
    let mut mouse = ChromeMouse::default();
    mouse.press(LEFT, header_of(&solved, 1), shown(&solved));
    mouse.motion(away, true, shown(&solved));
    away.over = Over::Away(None);
    let gone = Some(Act::Aim(pane(1), None));
    assert_eq!(mouse.motion(away, true, shown(&solved)), gone);
    assert_eq!(
        mouse.release(LEFT, away, shown(&solved)),
        Some(Act::Nothing)
    );

    // A pane that is not shown any more goes nowhere, here or there.
    let mut mouse = ChromeMouse::default();
    mouse.press(LEFT, header_of(&solved, 1), shown(&solved));
    away.over = Over::Away(Some(there));
    let other_tab = Shown {
        tab: tab(2),
        ..shown(&solved)
    };
    assert_eq!(mouse.motion(away, true, other_tab), Some(Act::Nothing));
}

#[test]
fn a_point_of_another_window_means_a_pane_a_tab_or_a_new_tab() {
    let solved = layout();
    let window = WindowId::new(7).expect("not zero");
    let at = |spot: Spot| arrival(window, spot.hit, &solved.panes, (spot.x, spot.y));
    // Every pane can be dropped on, as the dragged one is not among them.
    assert_eq!(
        at(within(&solved, 1, 2, 50)),
        Some(DropTarget::Beside(pane(1), Side::Left))
    );
    assert_eq!(
        at(within(&solved, 2, 50, 95)),
        Some(DropTarget::Beside(pane(2), Side::Down))
    );
    assert_eq!(
        at(within(&solved, 3, 50, 50)),
        Some(DropTarget::Swap(pane(3)))
    );
    // Any tab, also the one shown there, and its close mark.
    for hit in [TabHit::Tab(tab(4)), TabHit::Close(tab(4))] {
        assert_eq!(at(on_bar(hit)), Some(DropTarget::Tab(tab(4))));
    }
    for hit in [TabHit::New, TabHit::Empty, TabHit::Menu] {
        assert_eq!(at(on_bar(hit)), Some(DropTarget::NewTab(window)));
    }
    assert_eq!(at(spot(-5, 40, Hit::Nothing)), None);
    assert_eq!(at(spot(4000, 40, Hit::Nothing)), None);
}
