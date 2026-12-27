//! The windows of the application and which of them is being served. Everything
//! that is about one window reads and changes the served one, as if there were
//! no other: [`Windows`] stands for it wherever a window is wanted. Generic over
//! what a window is, so that the rules are tested without one.

use std::ops::{Deref, DerefMut};

use t3k_core::model::{PaneId, WindowId};

use super::table::PaneTable;

/// What the list needs to know of a window.
pub trait Identified {
    fn id(&self) -> WindowId;
}

/// The windows in the order they were opened; there is always at least one.
/// It reads as the one being served.
#[derive(Debug)]
pub struct Windows<W> {
    all: Vec<W>,
    /// The place of the served window in `all`.
    served: usize,
}

impl<W> Deref for Windows<W> {
    type Target = W;

    fn deref(&self) -> &W {
        &self.all[self.served]
    }
}

impl<W> DerefMut for Windows<W> {
    fn deref_mut(&mut self) -> &mut W {
        &mut self.all[self.served]
    }
}

impl<W: Identified> Windows<W> {
    pub fn new(first: W) -> Self {
        Self {
            all: vec![first],
            served: 0,
        }
    }

    /// Adds a window, which is not served by that.
    pub fn push(&mut self, window: W) {
        self.all.push(window);
    }

    /// Takes a window out that `closed` says is closed, unless it is the only
    /// one. If it is the served one, the first that is not closed is served
    /// from now on.
    pub fn take_closed(&mut self, closed: impl Fn(&W) -> bool) -> Option<W> {
        if self.all.len() == 1 {
            return None;
        }
        let place = self.all.iter().position(&closed)?;
        let window = self.all.remove(place);
        if self.served > place {
            self.served -= 1;
        } else if self.served == place {
            let open = self.all.iter().position(|window| !closed(window));
            self.served = open.unwrap_or(0);
        }
        Some(window)
    }

    pub fn iter(&self) -> impl Iterator<Item = &W> + Clone {
        self.all.iter()
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut W> {
        self.all.iter_mut()
    }

    /// The identifier of the window at `place` in the order of opening.
    pub fn id_at(&self, place: usize) -> Option<WindowId> {
        self.all.get(place).map(Identified::id)
    }

    pub fn at_mut(&mut self, place: usize) -> Option<&mut W> {
        self.all.get_mut(place)
    }

    /// Serves the window `id` from now on and returns the one served before.
    /// `None` changes nothing: there is no such window.
    pub fn serve(&mut self, id: WindowId) -> Option<WindowId> {
        let place = self.all.iter().position(|window| window.id() == id)?;
        let before = self.all[self.served].id();
        self.served = place;
        Some(before)
    }
}

/// Whether the loop ends: `closed` says of each window whether it is closed,
/// and `with_last` whether the program goes with the last one.
pub fn is_over(mut closed: impl Iterator<Item = bool>, with_last: bool) -> bool {
    with_last && closed.all(|closed| closed)
}

/// The window a message to the user goes to: the one used `last`, or the first
/// if that is not among the `open` ones any more.
pub fn front(open: impl Iterator<Item = WindowId>, last: WindowId) -> Option<WindowId> {
    let mut first = None;
    for id in open {
        if id == last {
            return Some(id);
        }
        first = first.or(Some(id));
    }
    first
}

/// Why a program may not replace what the user has copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyRefusal {
    PaneNotFocused,
    WindowNotActive,
}

/// Whether a program may replace what the user has copied: only the one in the
/// focused pane of the window the user is in. Every window has a focused pane;
/// `active` says that the window of `pane` is the active one of the system.
pub fn may_copy(pane: PaneId, focus: PaneId, active: bool) -> Result<(), CopyRefusal> {
    if pane != focus {
        Err(CopyRefusal::PaneNotFocused)
    } else if !active {
        Err(CopyRefusal::WindowNotActive)
    } else {
        Ok(())
    }
}

/// The pane `id`, in whichever of the tables it is.
pub fn find_pane<'a, S: 'a>(
    mut tables: impl Iterator<Item = &'a mut PaneTable<S>>,
    id: PaneId,
) -> Option<&'a mut S> {
    tables.find_map(|table| table.get_mut(id))
}

#[cfg(test)]
mod tests {
    use t3k_core::model::Ids;

    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    struct Fake(WindowId, char);

