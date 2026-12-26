//! The panes that nobody draws, those of the tabs that are not shown and those
//! behind a zoomed pane, and what that means for their wakes. Generic over what
//! a pane is, so that the rules are tested without a shell.
//!
//! A hidden pane keeps parsing. Its wake is answered without a copy, together
//! with those of the other hidden panes and no sooner than
//! [`HIDDEN_PANE_DELAY`] after the first of them. What was not copied stays
//! stale until the pane is shown: waking a hidden pane for it would go round
//! without end.

use std::time::Instant;

use t3k_core::model::PaneId;

use super::table::PaneTable;
use crate::frame::pacing::{Batch, HIDDEN_PANE_DELAY, PaneSchedule};

/// What these rules need to know of a pane.
pub trait Waiting {
    fn schedule(&self) -> &PaneSchedule;
    fn schedule_mut(&mut self) -> &mut PaneSchedule;
    /// Whether its terminal has changes that were not copied.
    fn stale(&self) -> bool;
    /// The user has seen what it printed up to `now`.
    fn mark_seen(&mut self, now: Instant);
}

/// The tab that holds `panes` is left while its panes are still the shown
/// ones: what those on the screen have printed does not count as unseen, also
/// what was not copied yet. A pane behind a zoomed one was not seen.
pub fn leave_tab<S: Waiting>(
    table: &mut PaneTable<S>,
    panes: impl Iterator<Item = PaneId>,
    now: Instant,
) {
    for id in panes {
        if table.position(id).is_none() {
            continue;
        }
        if let Some(pane) = table.get_mut(id) {
            pane.mark_seen(now);
        }
    }
}

/// Gives every shown pane with changes that were not copied a place in the next
/// frame. Hidden panes are left alone.
pub fn wake_stale<S: Waiting>(panes: &mut PaneTable<S>) {
    for pane in panes.shown_mut() {
        let stale = pane.stale();
        pane.schedule_mut().wake |= stale;
    }
}

