//! Which rows must be redrawn and which parts of the window changed, for a swap
//! chain with two buffers: the back buffer holds the frame before the last one,
//! so it needs the damage of the previous frame as well as of this one.

use super::{Cursor, Frames, PaneFrame, PixelRect, Rgb};

/// Number of swap chain buffers.
pub const BUFFERS: u8 = 2;

/// Widest gap, in pixels, across which two dirty rectangles still merge: the
/// separator between panes.
const MERGE_GAP: u32 = 1;

/// A set of rows of one pane, or all of them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RowSet {
    rows: usize,
    words: Vec<u64>,
    /// All rows and also the margin of the pane around them.
    all: bool,
}

impl RowSet {
    pub fn new(rows: usize) -> Self {
        Self {
            rows,
            words: vec![0; rows.div_ceil(64)],
            all: false,
        }
    }

    pub fn mark(&mut self, row: usize) {
        if row < self.rows
            && let Some(word) = self.words.get_mut(row / 64)
        {
            *word |= 1 << (row % 64);
        }
    }

    pub fn mark_all(&mut self) {
        self.all = true;
    }

    pub fn clear(&mut self) {
        self.words.fill(0);
        self.all = false;
    }

    pub fn is_all(&self) -> bool {
        self.all
    }

    pub fn is_empty(&self) -> bool {
        !self.all && self.words.iter().all(|&word| word == 0)
    }

    pub fn contains(&self, row: usize) -> bool {
        row < self.rows
            && (self.all
                || self
                    .words
                    .get(row / 64)
                    .is_some_and(|word| word & (1 << (row % 64)) != 0))
    }

    /// Adds the rows of `other`, a set over the same number of rows.
    pub fn union(&mut self, other: &RowSet) {
        self.all |= other.all;
        for (word, &more) in self.words.iter_mut().zip(&other.words) {
            *word |= more;
        }
    }

    /// Calls `action` with every run of adjacent rows as `(first, end)`.
    pub fn runs(&self, mut action: impl FnMut(usize, usize)) {
        let mut start = None;
        for row in 0..self.rows {
            match (start, self.contains(row)) {
                (None, true) => start = Some(row),
                (Some(first), false) => {
                    action(first, row);
                    start = None;
                }
                _ => {}
            }
        }
        if let Some(first) = start {
            action(first, self.rows);
        }
    }
}

struct PaneState {
    rect: PixelRect,
    cols: u16,
    rows: u16,
    visible: bool,
    background: Rgb,
    /// Which frame the last presented one showed here.
    key: u32,
    /// As shown by the last presented frame.
    cursor: Cursor,
    /// Changes of the frame being drawn.
    current: RowSet,
    /// Changes of the last presented frame.
    previous: RowSet,
    /// Rows the renderer itself still has to draw in the next frame.
    carried: RowSet,
    deferred: RowSet,
}

impl PaneState {
    fn new(pane: &PaneFrame) -> Self {
        let rows = usize::from(pane.rows());
        Self {
            rect: pane.rect,
            cols: pane.cols(),
            rows: pane.rows(),
            visible: pane.visible,
            background: pane.background,
            key: pane.key,
            cursor: pane.cursor,
            current: RowSet::new(rows),
            previous: RowSet::new(rows),
            carried: RowSet::new(rows),
            deferred: RowSet::new(rows),
        }
    }

    /// Whether a pane of the same layout has something to show.
    fn changed(&self, pane: &PaneFrame) -> bool {
        pane.visible
            && (self.key != pane.key
                || !pane.damage.is_empty()
                || !self.carried.is_empty()
                || self.cursor != pane.cursor)
    }

    fn same_layout(&self, pane: &PaneFrame) -> bool {
        self.rect == pane.rect
            && self.cols == pane.cols()
            && self.rows == pane.rows()
            && self.visible == pane.visible
            && self.background == pane.background
    }
}

