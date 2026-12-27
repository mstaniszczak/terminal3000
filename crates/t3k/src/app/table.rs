//! The panes by identifier, which of them are shown and in what order, and the
//! ones that are still closing. Generic over what a pane is, so that all of it
//! is tested without a shell or a window.
//!
//! The entries are kept in one vector, the shown ones first in reading order:
//! the renderer takes what is shown as a slice. A pane is found by looking
//! through the identifiers, of which there are a few hundred at the most.

use std::ops::{Deref, DerefMut};
use std::time::{Duration, Instant};

use t3k_core::Pane;
use t3k_core::model::PaneId;

use crate::frame::PaneFrame;

/// A pane in the table. It reads as the pane itself.
#[derive(Debug)]
pub struct Entry<S> {
    id: PaneId,
    pane: S,
}

impl<S> Entry<S> {
    pub fn id(&self) -> PaneId {
        self.id
    }
}

impl<S> Deref for Entry<S> {
    type Target = S;

    fn deref(&self) -> &S {
        &self.pane
    }
}

impl<S> DerefMut for Entry<S> {
    fn deref_mut(&mut self) -> &mut S {
        &mut self.pane
    }
}

impl<S: AsRef<PaneFrame>> AsRef<PaneFrame> for Entry<S> {
    fn as_ref(&self) -> &PaneFrame {
        self.pane.as_ref()
    }
}

impl<S: AsMut<PaneFrame>> AsMut<PaneFrame> for Entry<S> {
    fn as_mut(&mut self) -> &mut PaneFrame {
        self.pane.as_mut()
    }
}

#[derive(Debug)]
pub struct PaneTable<S> {
    /// The shown panes first, in reading order, then the others.
    entries: Vec<Entry<S>>,
    shown: usize,
}

impl<S> Default for PaneTable<S> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            shown: 0,
        }
    }
}

impl<S> PaneTable<S> {
    /// Adds a pane, which is not shown until [`PaneTable::show`] names it. An
    /// identifier that is taken gives the pane back.
    pub fn insert(&mut self, id: PaneId, pane: S) -> Result<(), S> {
        if self.index(id).is_some() {
            return Err(pane);
        }
        self.entries.push(Entry { id, pane });
        Ok(())
    }

    /// Takes a pane out, for whoever ends it. The others keep their order.
    pub fn remove(&mut self, id: PaneId) -> Option<S> {
        let index = self.index(id)?;
        if index < self.shown {
            self.shown -= 1;
        }
        Some(self.entries.remove(index).pane)
    }

    /// Shows the panes of `order`, in that reading order, and no others. An
    /// identifier that is not in the table, or named before, is skipped.
    pub fn show(&mut self, order: &[PaneId]) {
        let mut shown = 0;
        for &id in order {
            let found = self.entries[shown..]
                .iter()
                .position(|entry| entry.id == id);
            if let Some(found) = found {
                // What was between keeps its order.
                self.entries[shown..=shown + found].rotate_right(1);
                shown += 1;
            }
        }
        self.shown = shown;
    }

    /// The number of panes, shown or not.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Every pane: the shown ones first, in reading order.
    pub fn all(&self) -> &[Entry<S>] {
        &self.entries
    }

    pub fn all_mut(&mut self) -> &mut [Entry<S>] {
        &mut self.entries
    }

    /// The shown panes, in reading order.
    pub fn shown(&self) -> &[Entry<S>] {
        &self.entries[..self.shown]
    }

    pub fn shown_mut(&mut self) -> &mut [Entry<S>] {
        &mut self.entries[..self.shown]
    }

    /// The panes that are not shown.
    pub fn hidden(&self) -> &[Entry<S>] {
        &self.entries[self.shown..]
    }

    fn index(&self, id: PaneId) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }

    pub fn get(&self, id: PaneId) -> Option<&S> {
        self.index(id).map(|index| &self.entries[index].pane)
    }

    pub fn get_mut(&mut self, id: PaneId) -> Option<&mut S> {
        self.index(id).map(|index| &mut self.entries[index].pane)
    }

    /// Where a shown pane stands in the reading order.
    pub fn position(&self, id: PaneId) -> Option<usize> {
        self.shown().iter().position(|entry| entry.id == id)
    }

    /// The shown pane at this place in the reading order.
    pub fn id_at(&self, position: usize) -> Option<PaneId> {
        self.shown().get(position).map(Entry::id)
    }
}

