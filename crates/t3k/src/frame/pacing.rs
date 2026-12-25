//! When to draw and when to sleep. The swap chain's waitable object hands out
//! one token per frame; the token is waited for only while a frame is wanted,
//! so an idle window waits without a limit and draws nothing. If the token does
//! not come, the frame is drawn anyway: a window must not stop updating.

use std::time::{Duration, Instant};

use t3k_core::model::PaneId;

/// Longest wait for the frame token.
pub const FRAME_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Draw,
    /// Wait for messages. With `for_frame`, wait for the frame token too, but
    /// no longer than that.
    Wait {
        for_frame: Option<Duration>,
    },
}

#[derive(Debug, Default)]
pub struct Pacer {
    /// The token was taken and no frame has used it yet.
    ready: bool,
    /// Since when a frame has been waiting for the token.
    waiting_since: Option<Instant>,
}

impl Pacer {
    /// `paced` is false only for benchmarks that present without waiting.
    pub fn step(&mut self, wanted: bool, paced: bool, now: Instant) -> Step {
        if !wanted {
            self.waiting_since = None;
            return Step::Wait { for_frame: None };
        }
        if self.ready || !paced {
            return Step::Draw;
        }
        let since = *self.waiting_since.get_or_insert(now);
        match FRAME_TIMEOUT.checked_sub(now.saturating_duration_since(since)) {
            Some(left) if !left.is_zero() => Step::Wait {
                for_frame: Some(left),
            },
            _ => Step::Draw,
        }
    }

    pub fn ready(&self) -> bool {
        self.ready
    }

    /// The wait on the frame token succeeded.
    pub fn signalled(&mut self) {
        self.ready = true;
    }

    /// A frame was presented and used the token.
    pub fn presented(&mut self) {
        self.reset();
    }

    /// The swap chain was replaced, and its token with it.
    pub fn reset(&mut self) {
        self.ready = false;
        self.waiting_since = None;
    }
}

/// How long after the first wake the panes that are not shown are looked at:
/// at most four times a second, however fast they print.
pub const HIDDEN_PANE_DELAY: Duration = Duration::from_millis(250);
/// The same for the shown panes of a window that cannot be drawn, so that the
/// title and the end of the program still arrive, at little cost.
pub const UNDRAWABLE_DELAY: Duration = Duration::from_millis(100);

/// Woken panes that nobody draws are looked at together, at the earliest a
/// delay after the first of them woke.
#[derive(Debug, Default)]
pub struct Batch {
    due: Option<Instant>,
}

impl Batch {
    /// `woken` says that one of the panes waits. True when they are to be
    /// looked at now.
    ///
    /// Without a woken pane there is no deadline. One left behind, after a
    /// frame drawn inside a modal loop took the wake, would end every wait at
    /// once.
    pub fn turn(&mut self, woken: bool, delay: Duration, now: Instant) -> bool {
        if !woken {
            self.due = None;
            return false;
        }
        if now < *self.due.get_or_insert(now + delay) {
            return false;
        }
        self.due = None;
        true
    }

    /// The moment to wake up at, if a pane waits.
    pub fn deadline(&self) -> Option<Instant> {
        self.due
    }

    /// The panes are drawn again, each by its own schedule.
    pub fn clear(&mut self) {
        self.due = None;
    }
}

/// Shortest time between two redraws of the tab bar and the headers that only
/// new titles ask for: a program that animates its title costs at most two a
/// second.
pub const TITLE_PAUSE: Duration = Duration::from_millis(500);

/// Lets a change through at once, but no second one within [`TITLE_PAUSE`]:
/// what arrives in between is let through together when the pause ends. Without
/// a change there is no deadline.
#[derive(Debug, Default)]
pub struct Throttle {
    /// Before this moment a change is held back.
    until: Option<Instant>,
    held: bool,
}

impl Throttle {
    /// Something changed. True if it is to be shown now.
    pub fn changed(&mut self, now: Instant) -> bool {
        if self.until.is_some_and(|until| now < until) {
            self.held = true;
            return false;
        }
        self.pass(now);
        true
    }

