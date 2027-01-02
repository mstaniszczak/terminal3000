//! Opens windows while the program runs. A window is made with all it needs to
//! draw before the model gets it, so that a failure leaves everything as it was.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::Instant;

use t3k_core::ShellCommand;
use t3k_core::command::{Command, State};
use t3k_core::model::{PaneId, WindowId};

use super::commands::{self, ChromeOptions};
use super::event::InputEvent;
use super::focus::{self, Focus};
use super::layouts::{CASCADE, Restored};
use super::panes::{grid_size, mode_of};
use super::requests::PaneLaunch;
use super::table::PaneTable;
use super::windows::AppWindow;
use super::{App, Arrangement, menus};
use crate::frame::geometry::CellMetrics;
use crate::frame::grid;
use crate::frame::terminal::packed;
use crate::platform::types::{DragInput, DropAnswer};
use crate::platform::window::Window;
use crate::render::shared::Surface;

/// How big a window opens.
#[derive(Debug, Clone, Copy)]
pub(super) struct Opening {
    pub(super) tabs: usize,
    /// Panes across and down in each tab.
    pub(super) shape: (u8, u8),
    /// Columns and rows of each pane.
    pub(super) cells: (u32, u32),
    /// Whether a pane that it opens with has a name.
    pub(super) named: bool,
}

impl Opening {
    /// The same for a window whose client area can be no larger than `room`:
    /// its panes have no more columns and rows than fit into it, and at least
    /// one of each.
    pub(super) fn within(
        self,
        room: (u32, u32),
        cell: CellMetrics,
        dpi: u32,
        arrangement: Arrangement,
        options: ChromeOptions,
    ) -> Self {
        let one = Self {
            cells: (1, 1),
            ..self
        };
        let one = one.size(cell, dpi, arrangement, options);
        let fit = |room: u32, one: u32, step: u32| 1 + room.saturating_sub(one) / step.max(1);
        // One column more is one in every pane across, and so for the rows.
        let (across, down) = (u32::from(self.shape.0), u32::from(self.shape.1));
        let cells = (
            self.cells.0.min(fit(room.0, one.0, across * cell.width)),
            self.cells.1.min(fit(room.1, one.1, down * cell.height)),
        );
        Self { cells, ..self }
    }

    /// The client size in which every pane gets its columns and rows.
    pub(super) fn size(
        self,
        cell: CellMetrics,
        dpi: u32,
        arrangement: Arrangement,
        options: ChromeOptions,
    ) -> (u32, u32) {
        let across_and_down = (u32::from(self.shape.0), u32::from(self.shape.1));
        match arrangement {
            Arrangement::Grid => grid::window_size(cell, across_and_down, self.cells),
            Arrangement::Model => {
                let tabs = self.tabs.max(1);
                let cell = (cell, dpi);
                commands::client_size(cell, across_and_down, self.cells, tabs, self.named, options)
            }
        }
    }
}

/// The client area a window has while it is not maximized; `None` for a
/// maximized one that was never seen otherwise.
fn unmaximized(maximized: bool, restored: Option<Restored>, now: Restored) -> Option<Restored> {
    if maximized { restored } else { Some(now) }
}

/// A window the model does not have yet, or has only just got.
pub(super) struct Made {
    // Declared first: the swap chain must go before its window.
    surface: Surface,
    window: Rc<Window>,
    id: WindowId,
}

impl Made {
    /// Which window of the model it is made for.
    pub(super) fn id(&self) -> WindowId {
        self.id
    }
}

/// Says how the items of the menu bar of `window` look. It is called from the
/// window procedure, as a menu opens.
pub(super) fn menu_state(
    app: Weak<RefCell<App>>,
    window: WindowId,
) -> Box<dyn FnMut(Command) -> Option<State>> {
    Box::new(move |command| {
        let app = app.upgrade()?;
        let mut app = app.try_borrow_mut().ok()?;
        app.in_window(window, |app| app.menu_state(command))
    })
}

