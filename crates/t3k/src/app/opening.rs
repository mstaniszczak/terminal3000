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
use super::panes::{grid_size, mode_of};
use super::requests::PaneLaunch;
use super::table::PaneTable;
use super::windows::AppWindow;
use super::{App, Arrangement, menus};
use crate::frame::geometry::CellMetrics;
use crate::frame::grid;
use crate::render::shared::Surface;
use crate::win32::drop::{DragInput, DropAnswer};
use crate::win32::window::Window;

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
    /// Makes a window for the next identifier of the model, not shown yet.
    pub(super) fn make_window(
        &mut self,
        tabs: usize,
        shape: (u8, u8),
        named: bool,
    ) -> Result<Made, String> {
        let id = self
            .workspace
            .next_window_id()
            .ok_or_else(|| "opening a window failed: there are no more identifiers".to_owned())?;
        let opening = Opening {
            tabs,
            shape,
            cells: self.cells,
            named,
        };
        let (arrangement, options) = (self.arrangement, self.chrome_options);
        self.build_window(id, None, |cell, dpi| {
            opening.size(cell, dpi, arrangement, options)
        })
    }

    /// Makes a window for the window `id` of the model, not shown yet, of the
    /// client size that `size` gives for its cells and DPI. It opens on the
    /// monitor of the window of `beside`, moved by that many pixels if that is
    /// not where the system puts it.
    pub(super) fn build_window(
        &mut self,
        id: WindowId,
        beside: Option<(&Window, i32)>,
        size: impl FnOnce(CellMetrics, u32) -> (u32, u32),
    ) -> Result<Made, String> {
        let failed = |why: String| format!("opening a window failed: {why}");
        let window = Window::create_in(&self.class, self.options, &self.hub).map_err(failed)?;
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
        let (width, height) = size(cell, dpi);
        window.set_client_size(width, height).map_err(failed)?;
        if beside.is_some() {
            window.keep_on_screen().map_err(failed)?;
        }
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
        let made = self.make_window(tabs, shape, false)?;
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