    /// True if changes that were held back are to be shown now.
    pub fn take_due(&mut self, now: Instant) -> bool {
        let due = self.deadline().is_some_and(|due| now >= due);
        if due {
            self.pass(now);
        }
        due
    }

    /// The moment to wake up at for a change that is held back.
    pub fn deadline(&self) -> Option<Instant> {
        self.until.filter(|_| self.held)
    }

    fn pass(&mut self, now: Instant) {
        self.held = false;
        self.until = now.checked_add(TITLE_PAUSE);
    }
}

/// Pause after a copy of the terminal that gave nothing to draw: about one
/// refresh of a 60 Hz display. Just below the 15.6 ms timer tick of Windows: a
/// longer wait is rounded up to two ticks.
pub const COPY_INTERVAL: Duration = Duration::from_millis(15);

/// Paces the copies of the terminal that no frame follows. A frame is paced by
/// the frame token, which only a present spends; a copy that changed nothing
/// visible spends nothing, so the next wake would be served at once.
#[derive(Debug, Default)]
pub struct CopyGate {
    /// Before this moment the terminal is not copied again.
    until: Option<Instant>,
}

impl CopyGate {
    /// The terminal was copied at `now`; `to_draw` says that a frame follows.
    pub fn copied(&mut self, to_draw: bool, now: Instant) {
        self.until = if to_draw {
            None
        } else {
            now.checked_add(COPY_INTERVAL)
        };
    }

    /// Whether the terminal may be copied at `now`.
    pub fn open(&self, now: Instant) -> bool {
        self.until.is_none_or(|until| now >= until)
    }

    /// Whether to go for a frame: something waits to be drawn, or an unread
    /// change (`unread`) may be looked at.
    pub fn wanted(&self, unread: bool, needs_frame: bool, now: Instant) -> bool {
        needs_frame || unread && self.open(now)
    }

    /// The moment to wake up at for an unread change that has to wait. Without
    /// one there is no moment: an idle window waits without a limit.
    pub fn deadline(&self, unread: bool, now: Instant) -> Option<Instant> {
        self.until.filter(|&until| unread && until > now)
    }
}

/// What says when one pane's terminal is looked at again. Every pane has a gate
/// of its own, so that one whose output changes nothing does not hold another
/// back. A frame copies every pane that is due, however much the others print.
#[derive(Debug, Default)]
pub struct PaneSchedule {
    /// The pane has posted a wake that is not acknowledged yet.
    pub wake: bool,
    /// The user changed the view: it is copied whatever the gate says.
    pub view_changed: bool,
    gate: CopyGate,
}

impl PaneSchedule {
    /// A schedule that looks at its pane in the first frame, whether or not a
    /// wake has arrived: a pane that could not start posts nothing.
    pub fn woken() -> Self {
        Self {
            wake: true,
            ..Self::default()
        }
    }

    /// Whether the frame made at `now` copies this pane.
    pub fn due(&self, now: Instant) -> bool {
        self.view_changed || self.wake && self.gate.open(now)
    }

    /// Whether this pane is a reason for a frame, see [`CopyGate::wanted`].
    pub fn wanted(&self, unread: bool, needs_frame: bool, now: Instant) -> bool {
        self.view_changed || self.gate.wanted(unread, needs_frame, now)
    }

    /// The pane was copied at `now`; `to_draw` says that it changed something to
    /// draw.
    pub fn copied(&mut self, to_draw: bool, now: Instant) {
        self.gate.copied(to_draw, now);
    }

    /// The moment to wake up at for a wake that the gate holds.
    pub fn deadline(&self, drawable: bool, now: Instant) -> Option<Instant> {
        self.gate.deadline(drawable && self.wake, now)
    }
}

/// What the copies of one frame are made from.
pub trait Copies {
    /// The shown pane at this place in the reading order; `None` past the last.
    fn pane(&self, position: usize) -> Option<PaneId>;
    fn schedule(&mut self, pane: PaneId) -> Option<&mut PaneSchedule>;
    /// Copies the pane and returns whether that left something to draw.
    fn copy(&mut self, pane: PaneId, now: Instant) -> bool;
}

