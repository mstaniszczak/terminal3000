//! What belongs to one window: its panes and their screen frames, the focus,
//! the pacing of frames, whether it is covered and where the mouse goes.

use std::rc::Rc;

use t3k_core::model::{PaneId, Solved, TabId, WindowId};

use super::chrome::{self, ChromeView, Shown};
use super::closing::{Closing, Question};
use super::control::View;
use super::drag::Drag;
use super::event::MouseInput;
use super::focus::Focus;
use super::keymap::KeyRouter;
use super::layouts::Restored;
use super::links::LinkPointer;
use super::naming::Naming;
use super::panes::{Slot, grid_size};
use super::pointer::{self, ChromeMouse, Presses};
use super::route::MouseRouter;
use super::serving::Identified;
use super::table::{Entry, PaneTable};
use super::title::window_title;
use super::window_commands::{MenuRecord, WantedMenu};
use crate::frame::PixelRect;
use crate::frame::chrome::Hit;
use crate::frame::geometry::CellMetrics;
use crate::frame::grid;
use crate::frame::pacing::{Batch, Pacer};
use crate::frame::recovery::Occlusion;
use crate::frame::terminal::Screen;
use crate::log;
use crate::platform::window::Window;
use crate::render::shared::{Engine, Surface};
use crate::render::{Presented, Redraw, RenderError};

/// Gives a pane its place; its program learns the new size with the next
/// frame.
pub(super) fn place(slot: &mut Slot, rect: PixelRect, cell: CellMetrics) {
    slot.screen.set_area(rect, cell.width, cell.height);
    let grid = grid_size(cell, (rect.width, rect.height));
    slot.pending_grid = (grid != slot.grid).then_some(grid);
}

pub(super) struct AppWindow {
    // Declared first: the swap chain must go before its window.
    pub(super) surface: Surface,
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
    /// What became of the key that was pressed last.
    pub(super) keys: KeyRouter,
    /// A popup menu that is wanted: it opens from the loop, when nothing is
    /// borrowed.
    pub(super) wanted_menu: Option<WantedMenu>,
    /// What is being asked before it is closed.
    pub(super) closing: Closing,
    /// The last menu a window nobody attends to would have opened, until it is
    /// taken for the report.
    pub(super) menu_record: Option<MenuRecord>,
    /// What the mouse is doing on the tab bar, a header or a divider.
    pub(super) mouse: ChromeMouse,
    /// The name of a tab or pane being typed; it takes the keyboard.
    pub(super) naming: Option<Naming>,
    /// The last left press on the label of a tab or on a header.
    pub(super) presses: Presses,
    /// The link under the pointer while Ctrl is held.
    pub(super) links: LinkPointer,
    /// The client size the window last had while it was not maximized.
    pub(super) restored: Option<Restored>,
    /// Whether it fills the screen; kept while it is minimised.
    pub(super) maximized: bool,
    /// Where the pointer was last, in pixels of the client area.
    pub(super) pointer: Option<(i32, i32)>,
    /// Where a dragged header would land, outlined in place of the focused pane.
    pub(super) aim: Option<PixelRect>,
    /// Files being dragged over the window.
    pub(super) drag: Option<Drag>,
    /// A question was out of sight with the whole window, so that a frame has
    /// to show it again before a key can answer it.
    pub(super) reshow: bool,
    pub(super) pacer: Pacer,
    /// A frame waits for the token of the swap chain.
    pub(super) awaits_token: bool,
    /// Frames shown and messages taken from the queue since it opened.
    pub(super) frames: u64,
    pub(super) messages: u64,
    pub(super) occlusion: Occlusion,
    /// The shown panes that woke while nothing can be drawn.
    pub(super) undrawable: Batch,
    /// Shown in the title while the window itself cannot be drawn.
    pub(super) problem: Option<&'static str>,
    pub(super) title: String,
    /// The layout of the visible tab, as it was last solved.
    pub(super) solved: Solved,
    /// The tab bar and the headers.
    pub(super) chrome: ChromeView,
    /// The tab that was laid out last.
    pub(super) shown_tab: Option<TabId>,
    /// What is read as the screen of the focused pane if there is no such pane.
    blank: Screen,
}