/// Puts into `due` the hidden panes that are to be looked at now, in place of
/// what it held: those of all windows together. `batch` holds the moment the
/// next look is due.
pub fn take_due<'a, S: Waiting + 'a>(
    tables: impl Iterator<Item = &'a PaneTable<S>>,
    batch: &mut Batch,
    now: Instant,
    due: &mut Vec<PaneId>,
) {
    due.clear();
    let mut woken = tables
        .flat_map(PaneTable::hidden)
        .filter(|pane| pane.schedule().wake)
        .peekable();
    if batch.turn(woken.peek().is_some(), HIDDEN_PANE_DELAY, now) {
        due.extend(woken.map(|pane| pane.id()));
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use t3k_core::model::Ids;

    use super::*;

    #[derive(Default)]
    struct Fake {
        schedule: PaneSchedule,
        stale: bool,
        seen: bool,
    }

    impl Waiting for Fake {
        fn schedule(&self) -> &PaneSchedule {
            &self.schedule
        }

        fn schedule_mut(&mut self) -> &mut PaneSchedule {
            &mut self.schedule
        }

        fn stale(&self) -> bool {
            self.stale
        }

        fn mark_seen(&mut self, _: Instant) {
            self.seen = true;
        }
    }

    /// A table of `count` panes, the first of them shown.
    fn table(count: usize) -> (PaneTable<Fake>, Vec<PaneId>) {
        let mut ids = Ids::<PaneId>::new();
        let mut table = PaneTable::default();
        let all: Vec<PaneId> = (0..count)
            .map(|_| {
                let id = ids.allocate().expect("an identifier");
                assert!(table.insert(id, Fake::default()).is_ok());
                id
            })
            .collect();
        table.show(&all[..1]);
        (table, all)
    }

    /// The tables of a program with one window.
    fn one(table: &PaneTable<Fake>) -> impl Iterator<Item = &PaneTable<Fake>> {
        std::iter::once(table)
    }

    fn wake(table: &mut PaneTable<Fake>, id: PaneId) {
        table.get_mut(id).expect("there").schedule.wake = true;
    }

    /// What a look does to each pane, as the application does it.
    fn look(table: &mut PaneTable<Fake>, due: &[PaneId]) {
        for &id in due {
            let pane = table.get_mut(id).expect("there");
            pane.schedule.wake = false;
            pane.stale = true;
        }
    }

    #[test]
    fn the_first_wake_of_a_hidden_pane_starts_the_delay() {
        let (mut table, ids) = table(3);
        let (mut batch, mut due) = (Batch::default(), Vec::new());
        let start = Instant::now();
        // A shown pane is no reason.
        wake(&mut table, ids[0]);
        take_due(one(&table), &mut batch, start, &mut due);
        assert_eq!((due.as_slice(), batch.deadline()), (&[][..], None));

        wake(&mut table, ids[1]);
        take_due(one(&table), &mut batch, start, &mut due);
        assert!(due.is_empty());
        assert_eq!(batch.deadline(), Some(start + HIDDEN_PANE_DELAY));
        // Another one joins and does not move the moment.
        wake(&mut table, ids[2]);
        take_due(
            one(&table),
            &mut batch,
            start + HIDDEN_PANE_DELAY / 2,
            &mut due,
        );
        assert!(due.is_empty());
        take_due(one(&table), &mut batch, start + HIDDEN_PANE_DELAY, &mut due);
        assert_eq!(due, [ids[1], ids[2]]);
        assert_eq!(batch.deadline(), None);
    }

    #[test]
    fn the_panes_of_all_windows_are_looked_at_together() {
        let mut ids = Ids::<PaneId>::new();
        let mut tables = [PaneTable::default(), PaneTable::default()];
        for table in &mut tables {
            let id = ids.allocate().expect("an identifier");
            assert!(table.insert(id, Fake::default()).is_ok());
            wake(table, id);
        }
        let (mut batch, mut due) = (Batch::default(), Vec::new());
        let start = Instant::now();
        take_due(tables.iter(), &mut batch, start, &mut due);
        assert!(due.is_empty());
        take_due(
            tables.iter(),
            &mut batch,
            start + HIDDEN_PANE_DELAY,
            &mut due,
        );
        let all: Vec<PaneId> = tables.iter().map(|table| table.all()[0].id()).collect();
        assert_eq!(due, all);
    }

    #[test]
    fn without_a_wake_there_is_no_deadline() {
        let (table, _) = table(3);
        let (mut batch, mut due) = (Batch::default(), Vec::new());
        take_due(one(&table), &mut batch, Instant::now(), &mut due);
        assert_eq!(batch.deadline(), None);
    }

    /// Panes that wake again as soon as they are looked at.
    #[test]
    fn a_flood_is_looked_at_four_times_a_second_at_most() {
        let (mut table, ids) = table(4);
        let (mut batch, mut due) = (Batch::default(), Vec::new());
        let start = Instant::now();
        let mut looks = 0;
        for millisecond in 0..1000 {
            let now = start + Duration::from_millis(millisecond);
            for &id in &ids[1..] {
                wake(&mut table, id);
            }
            take_due(one(&table), &mut batch, now, &mut due);
            looks += usize::from(!due.is_empty());
            look(&mut table, &due);
        }
        assert!((1..=4).contains(&looks), "{looks}");
    }

    #[test]
    fn leaving_a_tab_marks_its_shown_panes_as_seen_and_no_others() {
        let (mut table, ids) = table(4);
        table.show(&[ids[0], ids[2]]);
        let unknown = PaneId::new(99).expect("not zero");
        // The last one is of the tab too, behind a zoomed pane.
        leave_tab(
            &mut table,
            [ids[0], unknown, ids[2], ids[3]].into_iter(),
            Instant::now(),
        );
        let seen: Vec<bool> = ids
            .iter()
            .map(|&id| table.get(id).expect("there").seen)
            .collect();
        assert_eq!(seen, [true, false, true, false]);
    }

    #[test]
    fn a_hidden_pane_with_uncopied_changes_does_not_wake() {
        let (mut table, ids) = table(2);
        for &id in &ids {
            table.get_mut(id).expect("there").stale = true;
        }
        wake_stale(&mut table);
        assert!(table.get(ids[0]).expect("there").schedule.wake);
        assert!(!table.get(ids[1]).expect("there").schedule.wake);
        // Shown, it gets its copy.
        table.show(&ids);
        wake_stale(&mut table);
        assert!(table.get(ids[1]).expect("there").schedule.wake);
    }
}
