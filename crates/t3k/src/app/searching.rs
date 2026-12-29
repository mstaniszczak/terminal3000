//! Carries out what [`super::finding`] asks for: opening and closing the search
//! bar of a pane, the keys and clicks on it, bringing the current match into
//! view and reading a long scrollback in slices.
//!
//! A bar stays with its pane until it is closed. It has the keys while its pane
//! has the focus and nothing was clicked in a pane since: then every key that is
//! not a shortcut of the application is for the bar.

use t3k_core::alacritty_terminal::Term;
use t3k_core::alacritty_terminal::event::EventListener;
use t3k_core::alacritty_terminal::grid::{Dimensions, Scroll};
use t3k_core::alacritty_terminal::index::Line;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::command::Command;
use t3k_core::model::{PaneId, Rect};
use t3k_core::search::{Found, Toward};

use super::App;
use super::chrome::FindSpot;
use super::control::Gate;
use super::dispatch::{self, Shortcuts};
use super::event::{InputEvent, KeyStroke};
use super::finding::{Asked, Finder, Pane, Standing};
use super::keyboard::{Keyboard, Typed, vk};
use super::keymap::Route;
use super::panes::Slot;
use super::table::Entry;
use crate::frame::chrome::{
    FindHit, FindLook, Scale, bar_rect, covered_rows, rows_under, stands_at_bottom,
};
use crate::frame::terminal::Screen;

/// What the developer commands read of the search bar of a pane.
pub struct SearchView {
    pub text: String,
    pub selected: bool,
    pub has_keys: bool,
    pub status: String,
    /// The place of the current match, the newest being 1.
    pub current: Option<usize>,
    pub matches: usize,
    /// There may be more matches than were counted.
    pub partial: bool,
    /// Lines the view of its pane is scrolled back, and those there are.
    pub offset: usize,
    pub history: usize,
    /// Where the bar is and what it says, if it was drawn.
    pub bar: Option<(Rect, String)>,
    /// The highlighted cells in view as `(row, first column, past the last,
    /// current)`.
    pub marks: Vec<(u16, u16, u16, bool)>,
}

/// The grid of a terminal as the search reads it.
fn grid_of<T>(term: &Term<T>) -> Pane<'_> {
    Pane {
        grid: term.grid(),
        alternate: term.mode().contains(TermMode::ALT_SCREEN),
    }
}

/// Scrolls so that the row on which `found` begins is in view and, if the lines
/// allow it, below the `covered` rows at the top. Returns whether the view
/// moved.
fn reveal<T: EventListener>(term: &mut Term<T>, found: &Found, covered: u16) -> bool {
    let rows = i64::try_from(term.screen_lines()).unwrap_or(i64::MAX);
    let offset = i64::try_from(term.grid().display_offset()).unwrap_or(i64::MAX);
    let history = i64::try_from(term.grid().history_size()).unwrap_or(i64::MAX);
    let line = i64::from(found.start.line.0);
    let row = line + offset;
    if row >= i64::from(covered).min(rows - 1) && row < rows {
        return false;
    }
    let target = (rows / 2 - line).clamp(0, history);
    let delta = i32::try_from(target - offset).unwrap_or(0);
    if delta == 0 {
        return false;
    }
    term.scroll_display(Scroll::Delta(delta));
    true
}

/// Whether nothing else has a claim on the keys that a bar would take: a
/// question on its pane or in the window, a name that is typed, a send through
/// the pane.
fn keys_are_free(asked: bool, naming: bool, gate: Gate) -> bool {
    !asked && !naming && gate == Gate::Open
}

/// Whether the bar of a pane stands better at the bottom, by what its screen
/// shows.
fn belongs_at_bottom(screen: &Screen, scale: Scale, cell: u32) -> bool {
    let frame = screen.frame();
    // A message takes the last row, which leaves the bar one row less.
    let rows = frame
        .rows()
        .saturating_sub(u16::from(screen.overlay().is_some()));
    let cursor = screen.cursor_row();
    let mut current = None;
    for mark in screen.marks().iter().filter(|mark| mark.current) {
        let (first, _) = current.unwrap_or((mark.row, mark.row));
        current = Some((first, mark.row));
    }
    stands_at_bottom(rows, covered_rows(scale, cell), cursor, current)
}