/// Takes the drags of files over `window`. It is called from the window
/// procedure, as the system says where the drag is.
pub(super) fn drop_handler(
    app: Weak<RefCell<App>>,
    window: WindowId,
) -> Box<dyn FnMut(DragInput) -> DropAnswer> {
    Box::new(move |input| {
        let answer = app.upgrade().and_then(|app| {
            let mut app = app.try_borrow_mut().ok()?;
            app.in_window(window, |app| app.drag_input(input))
        });
        answer.unwrap_or(DropAnswer::None)
    })
}

impl App {
    /// Makes a window for the next identifier of the model, not shown yet, in
    /// which each pane has `cells` columns and rows, or as many as there is room
    /// for on the monitor the system puts it on.
    pub(super) fn make_window(
        &mut self,
        tabs: usize,
        shape: (u8, u8),
        cells: (u32, u32),
        named: bool,
    ) -> Result<Made, String> {
        let id = self.next_window()?;
        let opening = Opening {
            tabs,
            shape,
            cells,
            named,
        };
        let (arrangement, options) = (self.arrangement, self.chrome_options);
        let menu = arrangement == Arrangement::Model && self.prefs.menu_bar();
        self.build_window(id, None, |window, cell, dpi| {
            let room = window.client_room(menu)?;
            let opening = opening.within(room, cell, dpi, arrangement, options);
            Ok(opening.size(cell, dpi, arrangement, options))
        })
    }

    /// [`App::make_window`] for a window of one pane that is opened from the
    /// one being served: of its size in cells, on its monitor, and no larger
    /// than there is room for there.
    pub(super) fn make_window_from_this(&mut self, named: bool) -> Result<Made, String> {
        let id = self.next_window()?;
        let source = Rc::clone(&self.win.window);
        let menu = self.arrangement == Arrangement::Model && self.prefs.menu_bar();
        let room = source
            .client_room(menu)
            .map_err(|why| format!("opening a window failed: {why}"))?;
        let opening = Opening {
            tabs: 1,
            shape: (1, 1),
            cells: self.cells_to_open_with(),
            named,
        };
        let (arrangement, options) = (self.arrangement, self.chrome_options);
        self.build_window(id, Some((&source, CASCADE)), |_, cell, dpi| {
            let opening = opening.within(room, cell, dpi, arrangement, options);
            Ok(opening.size(cell, dpi, arrangement, options))
        })
    }

    /// The identifier that the next window of the model gets.
    fn next_window(&self) -> Result<WindowId, String> {
        self.workspace
            .next_window_id()
            .ok_or_else(|| "opening a window failed: there are no more identifiers".to_owned())
    }

    /// The columns and rows of the window being served while it is not
    /// maximized; those the program started with if that is not known.
    fn cells_to_open_with(&self) -> (u32, u32) {
        if self.arrangement == Arrangement::Grid {
            return self.cells;
        }
        let surface = &self.win.surface;
        let now = Restored {
            size: surface.size(),
            cell: surface.metrics(),
            dpi: surface.dpi(),
        };
        let Some(own) = unmaximized(self.win.maximized, self.win.restored, now) else {
            return self.cells;
        };
        let tabs = self.workspace.window(self.win.id);
        let tabs = tabs.map_or(1, |window| window.tabs.len());
        // The header over a pane that is alone is no part of its rows. Beside
        // others it counts only if a new pane would have one too.
        let header = match self.win.solved.panes.as_slice() {
            [only] => only.header.is_some(),
            _ => self.chrome_options.shows_headers(1, false),
        };
        commands::cells_in(
            own.size,
            (own.cell, own.dpi),
            tabs,
            header,
            self.chrome_options,
        )
    }