impl Identified for AppWindow {
    fn id(&self) -> WindowId {
        self.id
    }
}

impl AppWindow {
    pub(super) fn new(
        surface: Surface,
        window: Rc<Window>,
        id: WindowId,
        panes: PaneTable<Slot>,
        focus: PaneId,
    ) -> Self {
        Self {
            surface,
            window,
            id,
            closed: false,
            panes,
            focus,
            focused: false,
            router: MouseRouter::default(),
            keys: KeyRouter::default(),
            wanted_menu: None,
            closing: Closing::default(),
            menu_record: None,
            mouse: ChromeMouse::default(),
            naming: None,
            presses: Presses::default(),
            links: LinkPointer::default(),
            restored: None,
            maximized: false,
            pointer: None,
            aim: None,
            drag: None,
            reshow: false,
            pacer: Pacer::default(),
            awaits_token: false,
            frames: 0,
            messages: 0,
            occlusion: Occlusion::default(),
            undrawable: Batch::default(),
            problem: None,
            title: window_title(None, None),
            solved: Solved::default(),
            chrome: ChromeView::default(),
            shown_tab: None,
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
            cell: self.surface.metrics(),
            grid: (frame.cols(), frame.rows()),
        })
    }

    /// What is at a point of the client area: a part of the tab bar, a header,
    /// a divider or a pane of the layout. The fixed grid has none of these and
    /// is answered [`Hit::Nothing`].
    pub(super) fn hit(&self, x: i32, y: i32) -> Hit {
        let dpi = self.window.dpi().unwrap_or(96);
        self.chrome.hit(&self.solved, x, y, dpi)
    }

    /// The pane under a point of the client area. The tab bar and the headers
    /// belong to none.
    pub(super) fn pane_under(&self, x: i32, y: i32) -> Option<PaneId> {
        let shown = self.panes.shown();
        let bodies = shown.iter().map(|slot| slot.screen.frame().rect);
        let tab_bar = self.chrome.tab_bar().is_some();
        let place = pointer::pane_under(self.hit(x, y), tab_bar, bodies, x, y)?;
        self.panes.id_at(place)
    }

    /// The pane a press gives the focus to, see [`pointer::focus_target`].
    pub(super) fn focus_target(&self, mouse: &MouseInput) -> Option<PaneId> {
        let under = self.pane_under(mouse.x, mouse.y);
        pointer::focus_target(self.hit(mouse.x, mouse.y), mouse.kind, under)
    }

    /// A frame has reached the screen at `time`. The panes that it shows have
    /// shown their questions; those of the others, of a pane that the question
    /// about closing covers and of one under the picture of a drag are out of
    /// sight.
    pub(super) fn questions_presented(&mut self, time: u32) {
        let covered = self.closing.question().map(Question::on);
        let over = self.drag.as_ref().and_then(|drag| drag.over.as_ref());
        let shown = self.panes.shown().len();
        let mut closing_hidden = false;
        for (place, slot) in self.panes.all_mut().iter_mut().enumerate() {
            let area = slot.screen.frame().rect;
            let under = over.is_some_and(|over| over.hides(slot.id(), area));
            closing_hidden |= under && covered == Some(slot.id());
            if place < shown && covered != Some(slot.id()) && !under {
                slot.control.presented(time);
            } else {
                slot.control.out_of_sight();
            }
        }
        if !closing_hidden {
            self.closing.presented();
        }
    }

    /// Nothing of the window can be seen.
    pub(super) fn questions_hidden(&mut self) {
        for slot in self.panes.all_mut() {
            self.reshow |= slot.control.out_of_sight();
        }
    }

    /// The surface and everything it is to show.
    fn surface_and_frames(&mut self) -> (&mut Surface, Shown<'_, Entry<Slot>>) {
        let over = self.drag.as_mut().and_then(|drag| drag.over.as_mut());
        let placed = over.and_then(|over| Some((self.panes.position(over.pane)?, over)));
        let (cover, top) = match placed {
            Some((place, over)) => (Some((place, &mut over.frame)), over.hint.as_mut()),
            None => (None, None),
        };
        let frames = self.chrome.with(self.panes.shown_mut());
        let frames = frames.covered(cover).topped(top);
        (&mut self.surface, frames)
    }

    pub(super) fn needs_frame(&mut self) -> bool {
        let (surface, frames) = self.surface_and_frames();
        surface.needs_frame(&frames)
    }

    /// Whether the shown pane at `position` has something that waits to be
    /// drawn.
    pub(super) fn pane_needs_frame(&mut self, position: usize) -> bool {
        let index = self.chrome.frames_before_panes() + position;
        let (surface, frames) = self.surface_and_frames();
        surface.pane_needs_frame(&frames, index)
    }

    pub(super) fn render(
        &mut self,
        engine: &mut Engine,
        redraw: Redraw,
    ) -> Result<(), RenderError> {
        // What lies under the box of a drag must not be drawn over it.
        let over = self.drag.as_ref().and_then(|drag| drag.over.as_ref());
        let redraw = match over.and_then(|over| over.hint.as_ref()) {
            Some(_) => Redraw::All,
            None => redraw,
        };
        let (surface, frames) = self.surface_and_frames();
        surface.render(engine, &frames, redraw)
    }

    pub(super) fn present(&mut self) -> Result<Presented, RenderError> {
        let (surface, mut frames) = self.surface_and_frames();
        surface.present(&mut frames, 1)
    }

    /// Gives every shown pane its place in the fixed grid of the developer
    /// commands `pane` and `grid`.
    pub(super) fn layout_grid(&mut self) {
        let size = self.surface.size();
        let cell = self.surface.metrics();
        let count = self.panes.shown().len();
        let mut rects = Vec::with_capacity(count);
        grid::pane_rects(size, count, &mut rects);
        for (slot, rect) in self.panes.shown_mut().iter_mut().zip(rects) {
            place(slot, rect, cell);
        }
    }

    /// Asks the shown panes for the sizes the layout gave them. A hidden pane
    /// keeps its size until it is shown. Returns how many were asked.
    pub(super) fn flush_grids(&mut self) -> u64 {
        let mut resized = 0;
        for slot in self.panes.shown_mut() {
            if let Some(grid) = slot.pending_grid.take() {
                slot.grid = grid;
                slot.pane.resize(grid);
                resized += 1;
            }
        }
        resized
    }

    /// Where the focused pane is, its header included.
    fn focused_area(&self) -> Option<PixelRect> {
        let body = self.focused_slot()?.screen.frame().rect;
        let header = self
            .solved
            .panes
            .iter()
            .find(|spot| spot.id == self.focus)
            .and_then(|spot| spot.header);
        Some(header.map_or(body, |header| PixelRect {
            height: header.height.saturating_add(body.height),
            ..header
        }))
    }

    /// Marks the focused pane, if there is more than one, or else the place a
    /// dragged header would land.
    pub(super) fn highlight(&mut self) {
        let rect = self.aim.or_else(|| {
            (self.panes.shown().len() > 1)
                .then(|| self.focused_area())
                .flatten()
        });
        self.surface.set_highlight(rect);
    }

    pub(super) fn update_title(&mut self) {
        let pane = self.focused_slot().and_then(|slot| {
            chrome::window_words(slot.title.as_deref(), &slot.launch.shell.program)
        });
        let title = window_title(pane, self.problem);
        if title != self.title {
            match self.window.set_title(&title) {
                Ok(()) => self.title = title,
                Err(error) => log::record(&error),
            }
        }
    }
}