/// The search bars of `slots`, the shown panes, as the chrome is to draw them.
/// `statuses` holds what each of those bars says.
pub(super) fn bars<'a>(
    slots: &'a [Entry<Slot>],
    statuses: &'a [(String, bool)],
    scale: Scale,
    cell: u32,
) -> Vec<FindSpot<'a>> {
    let mut statuses = statuses.iter();
    let bars = slots.iter().enumerate().filter_map(|(place, slot)| {
        let finder = slot.search.as_ref()?;
        let (status, none) = statuses.next()?;
        let standing = finder.standing;
        Some(FindSpot {
            pane: slot.id(),
            place,
            rect: bar_rect(
                slot.screen.frame().rect,
                scale,
                cell,
                standing.bottom,
                standing.message,
            ),
            look: FindLook {
                edit: finder.look(),
                selected: finder.is_selected(),
                has_keys: finder.has_keys && standing.free,
                status,
                none: *none,
            },
        })
    });
    bars.collect()
}

impl App {
    /// Opens the search bar of a pane of the window, or gives the one it has
    /// the keys again.
    pub(super) fn open_search(&mut self, id: PaneId) {
        self.turn_to_search(id);
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        if let Some(finder) = &mut slot.search {
            finder.take_keys();
            self.win.chrome.mark();
            return;
        }
        let previous = &slot.searched;
        let finder = slot.pane.read_term(|term| {
            let offset = i32::try_from(term.grid().display_offset()).unwrap_or(i32::MAX);
            let rows = i32::try_from(term.screen_lines()).unwrap_or(i32::MAX);
            // The bottom row in view.
            let anchor = Line(rows.saturating_sub(1).saturating_sub(offset));
            Finder::new(previous, anchor, grid_of(term))
        });
        // Nothing can be read of a terminal that failed.
        let Some(finder) = finder else {
            return;
        };
        slot.search = Some(Box::new(finder));
        self.work_search(id, Finder::search);
    }

    /// The keys are about to go to the bar of a pane: a question about a paste
    /// cannot be answered any more. One that stays keeps the keys until it is
    /// answered, see [`keys_are_free`].
    fn turn_to_search(&mut self, id: PaneId) {
        self.focus_id(id);
        if let Some(slot) = self.win.panes.get_mut(id) {
            slot.control.cancel_paste();
        }
        self.show_overlay(id);
    }

    /// Closes the search bar of a pane and leaves the view where it is.
    pub(super) fn close_search(&mut self, id: PaneId) {
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        let Some(finder) = slot.search.take() else {
            return;
        };
        finder.text().clone_into(&mut slot.searched);
        slot.screen.set_search(None);
        slot.screen.set_bar(None);
        slot.schedule.view_changed = true;
        self.win.chrome.mark();
    }

