//! The search of one pane: the text being typed, the matches and which of them
//! is the current one. It reads a grid it is given; nothing here calls Windows.
//! [`super::searching`] carries the answers out.
//!
//! The matches are read anew when the text changes, when a move is asked for
//! and when the grid gets another size, never on their own: output that arrives
//! meanwhile is taken into account by the next of these.

use t3k_core::alacritty_terminal::grid::{Dimensions, Grid};
use t3k_core::alacritty_terminal::index::Line;
use t3k_core::alacritty_terminal::term::cell::Cell;
use t3k_core::input::Mods;
use t3k_core::search::{
    Found, MAX_NEEDLE_CHARS, Needle, Scan, Stamp, Toward, first_at_or_above, moved_up, same_as,
    step,
};

use super::edit::{Edited, LineEdit};
use super::event::InputEvent;
use super::keyboard::vk;
use crate::frame::chrome::EditLook;

/// What an event given to the search bar asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// Nothing to draw again.
    Nothing,
    /// The caret or the selection of the text moved.
    Redraw,
    /// The text changed: [`Finder::search`].
    Text,
    /// [`Finder::go`], so many times.
    Go(Toward, u16),
    /// The clipboard is to be given to [`Finder::paste`].
    Paste,
    /// The bar is to be closed.
    Close,
}

/// What the grid of the pane is to the search.
#[derive(Debug, Clone, Copy)]
pub struct Pane<'a> {
    pub grid: &'a Grid<Cell>,
    /// The alternate screen is shown, which has no scrollback.
    pub alternate: bool,
}

/// A place in the text, which output moves up.
#[derive(Debug, Clone, Copy)]
struct Kept<T> {
    at: T,
    /// Made when it was there.
    stamp: Stamp,
}

impl<T> Kept<T> {
    fn new(at: T, pane: Pane<'_>) -> Self {
        Self {
            at,
            stamp: Stamp::of(pane.grid),
        }
    }

    /// By how many lines it has moved up since; `None` where that cannot be
    /// told any more.
    fn moved(&self, pane: Pane<'_>) -> Option<i32> {
        self.stamp.moved(pane.grid)
    }
}

/// The bottom row in view.
fn view_bottom(pane: Pane<'_>) -> Line {
    let rows = i32::try_from(pane.grid.screen_lines()).unwrap_or(i32::MAX);
    let offset = i32::try_from(pane.grid.display_offset()).unwrap_or(i32::MAX);
    Line(rows.saturating_sub(1).saturating_sub(offset))
}

fn size_of(pane: Pane<'_>) -> (usize, usize) {
    (pane.grid.columns(), pane.grid.screen_lines())
}

/// What stands around the bar, which decides how and where it is drawn.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    /// At the bottom of the pane, out of the way of what is at the top.
    pub bottom: bool,
    /// The bottom row of the pane shows a message.
    pub message: bool,
    /// Nothing else has a claim on the keys: no question, no send.
    pub free: bool,
}

/// What is still to be found out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    /// The match to start from, for a new text.
    Nearest,
    /// So many matches further: older ones if positive.
    Steps(i32),
    /// The current match of a grid that has another size since, whose lines
    /// may be broken anew: the one of the same line closest to its old place,
    /// then so many matches further.
    Again { line: u64, place: usize, steps: i32 },
}

/// The search bar of a pane and what it has found.
#[derive(Debug)]
pub struct Finder {
    edit: LineEdit,
    /// Typing goes to the bar and not to the program.
    pub has_keys: bool,
    /// The key whose first press the bar saw last: only its repeats count.
    held: Option<u16>,
    /// The text that is looked for, and `None` for an empty one.
    needle: Option<Needle>,
    text: String,
    scan: Scan,
    /// The screen the scan reads is the alternate one.
    alternate: bool,
    /// The columns and rows of the grid the scan reads.
    size: (usize, usize),
    /// The current match was in view when the copy of the pane was looked at
    /// last: after a new size it is brought into view again.
    shown: bool,
    current: Option<Kept<Found>>,
    /// The place of the current match among those of the scan.
    index: Option<usize>,
    /// The line from which on upwards a new text is looked for first.
    anchor: Kept<Line>,
    want: Option<Want>,
    /// As it was looked at last.
    pub standing: Standing,
}

