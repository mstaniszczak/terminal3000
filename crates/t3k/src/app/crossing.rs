//! A pane header dragged out of its window into another one of the program:
//! which window a point of the screen means, and what of that window.
//!
//! The window that was pressed holds the mouse, so every message of the drag is
//! its own, in the coordinates of its client area. The system says which window
//! is on top at that point of the screen and where the point is in it; neither
//! is worked out from cells or scaling, so monitors that differ in scaling need
//! nothing more. [`Desktop`] stands for that part of the system.

use t3k_core::model::{TabId, WindowId};

use super::App;
use super::pointer::{DropTarget, Over, arrival};
use crate::platform::window;

/// A point of the screen or of a client area, in pixels.
type Point = (i32, i32);

/// What a drag asks the system about windows, each named by its handle as a
/// number.
pub trait Desktop {
    /// The window on top at a point of the screen, of whatever program.
    fn on_top(&self, screen: Point) -> Option<isize>;
    /// Where a point of the client area of `window` is on the screen.
    fn to_screen(&self, window: isize, client: Point) -> Point;
    /// The point of the client area of `window` that a point of the screen is;
    /// `None` outside that area.
    fn to_client(&self, window: isize, screen: Point) -> Option<Point>;
}

/// A window of the program, as a drag asks about it.
#[derive(Debug, Clone, Copy)]
pub struct Own {
    pub id: WindowId,
    pub handle: isize,
    /// It is going away and takes nothing any more.
    pub closed: bool,
}

/// What of the program a drag is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Under {
    /// The window that was pressed.
    Home,
    /// Another window, and where in its client area.
    There(WindowId, Point),
    /// No window of the program.
    Nothing,
}

/// What the pointer of a drag is over, at `at` in the client area of the window
/// `home`, which holds the mouse; `released` says that the button has just gone
/// up. With one window the moves ask the system nothing, as there is nothing to
/// tell apart. The release asks even then: the window of another program may
/// cover this one, and what is covered takes no drop.
pub fn under_drag(
    desktop: &impl Desktop,
    windows: impl Iterator<Item = Own> + Clone,
    home: (WindowId, isize),
    at: Point,
    released: bool,
) -> Under {
    let open = windows.filter(|window| !window.closed);
    if !released && open.clone().nth(1).is_none() {
        return Under::Home;
    }
    let ours = open.map(|window| (window.id, window.handle));
    match window_under(desktop, ours, home.1, at) {
        Some((id, _)) if id == home.0 => Under::Home,
        Some((id, there)) => Under::There(id, there),
        None => Under::Nothing,
    }
}

/// The window among `ours` that the pointer is over, and where in its client
/// area, when it is at `at` in the client area of the window `from`. `None`
/// over the window of another program, over a title bar or a frame, and where
/// there is no window.
pub fn window_under(
    desktop: &impl Desktop,
    mut ours: impl Iterator<Item = (WindowId, isize)>,
    from: isize,
    at: Point,
) -> Option<(WindowId, Point)> {
    let screen = desktop.to_screen(from, at);
    let top = desktop.on_top(screen)?;
    let (id, window) = ours.find(|&(_, window)| window == top)?;
    Some((id, desktop.to_client(window, screen)?))
}

/// What the developer driver says is on top where its scripted pointer is: its
/// windows are never activated and may lie under anything. Only the order of
/// the windows is replaced; where a point lies in a window is still asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerOn {
    /// The window that was pressed.
    Source,
    Window(WindowId),
    /// No window of the program.
    Nothing,
}

/// The windows as the system has them.
struct System {
    /// What the driver says is on top, in place of the system's answer.
    stand_in: Option<Option<isize>>,
}

impl Desktop for System {
    fn on_top(&self, screen: Point) -> Option<isize> {
        self.stand_in.unwrap_or_else(|| window::window_at(screen))
    }

    fn to_screen(&self, window: isize, client: Point) -> Point {
        window::screen_point_of(window, client)
    }

    fn to_client(&self, window: isize, screen: Point) -> Option<Point> {
        window::client_point_within(window, screen)
    }
}

impl App {
    /// Says from now on what is on top at the pointer, see [`PointerOn`].
    pub fn script_pointer(&mut self, on: PointerOn) {
        self.pointer_on = Some(on);
    }