    /// Lets `act` work the search of a pane with its grid, then shows what came
    /// of it. A match that `act` returns is brought into view.
    fn work_search(
        &mut self,
        id: PaneId,
        act: impl FnOnce(&mut Finder, Pane<'_>) -> Option<Found>,
    ) {
        let scale = self.win.chrome.scale();
        let cell = self.win.surface.metrics().height.max(1);
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        let Some(finder) = slot.search.as_mut() else {
            return;
        };
        let scrolled = slot.pane.update_term(|term| {
            let found = act(finder, grid_of(term));
            found.is_some_and(|found| reveal(term, &found, covered_rows(scale, cell)))
        });
        let Some(scrolled) = scrolled else {
            // The terminal failed and cannot be read any more. A search left
            // open would wait for it for ever.
            self.close_search(id);
            return;
        };
        if scrolled {
            // What is typed next returns to the bottom.
            slot.control.mark_view();
        }
        slot.screen.set_search(finder.marked());
        slot.schedule.view_changed = true;
        self.win.chrome.mark();
    }

    /// Reads one slice more of every search of a shown pane that is not done,
    /// and reads anew those whose pane has another size. Returns whether any
    /// is not done.
    pub(super) fn search_step(&mut self) -> bool {
        let mut more = false;
        for position in 0..self.win.panes.shown().len() {
            let Some(id) = self.win.panes.id_at(position) else {
                continue;
            };
            let scanning = |app: &App| {
                let finder = app.win.panes.get(id).and_then(|slot| slot.search.as_ref());
                finder.is_some_and(|finder| finder.is_scanning())
            };
            // Once for each size the copy takes: a pane that is not copied,
            // or whose program is gone, keeps the one it had.
            let resized = self.win.panes.get_mut(id).is_some_and(|slot| {
                let frame = slot.screen.frame();
                let size = (frame.cols(), frame.rows());
                slot.search.as_mut().is_some_and(|finder| finder.sees(size))
            });
            if resized || scanning(self) {
                self.work_search(id, Finder::advance);
                more |= scanning(self);
            }
        }
        more
    }

    /// Looks at what stands around the bars of the shown panes, before they
    /// are drawn: where a message, the cursor and the current match are, and
    /// whether the keys are theirs.
    pub(super) fn settle_searches(&mut self) {
        let scale = self.win.chrome.scale();
        let cell = self.win.surface.metrics().height.max(1);
        for position in 0..self.win.panes.shown().len() {
            let Some(id) = self.win.panes.id_at(position) else {
                continue;
            };
            let has_bar = self.win.panes.get(id).map(|slot| slot.search.is_some());
            if has_bar != Some(true) {
                continue;
            }
            let free = self.search_is_free(id);
            let Some(slot) = self.win.panes.get_mut(id) else {
                continue;
            };
            let Some(finder) = slot.search.as_mut() else {
                continue;
            };
            // A copy that is due may show other marks than these.
            if !slot.schedule.view_changed {
                let frame = slot.screen.frame();
                let size = (frame.cols(), frame.rows());
                let current = slot.screen.marks().iter().any(|mark| mark.current);
                finder.looked_at(size, current, slot.screen.current_above());
            }
            let standing = Standing {
                bottom: belongs_at_bottom(&slot.screen, scale, cell),
                message: slot.screen.overlay().is_some(),
                free,
            };
            let changed = finder.standing != standing;
            finder.standing = standing;
            let pane = slot.screen.frame().rect;
            let bar = bar_rect(pane, scale, cell, standing.bottom, standing.message);
            if slot.screen.set_bar(Some(rows_under(pane, bar, cell))) {
                slot.schedule.view_changed = true;
            }
            if changed {
                self.win.chrome.mark();
            }
        }
    }

    /// [`keys_are_free`] for the pane `id` as it is now.
    fn search_is_free(&self, id: PaneId) -> bool {
        self.win.panes.get(id).is_some_and(|slot| {
            keys_are_free(
                slot.control.prompt().is_some() || self.win.closing.question().is_some(),
                self.win.naming.is_some(),
                self.transfers.gate(id, slot.control.agreed_send()),
            )
        })
    }

    /// Whether what is typed in the window is for the search bar of `id`.
    pub(super) fn search_has_keys(&self, id: PaneId) -> bool {
        let wants = self.win.panes.get(id).is_some_and(|slot| {
            let finder = slot.search.as_ref();
            finder.is_some_and(|finder| finder.has_keys)
        });
        id == self.win.focus && wants && self.search_is_free(id)
    }

    /// Takes the keys from the bar of a pane, which stays open.
    pub(super) fn leave_search(&mut self, id: PaneId) {
        let finder = self
            .win
            .panes
            .get_mut(id)
            .and_then(|slot| slot.search.as_mut());
        if let Some(finder) = finder
            && std::mem::take(&mut finder.has_keys)
        {
            self.win.chrome.mark();
        }
    }

    /// Every key that goes down comes by here. One that is not for the bar of
    /// the focused pane, such as the Enter that answers a question there, is
    /// not the one the bar saw last: its repeats are none of the bar's when
    /// the keys come back to it.
    pub(super) fn search_sees(&mut self, event: &InputEvent) {
        let id = self.win.focus;
        let first = matches!(event, InputEvent::Key(stroke) if !stroke.repeat);
        if !first || self.search_has_keys(id) {
            return;
        }
        let slot = self.win.panes.get_mut(id);
        if let Some(finder) = slot.and_then(|slot| slot.search.as_mut()) {
            finder.forget_held();
        }
    }

    /// Gives a key press or typed text to the search bar that has the keys.
    /// Returns whether it was used up.
    pub(super) fn search_input(&mut self, event: &InputEvent) -> bool {
        if !matches!(event, InputEvent::Key(_) | InputEvent::Text { .. }) {
            return false;
        }
        let id = self.win.focus;
        if !self.search_has_keys(id) {
            return false;
        }
        if let InputEvent::Key(stroke) = event {
            if is_bar_key(stroke) {
                // Its repeats are no business of a shortcut or the program.
                self.win.keys.reset();
            } else if self.run_shortcut(id, stroke) {
                return true;
            }
        }
        let asked = self
            .win
            .panes
            .get_mut(id)
            .and_then(|slot| slot.search.as_mut())
            .map(|finder| finder.handle(event));
        if let Some(asked) = asked {
            self.carry_search(id, asked);
        }
        true
    }

    /// Runs the command a key is bound to, as it would without the bar; a paste
    /// goes into the field. Returns whether the key is done with.
    fn run_shortcut(&mut self, id: PaneId, stroke: &KeyStroke) -> bool {
        // Only what a pane would take for a key: not a modifier by itself, and
        // not a digit of an Alt code, which looks like an arrow.
        let Some(Typed::Key { event, count }) = Keyboard::default().key(stroke) else {
            return false;
        };
        let alt_screen = self
            .win
            .panes
            .get(id)
            .is_some_and(|slot| slot.pane.mode().contains(TermMode::ALT_SCREEN));
        let far_end = self
            .win
            .panes
            .get(id)
            .is_some_and(|slot| slot.far_end.is_some());
        let win = &mut *self.win;
        let route = Shortcuts {
            router: &mut win.keys,
            bindings: self.prefs.bindings(),
            workspace: &self.workspace,
            window: win.id,
            pane: id,
            copying: self.transfers.busy(id),
            far_end,
        }
        .route(&event, alt_screen);
        match route {
            Route::Run(command) => {
                for _ in 0..dispatch::times(command, count) {
                    // A refusal is shown over the pane by the command itself.
                    if self.run_command(command).is_err() {
                        break;
                    }
                }
                true
            }
            Route::Swallow => true,
            Route::Program => false,
        }
    }

    fn carry_search(&mut self, id: PaneId, asked: Asked) {
        match asked {
            Asked::Nothing => {}
            Asked::Redraw => self.win.chrome.mark(),
            Asked::Text => self.work_search(id, Finder::search),
            Asked::Go(toward, times) => {
                self.work_search(id, |finder, pane| finder.go(toward, times, pane));
            }
            Asked::Paste => self.paste_search(id),
            Asked::Close => self.close_search(id),
        }
    }

    /// Puts the text of the clipboard into the field of the bar of a pane.
    pub(super) fn paste_search(&mut self, id: PaneId) {
        match self.clipboard.text() {
            Ok(Some(text)) => {
                let finder = self
                    .win
                    .panes
                    .get_mut(id)
                    .and_then(|slot| slot.search.as_mut());
                if let Some(asked) = finder.map(|finder| finder.paste(&text)) {
                    self.carry_search(id, asked);
                }
            }
            Ok(None) => {}
            Err(error) => self.show_error(id, format!("paste failed: {error}")),
        }
    }

    /// The left button went down on `part` of the search bar of a pane.
    pub(super) fn click_search(&mut self, id: PaneId, part: FindHit) {
        if part == FindHit::Close {
            self.focus_id(id);
            self.close_search(id);
            return;
        }
        self.turn_to_search(id);
        let finder = self
            .win
            .panes
            .get_mut(id)
            .and_then(|slot| slot.search.as_mut());
        let Some(finder) = finder else {
            return;
        };
        finder.has_keys = true;
        self.win.chrome.mark();
        let toward = match part {
            FindHit::Older => Toward::Older,
            FindHit::Newer => Toward::Newer,
            FindHit::Field | FindHit::Status | FindHit::Close => return,
        };
        self.work_search(id, |finder, pane| finder.go(toward, 1, pane));
    }

    /// The search bar of a pane, if it has one.
    pub fn search_view(&self, id: PaneId) -> Option<SearchView> {
        let window = self
            .win
            .iter()
            .find(|window| window.panes.get(id).is_some())?;
        let slot = window.panes.get(id)?;
        let (offset, history) = slot
            .pane
            .read_term(|term| {
                let grid = term.grid();
                (grid.display_offset(), grid.history_size())
            })
            .unwrap_or_default();
        let finder = slot.search.as_ref()?;
        let (current, matches) = finder.position();
        let marks = slot.screen.marks().iter();
        Some(SearchView {
            text: finder.text().to_owned(),
            selected: finder.is_selected(),
            has_keys: finder.has_keys && finder.standing.free,
            status: finder.status().0,
            current,
            matches,
            partial: finder.is_partial(),
            offset,
            history,
            bar: window
                .chrome
                .find_view(id)
                .map(|(rect, text)| (rect, text.to_owned())),
            marks: marks
                .map(|mark| (mark.row, mark.first, mark.end, mark.current))
                .collect(),
        })
    }

    /// Where a part of the search bar of the focused pane is, as it was drawn
    /// last.
    pub fn find_area(&mut self, part: FindHit) -> Option<Rect> {
        self.refresh_chrome();
        self.win.chrome.find_area(self.win.focus, part)
    }

    /// Whether `command` is one the search of `pane` carries out instead of the
    /// pane, and if so does it.
    pub(super) fn search_command(&mut self, pane: PaneId, command: Command) -> bool {
        match command {
            Command::Search => self.open_search(pane),
            Command::Paste if self.search_has_keys(pane) => self.paste_search(pane),
            _ => return false,
        }
        true
    }
}

/// Whether the bar itself gives this key a meaning, before any shortcut.
fn is_bar_key(stroke: &KeyStroke) -> bool {
    !stroke.mods.ctrl && !stroke.mods.alt && matches!(stroke.vk, vk::RETURN | vk::F3 | vk::ESCAPE)
}

#[cfg(test)]
mod tests;