/// The damage history of one window. Panes are identified by their position in
/// the slice; any change of the layout redraws everything, and another
/// [`PaneFrame::key`] in the same position redraws that pane.
#[derive(Default)]
pub struct Tracker {
    panes: Vec<PaneState>,
    /// Frames still to be redrawn completely, because a buffer is undefined.
    full_frames: u8,
    /// Whether the frame being drawn is a complete one.
    full: bool,
}

impl Tracker {
    pub fn new() -> Self {
        Self {
            full_frames: BUFFERS,
            ..Self::default()
        }
    }

    /// The content of the buffers is unknown.
    pub fn invalidate(&mut self) {
        self.full_frames = BUFFERS;
    }

    fn layout_changed<F: Frames + ?Sized>(&self, panes: &F) -> bool {
        self.panes.len() != panes.len()
            || self
                .panes
                .iter()
                .enumerate()
                .any(|(index, state)| !state.same_layout(panes.frame(index)))
    }

    /// Whether something is waiting to be shown.
    pub fn needs_frame<F: Frames + ?Sized>(&self, panes: &F) -> bool {
        // Both buffers are complete only after the next change, but nothing
        // has to be shown once one complete frame is out.
        self.full_frames == BUFFERS
            || self.layout_changed(panes)
            || self
                .panes
                .iter()
                .enumerate()
                .any(|(index, state)| state.changed(panes.frame(index)))
    }

    /// Like [`Tracker::needs_frame`], for the changes of one pane.
    pub fn pane_needs_frame<F: Frames + ?Sized>(&self, panes: &F, index: usize) -> bool {
        // Without a change of the layout there is a frame for every state.
        self.full_frames == BUFFERS
            || self.layout_changed(panes)
            || self
                .panes
                .get(index)
                .is_some_and(|state| state.changed(panes.frame(index)))
    }

    /// Decides what the next frame redraws. `force_full` redraws everything
    /// without touching the history. May be called again before the frame is
    /// presented.
    pub fn plan<F: Frames + ?Sized>(&mut self, panes: &F, force_full: bool) {
        if self.layout_changed(panes) {
            self.panes.clear();
            self.panes
                .extend((0..panes.len()).map(|index| PaneState::new(panes.frame(index))));
            self.full_frames = BUFFERS;
        }
        self.full = force_full || self.full_frames > 0;
        for (index, state) in self.panes.iter_mut().enumerate() {
            let pane = panes.frame(index);
            state.current.clear();
            state.deferred.clear();
            if !pane.visible {
                continue;
            }
            // Another pane in this place: nothing of the old one may stay, in
            // either buffer.
            if state.key != pane.key {
                state.current.mark_all();
            }
            state.current.union(&pane.damage);
            state.current.union(&state.carried);
            if state.cursor != pane.cursor {
                for cursor in [state.cursor, pane.cursor] {
                    if cursor.visible {
                        state.current.mark(usize::from(cursor.row));
                    }
                }
            }
        }
        // What is drawn anew under a floating frame would cover it, so it is
        // drawn anew as well. In the order of the frames: one may float over
        // another that floats.
        for index in 0..self.panes.len() {
            let pane = panes.frame(index);
            if !pane.floats || !pane.visible {
                continue;
            }
            let covered = self.panes[..index].iter().any(|below| {
                below.visible
                    && overlap(below.rect, pane.rect)
                    && !(below.current.is_empty() && below.previous.is_empty())
            });
            if covered && let Some(state) = self.panes.get_mut(index) {
                state.current.mark_all();
            }
        }
    }

    /// Whether the whole back buffer, separators included, must be redrawn.
    pub fn full(&self) -> bool {
        self.full
    }

    /// Whether the background of a pane, margins included, must be painted.
    pub fn fill(&self, pane: usize) -> bool {
        self.panes.get(pane).is_some_and(|state| {
            state.visible && (self.full || state.current.is_all() || state.previous.is_all())
        })
    }

    pub fn redraw(&self, pane: usize, row: usize) -> bool {
        self.panes.get(pane).is_some_and(|state| {
            state.visible
                && (self.full || state.current.contains(row) || state.previous.contains(row))
        })
    }

