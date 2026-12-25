//! What belongs to one window: its panes and their screen frames, the focus,
//! the pacing of frames, whether it is covered and where the mouse goes. There
//! is one window for now; a second one is another value of [`AppWindow`].

use std::rc::Rc;

use t3k_core::model::{PaneId, WindowId};

use super::control::View;
use super::focus::Focus;
use super::panes::{Slot, grid_size};
use super::route::MouseRouter;
use super::table::PaneTable;
use super::title::window_title;
use crate::frame::PixelRect;
use crate::frame::geometry::CellMetrics;
use crate::frame::grid;
use crate::frame::pacing::{Batch, Pacer};
use crate::frame::recovery::Occlusion;
use crate::frame::terminal::Screen;
use crate::log;
use crate::render::Renderer;
use crate::win32::window::Window;

/// Gives a pane its place; its program learns the new size with the next
/// frame.
pub(super) fn place(slot: &mut Slot, rect: PixelRect, cell: CellMetrics) {
    slot.screen.set_area(rect, cell.height);
    let grid = grid_size(cell, (rect.width, rect.height));
    slot.pending_grid = (grid != slot.grid).then_some(grid);
}

pub(super) struct AppWindow {
    // Declared first: the swap chain must go before its window.
    pub(super) renderer: Renderer,
    pub(super) window: Rc<Window>,
    /// Which window of the model it is.
    pub(super) id: WindowId,
    /// The model has closed it: it is hidden and nothing is drawn.
    pub(super) closed: bool,
    pub(super) panes: PaneTable<Slot>,
    /// The focused pane: a shown one of `panes`, as the model says.
    pub(super) focus: PaneId,
    /// Whether the window has the keyboard focus.
    pub(super) focused: bool,
    pub(super) router: MouseRouter,
    pub(super) pacer: Pacer,
    pub(super) occlusion: Occlusion,
    /// The shown panes that woke while nothing can be drawn.
    pub(super) undrawable: Batch,
    /// Shown in the title while the window itself cannot be drawn.
    pub(super) problem: Option<&'static str>,
    pub(super) title: String,
    /// What is read as the screen of the focused pane if there is no such pane.
    blank: Screen,
}

impl AppWindow {
    pub(super) fn new(
        renderer: Renderer,
        window: Rc<Window>,
        id: WindowId,
        panes: PaneTable<Slot>,
        focus: PaneId,
    ) -> Self {
        Self {
            renderer,
            window,
            id,
            closed: false,
            panes,
            focus,
            focused: false,
            router: MouseRouter::default(),
            pacer: Pacer::default(),
            occlusion: Occlusion::default(),
            undrawable: Batch::default(),
            problem: None,
            title: window_title(None, None),
            blank: Screen::new(),
        }
    }

    pub(super) fn focused_slot(&self) -> Option<&Slot> {
        self.panes.get(self.focus)
    }

    pub(super) fn focused_screen(&self) -> &Screen {
        self.focused_slot().map_or(&self.blank, |slot| &slot.screen)
    }

    pub(super) fn focus_now(&self) -> Focus {
        Focus {
            pane: self.focus,
            window: self.focused,
        }
    }

    /// Where a pane is and what its cells measure, for its controller.
    pub(super) fn view(&self, id: PaneId) -> Option<View> {
        let frame = self.panes.get(id)?.screen.frame();
        Some(View {
            pane: frame.rect,
            cell: self.renderer.metrics(),
            grid: (frame.cols(), frame.rows()),
        })
    }

    /// The pane under a point of the client area.
    pub(super) fn pane_under(&self, x: i32, y: i32) -> Option<PaneId> {
        let shown = self.panes.shown();
        // With one pane there is nothing to choose: the wheel turned over the
        // title bar scrolls it too.
        if shown.len() == 1 {
            return self.panes.id_at(0);
        }
        let rects = shown.iter().map(|slot| slot.screen.frame().rect);
        self.panes.id_at(grid::pane_at(rects, x, y)?)
    }

    pub(super) fn needs_frame(&self) -> bool {
        self.renderer.needs_frame(self.panes.shown())
    }

    /// Gives every shown pane its place in the fixed grid of the developer
    /// commands `pane` and `grid`.
    pub(super) fn layout_grid(&mut self) {
        let size = self.renderer.size();
        let cell = self.renderer.metrics();
        let count = self.panes.shown().len();
        let mut rects = Vec::with_capacity(count);
        grid::pane_rects(size, count, &mut rects);
        for (slot, rect) in self.panes.shown_mut().iter_mut().zip(rects) {
            place(slot, rect, cell);
        }
    }

    /// Asks the shown panes for the sizes the layout gave them. A hidden pane
    /// keeps its size until it is shown.
    pub(super) fn flush_grids(&mut self) {
        for slot in self.panes.shown_mut() {
            if let Some(grid) = slot.pending_grid.take() {
                slot.grid = grid;
                slot.pane.resize(grid);
            }
        }
    }

    /// Marks the focused pane, if there is more than one.
    pub(super) fn highlight(&mut self) {
        let rect = (self.panes.shown().len() > 1)
            .then(|| self.focused_slot().map(|slot| slot.screen.frame().rect))
            .flatten();
        self.renderer.set_highlight(rect);
    }

    pub(super) fn update_title(&mut self) {
        let pane = self.focused_slot().and_then(|slot| slot.title.as_deref());
        let title = window_title(pane, self.problem);
        if title != self.title {
            match self.window.set_title(&title) {
                Ok(()) => self.title = title,
                Err(error) => log::record(&error),
            }
        }
    }
}
