//! The mouse tokens of `dev workspace` that are not about the cells of a pane:
//! a click on the tab bar, a header dragged, a divider dragged, a drag taken
//! into another window. Each becomes the mouse messages a hand would make, at
//! the places the window has these things, and from there travels the way real
//! ones do.

use t3k_core::input::{Mods, MouseButton};
use t3k_core::model::{PaneId, Rect, Side, TabId, WindowId};

use super::script::{ChromePart, DropPlace, PointAct, Pointer, WorkspaceStep};
use crate::app::event::{InputEvent, MouseInput, MouseKind};
use crate::app::{App, PointerOn};
use crate::frame::chrome::TabHit;
use crate::frame::grid::LINE;
use crate::platform::input;

const LEFT: MouseButton = MouseButton::Left;
const MIDDLE: MouseButton = MouseButton::Middle;
const RIGHT: MouseButton = MouseButton::Right;

fn mouse(kind: MouseKind, (x, y): (i32, i32), time: u32) -> InputEvent {
    InputEvent::Mouse(MouseInput {
        kind,
        x,
        y,
        mods: Mods::default(),
        time,
    })
}

fn signed(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn centre(rect: Rect) -> (i32, i32) {
    (
        signed(rect.x.saturating_add(rect.width / 2)),
        signed(rect.y.saturating_add(rect.height / 2)),
    )
}

/// Where in a pane at `rect` a header is let go: the middle, or an eighth in
/// from the edge.
fn drop_point(rect: Rect, place: DropPlace) -> (i32, i32) {
    let (x, y) = centre(rect);
    let near = |start: u32, length: u32| signed(start.saturating_add(length / 8));
    let far = |start: u32, length: u32| {
        let last = start.saturating_add(length).saturating_sub(1);
        signed(last.saturating_sub(length / 8))
    };
    match place {
        DropPlace::Center => (x, y),
        DropPlace::Edge(Side::Left) => (near(rect.x, rect.width), y),
        DropPlace::Edge(Side::Right) => (far(rect.x, rect.width), y),
        DropPlace::Edge(Side::Up) => (x, near(rect.y, rect.height)),
        DropPlace::Edge(Side::Down) => (x, far(rect.y, rect.height)),
    }
}

fn click_with(button: MouseButton, at: (i32, i32), time: u32) -> Vec<InputEvent> {
    vec![
        mouse(MouseKind::Down(button), at, time),
        mouse(MouseKind::Up(button), at, time),
    ]
}

fn click(at: (i32, i32), time: u32) -> Vec<InputEvent> {
    click_with(LEFT, at, time)
}

/// The tab at `number` of the bar, counted from 1.
fn tab(app: &App, number: usize) -> Result<TabId, String> {
    app.workspace()
        .window(app.window_id())
        .zip(number.checked_sub(1))
        .and_then(|(window, at)| window.tabs.get(at))
        .map(|tab| tab.id)
        .ok_or_else(|| format!("there is no tab {number}"))
}

fn on_bar(app: &mut App, hit: TabHit) -> Result<(i32, i32), String> {
    app.bar_area(&[hit])
        .map(centre)
        .ok_or_else(|| "it is not in view in a tab bar".to_owned())
}

/// The pane shown at `place` of the reading order, with its header and all of
/// it.
fn shown_pane(app: &App, place: usize) -> Result<(PaneId, Option<Rect>, Rect), String> {
    let window = app.workspace().window(app.window_id());
    let shown = window
        .and_then(|window| window.tabs.iter().find(|tab| tab.id == window.active))
        .into_iter()
        .flat_map(|tab| tab.tree.panes())
        .filter(|&id| app.record(id).is_some_and(|record| record.visible))
        .nth(place);
    let (id, record) = shown
        .and_then(|id| Some((id, app.record(id)?)))
        .ok_or_else(|| format!("there is no pane {place}"))?;
    let body = record.info.screen.frame().rect;
    let header = record.header.map(|(rect, _)| rect);
    let all = header.map_or(body, |header| Rect {
        height: header.height.saturating_add(body.height),
        ..header
    });
    Ok((id, header, all))
}

/// The middle of the row `row` above the cells of a pane, -1 being the nearest:
/// its header, if it has one, then the tab bar, if that comes next, and then
/// rows as high as those of the cells.
fn row_above(row: i32, cell: u32, body: Rect, header: Option<Rect>, bar: Option<Rect>) -> i32 {
    let mut up = row.saturating_neg();
    let mut top = body.y;
    let next = bar.filter(|bar| {
        let above = header.map_or(body.y, |header| header.y);
        above <= bar.y.saturating_add(bar.height + LINE)
    });
    for part in [header, next].into_iter().flatten() {
        if up == 1 {
            return centre(part).1;
        }
        up -= 1;
        top = part.y;
    }
    signed(top)
        .saturating_sub(up.saturating_mul(signed(cell)))
        .saturating_add(signed(cell / 2))
}

/// The message of a pointer over the cells of the pane at `place` of the reading
/// order, or over what is above it.
pub fn over_pane(app: &App, place: usize, pointer: &Pointer) -> Result<InputEvent, String> {
    let cell = app.cell();
    let origin = app
        .pane(place)
        .map(|info| info.screen.frame().rect)
        .ok_or("--keys: there is no such pane")?;
    let mut event = pointer.event(cell.width, cell.height);
    if let InputEvent::Mouse(mouse) = &mut event {
        mouse.x = mouse.x.saturating_add(signed(origin.x));
        mouse.y = mouse.y.saturating_add(signed(origin.y));
        if pointer.row < 0 {
            let header = shown_pane(app, place)
                .ok()
                .and_then(|(_, header, _)| header);
            let bar = app.tab_bar().map(|bar| bar.rect);
            mouse.y = row_above(pointer.row, cell.height, origin, header, bar);
            // Over cells the half of a cell matters, here the middle is meant.
            let left = pointer.col.saturating_mul(signed(cell.width));
            mouse.x = signed(origin.x)
                .saturating_add(left)
                .saturating_add(signed(cell.width / 2));
        }
    }
    Ok(event)
}

/// The message of a drag whose pointer is at the cell of the pane `there` of
/// another window, for the window being served, which holds the mouse, and what
/// is on top at that point. Without `there` no window of the program is, and the
/// cell is one of the pane at `place` of the window being served.
pub fn across(
    app: &mut App,
    place: usize,
    pointer: &Pointer,
    there: Option<(WindowId, usize)>,
) -> Result<(InputEvent, PointerOn), String> {
    let Some((window, pane)) = there else {
        return Ok((over_pane(app, place, pointer)?, PointerOn::Nothing));
    };
    let found = app.in_window(window, |app| {
        app.refresh_chrome();
        let event = over_pane(app, pane, pointer)?;
        Ok::<_, String>((event, app.window()))
    });
    let (mut event, over) = found.ok_or_else(|| format!("there is no window {window}"))??;
    let held = app.window();
    if let InputEvent::Mouse(mouse) = &mut event {
        let (x, y) = over.screen_point(mouse.x, mouse.y);
        (mouse.x, mouse.y) = input::to_client(held.hwnd(), x, y);
    }
    Ok((event, PointerOn::Window(window)))
}

/// The token of a step that [`events`] knows, for the report.
pub fn token(step: &WorkspaceStep) -> Option<String> {
    Some(match *step {
        WorkspaceStep::TabClick { tab, .. } => format!("tabclick:{tab}"),
        WorkspaceStep::TabClose { tab, .. } => format!("tabclose:{tab}"),
        WorkspaceStep::TabNew { .. } => "tabnew".to_owned(),
        WorkspaceStep::Find { part, .. } => format!("find:{part:?}").to_lowercase(),
        WorkspaceStep::HeaderDrag { from, onto, .. } => format!("headerdrag:{from}-{onto}"),
        WorkspaceStep::Point { at, act, .. } => match (at, act) {
            (ChromePart::Tab(tab), PointAct::DoubleClick) => format!("tabdbl:{tab}"),
            (ChromePart::Tab(tab), PointAct::RightClick) => format!("tabright:{tab}"),
            (ChromePart::Tab(tab), PointAct::Hover) => format!("tabhover:{tab}"),
            (ChromePart::Close(tab), _) => format!("closehover:{tab}"),
            (ChromePart::Header(pane), PointAct::RightClick) => format!("headerright:{pane}"),
            (ChromePart::Header(pane), _) => format!("headerdbl:{pane}"),
        },
        WorkspaceStep::Leave => "leave".to_owned(),
        WorkspaceStep::Divider { number, cells, .. } => format!("divider:{number}:{cells:+}"),
        WorkspaceStep::Across { pointer, there } => {
            let part = match pointer.kind {
                MouseKind::Down(_) => "press",
                MouseKind::Up(_) => "release",
                MouseKind::Move | MouseKind::Wheel { .. } => "move",
            };
            let place = there.map_or_else(
                || "none".to_owned(),
                |(window, pane)| format!("{window}.{pane}"),
            );
            format!("{part}:{},{}@{place}", pointer.col, pointer.row)
        }
        WorkspaceStep::Input(_)
        | WorkspaceStep::Drag { .. }
        | WorkspaceStep::DragLeave
        | WorkspaceStep::Command(_)
        | WorkspaceStep::Window(_)
        | WorkspaceStep::Menu(_)
        | WorkspaceStep::Choose(_)
        | WorkspaceStep::CloseWindow
        | WorkspaceStep::EndSession(_)
        | WorkspaceStep::Minimise(_)
        | WorkspaceStep::Served(_)
        | WorkspaceStep::Events(_)
        | WorkspaceStep::Asked
        | WorkspaceStep::CopyOffered
        | WorkspaceStep::SendOffered
        | WorkspaceStep::Sending(_)
        | WorkspaceStep::Sent
        | WorkspaceStep::SendWait(_)
        | WorkspaceStep::SlowLook(_)
        | WorkspaceStep::Alert { .. }
        | WorkspaceStep::Ticks(_)
        | WorkspaceStep::Prompted(_)
        | WorkspaceStep::Noticed(_)
        | WorkspaceStep::Exited
        | WorkspaceStep::TextShown(_)
        | WorkspaceStep::Quit
        | WorkspaceStep::Tab(_) => return None,
    })
}

/// The mouse messages of a step that has a [`token`].
pub fn events(step: &WorkspaceStep, app: &mut App) -> Result<Vec<InputEvent>, String> {
    app.refresh_chrome();
    match *step {
        WorkspaceStep::TabClick { tab: number, time } => {
            let hit = TabHit::Tab(tab(app, number)?);
            Ok(click(on_bar(app, hit)?, time))
        }
        WorkspaceStep::TabClose { tab: number, time } => {
            let id = tab(app, number)?;
            // A narrow tab has a close mark only while it is the active one;
            // the others are closed with the middle button.
            match app.bar_area(&[TabHit::Close(id)]) {
                Some(mark) => Ok(click(centre(mark), time)),
                None => {
                    let at = on_bar(app, TabHit::Tab(id))?;
                    Ok(click_with(MIDDLE, at, time))
                }
            }
        }
        WorkspaceStep::TabNew { time } => Ok(click(on_bar(app, TabHit::New)?, time)),
        WorkspaceStep::Find { part, time } => {
            let area = app
                .find_area(part)
                .ok_or("the focused pane shows no search bar")?;
            Ok(click(centre(area), time))
        }
        WorkspaceStep::HeaderDrag {
            from,
            onto,
            place,
            time,
        } => {
            let (_, header, _) = shown_pane(app, from)?;
            let start = centre(header.ok_or_else(|| format!("pane {from} has no header"))?);
            let (_, _, target) = shown_pane(app, onto)?;
            let end = drop_point(target, place);
            let halfway = (start.0.midpoint(end.0), start.1.midpoint(end.1));
            Ok(vec![
                mouse(MouseKind::Down(LEFT), start, time),
                mouse(MouseKind::Move, halfway, time),
                mouse(MouseKind::Move, end, time),
                mouse(MouseKind::Up(LEFT), end, time),
            ])
        }
        WorkspaceStep::Point { at, act, time } => {
            let place = match at {
                ChromePart::Tab(number) => {
                    let hit = TabHit::Tab(tab(app, number)?);
                    on_bar(app, hit)?
                }
                ChromePart::Close(number) => {
                    let hit = TabHit::Close(tab(app, number)?);
                    on_bar(app, hit)?
                }
                ChromePart::Header(pane) => {
                    let (_, header, _) = shown_pane(app, pane)?;
                    centre(header.ok_or_else(|| format!("pane {pane} has no header"))?)
                }
            };
            Ok(match act {
                PointAct::DoubleClick => [click(place, time), click(place, time)].concat(),
                PointAct::RightClick => click_with(RIGHT, place, time),
                PointAct::Hover => vec![mouse(MouseKind::Move, place, time)],
            })
        }
        WorkspaceStep::Leave => Ok(vec![InputEvent::PointerLeft]),
        // A move for each cell, so that each is drawn.
        WorkspaceStep::Divider {
            number,
            cells,
            time,
        } => {
            let line = *number
                .checked_sub(1)
                .and_then(|at| app.dividers().get(at))
                .ok_or_else(|| format!("there is no divider {number}"))?;
            let cell = app.cell();
            let (mut x, mut y) = centre(line.rect);
            let (step_x, step_y) = match line.axis {
                t3k_core::model::Axis::Row => (signed(cell.width) * cells.signum(), 0),
                t3k_core::model::Axis::Column => (0, signed(cell.height) * cells.signum()),
            };
            let mut events = vec![mouse(MouseKind::Down(LEFT), (x, y), time)];
            for _ in 0..cells.unsigned_abs() {
                x = x.saturating_add(step_x);
                y = y.saturating_add(step_y);
                events.push(mouse(MouseKind::Move, (x, y), time));
            }
            events.push(mouse(MouseKind::Up(LEFT), (x, y), time));
            Ok(events)
        }
        // It comes with what is on top, see [`across`].
        WorkspaceStep::Across { .. }
        | WorkspaceStep::Input(_)
        | WorkspaceStep::Drag { .. }
        | WorkspaceStep::DragLeave
        | WorkspaceStep::Command(_)
        | WorkspaceStep::Window(_)
        | WorkspaceStep::Menu(_)
        | WorkspaceStep::Choose(_)
        | WorkspaceStep::CloseWindow
        | WorkspaceStep::EndSession(_)
        | WorkspaceStep::Minimise(_)
        | WorkspaceStep::Served(_)
        | WorkspaceStep::Events(_)
        | WorkspaceStep::Asked
        | WorkspaceStep::CopyOffered
        | WorkspaceStep::SendOffered
        | WorkspaceStep::Sending(_)
        | WorkspaceStep::Sent
        | WorkspaceStep::SendWait(_)
        | WorkspaceStep::SlowLook(_)
        | WorkspaceStep::Alert { .. }
        | WorkspaceStep::Ticks(_)
        | WorkspaceStep::Prompted(_)
        | WorkspaceStep::Noticed(_)
        | WorkspaceStep::Exited
        | WorkspaceStep::TextShown(_)
        | WorkspaceStep::Quit
        | WorkspaceStep::Tab(_) => Ok(Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_is_dropped_an_eighth_in_from_an_edge_or_in_the_middle() {
        let rect = Rect {
            x: 100,
            y: 40,
            width: 80,
            height: 40,
        };
        let at = |place| drop_point(rect, place);
        assert_eq!(at(DropPlace::Center), (140, 60));
        assert_eq!(at(DropPlace::Edge(Side::Left)), (110, 60));
        assert_eq!(at(DropPlace::Edge(Side::Right)), (169, 60));
        assert_eq!(at(DropPlace::Edge(Side::Up)), (140, 45));
        assert_eq!(at(DropPlace::Edge(Side::Down)), (140, 74));
    }

    /// A bar of 30 pixels, a line, a header of 22, and cells of 18; and a pane
    /// below that one.
    #[test]
    fn rows_above_a_pane_are_its_header_and_the_bar() {
        let rect = |y, height| Rect {
            x: 1,
            y,
            width: 200,
            height,
        };
        let bar = Some(rect(0, 30));
        let top = |row| row_above(row, 18, rect(53, 90), Some(rect(31, 22)), bar);
        assert_eq!([top(-1), top(-2), top(-3)], [42, 15, -9]);
        let low = |row| row_above(row, 18, rect(166, 90), Some(rect(144, 22)), bar);
        assert_eq!([low(-1), low(-2), low(-3)], [155, 135, 117]);
        // Without headers, and without a bar.
        let bare = |row, bar| row_above(row, 18, rect(30, 90), None, bar);
        assert_eq!([bare(-1, bar), bare(-2, bar)], [15, -9]);
        assert_eq!(bare(-1, None), 21);
    }

    #[test]
    fn a_step_is_named_by_its_token() {
        let across = "press:0,-1@w2.0 move:-3,8@w12.63 release:4,5@none";
        for (step, name) in super::super::script::parse_workspace(across)
            .expect("a script")
            .iter()
            .zip(across.split(' '))
        {
            assert_eq!(token(step).as_deref(), Some(name));
        }
        let steps = super::super::script::parse_workspace(
            "tabclick:2 tabclose:1 tabnew headerdrag:0-1@left divider:2:+3 divider:1:-1 tab:1",
        )
        .expect("a script");
        let points = "tabdbl:1 tabright:2 tabhover:3 closehover:1 headerdbl:0 headerright:2 leave";
        for (step, name) in super::super::script::parse_workspace(points)
            .expect("a script")
            .iter()
            .zip(points.split(' '))
        {
            assert_eq!(token(step).as_deref(), Some(name));
        }
        let tokens: Vec<Option<String>> = steps.iter().map(token).collect();
        let named = |text: &str| Some(text.to_owned());
        assert_eq!(
            tokens,
            [
                named("tabclick:2"),
                named("tabclose:1"),
                named("tabnew"),
                named("headerdrag:0-1"),
                named("divider:2:+3"),
                named("divider:1:-1"),
                None,
            ]
        );
    }
}
