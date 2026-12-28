//! Questions about several panes: which to go to, and what a tab shows.
//!
//! A failed pane needs the user like a waiting one, so both are in the order of
//! "waited longest first"; panes that have waited since the same time keep the
//! order they are given in.

use super::state::Status;

/// The pane that has waited longest.
pub fn longest_waiting<Id>(panes: impl IntoIterator<Item = (Id, Status)>) -> Option<Id> {
    panes
        .into_iter()
        .filter_map(|(id, status)| Some((status.since()?, id)))
        .min_by_key(|&(since, _)| since)
        .map(|(_, id)| id)
}

/// The waiting pane after `current` in the order "waited longest first", the
/// first one after the last, so that asking again visits them all. The first
/// one too where `current` is none or does not wait (any more); `current`
/// itself when it is the only one.
pub fn next_waiting<Id: Copy + PartialEq>(
    current: Option<Id>,
    panes: impl IntoIterator<Item = (Id, Status)>,
) -> Option<Id> {
    let mut waiting: Vec<(u64, Id)> = panes
        .into_iter()
        .filter_map(|(id, status)| Some((status.since()?, id)))
        .collect();
    waiting.sort_by_key(|&(since, _)| since);
    let next = current
        .and_then(|current| waiting.iter().position(|&(_, id)| id == current))
        .map_or(0, |at| at + 1);
    waiting
        .get(next)
        .or_else(|| waiting.first())
        .map(|&(_, id)| id)
}

/// What a set of panes, such as a tab, shows: waiting if any pane waits, else
/// failed if any failed, else done if any is done, else empty. A waiting pane
/// thus takes precedence over one that failed earlier, and working and
/// background work are not shown on a tab. `since` is the earliest of the panes
/// of that kind, and `why` belongs to that pane.
pub fn summarize(statuses: impl IntoIterator<Item = Status>) -> Status {
    // Waiting, then failed, then done; among equals the earliest.
    let rank = |status: &Status| match status {
        Status::Waiting { since, .. } => (0, *since),
        Status::Failed { since } => (1, *since),
        Status::Done => (2, 0),
        _ => (3, 0),
    };
    statuses
        .into_iter()
        .min_by_key(rank)
        .filter(|status| rank(status).0 < 3)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::super::state::Why;
    use super::*;

    fn waiting(since: u64) -> Status {
        Status::Waiting {
            why: Why::Text,
            since,
        }
    }

    fn failed(since: u64) -> Status {
        Status::Failed { since }
    }

    const OTHERS: [Status; 5] = [
        Status::Empty,
        Status::Idle,
        Status::Working,
        Status::Background,
        Status::Done,
    ];

    #[test]
    fn the_longest_waiting_pane_is_the_one_with_the_earliest_start() {
        let none: [(u32, Status); 0] = [];
        assert_eq!(longest_waiting(none), None);
        assert_eq!(longest_waiting((0..).zip(OTHERS)), None);
        assert_eq!(
            longest_waiting([(1, waiting(30)), (2, Status::Done), (3, waiting(10))]),
            Some(3)
        );
        assert_eq!(
            longest_waiting([(1, waiting(30)), (2, failed(20))]),
            Some(2),
            "a failed pane counts"
        );
        assert_eq!(
            longest_waiting([(1, failed(5)), (2, waiting(5))]),
            Some(1),
            "ties go by the order given"
        );
        assert_eq!(longest_waiting([(2, waiting(5)), (1, failed(5))]), Some(2));
    }

    #[test]
    fn asking_for_the_next_one_visits_every_waiting_pane_and_returns() {
        let panes = [
            (1, waiting(30)),
            (2, Status::Working),
            (3, failed(10)),
            (4, waiting(20)),
            (5, waiting(20)),
        ];
        let mut current = None;
        let mut visited = Vec::new();
        for _ in 0..5 {
            current = next_waiting(current, panes);
            visited.extend(current);
        }
        assert_eq!(visited, [3, 4, 5, 1, 3]);
    }

    #[test]
    fn the_next_one_from_a_pane_that_does_not_wait_is_the_longest_waiting() {
        let panes = [(1, waiting(30)), (2, Status::Idle), (3, waiting(10))];
        assert_eq!(next_waiting(Some(2), panes), Some(3));
        assert_eq!(next_waiting(Some(9), panes), Some(3));
        assert_eq!(next_waiting(Some(1), [(1, waiting(30))]), Some(1));
        assert_eq!(next_waiting(Some(1), [(1, Status::Done)]), None);
        assert_eq!(next_waiting::<u32>(None, []), None);
    }

    #[test]
    fn a_set_shows_waiting_before_failed_before_done() {
        assert_eq!(summarize([]), Status::Empty);
        assert_eq!(
            summarize([Status::Idle, Status::Working, Status::Background]),
            Status::Empty
        );
        assert_eq!(summarize(OTHERS), Status::Done);
        assert_eq!(summarize([Status::Done, failed(9), failed(4)]), failed(4));
        let permission = Status::Waiting {
            why: Why::Permission,
            since: 7,
        };
        assert_eq!(
            summarize([failed(1), waiting(8), Status::Done, permission]),
            permission
        );
    }
}