/// What can be told to close and then waited for.
pub trait Closable {
    /// Starts to close; returns at once.
    fn request_shutdown(&self);
    /// Waits, at most this long, and returns whether it has closed.
    fn wait_closed(&self, limit: Duration) -> bool;
}

impl Closable for Pane {
    fn request_shutdown(&self) {
        Pane::request_shutdown(self);
    }

    fn wait_closed(&self, limit: Duration) -> bool {
        Pane::wait_closed(self, limit)
    }
}

/// How soon after a pane was asked to close it is first looked at, and the
/// longest pause between two looks.
const REAP_FIRST: Duration = Duration::from_millis(20);
const REAP_PAUSE: Duration = Duration::from_secs(1);
/// A pane that has not closed after this long is reported.
pub const CLOSE_OVERDUE: Duration = Duration::from_secs(10);

/// The panes that were taken out and whose threads are still ending. A pane
/// does not say when it has closed, so they are looked at from time to time,
/// and only while there is one.
#[derive(Debug)]
pub struct ClosingPanes<P = Pane> {
    panes: Vec<Leaving<P>>,
    /// When to look next, and the pause that led there.
    look: Option<(Instant, Duration)>,
}

#[derive(Debug)]
struct Leaving<P> {
    pane: P,
    /// When it was asked to close.
    since: Instant,
    /// It has been reported as overdue.
    reported: bool,
}

impl<P> Default for ClosingPanes<P> {
    fn default() -> Self {
        Self {
            panes: Vec::new(),
            look: None,
        }
    }
}

impl<P: Closable> ClosingPanes<P> {
    /// Asks a pane to close, without waiting for it.
    pub fn add(&mut self, pane: P, now: Instant) {
        pane.request_shutdown();
        self.panes.push(Leaving {
            pane,
            since: now,
            reported: false,
        });
        let first = now + REAP_FIRST;
        let at = self.look.map_or(first, |(at, _)| at.min(first));
        self.look = Some((at, REAP_FIRST));
    }

    /// The panes that have not been seen to have closed.
    pub fn len(&self) -> usize {
        self.panes.len()
    }

    /// The moment to call [`ClosingPanes::reap`]; `None` while nothing is
    /// closing.
    pub fn deadline(&self) -> Option<Instant> {
        self.look.map(|(at, _)| at)
    }

    /// Lets go of those that have closed, if it is time to look. Returns how
    /// many of the others have just been found to take longer than
    /// [`CLOSE_OVERDUE`]; each is counted once.
    pub fn reap(&mut self, now: Instant) -> usize {
        let Some((at, pause)) = self.look else {
            return 0;
        };
        if now < at {
            return 0;
        }
        self.panes
            .retain(|leaving| !leaving.pane.wait_closed(Duration::ZERO));
        let mut overdue = 0;
        for leaving in &mut self.panes {
            if !leaving.reported && now.saturating_duration_since(leaving.since) >= CLOSE_OVERDUE {
                leaving.reported = true;
                overdue += 1;
            }
        }
        // Rarer and rarer, for a pane that takes long to go.
        let pause = (pause * 2).min(REAP_PAUSE);
        self.look = (!self.panes.is_empty()).then(|| (now + pause, pause));
        overdue
    }

    /// Waits for all of them with one `limit` for all. Returns whether all
    /// closed in time, which ends the processes attached to them.
    pub fn wait_all(&self, limit: Duration) -> bool {
        close_all(
            &self.panes,
            limit,
            // Each was asked when it was added.
            |_| {},
            |leaving, left| leaving.pane.wait_closed(left),
            Instant::now,
        )
    }
}