    /// A row drawn incompletely that the next frame has to finish.
    pub fn defer(&mut self, pane: usize, row: usize) {
        if let Some(state) = self.panes.get_mut(pane) {
            state.deferred.mark(row);
        }
    }

    /// Like [`Tracker::defer`], for a frame with a picture.
    pub fn defer_all(&mut self, pane: usize) {
        if let Some(state) = self.panes.get_mut(pane) {
            state.deferred.mark_all();
        }
    }

    /// Writes what changed since the last presented frame into `rects`. An
    /// empty result means the whole frame is to be presented.
    pub fn dirty_rects(&self, cell_height: u32, rects: &mut Vec<PixelRect>) {
        rects.clear();
        let everything = self
            .panes
            .iter()
            .all(|state| !state.visible || state.current.is_all());
        if self.full || everything {
            return;
        }
        for state in self.panes.iter().filter(|state| state.visible) {
            let rect = state.rect;
            if state.current.is_all() {
                merge_rect(rects, rect, MERGE_GAP);
                continue;
            }
            state.current.runs(|first, end| {
                let offset = |row: usize| {
                    u32::try_from(row)
                        .unwrap_or(u32::MAX)
                        .saturating_mul(cell_height)
                        .min(rect.height)
                };
                let (top, bottom) = (offset(first), offset(end));
                if bottom > top && rect.width > 0 {
                    let run = PixelRect {
                        x: rect.x,
                        y: rect.y + top,
                        width: rect.width,
                        height: bottom - top,
                    };
                    merge_rect(rects, run, MERGE_GAP);
                }
            });
        }
    }

    /// Call after the frame was presented: advances the history and clears the
    /// damage of the snapshots, which is now on screen.
    pub fn presented<F: Frames + ?Sized>(&mut self, panes: &mut F) {
        self.full_frames = self.full_frames.saturating_sub(1);
        let count = panes.len();
        for (index, state) in self.panes.iter_mut().enumerate().take(count) {
            let pane = panes.frame_mut(index);
            std::mem::swap(&mut state.previous, &mut state.current);
            std::mem::swap(&mut state.carried, &mut state.deferred);
            state.current.clear();
            state.deferred.clear();
            state.key = pane.key;
            state.cursor = pane.cursor;
            pane.damage.clear();
        }
    }
}

/// Whether two rectangles have pixels in common.
fn overlap(a: PixelRect, b: PixelRect) -> bool {
    a.x < b.x.saturating_add(b.width)
        && b.x < a.x.saturating_add(a.width)
        && a.y < b.y.saturating_add(b.height)
        && b.y < a.y.saturating_add(a.height)
}

