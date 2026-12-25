//! Which rows must be redrawn and which changed, for a swap chain with two
//! buffers: the back buffer holds the frame before the last one, so it needs the
//! damage of the previous frame as well as of this one.

/// Number of swap chain buffers.
pub const BUFFERS: u8 = 2;

pub struct Damage {
    current: Vec<bool>,
    previous: Vec<bool>,
    /// Frames still to be redrawn completely, because a buffer is undefined.
    full_frames: u8,
}

impl Damage {
    pub fn new(rows: usize) -> Self {
        Self {
            current: vec![false; rows],
            previous: vec![false; rows],
            full_frames: BUFFERS,
        }
    }

    /// The content of the buffers is unknown.
    pub fn invalidate(&mut self) {
        self.full_frames = BUFFERS;
    }

    pub fn mark(&mut self, row: usize) {
        if let Some(mark) = self.current.get_mut(row) {
            *mark = true;
        }
    }

    pub fn mark_all(&mut self) {
        self.current.fill(true);
    }

    /// Whether something is waiting to be shown.
    pub fn is_dirty(&self) -> bool {
        self.full_frames == BUFFERS || self.current.contains(&true)
    }

    /// Whether the whole back buffer, margins included, must be redrawn.
    pub fn full(&self) -> bool {
        self.full_frames > 0
    }

    pub fn redraw(&self, row: usize) -> bool {
        self.full() || self.current.get(row) == Some(&true) || self.previous.get(row) == Some(&true)
    }

    /// Writes the runs of changed rows as `(first, end)` into `spans`. An empty
    /// result means the whole frame is to be presented.
    pub fn present_spans(&self, spans: &mut Vec<(u32, u32)>) {
        spans.clear();
        if self.full() || self.current.iter().all(|&mark| mark) {
            return;
        }
        for (row, &mark) in self.current.iter().enumerate() {
            let row = row as u32;
            if !mark {
                continue;
            }
            match spans.last_mut() {
                Some((_, end)) if *end == row => *end = row + 1,
                _ => spans.push((row, row + 1)),
            }
        }
    }

    /// Call after the frame was presented.
    pub fn commit(&mut self) {
        self.full_frames = self.full_frames.saturating_sub(1);
        std::mem::swap(&mut self.current, &mut self.previous);
        self.current.fill(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redrawn(damage: &Damage) -> Vec<usize> {
        (0..6).filter(|&row| damage.redraw(row)).collect()
    }

    fn spans(damage: &Damage) -> Vec<(u32, u32)> {
        let mut spans = vec![(9, 9)];
        damage.present_spans(&mut spans);
        spans
    }

    fn settled() -> Damage {
        let mut damage = Damage::new(6);
        damage.commit();
        damage.commit();
        damage
    }

    #[test]
    fn both_buffers_are_filled_completely_after_invalidation() {
        let mut damage = Damage::new(6);
        for _ in 0..BUFFERS {
            assert!(damage.full());
            assert_eq!(redrawn(&damage).len(), 6);
            assert!(spans(&damage).is_empty());
            damage.commit();
        }
        assert!(!damage.full());
        assert!(!damage.is_dirty());
        assert!(redrawn(&damage).is_empty());
        damage.invalidate();
        assert!(damage.full() && damage.is_dirty());
    }

    #[test]
    fn redraw_is_the_union_of_this_and_the_previous_frame() {
        let mut damage = settled();
        damage.mark(1);
        assert_eq!(redrawn(&damage), [1]);
        damage.commit();
        damage.mark(4);
        assert_eq!(redrawn(&damage), [1, 4]);
        // Only this frame's change is reported to the compositor.
        assert_eq!(spans(&damage), [(4, 5)]);
        damage.commit();
        assert_eq!(redrawn(&damage), [4]);
        damage.commit();
        assert!(redrawn(&damage).is_empty());
    }

    #[test]
    fn adjacent_rows_merge_into_one_span() {
        let mut damage = settled();
        for row in [0, 1, 2, 4, 5, 99] {
            damage.mark(row);
        }
        assert_eq!(spans(&damage), [(0, 3), (4, 6)]);
        damage.mark_all();
        assert!(spans(&damage).is_empty());
    }
}