impl Finder {
    /// A bar holding `previous`, all of it selected, that looks from the line
    /// `anchor` upwards first. [`Finder::search`] is to be called next.
    pub fn new(previous: &str, anchor: Line, pane: Pane<'_>) -> Self {
        let mut edit = LineEdit::with_limit(previous, MAX_NEEDLE_CHARS);
        edit.select_all();
        Self {
            edit,
            has_keys: true,
            held: None,
            needle: None,
            text: String::new(),
            scan: Scan::default(),
            alternate: pane.alternate,
            size: size_of(pane),
            shown: false,
            current: None,
            index: None,
            anchor: Kept::new(anchor, pane),
            want: None,
            standing: Standing::default(),
        }
    }

    /// Gives the keys back to the bar, with its text selected.
    pub fn take_keys(&mut self) {
        self.has_keys = true;
        self.held = None;
        self.edit.select_all();
    }

    /// No key counts as held: a press went elsewhere.
    pub fn forget_held(&mut self) {
        self.held = None;
    }

    /// The text of the field.
    pub fn text(&self) -> &str {
        self.edit.text()
    }

    pub fn look(&self) -> EditLook<'_> {
        self.edit.look()
    }

    pub fn is_selected(&self) -> bool {
        self.edit.is_selected()
    }

    /// What an event of the keyboard asks for. Enter and F3 go to older
    /// matches, with Shift to newer ones; Esc closes; the rest edits the text.
    pub fn handle(&mut self, event: &InputEvent) -> Asked {
        if let InputEvent::Key(stroke) = event {
            if !stroke.repeat {
                self.held = Some(stroke.vk);
            } else if self.held != Some(stroke.vk) {
                return Asked::Nothing;
            }
            let Mods {
                shift, ctrl, alt, ..
            } = stroke.mods;
            if !ctrl && !alt {
                let toward = if shift { Toward::Newer } else { Toward::Older };
                match stroke.vk {
                    vk::RETURN | vk::F3 => return Asked::Go(toward, stroke.count.max(1)),
                    vk::ESCAPE if !stroke.repeat => return Asked::Close,
                    vk::ESCAPE => return Asked::Nothing,
                    _ => {}
                }
            }
        }
        match self.edit.handle(event) {
            Edited::Unchanged | Edited::Commit | Edited::Cancel => Asked::Nothing,
            Edited::Changed if self.edit.text() == self.text => Asked::Redraw,
            Edited::Changed => Asked::Text,
            Edited::Paste => Asked::Paste,
        }
    }

    /// Puts pasted text into the field.
    pub fn paste(&mut self, text: &str) -> Asked {
        if self.edit.insert(text) {
            Asked::Text
        } else {
            Asked::Nothing
        }
    }

    /// Looks for the text of the field, as it is now. Returns the current match
    /// if it is known already.
    pub fn search(&mut self, pane: Pane<'_>) -> Option<Found> {
        self.text.clear();
        self.text.push_str(self.edit.text());
        self.needle = Needle::new(&self.text);
        self.current = None;
        self.restart(pane);
        self.want = self.needle.is_some().then_some(Want::Nearest);
        self.advance(pane)
    }

    /// Moves to an older or a newer match, `times` over. Returns the current
    /// match once the move is made; [`Finder::advance`] does otherwise.
    pub fn go(&mut self, toward: Toward, times: u16, pane: Pane<'_>) -> Option<Found> {
        self.needle.as_ref()?;
        self.fit(pane);
        // A scan that runs is not begun again: a held key would never let it
        // come to an end.
        if self.scan.is_done() || self.alternate != pane.alternate {
            self.restart(pane);
        }
        self.forget_lost(pane);
        // Where to move from is not known yet: the key is spent on that.
        if self.want == Some(Want::Nearest) {
            return self.advance(pane);
        }
        let times = i32::from(times);
        let steps = match toward {
            Toward::Older => times,
            Toward::Newer => -times,
        };
        match &mut self.want {
            Some(Want::Again { steps: before, .. } | Want::Steps(before)) => {
                *before = before.saturating_add(steps);
            }
            _ => self.want = Some(Want::Steps(steps)),
        }
        self.advance(pane)
    }

    /// Lets go of a current match that cannot be followed any more, as when
    /// all of the scrollback has been printed anew: a line that reads the same
    /// is not taken for it. The next move goes from the view, as a new text
    /// does.
    fn forget_lost(&mut self, pane: Pane<'_>) {
        if self
            .current
            .is_some_and(|current| current.moved(pane).is_none())
        {
            (self.current, self.index) = (None, None);
            self.anchor = Kept::new(view_bottom(pane), pane);
            self.want = Some(Want::Nearest);
        }
    }

    /// Whether a copy of the pane of `columns` and `rows` is of a grid of
    /// another size than the one the matches were read from, which asks for
    /// [`Finder::advance`].
    pub fn is_resized(&self, (columns, rows): (u16, u16)) -> bool {
        self.size != (usize::from(columns), usize::from(rows))
    }

    /// Takes note of the copy of the pane, of `columns` and `rows`: whether it
    /// shows the current match.
    pub fn looked_at(&mut self, copy: (u16, u16), current_shown: bool) {
        // Not while that match is looked for anew, or before it is.
        if !self.is_resized(copy) && !matches!(self.want, Some(Want::Again { .. })) {
            self.shown = current_shown;
        }
    }

    /// Takes over another size of the grid: it is read again, as a new width
    /// breaks its lines anew, and the current match is looked for by the text
    /// of its line and its place among the matches.
    fn fit(&mut self, pane: Pane<'_>) {
        if self.size == size_of(pane) {
            return;
        }
        if let (Some(current), Some(place)) = (self.current, self.index) {
            let steps = match self.want {
                Some(Want::Steps(steps)) => steps,
                _ => 0,
            };
            let line = current.at.line;
            self.want = Some(Want::Again { line, place, steps });
            self.current = None;
        }
        self.restart(pane);
    }

    fn restart(&mut self, pane: Pane<'_>) {
        self.scan = Scan::default();
        self.size = size_of(pane);
        self.alternate = pane.alternate;
        self.index = None;
    }

    /// Whether there is more to read, one slice at a time.
    pub fn is_scanning(&self) -> bool {
        self.needle.is_some() && !self.scan.is_done()
    }

    /// Reads one slice more. Returns the current match when this has just
    /// decided which it is, so that it can be brought into view.
    pub fn advance(&mut self, pane: Pane<'_>) -> Option<Found> {
        self.fit(pane);
        let needle = self.needle.as_ref()?;
        if self.alternate != pane.alternate {
            self.scan = Scan::default();
            self.alternate = pane.alternate;
            self.index = None;
        }
        self.scan
            .run(pane.grid, needle, t3k_core::search::SLICE_CELLS);
        self.resolve(pane)
    }

    fn resolve(&mut self, pane: Pane<'_>) -> Option<Found> {
        // A move that is waited for may lose its starting point between two
        // slices. Counting alone moves nothing.
        if self.want.is_some() {
            self.forget_lost(pane);
        }
        let Some(want) = self.want else {
            // The scan only went on counting.
            self.index = self
                .current
                .and_then(|current| same_as(self.scan.found(), &current.at, current.moved(pane)?));
            return None;
        };
        let done = self.scan.is_done();
        let found = self.scan.found();
        let (index, steps) = match (want, self.current) {
            (Want::Steps(steps), Some(current)) => {
                // Followed, or it would have been let go above.
                let moved = current.moved(pane).unwrap_or(0);
                let line = moved_up(current.at.start.line, moved);
                // Not read that far yet.
                if !done && self.scan.unread().is_some_and(|unread| unread >= line) {
                    return None;
                }
                match same_as(found, &current.at, moved) {
                    Some(index) => (Some(index), steps),
                    // It is gone. The match above its place is one step older
                    // already.
                    None => match first_at_or_above(found, line) {
                        Some(index) if steps > 0 => (Some(index), steps - 1),
                        Some(index) => (Some(index), steps),
                        None => (found.len().checked_sub(1).filter(|_| done), steps),
                    },
                }
            }
            // A move from no match, as when output has brought the first ones,
            // lands on the newest.
            (Want::Steps(steps), None) => {
                ((!found.is_empty()).then_some(0), steps - steps.signum())
            }
            (Want::Again { line, place, steps }, _) => {
                let same = |index: usize| found.get(index).is_some_and(|found| found.line == line);
                let index = if same(place) {
                    Some(place)
                } else if !done {
                    return None;
                } else {
                    (0..found.len())
                        .filter(|&index| same(index))
                        .min_by_key(|index| index.abs_diff(place))
                };
                (index, steps)
            }
            (Want::Nearest, _) => {
                let line = match self.anchor.moved(pane) {
                    Some(moved) => moved_up(self.anchor.at, moved),
                    None => view_bottom(pane),
                };
                let wrapped = (done && !found.is_empty()).then_some(0);
                (first_at_or_above(found, line).or(wrapped), 0)
            }
        };
        let Some(mut index) = index else {
            if done {
                (self.current, self.index, self.want) = (None, None, None);
            }
            return None;
        };
        let toward = if steps > 0 {
            Toward::Older
        } else {
            Toward::Newer
        };
        let mut left = steps.unsigned_abs();
        // No further than once around, however many steps were asked for.
        if done && let Ok(count) = u32::try_from(found.len()) {
            left %= count.max(1);
        }
        while left > 0 {
            let next = step(index, found.len(), toward, done);
            if next == index {
                break;
            }
            index = next;
            left -= 1;
        }
        let chosen = *found.get(index)?;
        // What is still to be read is waited for: older matches, or the oldest
        // to come round to from the newest.
        self.want = (left > 0 && !done).then(|| {
            let left = i32::try_from(left).unwrap_or(i32::MAX);
            Want::Steps(if toward == Toward::Older { left } else { -left })
        });
        self.current = Some(Kept::new(chosen, pane));
        self.index = Some(index);
        if !matches!(want, Want::Nearest) {
            self.anchor = Kept::new(chosen.start.line, pane);
        }
        // A new size alone does not take a view back to a match that was not
        // in it.
        let asked = !matches!(want, Want::Again { steps: 0, .. }) || self.shown;
        (self.want.is_none() && asked).then_some(chosen)
    }

    /// What the highlighting of the screen needs: the text looked for and the
    /// current match with the stamp made when it was there.
    pub fn marked(&self) -> Option<(&Needle, Option<(Found, Stamp)>)> {
        let current = self.current.map(|kept| (kept.at, kept.stamp));
        Some((self.needle.as_ref()?, current))
    }

    /// The place of the current match counted from 1, the newest being the
    /// first, and the number of matches found.
    pub fn position(&self) -> (Option<usize>, usize) {
        let place = self.index.map(|index| index + 1);
        (place, self.scan.found().len())
    }

    /// Whether more matches than were counted may be there.
    pub fn is_partial(&self) -> bool {
        self.is_scanning() || self.scan.is_capped()
    }

    /// What the bar says about the matches, and whether there are none.
    pub fn status(&self) -> (String, bool) {
        if self.needle.is_none() {
            return (String::new(), false);
        }
        let (place, count) = self.position();
        let more = if self.is_partial() { "+" } else { "" };
        match place {
            Some(place) => (format!("{place} of {count}{more}"), false),
            None if count > 0 => (format!("{count}{more} found"), false),
            None if self.is_scanning() => ("Searching".to_owned(), false),
            None => ("No matches".to_owned(), true),
        }
    }
}

#[cfg(test)]
mod tests;
