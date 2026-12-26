//! The mouse tokens of `dev workspace` that are not about the cells of a pane:
//! a click on the tab bar, a header dragged, a divider dragged. Each becomes the
//! mouse messages a hand would make, at the places the window has these things,
//! and from there travels the way real ones do.

use t3k_core::input::{Mods, MouseButton};
use t3k_core::model::{PaneId, Rect, Side, TabId};

use super::script::{DropPlace, WorkspaceStep};
use crate::app::App;
use crate::app::event::{InputEvent, MouseInput, MouseKind};
use crate::frame::chrome::TabHit;

const LEFT: MouseButton = MouseButton::Left;
const MIDDLE: MouseButton = MouseButton::Middle;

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

/// The token of a step that [`events`] knows, for the report.
pub fn token(step: &WorkspaceStep) -> Option<String> {
    Some(match *step {
        WorkspaceStep::TabClick { tab, .. } => format!("tabclick:{tab}"),
        WorkspaceStep::TabClose { tab, .. } => format!("tabclose:{tab}"),
        WorkspaceStep::TabNew { .. } => "tabnew".to_owned(),
        WorkspaceStep::HeaderDrag { from, onto, .. } => format!("headerdrag:{from}-{onto}"),
        WorkspaceStep::Divider { number, cells, .. } => format!("divider:{number}:{cells:+}"),
        WorkspaceStep::Input(_)
        | WorkspaceStep::Command(_)
        | WorkspaceStep::Window(_)
        | WorkspaceStep::Menu(_)
        | WorkspaceStep::Choose(_)
        | WorkspaceStep::CloseWindow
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
            // Only the active tab has a close mark; the others are closed with
            // the middle button.
            match app.bar_area(&[TabHit::Close(id)]) {
                Some(mark) => Ok(click(centre(mark), time)),
                None => {
                    let at = on_bar(app, TabHit::Tab(id))?;
                    Ok(click_with(MIDDLE, at, time))
                }
            }
        }
        WorkspaceStep::TabNew { time } => Ok(click(on_bar(app, TabHit::New)?, time)),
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
        WorkspaceStep::Input(_)
        | WorkspaceStep::Command(_)
        | WorkspaceStep::Window(_)
        | WorkspaceStep::Menu(_)
        | WorkspaceStep::Choose(_)
        | WorkspaceStep::CloseWindow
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

    #[test]
    fn a_step_is_named_by_its_token() {
        let steps = super::super::script::parse_workspace(
            "tabclick:2 tabclose:1 tabnew headerdrag:0-1@left divider:2:+3 divider:1:-1 tab:1",
        )
        .expect("a script");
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