    /// Which window a held header is over, with the pointer at a point of the
    /// window being served, which holds the mouse; `released` as for
    /// [`under_drag`].
    pub(super) fn header_over(&mut self, x: i32, y: i32, released: bool) -> Over {
        let handle = |window: &window::Window| window.hwnd().0 as isize;
        let from = handle(&self.win.window);
        let windows = || {
            self.win.iter().map(|window| Own {
                id: window.id,
                handle: handle(&window.window),
                closed: window.closed,
            })
        };
        let stand_in = self.pointer_on.map(|on| match on {
            PointerOn::Source => Some(from),
            PointerOn::Window(id) => windows()
                .find(|window| window.id == id)
                .map(|window| window.handle),
            PointerOn::Nothing => None,
        });
        let system = System { stand_in };
        let home = (self.win.id, from);
        match under_drag(&system, windows(), home, (x, y), released) {
            Under::Home => Over::Home,
            Under::There(id, (x, y)) => Over::Away(
                self.in_window(id, |app| app.arrival_at(x, y))
                    .unwrap_or_default(),
            ),
            Under::Nothing => Over::Away(None),
        }
    }

    /// What a header from another window would be dropped on at a point of
    /// the window being served.
    fn arrival_at(&mut self, x: i32, y: i32) -> Option<DropTarget> {
        // The bar is hit as it was written last.
        self.refresh_chrome();
        let hit = self.win.hit(x, y);
        arrival(self.win.id, hit, &self.win.solved.panes, (x, y))
    }