    impl Identified for Fake {
        fn id(&self) -> WindowId {
            self.0
        }
    }

    fn id(number: u32) -> WindowId {
        WindowId::new(number).expect("not zero")
    }

    fn windows(names: &str) -> Windows<Fake> {
        let all = names.chars().zip(1..).map(|(name, at)| Fake(id(at), name));
        Windows {
            all: all.collect(),
            served: 0,
        }
    }

    #[test]
    fn it_reads_as_the_served_window() {
        let mut windows = windows("abc");
        assert_eq!(windows.1, 'a');
        assert_eq!(windows.serve(id(3)), Some(id(1)));
        assert_eq!(windows.1, 'c');
        windows.1 = 'z';
        assert_eq!(windows.serve(id(1)), Some(id(3)));
        assert_eq!(names(&windows), "abz");
        // A window that is not there leaves the served one alone.
        assert_eq!(windows.serve(id(4)), None);
        assert_eq!(windows.1, 'a');
    }

    fn names(windows: &Windows<Fake>) -> String {
        windows.iter().map(|window| window.1).collect()
    }

    #[test]
    fn a_closed_window_is_taken_out_and_another_is_served() {
        let closed = |names: &'static str| move |window: &Fake| names.contains(window.1);
        let mut all = windows("abc");
        assert_eq!(all.take_closed(closed("")), None);
        // One before the served one, which goes on being served.
        all.serve(id(2));
        assert_eq!(all.take_closed(closed("a")), Some(Fake(id(1), 'a')));
        assert_eq!((all.1, names(&all).as_str()), ('b', "bc"));
        // The served one.
        assert_eq!(all.take_closed(closed("b")), Some(Fake(id(2), 'b')));
        assert_eq!((all.1, names(&all).as_str()), ('c', "c"));
        // The last one stays.
        assert_eq!(all.take_closed(closed("c")), None);
        assert_eq!(all.1, 'c');
        all.push(Fake(id(9), 'z'));
        assert_eq!((all.1, names(&all).as_str()), ('c', "cz"));
        // An open one is served rather than another that is closed too.
        let mut all = windows("abc");
        assert_eq!(all.take_closed(closed("ab")), Some(Fake(id(1), 'a')));
        assert_eq!(all.1, 'c');
    }

    #[test]
    fn the_program_ends_with_its_last_window() {
        assert!(!is_over([true, false].into_iter(), true));
        assert!(!is_over([false].into_iter(), true));
        assert!(is_over([true].into_iter(), true));
        assert!(is_over([true, true].into_iter(), true));
        assert!(!is_over([true].into_iter(), false));
    }

    /// Regression: a program could replace what the user had copied while the
    /// user worked in another application.
    #[test]
    fn only_the_focused_pane_of_the_active_window_may_copy() {
        let pane = |raw| PaneId::new(raw).expect("an id");
        assert_eq!(may_copy(pane(1), pane(1), true), Ok(()));
        assert_eq!(
            may_copy(pane(1), pane(1), false),
            Err(CopyRefusal::WindowNotActive)
        );
        for active in [true, false] {
            assert_eq!(
                may_copy(pane(3), pane(1), active),
                Err(CopyRefusal::PaneNotFocused)
            );
        }
    }

    #[test]
    fn a_message_goes_to_the_window_used_last() {
        let open = || [1, 2, 3].map(id).into_iter();
        assert_eq!(front(open(), id(2)), Some(id(2)));
        assert_eq!(front(open(), id(7)), Some(id(1)));
        assert_eq!(front(std::iter::empty(), id(1)), None);
    }

    #[test]
    fn a_wake_finds_its_pane_in_any_window() {
        let mut ids = Ids::<PaneId>::new();
        let mut new = || ids.allocate().expect("an identifier");
        let (first, second, gone) = (new(), new(), new());
        let mut tables = [PaneTable::default(), PaneTable::default()];
        assert!(tables[0].insert(first, 'a').is_ok());
        assert!(tables[1].insert(second, 'b').is_ok());
        assert_eq!(find_pane(tables.iter_mut(), first), Some(&mut 'a'));
        assert_eq!(find_pane(tables.iter_mut(), second), Some(&mut 'b'));
        assert_eq!(find_pane(tables.iter_mut(), gone), None);
    }
}