/// Asks every item to close and then waits for each with what is left of one
/// `limit` for all: each closes on its own thread. Returns whether all did in
/// time.
fn close_all<T>(
    items: &[T],
    limit: Duration,
    request: impl Fn(&T),
    mut wait: impl FnMut(&T, Duration) -> bool,
    mut clock: impl FnMut() -> Instant,
) -> bool {
    for item in items {
        request(item);
    }
    let end = clock() + limit;
    let mut all = true;
    for item in items {
        // Every one is waited for, however the ones before it did.
        all &= wait(item, end.saturating_duration_since(clock()));
    }
    all
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use t3k_core::model::Ids;

    use super::*;

    /// A table of panes `a`, `b`, `c`, ... with `shown` of them shown.
    fn table(names: &str, shown: usize) -> (PaneTable<char>, Vec<PaneId>) {
        let mut ids = Ids::<PaneId>::new();
        let mut table = PaneTable::default();
        let all: Vec<PaneId> = names
            .chars()
            .map(|name| {
                let id = ids.allocate().expect("an identifier");
                table.insert(id, name).expect("new");
                id
            })
            .collect();
        table.show(&all[..shown]);
        (table, all)
    }

    fn names(entries: &[Entry<char>]) -> String {
        entries.iter().map(|entry| **entry).collect()
    }

    #[test]
    fn a_pane_is_found_by_its_identifier() {
        let (mut table, ids) = table("abc", 3);
        assert_eq!(table.len(), 3);
        assert_eq!(table.get(ids[1]), Some(&'b'));
        assert_eq!(table.position(ids[2]), Some(2));
        assert_eq!(table.id_at(0), Some(ids[0]));
        assert_eq!(table.id_at(3), None);
        *table.get_mut(ids[0]).expect("there") = 'x';
        assert_eq!(names(table.shown()), "xbc");
        assert_eq!(table.shown()[1].id(), ids[1]);
    }

    #[test]
    fn an_inserted_pane_is_not_shown_until_named() {
        let (mut table, ids) = table("abc", 0);
        assert_eq!(table.len(), 3);
        assert_eq!(names(table.shown()), "");
        assert_eq!(names(table.all()), "abc");
        assert_eq!(table.position(ids[0]), None);
        assert_eq!(table.id_at(0), None);
        assert_eq!(table.get(ids[0]), Some(&'a'));
        table.show(&[ids[2]]);
        assert_eq!(names(table.shown()), "c");
    }

    #[test]
    fn a_taken_identifier_is_refused() {
        let (mut table, ids) = table("ab", 2);
        assert_eq!(table.insert(ids[1], 'x'), Err('x'));
        assert_eq!(names(table.all()), "ab");
    }

    #[test]
    fn the_reading_order_is_what_show_says() {
        let (mut table, ids) = table("abcde", 5);
        table.show(&[ids[3], ids[0], ids[4]]);
        assert_eq!(names(table.shown()), "dae");
        // The hidden ones keep their order.
        assert_eq!(names(table.all()), "daebc");
        assert_eq!(table.position(ids[1]), None);
        // Unknown and repeated identifiers are skipped.
        let unknown = PaneId::new(99).expect("not zero");
        table.show(&[ids[1], unknown, ids[1], ids[0]]);
        assert_eq!(names(table.shown()), "ba");
        assert_eq!(table.len(), 5);
        table.show(&[]);
        assert_eq!(names(table.shown()), "");
    }

    #[test]
    fn removing_a_pane_keeps_the_order_of_the_others() {
        let (mut table, ids) = table("abcde", 3);
        assert_eq!(table.remove(ids[1]), Some('b'));
        assert_eq!(names(table.shown()), "ac");
        assert_eq!(names(table.all()), "acde");
        // A hidden one leaves what is shown as it is.
        assert_eq!(table.remove(ids[4]), Some('e'));
        assert_eq!(names(table.shown()), "ac");
        // Gone is gone, and so is its place.
        assert_eq!(table.remove(ids[1]), None);
        assert_eq!(table.get(ids[1]), None);
        assert_eq!(table.position(ids[2]), Some(1));
        for id in [ids[0], ids[2], ids[3]] {
            table.remove(id).expect("there");
        }
        assert_eq!(table.len(), 0);
        assert_eq!(names(table.shown()), "");
    }

    /// Notes what was done to it; closes when `closed` is set.
    #[derive(Default)]
    struct Fake {
        name: char,
        closed: Rc<Cell<bool>>,
        log: Rc<RefCell<String>>,
    }

    impl Closable for Fake {
        fn request_shutdown(&self) {
            self.log.borrow_mut().push(self.name);
        }

        fn wait_closed(&self, _: Duration) -> bool {
            self.closed.get()
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.log.borrow_mut().push('-');
            self.log.borrow_mut().push(self.name);
        }
    }

    /// A pane to close, the flag that says it has, and the log both write to.
    fn closable(name: char, log: &Rc<RefCell<String>>) -> (Fake, Rc<Cell<bool>>) {
        let closed = Rc::new(Cell::new(false));
        let pane = Fake {
            name,
            closed: Rc::clone(&closed),
            log: Rc::clone(log),
        };
        (pane, closed)
    }

    #[test]
    fn a_closing_pane_is_kept_until_it_has_closed() {
        let log = Rc::new(RefCell::new(String::new()));
        let mut closing = ClosingPanes::default();
        let start = Instant::now();
        let (a, a_closed) = closable('a', &log);
        let (b, b_closed) = closable('b', &log);
        closing.add(a, start);
        closing.add(b, start);
        assert_eq!(*log.borrow(), "ab", "each asked at once, none let go");
        assert!(!closing.wait_all(Duration::ZERO));
        a_closed.set(true);
        closing.reap(start + REAP_FIRST);
        assert_eq!(*log.borrow(), "ab-a");
        assert_eq!(closing.len(), 1);
        b_closed.set(true);
        assert!(closing.wait_all(Duration::ZERO));
        // Waiting asks nobody again.
        assert_eq!(*log.borrow(), "ab-a");
    }

    #[test]
    fn there_is_a_deadline_only_while_something_is_closing() {
        let log = Rc::new(RefCell::new(String::new()));
        let mut closing = ClosingPanes::default();
        let start = Instant::now();
        assert_eq!(closing.deadline(), None);
        closing.reap(start);
        assert_eq!(closing.deadline(), None);

        let (a, closed) = closable('a', &log);
        closing.add(a, start);
        assert_eq!(closing.deadline(), Some(start + REAP_FIRST));
        // Not looked at before its time.
        closed.set(true);
        closing.reap(start);
        assert_eq!(closing.len(), 1);
        closing.reap(start + REAP_FIRST);
        assert_eq!((closing.len(), closing.deadline()), (0, None));
        assert_eq!(*log.borrow(), "a-a");
    }

    #[test]
    fn a_pane_that_takes_long_is_looked_at_more_and_more_rarely() {
        let log = Rc::new(RefCell::new(String::new()));
        let mut closing = ClosingPanes::default();
        let start = Instant::now();
        let (a, _closed) = closable('a', &log);
        closing.add(a, start);
        let mut now = start;
        let mut pauses = Vec::new();
        for _ in 0..8 {
            let at = closing.deadline().expect("still closing");
            pauses.push((at - now).as_millis());
            now = at;
            closing.reap(now);
        }
        assert_eq!(pauses, [20, 40, 80, 160, 320, 640, 1000, 1000]);
        // Another pane is looked at soon again.
        let (b, _closed) = closable('b', &log);
        closing.add(b, now);
        assert_eq!(closing.deadline(), Some(now + REAP_FIRST));
    }

    #[test]
    fn a_pane_that_never_closes_is_reported_once() {
        let log = Rc::new(RefCell::new(String::new()));
        let mut closing = ClosingPanes::default();
        let start = Instant::now();
        let (a, _a_closed) = closable('a', &log);
        let (b, b_closed) = closable('b', &log);
        closing.add(a, start);
        closing.add(b, start);
        let mut now = start;
        let mut reported = Vec::new();
        while now < start + CLOSE_OVERDUE * 3 {
            now = closing.deadline().expect("still closing");
            // The second one closes in time.
            b_closed.set(now > start + CLOSE_OVERDUE / 2);
            let overdue = closing.reap(now);
            if overdue > 0 {
                reported.push((overdue, now - start >= CLOSE_OVERDUE));
            }
        }
        assert_eq!(reported, [(1, true)]);
        assert_eq!(closing.len(), 1);
    }

    #[test]
    fn all_panes_close_within_one_shared_limit() {
        let start = Instant::now();
        let limit = Duration::from_secs(2);
        let elapsed = Cell::new(Duration::ZERO);
        let calls = RefCell::new(Vec::new());
        // What each takes to close, in milliseconds.
        let close = |took: &[u64]| {
            elapsed.set(Duration::ZERO);
            calls.borrow_mut().clear();
            close_all(
                took,
                limit,
                |_| calls.borrow_mut().push(None),
                |&took, left| {
                    calls.borrow_mut().push(Some(left));
                    let took = Duration::from_millis(took);
                    elapsed.set(elapsed.get() + took.min(left));
                    took <= left
                },
                || start + elapsed.get(),
            )
        };
        let waited = |ms| Some(Duration::from_millis(ms));
        assert!(close(&[500, 700, 0]));
        assert_eq!(
            *calls.borrow(),
            [None, None, None, waited(2000), waited(1500), waited(800)]
        );
        // One that takes it all leaves nothing, and the rest are still waited
        // for, which finds the ones that are done.
        assert!(!close(&[1500, 900, 0]));
        assert_eq!(
            *calls.borrow(),
            [None, None, None, waited(2000), waited(500), waited(0)]
        );
    }
}