    /// Makes a window for the window `id` of the model, not shown yet, of the
    /// client size that `size` gives for it, its cells and its DPI. It opens on
    /// the monitor of the window of `beside`, moved by that many pixels if that
    /// is not where the system puts it, and as far inside of the screen as it
    /// fits.
    pub(super) fn build_window(
        &mut self,
        id: WindowId,
        beside: Option<(&Window, i32)>,
        size: impl FnOnce(&Window, CellMetrics, u32) -> Result<(u32, u32), String>,
    ) -> Result<Made, String> {
        let failed = |why: String| format!("opening a window failed: {why}");
        let window = Window::create_in(&self.class, self.options, &self.hub).map_err(failed)?;
        window.set_background(packed(self.prefs.palette().background));
        if self.pointer_ignored {
            window.ignore_pointer();
        }
        // Before it is measured: the monitor decides the DPI.
        if let Some((other, step)) = beside {
            window.move_to_monitor_of(other, step).map_err(failed)?;
        }
        let dpi = window.dpi().map_err(failed)?;
        let cell = self
            .engine
            .cell_at(dpi)
            .map_err(|e| failed(e.to_string()))?;
        // Before the size is set, which has to leave room for it.
        if self.arrangement == Arrangement::Model && self.prefs.menu_bar() {
            let bar = menus::bar(self.prefs.bindings()).map_err(failed)?;
            window.set_menu_bar(Some(bar)).map_err(failed)?;
        }
        let (width, height) = size(&window, cell, dpi).map_err(failed)?;
        window.set_client_size(width, height).map_err(failed)?;
        window.keep_on_screen().map_err(failed)?;
        let size = window.client_size().map_err(failed)?;
        let surface = self
            .engine
            .open(window.hwnd(), size, dpi)
            .map_err(|e| failed(e.to_string()))?;
        window.set_menu_state(menu_state(self.me.clone(), id));
        window.set_drop_handler(drop_handler(self.me.clone(), id));
        Ok(Made {
            surface,
            window: Rc::new(window),
            id,
        })
    }

    /// Lets go of a window that is not going to be shown.
    pub(super) fn discard_window(&mut self, made: Made) {
        let Made {
            surface, window, ..
        } = made;
        self.engine.close(surface);
        drop(window);
    }

    /// Takes over a window that the model has by now, and shows it, without
    /// activating it unless `activate`. Its panes are still to come.
    pub(super) fn add_window(&mut self, made: Made, activate: bool) {
        let Made {
            surface,
            window,
            id,
        } = made;
        let Some(focus) = commands::target(&self.workspace, id, None) else {
            return;
        };
        if activate {
            window.show();
        } else {
            window.show_in_background();
        }
        let panes = PaneTable::default();
        self.win
            .push(AppWindow::new(surface, window, id, panes, focus));
    }

    /// Opens another window at the start: `tabs` tabs, each a grid of `shape`
    /// panes, which run `shells`, tab by tab in reading order. The shells are
    /// launched when the window is on the screen.
    pub(super) fn open_another(
        &mut self,
        tabs: usize,
        shape: (u8, u8),
        shells: &[ShellCommand],
    ) -> Result<(), String> {
        let made = self.make_window(tabs, shape, self.cells, false)?;
        let (id, panes) =
            commands::open(&mut self.workspace, tabs, shape).map_err(|e| e.to_string())?;
        self.add_window(made, true);
        for (&pane, shell) in panes.iter().zip(shells) {
            self.prepare_pane(pane, PaneLaunch::shell(shell.clone()))?;
            self.launches.add(pane);
        }
        self.in_window(id, Self::arrange);
        Ok(())
    }

    /// Starts the pane that is new in the model, with the size it has in its
    /// window. A line to run is queued first, so that it is the first thing
    /// the shell reads.
    pub(super) fn start_pane(&mut self, pane: PaneId, launch: PaneLaunch) -> Result<(), String> {
        self.prepare_typed(pane, launch)?;
        if let Some(slot) = self.slot(pane) {
            slot.pane.launch();
        }
        Ok(())
    }

    /// [`App::start_pane`] without launching the shell.
    pub(super) fn prepare_typed(&mut self, pane: PaneId, launch: PaneLaunch) -> Result<(), String> {
        let line = launch.run.as_ref().map(|run| format!("{run}\r"));
        self.prepare_pane(pane, launch)?;
        let Some(slot) = self.slot(pane) else {
            return Ok(());
        };
        let typed = line.map_or(Ok(()), |line| slot.pane.write_input(line.as_bytes()));
        if let Err(error) = typed {
            let error = format!("the line to run was not typed: {error}");
            if let Some(window) = self.window_of(pane) {
                self.in_window(window, |app| app.show_error(pane, error));
            }
        }
        Ok(())
    }