/// Adds `rect`, growing an existing rectangle instead when the two cover the
/// same rows side by side or the same columns one above the other, at most
/// `gap` pixels apart.
pub fn merge_rect(rects: &mut Vec<PixelRect>, rect: PixelRect, gap: u32) {
    for other in rects.iter_mut() {
        let beside = other.y == rect.y && other.height == rect.height && {
            let right = other.x + other.width;
            rect.x >= right && rect.x - right <= gap
        };
        if beside {
            other.width = rect.x + rect.width - other.x;
            return;
        }
        let below = other.x == rect.x && other.width == rect.width && {
            let bottom = other.y + other.height;
            rect.y >= bottom && rect.y - bottom <= gap
        };
        if below {
            other.height = rect.y + rect.height - other.y;
            return;
        }
    }
    rects.push(rect);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROWS: u16 = 6;

    fn rect(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    fn pane(x: u32) -> PaneFrame {
        PaneFrame::new(rect(x, 0, 100, 60), 10, ROWS, 0)
    }

    fn redrawn(tracker: &Tracker, pane: usize) -> Vec<usize> {
        (0..usize::from(ROWS))
            .filter(|&row| tracker.redraw(pane, row))
            .collect()
    }

    fn rects(tracker: &Tracker) -> Vec<PixelRect> {
        let mut out = vec![rect(9, 9, 9, 9)];
        tracker.dirty_rects(10, &mut out);
        out
    }

    fn frame(tracker: &mut Tracker, panes: &mut [PaneFrame]) {
        tracker.plan(panes, false);
        tracker.presented(panes);
    }

    /// Both buffers complete and nothing pending.
    fn settled(panes: &mut [PaneFrame]) -> Tracker {
        let mut tracker = Tracker::new();
        frame(&mut tracker, panes);
        frame(&mut tracker, panes);
        tracker
    }

    #[test]
    fn row_sets_hold_rows_and_report_runs() {
        let mut set = RowSet::new(130);
        for row in [0, 1, 63, 64, 65, 129, 130, 500] {
            set.mark(row);
        }
        let mut runs = Vec::new();
        set.runs(|first, end| runs.push((first, end)));
        assert_eq!(runs, [(0, 2), (63, 66), (129, 130)]);
        assert!(!set.contains(130));
        let mut other = RowSet::new(130);
        other.mark(2);
        set.union(&other);
        assert!(set.contains(2) && !set.is_all());
        set.mark_all();
        assert!(set.contains(100) && !set.contains(130));
        set.clear();
        assert!(set.is_empty());
    }

    #[test]
    fn both_buffers_are_filled_completely_after_invalidation() {
        let mut panes = [pane(0)];
        let mut tracker = Tracker::new();
        for _ in 0..BUFFERS {
            tracker.plan(&panes, false);
            assert!(tracker.full() && tracker.fill(0));
            assert_eq!(redrawn(&tracker, 0).len(), usize::from(ROWS));
            assert!(rects(&tracker).is_empty());
            tracker.presented(&mut panes);
        }
        assert!(!tracker.needs_frame(&panes));
        tracker.plan(&panes, false);
        assert!(!tracker.full() && !tracker.fill(0));
        assert!(redrawn(&tracker, 0).is_empty());
        tracker.invalidate();
        assert!(tracker.needs_frame(&panes));
    }

    #[test]
    fn redraw_is_the_union_of_this_and_the_previous_frame() {
        let mut panes = [pane(0)];
        let mut tracker = settled(&mut panes);
        panes[0].damage.mark(1);
        assert!(tracker.needs_frame(&panes));
        tracker.plan(&panes, false);
        assert_eq!(redrawn(&tracker, 0), [1]);
        tracker.presented(&mut panes);
        assert!(panes[0].damage.is_empty());
        assert!(!tracker.needs_frame(&panes));

        panes[0].damage.mark(4);
        tracker.plan(&panes, false);
        assert_eq!(redrawn(&tracker, 0), [1, 4]);
        // Only this frame's change is reported to the compositor.
        assert_eq!(rects(&tracker), [rect(0, 40, 100, 10)]);
        tracker.presented(&mut panes);

        tracker.plan(&panes, false);
        assert_eq!(redrawn(&tracker, 0), [4]);
    }

    #[test]
    fn a_forced_full_redraw_keeps_the_history() {
        let mut panes = [pane(0)];
        let mut tracker = settled(&mut panes);
        panes[0].damage.mark(1);
        frame(&mut tracker, &mut panes);
        panes[0].damage.mark(3);
        tracker.plan(&panes, true);
        assert!(tracker.full());
        tracker.plan(&panes, false);
        assert_eq!(redrawn(&tracker, 0), [1, 3]);
    }

    #[test]
    fn each_pane_says_whether_it_changed() {
        let mut panes = [pane(0), pane(101)];
        let tracker = settled(&mut panes);
        assert!(!tracker.pane_needs_frame(&panes, 0));
        assert!(!tracker.pane_needs_frame(&panes, 1));
        panes[1].damage.mark(2);
        assert!(!tracker.pane_needs_frame(&panes, 0));
        assert!(tracker.pane_needs_frame(&panes, 1));
        assert!(!tracker.pane_needs_frame(&panes, 9));
        panes[0].cursor.visible = true;
        assert!(tracker.pane_needs_frame(&panes, 0));
    }

    #[test]
    fn a_cursor_move_damages_the_old_and_the_new_row() {
        let mut panes = [pane(0)];
        panes[0].cursor = Cursor {
            row: 1,
            visible: true,
            ..Cursor::default()
        };
        let mut tracker = settled(&mut panes);
        assert!(!tracker.needs_frame(&panes));
        panes[0].cursor.row = 3;
        assert!(tracker.needs_frame(&panes));
        tracker.plan(&panes, false);
        assert_eq!(redrawn(&tracker, 0), [1, 3]);
        tracker.presented(&mut panes);
        frame(&mut tracker, &mut panes);
        panes[0].cursor.visible = false;
        tracker.plan(&panes, false);
        assert_eq!(redrawn(&tracker, 0), [3]);
    }

    #[test]
    fn deferred_rows_are_drawn_in_the_next_frame() {
        let mut panes = [pane(0)];
        let mut tracker = Tracker::new();
        tracker.plan(&panes, false);
        tracker.defer(0, 2);
        tracker.presented(&mut panes);
        assert!(tracker.needs_frame(&panes));
        frame(&mut tracker, &mut panes);
        assert!(!tracker.needs_frame(&panes));
    }

    /// A frame of the chrome has no rows.
    #[test]
    fn a_picture_is_redrawn_and_presented_as_a_whole() {
        let chrome = PaneFrame::new(rect(0, 0, 201, 30), 0, 0, 0);
        let mut panes = [chrome, pane(0), pane(101)];
        for pane in &mut panes[1..] {
            pane.rect.y = 30;
        }
        let mut tracker = settled(&mut panes);
        panes[0].damage.mark_all();
        for changed in [true, false] {
            tracker.plan(&panes, false);
            assert!(!tracker.full() && tracker.fill(0) && !tracker.fill(1));
            if changed {
                assert_eq!(rects(&tracker), [rect(0, 0, 201, 30)]);
                tracker.presented(&mut panes);
            }
        }
        // What could not be drawn yet is drawn with the next frame.
        tracker.defer_all(0);
        tracker.presented(&mut panes);
        assert!(tracker.needs_frame(&panes) && tracker.pane_needs_frame(&panes, 0));
        frame(&mut tracker, &mut panes);
        assert!(!tracker.needs_frame(&panes));
    }

    #[test]
    fn a_floating_frame_is_drawn_again_with_what_lies_under_it() {
        let mut bar = PaneFrame::new(rect(50, 0, 40, 20), 0, 0, 0);
        bar.floats = true;
        let mut panes = [pane(0), pane(101), bar];
        let mut tracker = settled(&mut panes);
        assert!(!tracker.needs_frame(&panes));
        // Past the buffer that followed the last change under it.
        frame(&mut tracker, &mut panes);

        // The pane beside the one under it.
        panes[1].damage.mark(0);
        tracker.plan(&panes, false);
        assert!(!tracker.fill(2));
        tracker.presented(&mut panes);
        frame(&mut tracker, &mut panes);

        // The one under it: now, and for the other buffer.
        panes[0].damage.mark(5);
        for _ in 0..BUFFERS {
            tracker.plan(&panes, false);
            assert!(tracker.fill(2));
            tracker.presented(&mut panes);
        }
        // And nothing on its own account.
        assert!(!tracker.needs_frame(&panes));

        // Its own change redraws nothing under it.
        frame(&mut tracker, &mut panes);
        frame(&mut tracker, &mut panes);
        panes[2].damage.mark_all();
        tracker.plan(&panes, false);
        assert!(tracker.fill(2) && !tracker.fill(0) && redrawn(&tracker, 0).is_empty());
    }

    #[test]
    fn layout_changes_redraw_everything() {
        let mut panes = [pane(0)];
        let mut tracker = settled(&mut panes);
        panes[0].rect.width = 90;
        assert!(tracker.needs_frame(&panes));
        tracker.plan(&panes, false);
        assert!(tracker.full());
    }

    /// Regression: after switching tabs, a pane of the same geometry as the one
    /// shown before counted as unchanged and the old rows stayed on screen.
    #[test]
    fn another_pane_of_the_same_geometry_is_redrawn_completely() {
        let mut panes = [pane(0), pane(101)];
        for (index, pane) in panes.iter_mut().enumerate() {
            pane.key = index as u32 + 1;
        }
        let mut tracker = settled(&mut panes);
        assert!(!tracker.needs_frame(&panes));

        // The pane of another tab, already shown before: no damage of its own.
        panes[1] = pane(101);
        panes[1].damage.clear();
        panes[1].key = 3;
        assert!(tracker.needs_frame(&panes));
        assert!(!tracker.pane_needs_frame(&panes, 0));
        assert!(tracker.pane_needs_frame(&panes, 1));
        // Both buffers hold the old pane.
        for _ in 0..BUFFERS {
            tracker.plan(&panes, false);
            assert!(!tracker.full());
            assert!(tracker.fill(1) && !tracker.fill(0));
            assert_eq!(redrawn(&tracker, 1).len(), usize::from(ROWS));
            assert!(redrawn(&tracker, 0).is_empty());
            tracker.presented(&mut panes);
        }
        assert!(!tracker.needs_frame(&panes));

        // The same key without damage draws nothing.
        tracker.plan(&panes, false);
        for pane in 0..2 {
            assert!(!tracker.fill(pane) && redrawn(&tracker, pane).is_empty());
        }
    }

    #[test]
    fn a_new_key_reports_only_its_pane_to_the_compositor() {
        let mut panes = [pane(0), pane(101)];
        let mut tracker = settled(&mut panes);
        panes[0].key = 7;
        tracker.plan(&panes, false);
        assert_eq!(rects(&tracker), [rect(0, 0, 100, 60)]);
        // Planned again before the present, as when the atlas grows.
        tracker.plan(&panes, false);
        assert_eq!(rects(&tracker), [rect(0, 0, 100, 60)]);
    }

    #[test]
    fn hidden_panes_are_never_drawn() {
        let mut panes = [pane(0), pane(101)];
        panes[1].visible = false;
        let mut tracker = settled(&mut panes);
        panes[1].damage.mark_all();
        assert!(!tracker.needs_frame(&panes));
        tracker.invalidate();
        tracker.plan(&panes, false);
        assert!(!tracker.fill(1) && !tracker.redraw(1, 0));
        assert!(tracker.fill(0));
    }

    #[test]
    fn dirty_rects_merge_across_the_separator() {
        let mut panes = [pane(0), pane(101)];
        let mut tracker = settled(&mut panes);
        for pane in &mut panes {
            pane.damage.mark(0);
            pane.damage.mark(1);
        }
        panes[1].damage.mark(4);
        tracker.plan(&panes, false);
        assert_eq!(
            rects(&tracker),
            [rect(0, 0, 201, 20), rect(101, 40, 100, 10)]
        );
    }

    #[test]
    fn a_fully_damaged_pane_is_presented_with_its_margins() {
        let mut panes = [pane(0), pane(101)];
        let mut tracker = settled(&mut panes);
        panes[1].damage.mark_all();
        tracker.plan(&panes, false);
        assert!(tracker.fill(1) && !tracker.fill(0));
        assert_eq!(rects(&tracker), [rect(101, 0, 100, 60)]);
        // With every pane damaged the whole frame is presented.
        panes[0].damage.mark_all();
        tracker.plan(&panes, false);
        assert!(rects(&tracker).is_empty());
    }

    #[test]
    fn rects_are_clipped_to_the_pane() {
        let mut panes = [PaneFrame::new(rect(0, 0, 100, 25), 10, ROWS, 0)];
        let mut tracker = settled(&mut panes);
        panes[0].damage.mark(2);
        panes[0].damage.mark(5);
        tracker.plan(&panes, false);
        assert_eq!(rects(&tracker), [rect(0, 20, 100, 5)]);
    }

    #[test]
    fn only_touching_rects_merge() {
        let mut rects = Vec::new();
        merge_rect(&mut rects, rect(0, 0, 10, 10), 1);
        merge_rect(&mut rects, rect(12, 0, 10, 10), 1);
        merge_rect(&mut rects, rect(0, 11, 10, 10), 1);
        assert_eq!(rects, [rect(0, 0, 10, 21), rect(12, 0, 10, 10)]);
    }
}