/// Copies, for the frame made at `now`, every shown pane that is due: each by
/// its own schedule, so that none takes the turn of another.
pub fn copy_due(panes: &mut impl Copies, now: Instant) {
    let mut position = 0;
    while let Some(pane) = panes.pane(position) {
        if panes
            .schedule(pane)
            .is_some_and(|schedule| schedule.due(now))
        {
            let to_draw = panes.copy(pane, now);
            if let Some(schedule) = panes.schedule(pane) {
                schedule.copied(to_draw, now);
            }
        }
        position += 1;
    }
}

/// What a tick inside a modal loop of the system has to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModalTick {
    /// Nothing can come of further ticks: the timer goes.
    Stop,
    /// Something waits that cannot be drawn yet: the timer stays, as nothing
    /// else would start it again.
    Later,
    Draw,
}

/// `pending`: something is unread or undrawn. `blocked`: the window is covered
/// or drawing is backing off after a failure. `wanted`: see
/// [`CopyGate::wanted`].
pub fn modal_tick(minimised: bool, blocked: bool, pending: bool, wanted: bool) -> ModalTick {
    if minimised || !pending {
        ModalTick::Stop
    } else if blocked || !wanted {
        ModalTick::Later
    } else {
        ModalTick::Draw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDLE: Step = Step::Wait { for_frame: None };
    const WHOLE: Step = Step::Wait {
        for_frame: Some(FRAME_TIMEOUT),
    };

    #[test]
    fn idle_waits_without_the_frame_token() {
        let mut pacer = Pacer::default();
        let now = Instant::now();
        assert_eq!(pacer.step(false, true, now), IDLE);
        pacer.signalled();
        assert_eq!(pacer.step(false, true, now), IDLE);
    }

    #[test]
    fn a_wanted_frame_waits_for_the_token_then_draws() {
        let mut pacer = Pacer::default();
        let now = Instant::now();
        assert_eq!(pacer.step(true, true, now), WHOLE);
        pacer.signalled();
        assert_eq!(pacer.step(true, true, now), Step::Draw);
        pacer.presented();
        assert_eq!(pacer.step(true, true, now), WHOLE);
    }

    /// Regression: a token that never came stopped the window from updating.
    #[test]
    fn a_frame_is_drawn_when_the_token_does_not_come() {
        let mut pacer = Pacer::default();
        let start = Instant::now();
        assert_eq!(pacer.step(true, true, start), WHOLE);
        let left = Duration::from_millis(1);
        assert_eq!(
            pacer.step(true, true, start + FRAME_TIMEOUT - left),
            Step::Wait {
                for_frame: Some(left)
            }
        );
        assert_eq!(pacer.step(true, true, start + FRAME_TIMEOUT), Step::Draw);
        pacer.presented();
        // The next frame gets a whole timeout again, as does one that was not
        // wanted for a while.
        let later = start + FRAME_TIMEOUT * 3;
        assert_eq!(pacer.step(true, true, later), WHOLE);
        assert_eq!(pacer.step(false, true, later), IDLE);
        assert_eq!(pacer.step(true, true, later + FRAME_TIMEOUT), WHOLE);
    }

    #[test]
    fn a_token_is_kept_until_used_or_reset() {
        let mut pacer = Pacer::default();
        let now = Instant::now();
        pacer.signalled();
        assert_eq!(pacer.step(false, true, now), IDLE);
        assert_eq!(pacer.step(true, true, now), Step::Draw);
        pacer.reset();
        assert!(!pacer.ready());
    }

    /// Regression: output that changed nothing visible was copied as fast as it
    /// came, because without a present the token was never spent.
    #[test]
    fn a_copy_without_a_frame_holds_the_next_one_for_a_refresh() {
        let mut gate = CopyGate::default();
        let start = Instant::now();
        assert!(gate.wanted(true, false, start));
        gate.copied(false, start);
        let early = start + COPY_INTERVAL - Duration::from_millis(1);
        for now in [start, early] {
            assert!(!gate.open(now));
            assert!(!gate.wanted(true, false, now));
            assert_eq!(gate.deadline(true, now), Some(start + COPY_INTERVAL));
            // What already waits to be drawn does not wait for the gate.
            assert!(gate.wanted(true, true, now));
        }
        let later = start + COPY_INTERVAL;
        assert!(gate.wanted(true, false, later));
        assert_eq!(gate.deadline(true, later), None);
        // A copy that is drawn is paced by the frame token alone.
        gate.copied(false, later);
        gate.copied(true, later);
        assert!(gate.open(later));
        assert_eq!(gate.deadline(true, later), None);
    }

    #[test]
    fn an_idle_window_has_no_copy_deadline() {
        let mut gate = CopyGate::default();
        let now = Instant::now();
        assert_eq!(gate.deadline(false, now), None);
        gate.copied(false, now);
        assert_eq!(gate.deadline(false, now), None);
        assert!(!gate.wanted(false, false, now));
    }

    /// Panes whose copies are only noted down.
    struct Noted {
        schedules: Vec<PaneSchedule>,
        /// Whether a copy of the pane gives something to draw.
        draws: Vec<bool>,
        copied: Vec<usize>,
    }

    impl Noted {
        fn new(draws: &[bool]) -> Self {
            Self {
                schedules: draws.iter().map(|_| PaneSchedule::default()).collect(),
                draws: draws.to_vec(),
                copied: Vec::new(),
            }
        }

        /// Wakes the panes of `woken`, one bit for each place, and returns
        /// the places of those the frame copies.
        fn frame(&mut self, woken: u64, now: Instant) -> Vec<usize> {
            for (bit, schedule) in (0..u64::BITS).zip(&mut self.schedules) {
                schedule.wake |= woken >> bit & 1 != 0;
            }
            copy_due(self, now);
            std::mem::take(&mut self.copied)
        }
    }

    /// The place of a pane: its identifier is one more.
    fn place(pane: PaneId) -> usize {
        pane.get() as usize - 1
    }

    impl Copies for Noted {
        fn pane(&self, position: usize) -> Option<PaneId> {
            (position < self.schedules.len())
                .then(|| PaneId::new(position as u32 + 1))
                .flatten()
        }

        fn schedule(&mut self, pane: PaneId) -> Option<&mut PaneSchedule> {
            self.schedules.get_mut(place(pane))
        }

        fn copy(&mut self, pane: PaneId, _: Instant) -> bool {
            // As the window does: the copy takes the wake.
            let index = place(pane);
            self.schedules[index].wake = false;
            self.copied.push(index);
            self.draws[index]
        }
    }

    /// A pane whose output changes nothing is held by its own gate; a key echo
    /// in the pane beside it is copied by the very next frame.
    #[test]
    fn a_noisy_pane_holds_no_other_back() {
        let start = Instant::now();
        // The noisy pane first, so that it would be in the way of the other.
        let mut panes = Noted::new(&[false, true]);
        assert_eq!(panes.frame(0b11, start), [0, 1]);
        assert_eq!(panes.frame(0b11, start), [1]);
        assert_eq!(
            panes.schedules[0].deadline(true, start),
            Some(start + COPY_INTERVAL)
        );
        assert_eq!(panes.schedules[1].deadline(true, start), None);
        // The held wake is not lost.
        assert_eq!(panes.frame(0, start + COPY_INTERVAL), [0]);
        assert_eq!(panes.frame(0, start + COPY_INTERVAL), [0_usize; 0]);
    }

    /// Under a flood every frame still copies every pane with something new.
    #[test]
    fn a_flooding_pane_never_takes_the_turn_of_another() {
        let mut now = Instant::now();
        let mut panes = Noted::new(&[true, true, true]);
        for frame in 0..100 {
            let seventh = frame % 7 == 0;
            let woken = 0b001 | u64::from(seventh) << 2;
            let expected: &[usize] = if seventh { &[0, 2] } else { &[0] };
            assert_eq!(panes.frame(woken, now), expected, "frame {frame}");
            now += Duration::from_millis(7);
        }
    }

    #[test]
    fn a_change_of_the_view_does_not_wait_for_the_gate() {
        let now = Instant::now();
        let mut pane = PaneSchedule::default();
        pane.copied(false, now);
        assert!(!pane.due(now));
        pane.view_changed = true;
        assert!(pane.due(now) && pane.wanted(false, false, now));
        // Nothing to wake up for while it cannot be drawn.
        pane.wake = true;
        assert_eq!(pane.deadline(false, now), None);
    }

    /// Regression: the modal timer was removed while drawing only had to back
    /// off or the window was covered, and nothing started it again.
    #[test]
    fn a_modal_tick_keeps_the_timer_while_something_waits() {
        for (minimised, blocked, pending, wanted, expected) in [
            (false, false, false, false, ModalTick::Stop),
            (false, true, false, false, ModalTick::Stop),
            (true, false, true, true, ModalTick::Stop),
            (false, true, true, true, ModalTick::Later),
            // Held by the copy gate.
            (false, false, true, false, ModalTick::Later),
            (false, false, true, true, ModalTick::Draw),
        ] {
            assert_eq!(
                modal_tick(minimised, blocked, pending, wanted),
                expected,
                "{minimised} {blocked} {pending} {wanted}"
            );
        }
    }

    #[test]
    fn woken_panes_are_looked_at_together_after_the_delay() {
        let start = Instant::now();
        let delay = UNDRAWABLE_DELAY;
        let mut batch = Batch::default();
        assert!(!batch.turn(false, delay, start));
        assert_eq!(batch.deadline(), None);
        // The first wake starts the delay; later ones do not move it.
        assert!(!batch.turn(true, delay, start));
        assert_eq!(batch.deadline(), Some(start + delay));
        assert!(!batch.turn(true, delay, start + delay / 2));
        assert_eq!(batch.deadline(), Some(start + delay));
        assert!(batch.turn(true, delay, start + delay));
        assert_eq!(batch.deadline(), None);
    }

    /// Regression: the wake was taken by a frame drawn inside a modal loop,
    /// the deadline stayed, and once it had passed the loop never slept.
    #[test]
    fn a_deadline_without_a_woken_pane_is_dropped() {
        let start = Instant::now();
        let delay = UNDRAWABLE_DELAY;
        let mut batch = Batch::default();
        assert!(!batch.turn(true, delay, start));
        let after = start + delay * 3;
        assert!(!batch.turn(false, delay, after));
        assert_eq!(batch.deadline(), None);
        // The next wake waits its own delay.
        assert!(!batch.turn(true, delay, after));
        assert_eq!(batch.deadline(), Some(after + delay));
    }

    #[test]
    fn an_animated_title_is_shown_twice_a_second_at_most() {
        let start = Instant::now();
        let mut titles = Throttle::default();
        assert_eq!(titles.deadline(), None);
        let mut shown = 0;
        // A new title every 10 ms for two seconds.
        for millisecond in (0..2000).step_by(10) {
            let now = start + Duration::from_millis(millisecond);
            shown += u32::from(titles.take_due(now));
            shown += u32::from(titles.changed(now));
        }
        assert_eq!(shown, 4);
        // The last one is still to come, once.
        let due = titles.deadline().expect("a change is held");
        assert!(due <= start + Duration::from_millis(2000));
        assert!(!titles.take_due(due - Duration::from_millis(1)));
        assert!(titles.take_due(due));
        assert_eq!(titles.deadline(), None);
        assert!(!titles.take_due(due + TITLE_PAUSE));
    }

    #[test]
    fn a_single_title_is_shown_at_once() {
        let start = Instant::now();
        let mut titles = Throttle::default();
        assert!(titles.changed(start));
        assert_eq!(titles.deadline(), None);
        assert!(titles.changed(start + TITLE_PAUSE));
        assert_eq!(titles.deadline(), None);
    }

    #[test]
    fn unpaced_drawing_needs_no_token() {
        assert_eq!(
            Pacer::default().step(true, false, Instant::now()),
            Step::Draw
        );
    }
}