    /// The window in which `onto` is.
    pub(super) fn window_of_target(&self, onto: DropTarget) -> Option<WindowId> {
        let of_tab = |tab: TabId| {
            let mut windows = self.workspace.windows().iter();
            let window = windows.find(|window| window.tabs.iter().any(|own| own.id == tab));
            window.map(|window| window.id)
        };
        match onto {
            DropTarget::Swap(pane) | DropTarget::Beside(pane, _) => {
                self.workspace.locate(pane).map(|(window, _)| window)
            }
            DropTarget::Tab(tab) => of_tab(tab),
            DropTarget::NewTab(window) => self.workspace.window(window).map(|window| window.id),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// Windows with their client areas in screen coordinates, the topmost
    /// first. A window may map its points by any rule of the system; here one
    /// of them is scaled, as on a monitor of another scaling.
    struct Stand {
        /// Handle, left, top, width, height, and screen pixels per point of the
        /// client area.
        order: Vec<(isize, i32, i32, i32, i32, i32)>,
    }

    impl Stand {
        fn of(&self, window: isize) -> (isize, i32, i32, i32, i32, i32) {
            *self
                .order
                .iter()
                .find(|entry| entry.0 == window)
                .expect("a window")
        }
    }

    impl Desktop for Stand {
        fn on_top(&self, (x, y): Point) -> Option<isize> {
            // A frame of 10 pixels around the client area is part of a window.
            self.order
                .iter()
                .find(|&&(_, left, top, width, height, _)| {
                    (left - 10..left + width + 10).contains(&x)
                        && (top - 10..top + height + 10).contains(&y)
                })
                .map(|entry| entry.0)
        }

        fn to_screen(&self, window: isize, (x, y): Point) -> Point {
            let (_, left, top, _, _, scale) = self.of(window);
            (left + x * scale, top + y * scale)
        }

        fn to_client(&self, window: isize, (x, y): Point) -> Option<Point> {
            let (_, left, top, width, height, scale) = self.of(window);
            let inside = (left..left + width).contains(&x) && (top..top + height).contains(&y);
            inside.then(|| ((x - left) / scale, (y - top) / scale))
        }
    }

    fn id(number: u32) -> WindowId {
        WindowId::new(number).expect("not zero")
    }

    #[test]
    fn the_topmost_window_at_the_point_of_the_screen_is_the_one() {
        // A window of another program (9) lies over a part of the second.
        let stand = Stand {
            order: vec![
                (9, 1100, 0, 200, 200, 1),
                (1, 0, 0, 800, 600, 1),
                (2, 700, 100, 800, 600, 2),
            ],
        };
        let ours = [(id(1), 1), (id(2), 2)];
        let under = |at| window_under(&stand, ours.into_iter(), 1, at);
        assert_eq!(under((5, 6)), Some((id(1), (5, 6))));
        // Where both lie, the one on top.
        assert_eq!(under((750, 300)), Some((id(1), (750, 300))));
        // Past the first, in the client area of the second by its own mapping.
        assert_eq!(under((900, 300)), Some((id(2), (100, 100))));
        // Negative: the pointer left the source to the left, or above.
        assert_eq!(under((-500, 300)), None);
        // Another program is on top there.
        assert_eq!(under((1150, 150)), None);
        // The frame of a window is no place to drop on.
        assert_eq!(under((805, 50)), None);
        assert_eq!(under((2000, 2000)), None);
    }

    /// The pointer is measured in the window that holds the mouse, whichever
    /// that is.
    #[test]
    fn the_point_is_taken_from_the_window_that_holds_the_mouse() {
        let stand = Stand {
            order: vec![(1, 0, 0, 800, 600, 1), (2, 1000, 0, 800, 600, 2)],
        };
        let ours = [(id(1), 1), (id(2), 2)];
        // Point (-300, 10) of the second window is (400, 20) on the screen.
        let under = window_under(&stand, ours.into_iter(), 2, (-300, 10));
        assert_eq!(under, Some((id(1), (400, 20))));
        // A window that is not of the program any more is not one of ours.
        let under = window_under(&stand, ours.into_iter().skip(1), 2, (-300, 10));
        assert_eq!(under, None);
    }

    /// Counts what it is asked of what lies on top.
    struct Asked {
        stand: Stand,
        times: Cell<u32>,
    }

    impl Desktop for Asked {
        fn on_top(&self, screen: Point) -> Option<isize> {
            self.times.set(self.times.get() + 1);
            self.stand.on_top(screen)
        }

        fn to_screen(&self, window: isize, client: Point) -> Point {
            self.stand.to_screen(window, client)
        }

        fn to_client(&self, window: isize, screen: Point) -> Option<Point> {
            self.stand.to_client(window, screen)
        }
    }

    fn own(number: u32, closed: bool) -> Own {
        Own {
            id: id(number),
            handle: isize::try_from(number).expect("small"),
            closed,
        }
    }

    #[test]
    fn with_one_window_only_the_release_asks_what_is_on_top() {
        // A window of another program (9) lies over a part of the only one.
        let desktop = Asked {
            stand: Stand {
                order: vec![(9, 100, 100, 50, 50, 1), (1, 0, 0, 800, 600, 1)],
            },
            times: Cell::new(0),
        };
        let under = |windows: &[Own], at, released| {
            under_drag(&desktop, windows.iter().copied(), (id(1), 1), at, released)
        };
        // A window that is closed is not a second one.
        for windows in [vec![own(1, false)], vec![own(1, false), own(2, true)]] {
            desktop.times.set(0);
            assert_eq!(under(&windows, (120, 120), false), Under::Home);
            assert_eq!(under(&windows, (5, 5), false), Under::Home);
            assert_eq!(desktop.times.get(), 0, "a move asked");
            assert_eq!(under(&windows, (5, 5), true), Under::Home);
            // As with a second window: what is covered takes no drop.
            assert_eq!(under(&windows, (120, 120), true), Under::Nothing);
            assert_eq!(desktop.times.get(), 2);
        }
    }

    #[test]
    fn a_closed_window_is_never_a_target() {
        // The closed one is still there to the system, and on top.
        let desktop = Stand {
            order: vec![
                (2, 0, 0, 100, 100, 1),
                (1, 0, 0, 800, 600, 1),
                (3, 900, 0, 800, 600, 1),
            ],
        };
        let under = |closed, at| {
            let windows = [own(1, false), own(2, closed), own(3, false)];
            under_drag(&desktop, windows.into_iter(), (id(1), 1), at, false)
        };
        assert_eq!(under(false, (50, 50)), Under::There(id(2), (50, 50)));
        assert_eq!(under(true, (50, 50)), Under::Nothing);
        assert_eq!(under(true, (950, 50)), Under::There(id(3), (50, 50)));
    }
}