    /// Makes a pane that is new in the model, with the size it has in its
    /// window; its shell is still to be launched.
    fn prepare_pane(&mut self, pane: PaneId, launch: PaneLaunch) -> Result<(), String> {
        let prepare = |app: &mut Self| {
            let body = commands::body_of(&app.workspace, pane, &app.geometry());
            let pixels = body.map_or((0, 0), |rect| (rect.width, rect.height));
            let grid = grid_size(app.win.surface.metrics(), pixels);
            app.host
                .prepare_launch(&mut app.win.panes, pane, launch, grid)
        };
        let window = self.workspace.locate(pane).map(|(window, _)| window);
        window
            .and_then(|window| self.in_window(window, prepare))
            .unwrap_or_else(|| Err(format!("pane {pane} has no window")))
    }

    /// Takes the panes that the model has put into another window over there,
    /// as they are: their programs and terminals do not notice.
    pub(super) fn follow_moves(&mut self) {
        let held = self.win.iter().flat_map(|window| {
            let panes = window.panes.all().iter();
            panes.map(|slot| (window.id, slot.id()))
        });
        for (pane, from, to) in commands::moved(&self.workspace, held) {
            let slot = self.in_window(from, |app| {
                app.let_go(pane);
                app.win.surface.invalidate();
                app.win.panes.remove(pane)
            });
            let Some(slot) = slot.flatten() else {
                continue;
            };
            let mut windows = self.win.iter_mut();
            match windows.find(|window| window.id == to) {
                Some(window) => {
                    // An identifier is in one table only.
                    let _ = window.panes.insert(pane, slot);
                }
                None => self.host.retire(slot),
            }
        }
    }

    /// Ends what is going on in a pane that is about to leave the window: a
    /// drag, a question about a paste and the focus.
    fn let_go(&mut self, pane: PaneId) {
        self.win.router.forget(pane);
        self.control_pane(pane, Some(InputEvent::CaptureLost), Instant::now());
        if let Some(slot) = self.win.panes.get_mut(pane) {
            slot.control.cancel_paste();
        }
        self.show_overlay(pane);
        if self.win.focus == pane {
            let from = self.win.focus_now();
            let to = Focus {
                window: false,
                ..from
            };
            let panes = &self.win.panes;
            let steps = focus::change(from, to, |id| mode_of(panes, id));
            self.do_focus_steps(steps);
        }
    }

    /// Lets go of the windows that have closed: the swap chain, then the window.
    /// Only the loop does this, never a modal loop that may be one of theirs.
    pub(super) fn drop_closed_windows(&mut self) {
        while let Some(gone) = self.win.take_closed(|window| window.closed) {
            self.engine.close(gone.surface);
        }
    }
}

#[cfg(test)]
mod tests {
    use t3k_core::settings::{PaneHeader, TabBar};

    use super::*;
    use crate::frame::geometry::{FontUnits, em_pixels};

    fn cell(dpi: u32) -> CellMetrics {
        let units = FontUnits {
            units_per_em: 2048,
            advance: 1200,
            ascent: 1900,
            descent: 480,
            line_gap: 0,
            underline_position: -200,
            underline_thickness: 100,
            strikeout_position: 600,
            strikeout_thickness: 100,
        };
        CellMetrics::new(units, em_pixels(11.0, dpi), dpi)
    }

    /// A window that is opened from another has its size in cells, whatever
    /// chrome either of them has.
    #[test]
    fn a_window_of_one_pane_gives_its_cells_to_the_next() {
        for dpi in [96, 144, 192] {
            let cell = cell(dpi);
            for tab_bar in [TabBar::Always, TabBar::Auto] {
                for pane_header in [PaneHeader::Auto, PaneHeader::Always, PaneHeader::Never] {
                    let options = ChromeOptions {
                        tab_bar,
                        pane_header,
                    };
                    for (tabs, named) in [(1, false), (3, false), (1, true)] {
                        let size = commands::client_size(
                            (cell, dpi),
                            (1, 1),
                            (100, 40),
                            tabs,
                            named,
                            options,
                        );
                        let header = options.shows_headers(1, named);
                        assert_eq!(
                            commands::cells_in(size, (cell, dpi), tabs, header, options),
                            (100, 40),
                            "{dpi} {options:?} {tabs} {named}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn pixels_beside_the_cells_are_left_out_and_there_is_always_one_cell() {
        let options = ChromeOptions {
            tab_bar: TabBar::Auto,
            pane_header: PaneHeader::Never,
        };
        let cell = cell(96);
        let cells = |size| commands::cells_in(size, (cell, 96), 1, false, options);
        let (width, height) = cell.client_size(80, 24);
        let more = (width + cell.width - 1, height + cell.height - 1);
        assert_eq!(cells(more), (80, 24));
        assert_eq!(cells((1, 1)), (1, 1));
    }

    #[test]
    fn a_window_is_no_larger_than_the_room_for_it() {
        let options = ChromeOptions {
            tab_bar: TabBar::Always,
            pane_header: PaneHeader::Always,
        };
        let opening = Opening {
            tabs: 1,
            shape: (1, 1),
            cells: (200, 90),
            named: false,
        };
        for dpi in [96, 144, 192] {
            let cell = cell(dpi);
            let size = |opening: Opening| opening.size(cell, dpi, Arrangement::Model, options);
            let within = |room| opening.within(room, cell, dpi, Arrangement::Model, options);
            let whole = size(opening);
            assert_eq!(within(whole).cells, (200, 90), "{dpi}");
            assert_eq!(within((u32::MAX, u32::MAX)).cells, (200, 90), "{dpi}");
            // One pixel short of a column and of a row.
            let less = (whole.0 - 1, whole.1 - 1);
            assert_eq!(within(less).cells, (199, 89), "{dpi}");
            // A screen lower than the window: whole cells that fit, not more
            // of them than asked for across.
            let low = (whole.0 * 2, whole.1 / 2);
            let cut = within(low);
            assert_eq!(cut.cells.0, 200, "{dpi}");
            let height = size(cut).1;
            assert!(height <= low.1 && low.1 - height < cell.height, "{dpi}");
            assert_eq!(within((0, 0)).cells, (1, 1), "{dpi}");
        }
    }

    /// A window that opens with several panes: one column or row less is one
    /// less in each of those beside or below each other.
    #[test]
    fn a_window_of_several_panes_is_no_larger_than_the_room_for_it() {
        let options = ChromeOptions {
            tab_bar: TabBar::Always,
            pane_header: PaneHeader::Always,
        };
        let opening = Opening {
            tabs: 2,
            shape: (3, 2),
            cells: (80, 40),
            named: false,
        };
        for arrangement in [Arrangement::Model, Arrangement::Grid] {
            let cell = cell(144);
            let size = |opening: Opening| opening.size(cell, 144, arrangement, options);
            let within = |room| opening.within(room, cell, 144, arrangement, options);
            let whole = size(opening);
            assert_eq!(within(whole).cells, (80, 40), "{arrangement:?}");
            let less = within((whole.0 - 1, whole.1 - 1));
            assert_eq!(less.cells, (79, 39), "{arrangement:?}");
            let small = (whole.0 / 2, whole.1 / 2);
            let cut = size(within(small));
            assert!(cut.0 <= small.0 && cut.1 <= small.1, "{cut:?} {small:?}");
            assert!(small.0 - cut.0 < 3 * cell.width, "{arrangement:?}");
            assert!(small.1 - cut.1 < 2 * cell.height, "{arrangement:?}");
        }
    }

    #[test]
    fn a_maximized_window_gives_the_size_it_had_before() {
        let measured = |size| Restored {
            size,
            cell: cell(96),
            dpi: 96,
        };
        let (now, before) = (measured((1920, 1000)), measured((900, 600)));
        let size = |maximized, restored| unmaximized(maximized, restored, now).map(|own| own.size);
        assert_eq!(size(false, Some(before)), Some((1920, 1000)));
        assert_eq!(size(true, Some(before)), Some((900, 600)));
        assert_eq!(size(true, None), None);
    }
}
