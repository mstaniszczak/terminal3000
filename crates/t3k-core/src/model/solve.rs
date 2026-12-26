//! From a tree and a window area to rectangles, and the questions asked of
//! them.
//!
//! All sizes are physical pixels. What is placed never overlaps, and no call
//! may panic for any area, from 0 x 0 to `u32::MAX`.
//!
//! **Which layout the questions take.** [`can_split`], [`can_grid`],
//! [`can_move`], [`drag_divider`], [`nudge`] and [`neighbour`] are asked about
//! the layout **without zoom**: `solve(.., None, ..)`, also while a pane is
//! zoomed and the layout on screen holds that pane alone. (Moving the focus,
//! splitting and dragging end the zoom, so the answer has to be about what is
//! shown after.) [`can_split`], [`can_grid`] and [`can_move`] take the
//! `Metrics` that hold **after** the operation: `m.header` is the height the
//! headers will have then, even if `solved` was made without headers because
//! the tab had one unnamed pane. They do the operation on a copy of the tree
//! the layout was made from and lay that out over the same area, so `solved`
//! has to be what [`solve`] filled for the tree as it is now.
//!
//! **Weights and pixels.** Along a split, a child's share is its size without
//! the dividers between the children and, in a column of panes with headers,
//! without the header at the top of every child: headers have a fixed height,
//! only what is below them is shared. [`drag_divider`] and [`nudge`] return
//! such sizes for all children of the split, and solving again with them puts
//! the divider where it was dragged (to the cell, since sizes snap to cells).
//! The sizes they return are whole cells: the margin below one cell that the
//! last child holds is left out, so that solving again gives every child the
//! number of cells it was given here.
//!
//! **Whole cells.** Take a pane and one of the two axes, and the nearest split
//! of that axis above the pane. Unless the pane lies in the last child of that
//! split, its body is a whole number of cells along the axis, however deep the
//! tree is and however high the headers are. In the last child it holds what is left over. A
//! pane with no split of the axis above it is as large as the area leaves it.

use super::{
    Axis, Child, MAX_GRID_SIDE, Node, PaneId, Rect, Side, Split, SplitId, Tree, TreeError,
};

/// The sizes of the things a layout is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Metrics {
    /// Width and height of one cell. A dimension of 0 counts as one pixel.
    pub cell: (u32, u32),
    /// Width of a divider, and of the line around the panes.
    pub line: u32,
    /// Height of the header of a pane; 0 for no headers.
    pub header: u32,
    /// The smallest pane, in columns and rows, that splitting and dragging may
    /// produce (10 x 3; the pane itself takes down to 2 x 1).
    pub min_cells: (u16, u16),
}

impl Metrics {
    /// The cell along `axis`: its width in a row, its height in a column.
    fn cell_along(&self, axis: Axis) -> u32 {
        match axis {
            Axis::Row => self.cell.0.max(1),
            Axis::Column => self.cell.1.max(1),
        }
    }

    /// The minimum of a pane along `axis`, in cells of its body.
    fn min_cells_along(&self, axis: Axis) -> u32 {
        u32::from(match axis {
            Axis::Row => self.min_cells.0,
            Axis::Column => self.min_cells.1,
        })
    }

    /// What every child of a split along `axis` starts with and does not share:
    /// in a column the header of its first pane.
    fn lead(&self, axis: Axis) -> u32 {
        match axis {
            Axis::Row => 0,
            Axis::Column => self.header,
        }
    }

    /// The size along `axis`, header included, at which the body of a pane has
    /// `cells` cells; 0 for no cells.
    fn length_for(&self, axis: Axis, cells: u32) -> u64 {
        let lead = if cells > 0 { self.lead(axis) } else { 0 };
        u64::from(cells) * u64::from(self.cell_along(axis)) + u64::from(lead)
    }

    /// The cells along `axis` of the body of a pane that is `length` long there,
    /// header included.
    fn body_cells(&self, axis: Axis, length: u32) -> u32 {
        length.saturating_sub(self.lead(axis)) / self.cell_along(axis)
    }
}

/// Where one pane lies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanePlace {
    pub id: PaneId,
    /// Above `body` and as wide; `None` when there are no headers.
    pub header: Option<Rect>,
    /// Where the cells are.
    pub body: Rect,
}

impl PanePlace {
    /// Header and body together: the room the pane takes in the layout.
    fn outer(&self) -> Rect {
        match self.header {
            Some(header) => Rect {
                height: header.height.saturating_add(self.body.height),
                ..header
            },
            None => self.body,
        }
    }
}

/// The line between two neighbouring children of a split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DividerPlace {
    pub split: SplitId,
    /// It lies between the children `index` and `index + 1`.
    pub index: usize,
    /// The axis of the split: in a `Row` the line is vertical.
    pub axis: Axis,
    pub rect: Rect,
}

/// The layout of one tree. Meant to be kept and filled again, so that solving
/// does not allocate.
///
/// Two layouts are equal when they place the same things in the same places.
/// Trees with other weights can give equal layouts and still answer
/// [`can_split`], [`can_grid`] and [`can_move`] differently, so equality is no
/// reason to keep an old layout in place of a new one.
#[derive(Debug, Clone, Default)]
pub struct Solved {
    /// In reading order.
    pub panes: Vec<PanePlace>,
    pub dividers: Vec<DividerPlace>,
    /// What the layout was made from. Filled by [`solve`] only: a layout put
    /// together by hand takes the default, and [`can_split`], [`can_grid`] and
    /// [`can_move`] answer `false` for it. So does the layout of a zoomed pane
    /// that has others beside it, which says nothing about their sizes.
    pub source: Source,
}

impl PartialEq for Solved {
    fn eq(&self, other: &Self) -> bool {
        self.panes == other.panes && self.dividers == other.dividers
    }
}

impl Eq for Solved {}

/// The tree and the area of a [`Solved`], for the questions that have to lay
/// the tree out again. It cannot be looked into.
#[derive(Debug, Clone, Default)]
pub struct Source {
    area: Rect,
    /// The nodes in the order [`solve`] comes to them: a split, then its
    /// children. A flat list, so that filling it again does not allocate.
    nodes: Vec<Visited>,
}

#[derive(Debug, Clone, Copy)]
struct Visited {
    /// Of the node among its siblings; 1 for the first of the list.
    weight: u32,
    kind: Kind,
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Pane(PaneId),
    Split {
        id: SplitId,
        axis: Axis,
        children: usize,
    },
}

impl Source {
    /// A copy of the tree that was laid out; `None` when nothing was.
    fn tree(&self) -> Option<Tree> {
        fn read(rest: &mut std::slice::Iter<'_, Visited>) -> Option<Child> {
            let &Visited { weight, kind } = rest.next()?;
            let node = match kind {
                Kind::Pane(id) => Node::Pane(id),
                Kind::Split { id, axis, children } => Node::Split(Split {
                    id,
                    axis,
                    children: (0..children).map(|_| read(rest)).collect::<Option<_>>()?,
                }),
            };
            Some(Child { weight, node })
        }
        read(&mut self.nodes.iter()).map(|root| Tree::from_root(root.node))
    }
}

impl Solved {
    /// Empties the layout and keeps its memory.
    pub fn clear(&mut self) {
        self.panes.clear();
        self.dividers.clear();
        self.source.area = Rect::default();
        self.source.nodes.clear();
    }

    fn pane(&self, id: PaneId) -> Option<&PanePlace> {
        self.panes.iter().find(|place| place.id == id)
    }
}

/// Where `rect` starts along `axis`, and how far it reaches.
fn span(rect: Rect, axis: Axis) -> (u32, u32) {
    match axis {
        Axis::Row => (rect.x, rect.width),
        Axis::Column => (rect.y, rect.height),
    }
}

/// `rect` with another start and length along `axis`.
fn with_span(rect: Rect, axis: Axis, start: u32, length: u32) -> Rect {
    match axis {
        Axis::Row => Rect {
            x: start,
            width: length,
            ..rect
        },
        Axis::Column => Rect {
            y: start,
            height: length,
            ..rect
        },
    }
}

/// `rect` without a margin of `by` on each side; empty when there is no room.
fn inset(rect: Rect, by: u32) -> Rect {
    Rect {
        x: rect.x.saturating_add(by.min(rect.width)),
        y: rect.y.saturating_add(by.min(rect.height)),
        width: rect.width.saturating_sub(by.saturating_mul(2)),
        height: rect.height.saturating_sub(by.saturating_mul(2)),
    }
}

/// What `parts` children of a split along `axis` do not share: the dividers
/// between them and what each starts with.
fn unshared(parts: usize, axis: Axis, m: &Metrics) -> u32 {
    let parts = u32::try_from(parts).unwrap_or(u32::MAX);
    let dividers = parts.saturating_sub(1).saturating_mul(m.line);
    dividers.saturating_add(parts.saturating_mul(m.lead(axis)))
}

/// How a split hands out its length along its axis: whole cells by weight, by
/// the largest remainder method, equal remainders to the earlier child; what is
/// less than a cell goes to the last child. [`solve`] and the judging of a drag
/// both take the sizes from here.
///
/// What all children need is computed once; a child's own share takes one more
/// pass over them, and no memory.
struct Shares<'a> {
    children: &'a [Child],
    cell: u32,
    /// What every child has before its cells.
    lead: u32,
    /// The cells shared, and the pixels beyond them.
    total: u32,
    margin: u32,
    /// The sum of the weights.
    sum: u64,
    /// The cells left after every child got the whole part of its quota.
    left: u64,
}

impl<'a> Shares<'a> {
    /// For a split that is `length` pixels long along its axis.
    fn new(split: &'a Split, length: u32, m: &Metrics) -> Self {
        let children = split.children.as_slice();
        let cell = m.cell_along(split.axis);
        let space = length.saturating_sub(unshared(children.len(), split.axis, m));
        let total = space / cell;
        // Weights are above zero in a tree in normal form; `max` only keeps a
        // broken one from dividing by zero.
        let sum = children
            .iter()
            .fold(0u64, |sum, child| {
                sum.saturating_add(u64::from(child.weight))
            })
            .max(1);
        let whole: u64 = children
            .iter()
            .map(|child| u64::from(total) * u64::from(child.weight) / sum)
            .sum();
        Self {
            children,
            cell,
            lead: m.lead(split.axis),
            total,
            margin: space % cell,
            sum,
            left: u64::from(total).saturating_sub(whole),
        }
    }

    /// The part of the total that is child `index`'s, times the sum of the
    /// weights. Both factors fit in `u32`, so the product fits in `u64`.
    fn quota(&self, index: usize) -> u64 {
        let weight = self.children.get(index).map_or(0, |child| child.weight);
        u64::from(self.total) * u64::from(weight)
    }

    /// The whole part of the quota: the child gets this or one cell more.
    fn at_least(&self, index: usize) -> u32 {
        u32::try_from(self.quota(index) / self.sum).unwrap_or(self.total)
    }

    /// The cells child `index` gets.
    fn cells(&self, index: usize) -> u32 {
        let remainder = self.quota(index) % self.sum;
        let ahead = (0..self.children.len())
            .filter(|&other| {
                let theirs = self.quota(other) % self.sum;
                theirs > remainder || (theirs == remainder && other < index)
            })
            .count();
        let extra = u32::from((ahead as u64) < self.left);
        self.at_least(index).saturating_add(extra)
    }

    /// The length of child `index` when it gets `cells` cells, also for one
    /// more than the split has.
    fn length_of(&self, index: usize, cells: u32) -> u32 {
        let margin = if index + 1 == self.children.len() {
            self.margin
        } else {
            0
        };
        let shared = cells.saturating_mul(self.cell).saturating_add(margin);
        shared.saturating_add(self.lead)
    }

    /// The length of child `index`.
    fn length(&self, index: usize) -> u32 {
        self.length_of(index, self.cells(index))
    }
}

fn holds(node: &Node, pane: PaneId) -> bool {
    match node {
        Node::Pane(id) => *id == pane,
        Node::Split(split) => split.children.iter().any(|child| holds(&child.node, pane)),
    }
}

fn place_pane(id: PaneId, rect: Rect, m: &Metrics, out: &mut Solved) {
    let taken = m.header.min(rect.height);
    let header = (m.header > 0).then_some(Rect {
        height: taken,
        ..rect
    });
    let body = Rect {
        y: rect.y + taken,
        height: rect.height - taken,
        ..rect
    };
    out.panes.push(PanePlace { id, header, body });
}

/// Lays `node`, of the given weight, out in `rect`, which does not reach past
/// `u32::MAX`. The depth is that of the tree, which has at most 64 panes (more
/// only in the copy that [`can_split`] and [`can_grid`] measure).
fn place(node: &Node, weight: u32, rect: Rect, m: &Metrics, out: &mut Solved) {
    let kind = match node {
        Node::Pane(id) => Kind::Pane(*id),
        Node::Split(split) => Kind::Split {
            id: split.id,
            axis: split.axis,
            children: split.children.len(),
        },
    };
    out.source.nodes.push(Visited { weight, kind });
    let split = match node {
        Node::Pane(id) => return place_pane(*id, rect, m, out),
        Node::Split(split) => split,
    };
    let axis = split.axis;
    let (start, length) = span(rect, axis);
    let end = start + length;
    let shares = Shares::new(split, length, m);
    let mut at = start;
    for (index, child) in split.children.iter().enumerate() {
        let last = index + 1 == split.children.len();
        // All cells together fit beside the dividers and headers. Where not even
        // those fit there are no cells, and the first ones take what there is.
        let size = shares.length(index).min(end - at);
        let room = with_span(rect, axis, at, size);
        place(&child.node, child.weight, room, m, out);
        at += size;
        if !last {
            let thickness = m.line.min(end - at);
            out.dividers.push(DividerPlace {
                split: split.id,
                index,
                axis,
                rect: with_span(rect, axis, at, thickness),
            });
            at += thickness;
        }
    }
}

/// Lays the tree out in `area`, replacing what `out` held.
///
/// Along each split the pixels left after the dividers, and in a column after
/// the header of each child, go to the children by weight in whole cells
/// (largest remainder); what is less than a cell is left to the last child as a
/// margin. A window too small for the minimum sizes is laid out anyway, and
/// panes may get size zero.
///
/// With more than one pane placed, a margin of `m.line` pixels stays free
/// around the whole area, for the line around the panes; panes, headers and
/// dividers cover the rest of the area exactly.
///
/// With `zoomed` naming a pane of the tree, that pane alone is placed, in the
/// whole area, and there are no dividers. A pane that is not in the tree is
/// ignored.
///
/// An `area` that reaches past `u32::MAX` is cut off there. Nothing is
/// allocated once the lists of `out` have grown to the size of the tree.
pub fn solve(tree: &Tree, area: Rect, m: &Metrics, zoomed: Option<PaneId>, out: &mut Solved) {
    out.clear();
    let area = Rect {
        width: area.width.min(u32::MAX - area.x),
        height: area.height.min(u32::MAX - area.y),
        ..area
    };
    out.source.area = area;
    if let Some(id) = zoomed.filter(|&id| holds(tree.root(), id)) {
        // Only a pane that is alone has the layout it has without zoom. For
        // any other, nothing is recorded, and the questions about sizes
        // answer no instead of answering for a tree of one pane.
        if matches!(tree.root(), Node::Pane(_)) {
            out.source.nodes.push(Visited {
                weight: 1,
                kind: Kind::Pane(id),
            });
        }
        place_pane(id, area, m, out);
        return;
    }
    let inside = match tree.root() {
        Node::Pane(_) => area,
        Node::Split(_) => inset(area, m.line),
    };
    place(tree.root(), 1, inside, m, out);
}

/// The rule for a pane that keeps its place, along one axis: it has the
/// minimum, or at least what it had.
fn enough(now: u32, was: u32, minimum: u32) -> bool {
    now >= minimum.min(was)
}

/// Whether every pane of `after` has the room it needs, coming from `before`:
/// `at`, the pane that was `moved` there and the panes that are new have the
/// minimum, every other one has the minimum or at least what it had. Counted in
/// whole cells of the bodies.
fn keeps_room(
    before: &Solved,
    after: &Solved,
    at: PaneId,
    moved: Option<PaneId>,
    m: &Metrics,
) -> bool {
    after.panes.iter().all(|now| {
        let was = before
            .pane(now.id)
            .filter(|_| now.id != at && Some(now.id) != moved);
        [Axis::Row, Axis::Column].into_iter().all(|axis| {
            let cells = |place: &PanePlace| span(place.body, axis).1 / m.cell_along(axis);
            let minimum = m.min_cells_along(axis);
            enough(cells(now), was.map_or(minimum, cells), minimum)
        })
    })
}

/// Does `change` on a copy of the tree of `solved`, giving it `added` unused
/// identifiers, lays the copy out over the same area and judges the result.
/// `false` when `at` is not placed or the change cannot be made.
fn room_after(
    solved: &Solved,
    at: PaneId,
    added: usize,
    m: &Metrics,
    change: impl FnOnce(&mut Tree, &[PaneId]) -> Result<(), TreeError>,
) -> bool {
    if solved.pane(at).is_none() {
        return false;
    }
    let Some(mut tree) = solved.source.tree() else {
        return false;
    };
    let new: Vec<PaneId> = (1..=u32::MAX)
        .filter_map(PaneId::new)
        .filter(|&id| !holds(tree.root(), id))
        .take(added)
        .collect();
    if change(&mut tree, &new).is_err() {
        return false;
    }
    fits_after(solved, &tree, at, None, m)
}

/// Lays `tree` out where `solved` was and judges the result by [`keeps_room`].
fn fits_after(
    solved: &Solved,
    tree: &Tree,
    at: PaneId,
    moved: Option<PaneId>,
    m: &Metrics,
) -> bool {
    let mut after = Solved::default();
    solve(tree, solved.source.area, m, None, &mut after);
    keeps_room(solved, &after, at, moved, m)
}

/// Whether splitting `at` towards `side` leaves every pane the room it needs.
///
/// The answer is exact: the split is made on a copy of the tree `solved` was
/// made from, and the copy is laid out over the same area with `m`. Sizes are
/// whole cells of the body of a pane, which is the part below its header, and
/// the minimum is `m.min_cells`. The answer is `true` if and only if
///
/// - `at` and the new pane have the minimum along both axes, and
/// - every other pane has, along each axis, the minimum or at least as many
///   cells as it has in `solved`.
///
/// So a pane that is too small already (the window was made small) does not
/// stand in the way of a split elsewhere, as long as that split does not make
/// it smaller still.
///
/// `false` also for a pane that is not placed. The limit on the panes of a tab
/// is not looked at here; [`Tree::split`] reports it.
///
/// It allocates: it is for a command or a menu, not for every frame.
pub fn can_split(solved: &Solved, at: PaneId, side: Side, m: &Metrics) -> bool {
    room_after(solved, at, 1, m, |tree, new| {
        new.iter()
            .try_for_each(|&new| tree.put_beside(at, side, new))
    })
}

/// [`can_split`] for a split that gives the new pane `percent` of what `at`
/// had, as [`Tree::split_with`] does. `false` also for a share outside 1 to 99.
pub fn can_split_share(solved: &Solved, at: PaneId, side: Side, percent: u8, m: &Metrics) -> bool {
    if !(1..=99).contains(&percent) {
        return false;
    }
    room_after(solved, at, 1, m, |tree, new| {
        new.iter()
            .try_for_each(|&new| tree.put_share(at, side, new, percent))
    })
}

/// Whether replacing `at` with `columns` x `rows` cells ([`Tree::grid`]) leaves
/// every pane the room it needs: the rule of [`can_split`], every cell of the
/// grid counting as `at` or a new pane. The dividers and headers the cells get
/// are counted.
///
/// `false` also for a pane that is not placed, for 0 columns or rows and for
/// more than [`MAX_GRID_SIDE`] of either.
pub fn can_grid(solved: &Solved, at: PaneId, columns: u8, rows: u8, m: &Metrics) -> bool {
    let sides = 1..=MAX_GRID_SIDE;
    if !sides.contains(&columns) || !sides.contains(&rows) {
        return false;
    }
    let added = usize::from(columns) * usize::from(rows) - 1;
    room_after(solved, at, added, m, |tree, new| {
        tree.put_grid(at, columns, new)
    })
}

/// Whether moving `pane` to the `side` of `target`
/// ([`Workspace::move_pane`](super::Workspace::move_pane) with
/// [`Place::Beside`](super::Place::Beside)) leaves every pane the room it
/// needs. A pane moved into a tab goes to the right of the focused pane there.
///
/// `solved` is the layout of the tab of `target`, and `pane` is either a pane
/// of that tab or one that arrives from another. `m` holds after the move, so
/// its header is that of a tab with one pane more when the pane arrives.
///
/// The answer is exact in the way of [`can_split`]: the move is made on a copy
/// of the tree, and the answer is `true` if and only if
///
/// - `pane` and `target` have the minimum along both axes, and
/// - every other pane of the tab has, along each axis, the minimum or at least
///   as many cells as it has in `solved`, also a pane far from both that only
///   gets the cells shared anew.
///
/// The tab the pane leaves, when it is another one, is not judged, as no tab is
/// when a pane of it is closed.
///
/// Also `true`, whatever the sizes, when the move changes nothing: the pane
/// stands on that side of `target` already, or is `target` itself.
///
/// `false` for a `target` that is not placed, and for a pane that would arrive
/// in a tab with [`MAX_PANES_PER_TAB`](super::MAX_PANES_PER_TAB) panes.
///
/// It allocates: it is for a command or a menu, not for every frame.
pub fn can_move(solved: &Solved, pane: PaneId, target: PaneId, side: Side, m: &Metrics) -> bool {
    if solved.pane(target).is_none() {
        return false;
    }
    let Some(mut tree) = solved.source.tree() else {
        return false;
    };
    if pane == target {
        return true;
    }
    if holds(tree.root(), pane) {
        if tree.is_beside(pane, target, side) {
            return true;
        }
        if tree.remove(pane).is_err() {
            return false;
        }
    }
    if tree.split(target, side, pane).is_err() {
        return false;
    }
    fits_after(solved, &tree, target, Some(pane), m)
}

fn find_split(node: &Node, id: SplitId) -> Option<&Split> {
    match node {
        Node::Pane(_) => None,
        Node::Split(split) if split.id == id => Some(split),
        Node::Split(split) => split
            .children
            .iter()
            .find_map(|child| find_split(&child.node, id)),
    }
}

/// The first or, with `last`, the last pane of a node in reading order. The
/// first starts where the node starts and the last ends where it ends, along
/// either axis.
fn end_pane(mut node: &Node, last: bool) -> Option<PaneId> {
    loop {
        match node {
            Node::Pane(id) => return Some(*id),
            Node::Split(split) => {
                let child = if last {
                    split.children.last()
                } else {
                    split.children.first()
                };
                node = &child?.node;
            }
        }
    }
}

/// Where a child of a split starts along `axis` and how far it reaches.
fn extent_of(node: &Node, solved: &Solved, axis: Axis) -> Option<(u32, u32)> {
    let first = solved.pane(end_pane(node, false)?)?;
    let last = solved.pane(end_pane(node, true)?)?;
    let (start, _) = span(first.outer(), axis);
    let (last_start, last_length) = span(last.outer(), axis);
    let end = last_start.saturating_add(last_length);
    Some((start, end.saturating_sub(start)))
}

/// The places of the panes of `node` and of all after it, in reading order.
fn places_from<'a>(node: &Node, solved: &'a Solved) -> Option<std::slice::Iter<'a, PanePlace>> {
    let first = end_pane(node, false)?;
    let at = solved.panes.iter().position(|place| place.id == first)?;
    Some(solved.panes[at..].iter())
}

/// Whether the pane at `place` keeps its room when it becomes `length` long
/// along `axis`, header included.
fn pane_keeps(place: &PanePlace, length: u32, axis: Axis, m: &Metrics) -> bool {
    let was = span(place.body, axis).1 / m.cell_along(axis);
    enough(m.body_cells(axis, length), was, m.min_cells_along(axis))
}

/// Whether every pane under `node` keeps its room when the node gets `length`
/// along `axis`: [`keeps_room`] for a drag, without laying out the whole tree.
/// The lengths are those [`solve`] will give, and nothing changes along the
/// other axis. `now` yields the places of those panes as they are.
fn keeps(
    node: &Node,
    length: u32,
    axis: Axis,
    m: &Metrics,
    now: &mut std::slice::Iter<'_, PanePlace>,
) -> bool {
    match node {
        Node::Pane(_) => now
            .next()
            .is_some_and(|place| pane_keeps(place, length, axis, m)),
        Node::Split(split) if split.axis != axis => split
            .children
            .iter()
            .all(|child| keeps(&child.node, length, axis, m, now)),
        Node::Split(split) => {
            let shares = Shares::new(split, length, m);
            split
                .children
                .iter()
                .enumerate()
                .all(|(index, child)| match child.node {
                    // More room never hurts a pane, so the remainders are only
                    // ranked when the whole part of the quota does not settle it.
                    Node::Pane(_) => now.next().is_some_and(|place| {
                        let with =
                            |cells| pane_keeps(place, shares.length_of(index, cells), axis, m);
                        let fewest = shares.at_least(index);
                        with(fewest)
                            || (with(fewest.saturating_add(1)) && with(shares.cells(index)))
                    }),
                    Node::Split(_) => keeps(&child.node, shares.length(index), axis, m, now),
                })
        }
    }
}

/// A length along `axis` below which [`keeps`] is false for `node`, so that a
/// drag can leave out positions without trying them. It is never more than the
/// shortest length that passes, and may be less.
fn at_least(
    node: &Node,
    axis: Axis,
    m: &Metrics,
    now: &mut std::slice::Iter<'_, PanePlace>,
) -> u64 {
    match node {
        Node::Pane(_) => now.next().map_or(0, |place| {
            let was = span(place.body, axis).1 / m.cell_along(axis);
            m.length_for(axis, was.min(m.min_cells_along(axis)))
        }),
        Node::Split(split) if split.axis != axis => split.children.iter().fold(0, |most, child| {
            most.max(at_least(&child.node, axis, m, now))
        }),
        Node::Split(split) => {
            let cell = u64::from(m.cell_along(axis));
            let sum: u64 = split
                .children
                .iter()
                .map(|child| u64::from(child.weight))
                .sum();
            // The cells of the split: all that the children need together...
            let mut together: u64 = 0;
            // ... and, as a child gets its quota rounded down or up, enough
            // that the quota is above one cell less than it needs.
            let mut by_weight: u64 = 0;
            for (index, child) in split.children.iter().enumerate() {
                let length = at_least(&child.node, axis, m, now);
                let length = length.saturating_sub(u64::from(m.lead(axis)));
                // The last child has up to a cell of margin besides its cells.
                let cells = if index + 1 == split.children.len() {
                    length / cell
                } else {
                    length.div_ceil(cell)
                };
                together = together.saturating_add(cells);
                if cells > 0 {
                    let quota = (cells - 1).saturating_mul(sum) / u64::from(child.weight.max(1));
                    by_weight = by_weight.max(quota.saturating_add(1));
                }
            }
            match together.max(by_weight) {
                0 => 0,
                total => total
                    .saturating_mul(cell)
                    .saturating_add(u64::from(unshared(split.children.len(), axis, m))),
            }
        }
    }
}

/// Moves divider `index` of `split` so that the child before it gets the number
/// of cells `wanted` asks for, or the nearest to that, coming back towards the
/// divider, at which every pane keeps its room. With `go_on`, if there is none
/// up to there, the first one past it is taken instead. `wanted` is given where
/// the cells of that child start and how many it has now.
fn move_divider(
    split: &Split,
    solved: &Solved,
    index: usize,
    m: &Metrics,
    go_on: bool,
    wanted: impl FnOnce(u32, u32) -> i64,
) -> Option<Vec<u32>> {
    let axis = split.axis;
    let next = index.checked_add(1)?;
    if next >= split.children.len()
        || !solved
            .dividers
            .iter()
            .any(|divider| divider.split == split.id && divider.index == index)
    {
        return None;
    }
    let cell = m.cell_along(axis);
    let lead = m.lead(axis);
    let mut cells = Vec::with_capacity(split.children.len());
    let mut start = 0;
    // What the last child holds beyond its cells.
    let mut margin = 0;
    for (child_index, child) in split.children.iter().enumerate() {
        let (at, length) = extent_of(&child.node, solved, axis)?;
        let length = length.saturating_sub(lead);
        if child_index == index {
            start = at.saturating_add(lead);
        }
        if child_index + 1 == split.children.len() {
            margin = length % cell;
        }
        cells.push(length / cell);
    }
    // A weight of zero cannot be stored: in a window so small that a child has
    // no cell at all, and would not get one here, nothing is dragged.
    if cells
        .iter()
        .enumerate()
        .any(|(child, &size)| size == 0 && child != index && child != next)
    {
        return None;
    }

    let before = cells[index];
    let pair = before.saturating_add(cells[next]);
    let target = u32::try_from(wanted(start, before).clamp(0, i64::from(pair))).unwrap_or(pair);
    if target == before {
        return None;
    }

    let (first, second) = (&split.children[index].node, &split.children[next].node);
    let (first_now, second_now) = (places_from(first, solved)?, places_from(second, solved)?);
    let after_margin = if next + 1 == split.children.len() {
        margin
    } else {
        0
    };
    let works = |new: u32| {
        let length = new.saturating_mul(cell).saturating_add(lead);
        let rest = (pair - new)
            .saturating_mul(cell)
            .saturating_add(after_margin)
            .saturating_add(lead);
        keeps(first, length, axis, m, &mut first_now.clone())
            && keeps(second, rest, axis, m, &mut second_now.clone())
    };
    // Each side keeps at least one cell, and positions that leave a side
    // shorter than it could ever do with are not tried.
    let cells_for = |length: u64| {
        let shared = length.saturating_sub(u64::from(lead));
        u32::try_from(shared.div_ceil(u64::from(cell)))
            .unwrap_or(u32::MAX)
            .max(1)
    };
    let low = cells_for(at_least(first, axis, m, &mut first_now.clone()));
    let needed = at_least(second, axis, m, &mut second_now.clone());
    let high = pair.saturating_sub(cells_for(needed.saturating_sub(u64::from(after_margin))));
    // From the target back to where the divider is: the first that passes.
    // Then, if asked for, the first past the target.
    let new = if target > before {
        (low.max(before + 1)..=high.min(target))
            .rev()
            .find(|&new| works(new))
            .or_else(|| {
                let mut past = low.max(target.saturating_add(1))..=high;
                go_on.then(|| past.find(|&new| works(new))).flatten()
            })
    } else {
        (low.max(target)..=high.min(before - 1))
            .find(|&new| works(new))
            .or_else(|| {
                let mut past = low..=high.min(target.checked_sub(1)?);
                go_on.then(|| past.rfind(|&new| works(new))).flatten()
            })
    }?;

    cells[index] = new;
    cells[next] = pair - new;
    for size in &mut cells {
        *size = size.saturating_mul(cell);
    }
    Some(cells)
}

/// The weights of the children of `split` after its divider `index` is dragged
/// to `to_px`: the window coordinate, along the axis of the split, that the
/// left or top edge of the divider is to have. No other split changes.
///
/// `None` when there is no such divider or nothing would change. The result
/// goes to [`Tree::set_sizes`].
///
/// (Past 2^20 cells along one split, `set_sizes` has to scale the sizes down
/// and the promise below holds only roughly. No screen is that large.)
///
/// The divider goes to the nearest whole cell, as far as every pane keeps its
/// room, judged on what [`solve`] gives with the returned sizes: along each
/// axis a pane has the minimum of `m.min_cells` in whole cells of its body, or
/// at least the cells it has now. So a pane that has the minimum does not lose
/// it, and one that is below it already (the window got small) does not get
/// smaller. Of the positions from the one asked for back to the current one,
/// the first that keeps this is taken; the same drag again changes nothing.
///
/// A position may fail while one farther away passes, because cells are shared
/// by largest remainder. A drag goes on to the farther one when the mouse
/// reaches it; [`nudge`] goes there at once.
///
/// Also `None` in a window so small that a child of the split would be left
/// with no cell, which no weight can express.
pub fn drag_divider(
    tree: &Tree,
    solved: &Solved,
    split: SplitId,
    index: usize,
    to_px: u32,
    m: &Metrics,
) -> Option<Vec<u32>> {
    let split = find_split(tree.root(), split)?;
    let cell = u64::from(m.cell_along(split.axis));
    move_divider(split, solved, index, m, false, |start, _| {
        let offset = u64::from(to_px.saturating_sub(start));
        i64::try_from((offset + cell / 2) / cell).unwrap_or(i64::MAX)
    })
}

/// The splits from the root down to `pane`, each with the child that holds it.
fn path_to<'a>(node: &'a Node, pane: PaneId, path: &mut Vec<(&'a Split, usize)>) -> bool {
    match node {
        Node::Pane(id) => *id == pane,
        Node::Split(split) => split.children.iter().enumerate().any(|(index, child)| {
            path.push((split, index));
            let found = path_to(&child.node, pane, path);
            if !found {
                path.pop();
            }
            found
        }),
    }
}

/// Like [`drag_divider`], for the keyboard: moves a divider at `pane` by
/// `cells` cells towards `side` (negative: the other way). It is the divider on
/// that side of the pane, or the one on the opposite side when the pane is at
/// the edge.
///
/// It goes as far as `cells`, or the nearest position before that at which
/// every pane keeps its room, by the rule of [`drag_divider`]. When every
/// position up to `cells` would take room from a pane, it goes on to the first
/// one past it that does not: a key has no way to ask for that one, and would
/// be stuck.
///
/// `None` when nothing can move that way.
pub fn nudge(
    tree: &Tree,
    solved: &Solved,
    pane: PaneId,
    side: Side,
    cells: i32,
    m: &Metrics,
) -> Option<(SplitId, Vec<u32>)> {
    let (axis, forward) = match side {
        Side::Left => (Axis::Row, false),
        Side::Right => (Axis::Row, true),
        Side::Up => (Axis::Column, false),
        Side::Down => (Axis::Column, true),
    };
    let mut path = Vec::new();
    if !path_to(tree.root(), pane, &mut path) {
        return None;
    }
    // The innermost split with a divider after (or before) the pane's branch.
    let divider = |after: bool| {
        path.iter().rev().find_map(|&(split, child)| {
            if split.axis != axis {
                None
            } else if after {
                (child + 1 < split.children.len()).then_some((split, child))
            } else {
                child.checked_sub(1).map(|index| (split, index))
            }
        })
    };
    let (split, index) = divider(forward).or_else(|| divider(!forward))?;
    let step = if forward {
        i64::from(cells)
    } else {
        -i64::from(cells)
    };
    let wanted = |_, now| i64::from(now) + step;
    let sizes = move_divider(split, solved, index, m, true, wanted)?;
    Some((split.id, sizes))
}

/// The length of the edge that `other` shares with `from` across a divider
/// `gap` wide, on the `side` of `from`; 0 when they do not touch there.
fn shared(from: Rect, other: Rect, side: Side, gap: u32) -> u32 {
    let (along, across) = match side {
        Side::Left | Side::Right => (Axis::Row, Axis::Column),
        Side::Up | Side::Down => (Axis::Column, Axis::Row),
    };
    let (near, far) = match side {
        Side::Right | Side::Down => (from, other),
        Side::Left | Side::Up => (other, from),
    };
    let (start, length) = span(near, along);
    if start.saturating_add(length).saturating_add(gap) != span(far, along).0 {
        return 0;
    }
    let (first, first_length) = span(from, across);
    let (second, second_length) = span(other, across);
    let end = first
        .saturating_add(first_length)
        .min(second.saturating_add(second_length));
    end.saturating_sub(first.max(second))
}

/// Of the panes that touch `from` on `side`: the longest shared edge, then the
/// earliest in `recent`, then the first in reading order.
fn longest_neighbour(
    solved: &Solved,
    from: PaneId,
    side: Side,
    gap: u32,
    recent: &[PaneId],
) -> Option<PaneId> {
    let edge = solved.pane(from)?.outer();
    solved
        .panes
        .iter()
        .enumerate()
        .filter(|(_, other)| other.id != from)
        .filter_map(|(order, other)| {
            let length = shared(edge, other.outer(), side, gap);
            let used = recent.iter().position(|&id| id == other.id);
            (length > 0).then_some((
                (std::cmp::Reverse(length), used.unwrap_or(usize::MAX), order),
                other.id,
            ))
        })
        .min_by_key(|&(rank, _)| rank)
        .map(|(_, id)| id)
}

/// The pane to focus when moving from `from` towards `side`: of those that
/// touch that edge, the one that shares the longest stretch with it; among
/// equals the one that comes first in `recent`, which starts with the most
/// recently focused. No wrapping around.
///
/// One case goes before the length, so that moving there and back returns to
/// the start: when `recent` begins with `from` and then a pane from which
/// moving the opposite way leads to `from`, that pane is taken.
///
/// Two panes touch when exactly one divider lies between their facing edges and
/// they have some length in common along it (headers count, corners do not).
pub fn neighbour(solved: &Solved, from: PaneId, side: Side, recent: &[PaneId]) -> Option<PaneId> {
    let (axis, back) = match side {
        Side::Left => (Axis::Row, Side::Right),
        Side::Right => (Axis::Row, Side::Left),
        Side::Up => (Axis::Column, Side::Down),
        Side::Down => (Axis::Column, Side::Up),
    };
    // Without a divider of this axis nothing lies on that side.
    let gap = solved
        .dividers
        .iter()
        .filter(|divider| divider.axis == axis)
        .map(|divider| span(divider.rect, axis).1)
        .max()?;
    let longest = longest_neighbour(solved, from, side, gap, recent)?;
    if let [first, previous, ..] = *recent
        && first == from
        && previous != longest
        && let (Some(here), Some(there)) = (solved.pane(from), solved.pane(previous))
        && shared(here.outer(), there.outer(), side, gap) > 0
        && longest_neighbour(solved, previous, back, gap, recent) == Some(from)
    {
        return Some(previous);
    }
    Some(longest)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cascadia Mono at 96 DPI, without headers.
    const PLAIN: Metrics = Metrics {
        cell: (9, 18),
        line: 1,
        header: 0,
        min_cells: (10, 3),
    };
    const HEADED: Metrics = Metrics {
        header: 18,
        ..PLAIN
    };
    /// Cells of one pixel: whole cells are whole pixels.
    const PIXELS: Metrics = Metrics {
        cell: (1, 1),
        ..PLAIN
    };
    const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Up, Side::Down];

    fn id(raw: u32) -> PaneId {
        PaneId::new(raw).expect("not zero")
    }

    fn split_id(raw: u32) -> SplitId {
        SplitId::new(raw).expect("not zero")
    }

    fn leaf(raw: u32) -> Node {
        Node::Pane(id(raw))
    }

    fn weighted(raw: u32, axis: Axis, children: Vec<(u32, Node)>) -> Node {
        Node::Split(Split {
            id: split_id(raw),
            axis,
            children: children
                .into_iter()
                .map(|(weight, node)| Child { weight, node })
                .collect(),
        })
    }

    fn row(raw: u32, nodes: Vec<Node>) -> Node {
        weighted(raw, Axis::Row, nodes.into_iter().map(|n| (1, n)).collect())
    }

    fn column(raw: u32, nodes: Vec<Node>) -> Node {
        weighted(
            raw,
            Axis::Column,
            nodes.into_iter().map(|n| (1, n)).collect(),
        )
    }

    /// A column of rows of equal cells, as `Tree::grid` makes it.
    fn grid(columns: u32, rows: u32) -> Tree {
        let line = |y: u32| {
            let panes: Vec<Node> = (0..columns).map(|x| leaf(y * columns + x + 1)).collect();
            match <[Node; 1]>::try_from(panes) {
                Ok([one]) => one,
                Err(panes) => row(y + 2, panes),
            }
        };
        let lines: Vec<Node> = (0..rows).map(line).collect();
        Tree::from_root(match <[Node; 1]>::try_from(lines) {
            Ok([one]) => one,
            Err(lines) => column(1, lines),
        })
    }

    fn area(width: u32, height: u32) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    fn rect(x: u32, y: u32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn solved(tree: &Tree, width: u32, height: u32, m: &Metrics) -> Solved {
        let mut out = Solved::default();
        solve(tree, area(width, height), m, None, &mut out);
        out
    }

    fn bodies(out: &Solved) -> Vec<Rect> {
        out.panes.iter().map(|pane| pane.body).collect()
    }

    /// What `Tree::set_sizes` will do.
    fn set_weights(node: &mut Node, target: SplitId, sizes: &[u32]) {
        let Node::Split(split) = node else { return };
        if split.id == target {
            assert_eq!(split.children.len(), sizes.len());
        }
        for (index, child) in split.children.iter_mut().enumerate() {
            if split.id == target {
                assert!(sizes[index] > 0);
                child.weight = sizes[index];
            }
            set_weights(&mut child.node, target, sizes);
        }
    }

    fn resized(tree: &Tree, target: SplitId, sizes: &[u32]) -> Tree {
        let mut root = tree.root().clone();
        set_weights(&mut root, target, sizes);
        Tree::from_root(root)
    }

    fn pane_ids(node: &Node, into: &mut Vec<PaneId>) {
        match node {
            Node::Pane(pane) => into.push(*pane),
            Node::Split(split) => {
                for child in &split.children {
                    pane_ids(&child.node, into);
                }
            }
        }
    }

    fn splits<'a>(node: &'a Node, into: &mut Vec<&'a Split>) {
        if let Node::Split(split) = node {
            into.push(split);
            for child in &split.children {
                splits(&child.node, into);
            }
        }
    }

    /// xorshift64*, so that the random tests are the same on every run.
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn below(&mut self, limit: u32) -> u32 {
            (self.next() % u64::from(limit.max(1))) as u32
        }

        fn pick<T: Copy>(&mut self, of: &[T]) -> T {
            of[self.below(of.len() as u32) as usize]
        }

        fn weight(&mut self) -> u32 {
            match self.below(4) {
                0 => 1,
                1 => 1 + self.below(9),
                2 => 1 + self.below(2000),
                _ => 1 + self.below(u32::MAX - 1),
            }
        }

        fn node(&mut self, axis: Axis, depth: u32, panes: &mut u32, splits: &mut u32) -> Node {
            let want_split = depth < 5 && *panes < 24 && (depth == 0 || self.below(3) == 0);
            if !want_split {
                *panes += 1;
                return leaf(*panes);
            }
            *splits += 1;
            let raw = *splits;
            let other = match axis {
                Axis::Row => Axis::Column,
                Axis::Column => Axis::Row,
            };
            let count = 2 + self.below(4);
            let children = (0..count)
                .map(|_| {
                    let weight = self.weight();
                    (weight, self.node(other, depth + 1, panes, splits))
                })
                .collect();
            weighted(raw, axis, children)
        }

        /// A tree in normal form: the axes of nested splits alternate.
        fn tree(&mut self) -> Tree {
            let axis = self.pick(&[Axis::Row, Axis::Column]);
            let depth = if self.below(20) == 0 { 5 } else { 0 };
            Tree::from_root(self.node(axis, depth, &mut 0, &mut 0))
        }

        fn metrics(&mut self) -> Metrics {
            let cell = (1 + self.below(20), 1 + self.below(40));
            Metrics {
                cell,
                line: self.below(4),
                header: self.pick(&[0, cell.1, 22, 1, 61]),
                min_cells: (1 + self.below(10) as u16, 1 + self.below(3) as u16),
            }
        }

        fn area(&mut self) -> Rect {
            let limit = self.pick(&[1, 40, 600, 4000, 4000, 100_000, u32::MAX]);
            Rect {
                x: self.below(50),
                y: self.below(50),
                width: self.below(limit),
                height: self.below(limit),
            }
        }
    }

    /// Invariant 2: headers, bodies and dividers cover the inside of the area
    /// with nothing twice.
    fn assert_tiles(out: &Solved, inside: Rect) {
        let mut rects: Vec<Rect> = Vec::new();
        for pane in &out.panes {
            if let Some(header) = pane.header {
                assert_eq!((header.x, header.width), (pane.body.x, pane.body.width));
                assert_eq!(header.y + header.height, pane.body.y);
                rects.push(header);
            }
            rects.push(pane.body);
        }
        rects.extend(out.dividers.iter().map(|divider| divider.rect));
        rects.retain(|r| r.width > 0 && r.height > 0);
        let mut covered = 0u128;
        for (index, a) in rects.iter().enumerate() {
            assert!(a.x >= inside.x && a.y >= inside.y, "{a:?} {inside:?}");
            assert!(a.x + a.width <= inside.x + inside.width);
            assert!(a.y + a.height <= inside.y + inside.height);
            covered += u128::from(a.width) * u128::from(a.height);
            for b in &rects[index + 1..] {
                let apart = a.x + a.width <= b.x
                    || b.x + b.width <= a.x
                    || a.y + a.height <= b.y
                    || b.y + b.height <= a.y;
                assert!(apart, "{a:?} over {b:?}");
            }
        }
        assert_eq!(
            covered,
            u128::from(inside.width) * u128::from(inside.height),
            "{inside:?}"
        );
    }

    /// Invariant 3, in the form the module documents.
    fn assert_whole_cells(tree: &Tree, out: &Solved, inside: Rect, m: &Metrics) {
        for place in &out.panes {
            let mut path = Vec::new();
            assert!(path_to(tree.root(), place.id, &mut path));
            for axis in [Axis::Row, Axis::Column] {
                let (_, length) = span(place.outer(), axis);
                let (_, body) = span(place.body, axis);
                match path.iter().rev().find(|(split, _)| split.axis == axis) {
                    Some(&(split, child)) if child + 1 < split.children.len() => {
                        assert_eq!(body % m.cell_along(axis), 0, "{place:?} {m:?}");
                    }
                    Some(_) => {}
                    None => assert_eq!(length, span(inside, axis).1),
                }
            }
        }
    }

    fn meets_minimum(place: &PanePlace, axis: Axis, m: &Metrics) -> bool {
        u64::from(span(place.outer(), axis).1) >= m.length_for(axis, m.min_cells_along(axis))
    }

    #[test]
    fn a_cleared_layout_keeps_its_memory() {
        let mut solved = Solved::default();
        solved.panes.push(PanePlace {
            id: id(1),
            header: None,
            body: Rect::default(),
        });
        let capacity = solved.panes.capacity();
        solved.clear();
        assert_eq!(solved, Solved::default());
        assert_eq!(solved.panes.capacity(), capacity);
    }

    #[test]
    fn one_pane_fills_the_area() {
        let tree = Tree::new(id(1));
        let out = solved(&tree, 101, 57, &PLAIN);
        assert_eq!(bodies(&out), [area(101, 57)]);
        assert_eq!(out.panes[0].header, None);
        assert!(out.dividers.is_empty());

        let out = solved(&tree, 101, 57, &HEADED);
        assert_eq!(out.panes[0].header, Some(rect(0, 0, 101, 18)));
        assert_eq!(out.panes[0].body, rect(0, 18, 101, 39));
        // Lower than the header.
        let out = solved(&tree, 101, 7, &HEADED);
        assert_eq!(out.panes[0].header, Some(rect(0, 0, 101, 7)));
        assert_eq!(out.panes[0].body, rect(0, 7, 101, 0));
    }

    /// Invariant 8: the rectangles of `frame::grid::pane_rects` for the
    /// sizes its `window_size` gives, 60 x 30 cells a pane.
    #[test]
    fn the_grids_of_m1_are_reproduced() {
        let at = |x, y| rect(x, y, 540, 540);
        let eight = solved(&grid(4, 2), 2165, 1083, &PLAIN);
        assert_eq!(
            bodies(&eight),
            [
                at(1, 1),
                at(542, 1),
                at(1083, 1),
                at(1624, 1),
                at(1, 542),
                at(542, 542),
                at(1083, 542),
                at(1624, 542),
            ]
        );
        assert_eq!(eight.dividers.len(), 7);
        assert_eq!(
            bodies(&solved(&grid(2, 2), 1083, 1083, &PLAIN)),
            [at(1, 1), at(542, 1), at(1, 542), at(542, 542)]
        );
        assert_eq!(
            bodies(&solved(&grid(2, 1), 1083, 542, &PLAIN)),
            [at(1, 1), at(542, 1)]
        );
        assert_eq!(bodies(&solved(&grid(1, 1), 540, 540, &PLAIN)), [at(0, 0)]);
    }

    /// The grid divides pixels; with cells of one pixel the solver does the same,
    /// leftover to the first panes included.
    #[test]
    fn with_pixel_cells_the_division_is_that_of_m1() {
        // `frame::geometry::pane_grid` along one direction.
        let part = |space: u32, parts: u32, index: u32| {
            let usable = space.saturating_sub(parts - 1);
            let (size, extra) = (usable / parts, usable % parts);
            (
                index * (size + 1) + index.min(extra),
                size + u32::from(index < extra),
            )
        };
        for (across, down) in [(2, 1), (2, 2), (4, 2)] {
            for (width, height) in [(100, 61), (103, 64), (2161, 1083), (203, 103), (103, 63)] {
                let mut expected = Vec::new();
                for y in 0..down {
                    let (top, h) = part(height - 2, down, y);
                    for x in 0..across {
                        let (left, w) = part(width - 2, across, x);
                        expected.push(rect(left + 1, top + 1, w, h));
                    }
                }
                let out = solved(&grid(across, down), width, height, &PIXELS);
                assert_eq!(bodies(&out), expected, "{across}x{down} {width}x{height}");
            }
        }
        // The tiny windows of the grid's tests, by size.
        let sizes = |width, height| -> Vec<(u32, u32)> {
            bodies(&solved(&grid(4, 2), width, height, &PIXELS))
                .iter()
                .map(|r| (r.width, r.height))
                .collect()
        };
        for (width, height) in [(0, 0), (1, 1), (3, 2)] {
            assert!(sizes(width, height).iter().all(|&(w, h)| w == 0 || h == 0));
        }
        assert_eq!(sizes(30, 3), [(7, 0), (6, 0), (6, 0), (6, 0)].repeat(2));
        assert_eq!(sizes(11, 5), [(2, 1), (2, 1), (1, 1), (1, 1)].repeat(2));
    }

    #[test]
    fn cells_are_shared_by_weight_and_the_last_child_takes_the_margin() {
        let tree = Tree::from_root(weighted(
            1,
            Axis::Row,
            vec![(2, leaf(1)), (1, leaf(2)), (1, leaf(3))],
        ));
        // Inside 200 x 100: 198 / 9 = 22 cells, 11 + 5.5 + 5.5; the half
        // cell goes to the earlier one.
        let out = solved(&tree, 204, 102, &PLAIN);
        assert_eq!(
            bodies(&out),
            [
                rect(1, 1, 99, 100),
                rect(101, 1, 54, 100),
                rect(156, 1, 47, 100),
            ]
        );
        assert_eq!(
            out.dividers,
            [
                DividerPlace {
                    split: split_id(1),
                    index: 0,
                    axis: Axis::Row,
                    rect: rect(100, 1, 1, 100),
                },
                DividerPlace {
                    split: split_id(1),
                    index: 1,
                    axis: Axis::Row,
                    rect: rect(155, 1, 1, 100),
                },
            ]
        );
    }

    #[test]
    fn headers_are_not_shared_in_a_column() {
        let tree = Tree::from_root(column(1, vec![leaf(1), leaf(2)]));
        // Inside: 217 rows of pixels, 216 beside the divider: 12 cells.
        let out = solved(&tree, 102, 219, &HEADED);
        assert_eq!(out.panes[0].header, Some(rect(1, 1, 100, 18)));
        assert_eq!(out.panes[0].body, rect(1, 19, 100, 90));
        assert_eq!(out.panes[1].header, Some(rect(1, 110, 100, 18)));
        assert_eq!(out.panes[1].body, rect(1, 128, 100, 90));

        // Headers that are no whole number of cells high take nothing from the
        // cells: what is left over is in the last pane alone.
        let odd = Metrics {
            header: 22,
            ..HEADED
        };
        let tree = Tree::from_root(column(1, vec![leaf(1), leaf(2), leaf(3)]));
        let height = 2 + 2 + 3 * (22 + 4 * 18);
        let out = solved(&tree, 102, height + 5, &odd);
        let rows: Vec<u32> = out.panes.iter().map(|pane| pane.body.height).collect();
        assert_eq!(rows, [72, 72, 77]);
        assert!(can_grid(
            &solved(&Tree::new(id(1)), 102, height - 3 * 18, &PLAIN),
            id(1),
            1,
            3,
            &odd
        ));
        // The weights are those of the cells.
        let tree = Tree::from_root(weighted(1, Axis::Column, vec![(1, leaf(1)), (3, leaf(2))]));
        let out = solved(&tree, 102, 2 + 1 + 44 + 12 * 18, &odd);
        let rows: Vec<u32> = out.panes.iter().map(|pane| pane.body.height).collect();
        assert_eq!(rows, [54, 162]);
        // Lower than the headers: the first ones take what there is.
        let out = solved(&tree, 102, 2 + 30, &odd);
        assert_eq!(out.panes[0].header, Some(rect(1, 1, 100, 22)));
        assert_eq!(out.panes[1].header, Some(rect(1, 24, 100, 7)));
    }

    #[test]
    fn zoom_places_one_pane_and_ignores_strangers() {
        let tree = grid(2, 2);
        let mut out = Solved::default();
        solve(&tree, area(300, 200), &HEADED, Some(id(3)), &mut out);
        assert_eq!(out.panes.len(), 1);
        assert_eq!(out.panes[0].id, id(3));
        assert_eq!(out.panes[0].header, Some(rect(0, 0, 300, 18)));
        assert_eq!(out.panes[0].body, rect(0, 18, 300, 182));
        assert!(out.dividers.is_empty());

        solve(&tree, area(300, 200), &HEADED, Some(id(99)), &mut out);
        assert_eq!(out, solved(&tree, 300, 200, &HEADED));
    }

    #[test]
    fn solving_again_reuses_the_lists() {
        let tree = grid(8, 8);
        let mut out = solved(&tree, 4000, 3000, &HEADED);
        let memory = |out: &Solved| {
            (
                (out.panes.as_ptr(), out.panes.capacity()),
                (out.dividers.as_ptr(), out.dividers.capacity()),
                (out.source.nodes.as_ptr(), out.source.nodes.capacity()),
            )
        };
        let before = memory(&out);
        for width in [100, 0, 4000] {
            solve(&tree, area(width, 3000), &HEADED, None, &mut out);
        }
        assert_eq!(memory(&out), before);
    }

    #[test]
    fn a_layout_remembers_the_tree_it_was_made_from() {
        let mut random = Random(0x5EED_0005);
        let mut out = Solved::default();
        for _ in 0..500 {
            let tree = random.tree();
            solve(&tree, random.area(), &random.metrics(), None, &mut out);
            assert_eq!(out.source.tree(), Some(tree));
        }
        // A zoomed pane among others: nothing is remembered, and the
        // questions about sizes answer no. Asked of the layout without zoom,
        // the same split is possible.
        let tree = grid(2, 2);
        solve(&tree, area(900, 600), &PLAIN, Some(id(3)), &mut out);
        assert_eq!(out.source.tree(), None);
        assert!(!can_split(&out, id(3), Side::Right, &PLAIN));
        assert!(!can_grid(&out, id(3), 2, 2, &PLAIN));
        solve(&tree, area(900, 600), &PLAIN, None, &mut out);
        assert!(can_split(&out, id(3), Side::Right, &PLAIN));
        // Zoomed and alone, it is the layout without zoom.
        let alone = Tree::new(id(3));
        solve(&alone, area(900, 600), &PLAIN, Some(id(3)), &mut out);
        assert_eq!(out.source.tree(), Some(alone));
        out.clear();
        assert_eq!(out.source.tree(), None);
    }

    #[test]
    fn splitting_needs_room_for_both_and_for_what_appears() {
        let alone = |width, height| solved(&Tree::new(id(1)), width, height, &PLAIN);
        let can =
            |width, height, side, m: &Metrics| can_split(&alone(width, height), id(1), side, m);
        // Two times 10 cells, the divider and the line on both sides.
        assert!(can(183, 56, Side::Right, &PLAIN));
        assert!(can(183, 56, Side::Left, &PLAIN));
        assert!(!can(182, 56, Side::Right, &PLAIN));
        assert!(!can(183, 55, Side::Right, &PLAIN));
        // Two times 3 rows.
        assert!(can(92, 111, Side::Down, &PLAIN));
        assert!(!can(92, 110, Side::Up, &PLAIN));
        assert!(!can(91, 111, Side::Down, &PLAIN));
        // The headers that appear take a row from each.
        assert!(!can(92, 111, Side::Down, &HEADED));
        assert!(can(92, 147, Side::Down, &HEADED));
        assert!(!can(92, 146, Side::Down, &HEADED));
        assert!(!can_split(&alone(900, 900), id(2), Side::Down, &PLAIN));
        assert!(!can_split(&Solved::default(), id(1), Side::Down, &PLAIN));
    }

    #[test]
    fn a_share_needs_room_on_both_sides_of_the_split() {
        // One pane of 80 columns.
        let out = solved(&Tree::new(id(1)), 720, 300, &PLAIN);
        assert_eq!(out.panes[0].body.width / 9, 80);
        for side in [Side::Left, Side::Right] {
            let can = |percent| can_split_share(&out, id(1), side, percent, &PLAIN);
            assert!(!can(0) && !can(1) && !can(99) && !can(100), "{side:?}");
            // The new pane gets its 10 columns from 13 percent on, and the old
            // one keeps them up to 87.
            assert!(!can(12) && can(13), "{side:?}");
            assert!(can(87) && !can(88), "{side:?}");
            assert_eq!(can(50), can_split(&out, id(1), side, &PLAIN));
        }
        for (percent, columns) in [(13, [69, 10]), (12, [70, 9])] {
            let mut tree = Tree::new(id(1));
            tree.split_with(id(1), Side::Right, id(2), percent)
                .expect("splits");
            let after = solved(&tree, 720, 300, &PLAIN);
            let cells: Vec<u32> = after.panes.iter().map(|p| p.body.width / 9).collect();
            assert_eq!(cells, columns, "{percent}");
        }
    }

    #[test]
    fn a_pane_among_others_has_its_line_already() {
        let tree = grid(2, 1);
        // The row is shared again, 1 : 1 : 2, over the cells left beside two
        // dividers: 38 cells give the quarters 10 and 9, 39 give 10 and 10.
        // No second margin is taken off.
        let out = solved(&tree, 354, 56, &PLAIN);
        assert!(!can_split(&out, id(1), Side::Right, &PLAIN));
        let out = solved(&tree, 355, 56, &PLAIN);
        assert!(can_split(&out, id(1), Side::Right, &PLAIN));
        assert!(!can_split(&out, id(1), Side::Down, &PLAIN));
    }

    /// The regression: the room of pane 1 is enough for two halves, but the
    /// second divider takes a cell of the row, and it is pane 2 that loses it.
    #[test]
    fn a_split_that_would_take_a_cell_from_a_sibling_is_refused() {
        let tree = Tree::from_root(weighted(1, Axis::Row, vec![(7, leaf(1)), (3, leaf(2))]));
        let out = solved(&tree, 291, 100, &PLAIN);
        let columns = |out: &Solved| -> Vec<u32> {
            out.panes.iter().map(|pane| pane.body.width / 9).collect()
        };
        assert_eq!(columns(&out), [22, 10]);
        assert!(!can_split(&out, id(1), Side::Right, &PLAIN));
        assert!(!can_split(&out, id(1), Side::Left, &PLAIN));
        assert!(!can_grid(&out, id(1), 2, 1, &PLAIN));

        let mut split = tree.clone();
        split.split(id(1), Side::Right, id(3)).expect("splits");
        assert_eq!(columns(&solved(&split, 291, 100, &PLAIN)), [11, 11, 9]);
    }

    #[test]
    fn a_pane_that_is_too_small_already_only_refuses_what_shrinks_it() {
        // 5 and 45 columns, over one pane of the whole width.
        let narrow = weighted(2, Axis::Row, vec![(1, leaf(1)), (9, leaf(2))]);
        let tree = Tree::from_root(column(1, vec![narrow, leaf(3)]));
        let out = solved(&tree, 453, 300, &PLAIN);
        assert_eq!(out.panes[0].body.width / 9, 5);
        let can = |pane, side| can_split(&out, id(pane), side, &PLAIN);
        // Elsewhere: allowed, although pane 1 stays at 5 columns.
        assert!(can(3, Side::Right));
        assert!(can(2, Side::Down));
        // The too small pane itself cannot be split in either direction.
        assert!(!can(1, Side::Right));
        assert!(!can(1, Side::Down));
        // Beside it: the second divider of the row costs it no cell here.
        let mut split = tree.clone();
        split.split(id(2), Side::Right, id(4)).expect("splits");
        assert_eq!(solved(&split, 453, 300, &PLAIN).panes[0].body.width / 9, 5);
        assert!(can(2, Side::Right));

        // 20 and 9 columns with no pixel to spare: the second divider takes a
        // cell from pane 2, which was below the minimum before. The halves of
        // pane 1 would have 10 each, so that cell alone refuses.
        let tree = Tree::from_root(weighted(1, Axis::Row, vec![(7, leaf(1)), (3, leaf(2))]));
        let out = solved(&tree, 264, 100, &PLAIN);
        let mut split = tree.clone();
        split.split(id(1), Side::Right, id(3)).expect("splits");
        let columns = |out: &Solved| -> Vec<u32> {
            out.panes.iter().map(|pane| pane.body.width / 9).collect()
        };
        assert_eq!(columns(&out), [20, 9]);
        assert_eq!(columns(&solved(&split, 264, 100, &PLAIN)), [10, 10, 8]);
        assert!(!can_split(&out, id(1), Side::Right, &PLAIN));
        // Across the row nothing of pane 2 changes.
        let out = solved(&tree, 264, 200, &PLAIN);
        assert!(can_split(&out, id(1), Side::Down, &PLAIN));
    }

    #[test]
    fn a_layout_put_together_by_hand_answers_no() {
        let made = solved(&Tree::new(id(1)), 900, 900, &PLAIN);
        let by_hand = Solved {
            panes: made.panes.clone(),
            ..Solved::default()
        };
        assert_eq!(by_hand, made);
        assert!(can_split(&made, id(1), Side::Down, &PLAIN));
        assert!(!can_split(&by_hand, id(1), Side::Down, &PLAIN));
        assert!(!can_grid(&by_hand, id(1), 2, 2, &PLAIN));
    }

    /// The limit on the panes of a tab is the tree's to report.
    #[test]
    fn the_answer_is_about_size_also_in_a_full_tab() {
        let mut tree = grid(8, 8);
        let out = solved(&tree, 4000, 3000, &HEADED);
        assert!(can_split(&out, id(1), Side::Right, &HEADED));
        assert!(can_grid(&out, id(1), 2, 2, &HEADED));
        assert_eq!(
            tree.split(id(1), Side::Right, id(100)),
            Err(TreeError::TooMany)
        );
    }

    #[test]
    fn a_grid_needs_room_for_every_cell() {
        let tree = Tree::new(id(1));
        // 4 x 2 of 10 x 3 cells with headers.
        let (width, height) = (4 * 90 + 3 + 2, 2 * 72 + 1 + 2);
        let out = solved(&tree, width, height, &PLAIN);
        assert!(can_grid(&out, id(1), 4, 2, &HEADED));
        assert!(!can_grid(
            &solved(&tree, width - 1, height, &PLAIN),
            id(1),
            4,
            2,
            &HEADED
        ));
        assert!(!can_grid(
            &solved(&tree, width, height - 1, &PLAIN),
            id(1),
            4,
            2,
            &HEADED
        ));
        assert!(!can_grid(&out, id(1), 0, 2, &HEADED));
        assert!(!can_grid(&out, id(1), 4, 0, &HEADED));
        assert!(!can_grid(&out, id(2), 1, 1, &HEADED));
        assert!(!can_grid(&out, id(1), 255, 255, &HEADED));
        // One cell changes nothing: no line appears around it.
        let out = solved(&tree, 90, 54, &PLAIN);
        assert!(can_grid(&out, id(1), 1, 1, &PLAIN));
    }

    /// 2 x 2 panes of 20 x 5 cells: half the height of one is 2 rows, below
    /// the minimum of 3.
    fn four_panes() -> (Tree, Solved) {
        let tree = grid(2, 2);
        let out = solved(&tree, 363, 183, &PLAIN);
        assert_eq!(bodies(&out)[0], rect(1, 1, 180, 90));
        (tree, out)
    }

    #[test]
    fn a_move_that_would_leave_panes_below_the_minimum_is_refused() {
        let (tree, out) = four_panes();
        let ask = |pane, target, side| can_move(&out, id(pane), id(target), side, &PLAIN);
        for (pane, target, side) in [
            (1, 3, Side::Down),
            (1, 2, Side::Down),
            (2, 1, Side::Up),
            (1, 4, Side::Up),
        ] {
            assert!(!ask(pane, target, side), "{pane} {side:?} of {target}");
            // What the tree would give without the question.
            let mut moved = tree.clone();
            moved.remove(id(pane)).expect("there");
            moved.split(id(target), side, id(pane)).expect("splits");
            let after = solved(&moved, 363, 183, &PLAIN);
            assert_eq!(after.pane(id(pane)).expect("placed").body.height / 18, 2);
        }
        // Side by side there is room: the columns are wide enough.
        assert!(ask(1, 2, Side::Right));
        assert!(ask(1, 3, Side::Right));
        assert!(ask(1, 4, Side::Left));
    }

    /// A move that changes nothing needs no room.
    #[test]
    fn a_pane_may_stay_where_it_is_in_any_window() {
        let tree = grid(2, 2);
        let out = solved(&tree, 40, 20, &PLAIN);
        assert!(can_move(&out, id(1), id(2), Side::Left, &PLAIN));
        assert!(can_move(&out, id(2), id(1), Side::Right, &PLAIN));
        assert!(can_move(&out, id(1), id(1), Side::Down, &PLAIN));
        assert!(!can_move(&out, id(2), id(1), Side::Left, &PLAIN));
    }

    /// A tab of one pane gets a second one, and with it headers: 10 x 3 cells
    /// each need 183 x 74 pixels.
    #[test]
    fn a_pane_arriving_from_another_tab_needs_room_for_both() {
        let tree = Tree::new(id(1));
        let ask = |width, height, side| {
            let out = solved(&tree, width, height, &PLAIN);
            can_move(&out, id(9), id(1), side, &HEADED)
        };
        assert!(ask(183, 74, Side::Right));
        assert!(!ask(182, 74, Side::Right));
        assert!(!ask(183, 73, Side::Right));
        // Below one another: 10 columns and two panes of 3 rows.
        assert!(ask(92, 147, Side::Down));
        assert!(!ask(92, 146, Side::Down));
    }

    #[test]
    fn no_move_goes_into_a_full_tab_but_panes_move_within_one() {
        let tree = grid(8, 8);
        let out = solved(&tree, 4000, 3000, &HEADED);
        assert!(!can_move(&out, id(100), id(1), Side::Right, &HEADED));
        assert!(can_move(&out, id(1), id(64), Side::Right, &HEADED));
    }

    #[test]
    fn a_move_is_not_judged_on_a_layout_that_says_nothing_about_it() {
        let (tree, out) = four_panes();
        let by_hand = Solved {
            panes: out.panes.clone(),
            ..Solved::default()
        };
        assert!(!can_move(&by_hand, id(1), id(2), Side::Right, &PLAIN));
        let mut zoomed = Solved::default();
        solve(&tree, area(363, 183), &PLAIN, Some(id(2)), &mut zoomed);
        assert!(!can_move(&zoomed, id(1), id(2), Side::Right, &PLAIN));
        // The target is not placed.
        assert!(!can_move(&out, id(1), id(9), Side::Right, &PLAIN));
    }

    /// The first pane has 18 columns. With 17 the column beside it shares its
    /// 24 columns so that a pane loses one; with 16 it does not.
    #[test]
    fn a_step_of_one_cell_goes_on_to_the_next_position_that_keeps_every_pane() {
        let inner = weighted(
            3,
            Axis::Row,
            vec![(16, leaf(3)), (31, leaf(4)), (6, leaf(5))],
        );
        let beside = weighted(2, Axis::Column, vec![(31, leaf(2)), (14, inner)]);
        let tree = Tree::from_root(weighted(1, Axis::Row, vec![(3, leaf(1)), (4, beside)]));
        let out = solved(&tree, 44, 34, &PIXELS);
        assert_eq!(bodies(&out)[0].width, 18);
        // The mouse stops short of 17 cells and goes to 16 when it gets there.
        let drag = |to| drag_divider(&tree, &out, split_id(1), 0, to, &PIXELS);
        assert_eq!(drag(18), None);
        assert_eq!(drag(17), Some(vec![16, 25]));
        let step = |cells| nudge(&tree, &out, id(1), Side::Left, cells, &PIXELS);
        assert_eq!(step(1), Some((split_id(1), vec![16, 25])));
        assert_eq!(step(2), step(1));
    }

    #[test]
    fn dragging_moves_a_divider_to_the_nearest_cell() {
        let tree = Tree::from_root(row(1, vec![leaf(1), leaf(2), leaf(3)]));
        // 30 columns each.
        let out = solved(&tree, 814, 100, &PLAIN);
        let drag = |to| drag_divider(&tree, &out, split_id(1), 0, to, &PLAIN);
        // The divider is at 271; 5 cells to the right is 316.
        assert_eq!(drag(316), Some(vec![315, 225, 270]));
        assert_eq!(drag(312), Some(vec![315, 225, 270]));
        assert_eq!(drag(311), Some(vec![306, 234, 270]));
        assert_eq!(drag(271), None);
        assert_eq!(drag(275), None);
        let after = resized(&tree, split_id(1), &[315, 225, 270]);
        assert_eq!(solved(&after, 814, 100, &PLAIN).dividers[0].rect.x, 316);
        // Both neighbours stop at 10 columns; the third keeps its 30.
        assert_eq!(drag(0), Some(vec![90, 450, 270]));
        assert_eq!(drag(u32::MAX), Some(vec![450, 90, 270]));
        assert_eq!(
            drag_divider(&tree, &out, split_id(1), 1, u32::MAX, &PLAIN),
            Some(vec![270, 450, 90])
        );
        for (split, index) in [(1, 2), (1, usize::MAX), (2, 0)] {
            assert_eq!(
                drag_divider(&tree, &out, split_id(split), index, 316, &PLAIN),
                None
            );
        }
        // A layout without the divider, such as a zoomed one.
        let mut zoomed = Solved::default();
        solve(&tree, area(814, 100), &PLAIN, Some(id(1)), &mut zoomed);
        assert_eq!(
            drag_divider(&tree, &zoomed, split_id(1), 0, 316, &PLAIN),
            None
        );
    }

    /// With pixel sizes, margin included, as weights, 9 + 1 cells and 8 pixels
    /// of margin would come back as 8 + 2.
    #[test]
    fn the_margin_of_the_last_child_does_not_move_the_divider() {
        let tree = Tree::from_root(row(1, vec![leaf(1), leaf(2)]));
        let m = Metrics {
            min_cells: (1, 1),
            ..PLAIN
        };
        let out = solved(&tree, 101, 100, &m);
        let sizes = drag_divider(&tree, &out, split_id(1), 0, 82, &m).expect("moves");
        assert_eq!(sizes, [81, 9]);
        let after = solved(&resized(&tree, split_id(1), &sizes), 101, 100, &m);
        assert_eq!(after.dividers[0].rect.x, 82);
        assert_eq!(after.panes[1].body.width, 17);
    }

    #[test]
    fn dragging_keeps_the_minimum_of_nested_panes() {
        // The first child: two panes side by side above a third.
        let inner = weighted(3, Axis::Row, vec![(1, leaf(1)), (3, leaf(2))]);
        let tree = Tree::from_root(row(1, vec![column(2, vec![inner, leaf(3)]), leaf(4)]));
        let out = solved(&tree, 903, 200, &PLAIN);
        let sizes = drag_divider(&tree, &out, split_id(1), 0, 0, &PLAIN).expect("moves");
        // Pane 1 has a quarter of the inner row and needs 10 columns there.
        let after = solved(&resized(&tree, split_id(1), &sizes), 903, 200, &PLAIN);
        assert_eq!(after.panes[0].body.width, 90);
        assert!(after.panes[1].body.width >= 90);
        // One cell less would not do.
        let less = [sizes[0] - 9, sizes[1] + 9];
        let after = solved(&resized(&tree, split_id(1), &less), 903, 200, &PLAIN);
        assert!(after.panes[0].body.width < 90);
    }

    #[test]
    fn dragging_a_column_counts_headers() {
        let tree = Tree::from_root(column(1, vec![leaf(1), leaf(2)]));
        let out = solved(&tree, 200, 363, &HEADED);
        // 3 rows and the header each.
        assert_eq!(
            drag_divider(&tree, &out, split_id(1), 0, 0, &HEADED),
            Some(vec![54, 270])
        );
    }

    #[test]
    fn a_side_below_the_minimum_may_only_grow() {
        let tree = Tree::from_root(weighted(1, Axis::Row, vec![(1, leaf(1)), (9, leaf(2))]));
        // 5 and 45 columns.
        let out = solved(&tree, 453, 100, &PLAIN);
        let drag = |to| drag_divider(&tree, &out, split_id(1), 0, to, &PLAIN);
        assert_eq!(drag(1), None);
        assert_eq!(drag(1 + 7 * 9), Some(vec![63, 387]));
        assert_eq!(drag(u32::MAX), Some(vec![360, 90]));
    }

    #[test]
    fn nothing_is_dragged_when_a_child_has_no_cell() {
        let tree = Tree::from_root(weighted(
            1,
            Axis::Row,
            vec![(100, leaf(1)), (100, leaf(2)), (1, leaf(3))],
        ));
        let out = solved(&tree, 300, 100, &PLAIN);
        assert_eq!(out.panes[2].body.width / 9, 0);
        assert_eq!(drag_divider(&tree, &out, split_id(1), 0, 120, &PLAIN), None);
    }

    #[test]
    fn nudging_takes_the_divider_on_that_side_or_else_the_opposite_one() {
        let tree = Tree::from_root(row(1, vec![leaf(1), leaf(2), leaf(3)]));
        let out = solved(&tree, 814, 100, &PLAIN);
        let go = |pane, side, cells| nudge(&tree, &out, id(pane), side, cells, &PLAIN);
        let split = split_id(1);
        assert_eq!(go(2, Side::Right, 1), Some((split, vec![270, 279, 261])));
        assert_eq!(go(2, Side::Left, 1), Some((split, vec![261, 279, 270])));
        assert_eq!(go(2, Side::Right, -1), Some((split, vec![270, 261, 279])));
        // At the edge: the divider on the other side moves towards `side`.
        assert_eq!(go(3, Side::Right, 1), Some((split, vec![270, 279, 261])));
        assert_eq!(go(1, Side::Left, 1), Some((split, vec![261, 279, 270])));
        assert_eq!(
            go(1, Side::Right, i32::MAX),
            Some((split, vec![450, 90, 270]))
        );
        assert_eq!(
            go(1, Side::Right, i32::MIN),
            Some((split, vec![90, 450, 270]))
        );
        assert_eq!(go(1, Side::Right, 0), None);
        assert_eq!(go(1, Side::Up, 1), None);
        assert_eq!(go(9, Side::Right, 1), None);
    }

    #[test]
    fn nudging_finds_the_nearest_split_of_the_axis() {
        // Row [ a | Column [ Row [b | c] / d ] | e ]
        let tree = Tree::from_root(row(
            1,
            vec![
                leaf(1),
                column(2, vec![row(3, vec![leaf(2), leaf(3)]), leaf(4)]),
                leaf(5),
            ],
        ));
        let out = solved(&tree, 900, 400, &PLAIN);
        let split_of = |pane, side| {
            nudge(&tree, &out, id(pane), side, 1, &PLAIN).map(|(split, _)| split.get())
        };
        assert_eq!(split_of(2, Side::Right), Some(3));
        // No divider of the inner row on that side: the outer one has it.
        assert_eq!(split_of(3, Side::Right), Some(1));
        assert_eq!(split_of(2, Side::Left), Some(1));
        assert_eq!(split_of(2, Side::Down), Some(2));
        assert_eq!(split_of(4, Side::Down), Some(2));
        assert_eq!(split_of(1, Side::Down), None);
        // At the edge of the window, the nearest opposite divider.
        assert_eq!(split_of(5, Side::Right), Some(1));
    }

    fn step(out: &Solved, recent: &mut Vec<PaneId>, side: Side) -> Option<PaneId> {
        let to = neighbour(out, recent[0], side, recent)?;
        recent.retain(|&pane| pane != to);
        recent.insert(0, to);
        Some(to)
    }

    #[test]
    fn focus_moves_across_dividers_without_wrapping() {
        let out = solved(&grid(3, 2), 900, 400, &HEADED);
        let from = |pane, side| neighbour(&out, id(pane), side, &[]).map(PaneId::get);
        assert_eq!(from(2, Side::Left), Some(1));
        assert_eq!(from(2, Side::Right), Some(3));
        assert_eq!(from(2, Side::Down), Some(5));
        assert_eq!(from(5, Side::Up), Some(2));
        assert_eq!(from(2, Side::Up), None);
        assert_eq!(from(1, Side::Left), None);
        assert_eq!(from(3, Side::Right), None);
        assert_eq!(from(6, Side::Down), None);
        assert_eq!(from(9, Side::Down), None);
        assert_eq!(
            neighbour(
                &solved(&Tree::new(id(1)), 90, 90, &PLAIN),
                id(1),
                Side::Left,
                &[]
            ),
            None
        );
    }

    #[test]
    fn the_longest_edge_wins_and_then_the_recent_one() {
        // Left: two panes of 1 : 3. Right: one over the whole height.
        let tree = Tree::from_root(row(
            1,
            vec![
                weighted(2, Axis::Column, vec![(1, leaf(1)), (3, leaf(2))]),
                leaf(3),
            ],
        ));
        let out = solved(&tree, 400, 400, &PLAIN);
        assert_eq!(neighbour(&out, id(3), Side::Left, &[id(3)]), Some(id(2)));
        assert_eq!(
            neighbour(&out, id(3), Side::Left, &[id(3), id(1)]),
            Some(id(1)),
            "back to where moving right came from"
        );
        // Not when the previous pane was on another side.
        assert_eq!(
            neighbour(&out, id(3), Side::Left, &[id(1), id(3)]),
            Some(id(2))
        );

        // Equal edges: the one used last, else the first in reading order.
        let tree = Tree::from_root(row(1, vec![column(2, vec![leaf(1), leaf(2)]), leaf(3)]));
        let out = solved(&tree, 400, 399, &PLAIN);
        assert_eq!(out.panes[0].body.height, out.panes[1].body.height);
        let left = |recent: &[PaneId]| neighbour(&out, id(3), Side::Left, recent);
        assert_eq!(left(&[]), Some(id(1)));
        assert_eq!(left(&[id(3), id(9), id(2), id(1)]), Some(id(2)));
        assert_eq!(left(&[id(3), id(1), id(2)]), Some(id(1)));
    }

    #[test]
    fn there_and_back_returns_to_the_start() {
        let tree = Tree::from_root(row(
            1,
            vec![
                weighted(2, Axis::Column, vec![(1, leaf(1)), (3, leaf(2))]),
                weighted(3, Axis::Column, vec![(3, leaf(3)), (1, leaf(4))]),
            ],
        ));
        let out = solved(&tree, 400, 400, &PLAIN);
        let mut recent = vec![id(1)];
        assert_eq!(step(&out, &mut recent, Side::Right), Some(id(3)));
        // Pane 2 shares more with pane 3 than pane 1 does.
        assert_eq!(step(&out, &mut recent, Side::Left), Some(id(1)));
        assert_eq!(step(&out, &mut recent, Side::Right), Some(id(3)));
    }

    #[test]
    fn extreme_values_do_not_panic() {
        let extremes = [0, 1, 2, 17, u32::MAX - 1, u32::MAX];
        let metrics = [
            PLAIN,
            HEADED,
            PIXELS,
            Metrics {
                cell: (0, 0),
                line: 0,
                header: 0,
                min_cells: (0, 0),
            },
            Metrics {
                cell: (u32::MAX, u32::MAX),
                line: u32::MAX,
                header: u32::MAX,
                min_cells: (u16::MAX, u16::MAX),
            },
            Metrics {
                cell: (1, 1),
                line: u32::MAX,
                header: 1,
                min_cells: (u16::MAX, u16::MAX),
            },
        ];
        let huge = Tree::from_root(weighted(
            1,
            Axis::Row,
            vec![
                (u32::MAX, leaf(1)),
                (u32::MAX, column(2, vec![leaf(2), leaf(3)])),
                (1, leaf(4)),
            ],
        ));
        let mut out = Solved::default();
        for tree in [Tree::new(id(1)), grid(8, 8), huge] {
            let mut all = Vec::new();
            splits(tree.root(), &mut all);
            for m in &metrics {
                for width in extremes {
                    for height in extremes {
                        for origin in [0, u32::MAX] {
                            let space = rect(origin, origin, width, height);
                            solve(&tree, space, m, Some(id(1)), &mut out);
                            solve(&tree, space, m, None, &mut out);
                            for side in SIDES {
                                can_split(&out, id(1), side, m);
                                nudge(&tree, &out, id(1), side, i32::MAX, m);
                                neighbour(&out, id(1), side, &[id(1), id(2)]);
                            }
                            can_grid(&out, id(1), 255, 255, m);
                            for split in &all {
                                for to in extremes {
                                    drag_divider(&tree, &out, split.id, 0, to, m);
                                }
                            }
                        }
                    }
                }
            }
        }
        // With no cell size, a pixel is a cell.
        let out = solved(&grid(2, 1), 13, 5, &metrics[3]);
        assert_eq!(bodies(&out), [rect(0, 0, 7, 5), rect(7, 0, 6, 5)]);
    }

    #[test]
    fn random_layouts_tile_the_area_in_whole_cells_and_do_not_drift() {
        let mut random = Random(0x5EED_0001);
        let (mut first, mut again) = (Solved::default(), Solved::default());
        for _ in 0..3000 {
            let tree = random.tree();
            let untouched = tree.clone();
            let m = random.metrics();
            let space = random.area();
            solve(&tree, space, &m, None, &mut first);

            let inside = match tree.root() {
                Node::Pane(_) => space,
                Node::Split(_) => inset(space, m.line),
            };
            let mut expected = Vec::new();
            pane_ids(tree.root(), &mut expected);
            let placed: Vec<PaneId> = first.panes.iter().map(|pane| pane.id).collect();
            assert_eq!(placed, expected);
            if inside.width > 0 && inside.height > 0 {
                assert_tiles(&first, inside);
            }
            assert_whole_cells(&tree, &first, inside, &m);

            let mut all = Vec::new();
            splits(tree.root(), &mut all);
            let dividers: usize = all.iter().map(|split| split.children.len() - 1).sum();
            assert_eq!(first.dividers.len(), dividers);

            solve(&tree, random.area(), &m, None, &mut again);
            solve(&tree, space, &m, None, &mut again);
            assert_eq!(first, again);
            assert_eq!(tree, untouched);
        }
    }

    #[test]
    fn random_drags_move_one_divider_and_keep_the_minimum() {
        let mut random = Random(0x5EED_0002);
        let mut moved = 0;
        for _ in 0..6000 {
            let tree = random.tree();
            let m = random.metrics();
            let width = 200 + random.below(5000);
            let height = 200 + random.below(5000);
            let out = solved(&tree, width, height, &m);
            if out.dividers.is_empty() {
                continue;
            }
            let divider = out.dividers[random.below(out.dividers.len() as u32) as usize];
            let to = random.below(width.max(height));
            let by_key = random.below(2) == 0;
            let (target, sizes) = if by_key {
                let pane = out.panes[random.below(out.panes.len() as u32) as usize].id;
                let side = random.pick(&SIDES);
                let cells = random.below(81) as i32 - 40;
                match nudge(&tree, &out, pane, side, cells, &m) {
                    Some(result) => result,
                    None => continue,
                }
            } else {
                match drag_divider(&tree, &out, divider.split, divider.index, to, &m) {
                    Some(sizes) => (divider.split, sizes),
                    None => continue,
                }
            };
            moved += 1;
            let split = find_split(tree.root(), target).expect("of this tree");
            let axis = split.axis;
            let cell = m.cell_along(axis);
            let after_tree = resized(&tree, target, &sizes);
            let after = solved(&after_tree, width, height, &m);

            // Two neighbours changed by opposite amounts, the others kept
            // their cells, and solving gives exactly the sizes returned.
            let mut changed = Vec::new();
            for (index, child) in split.children.iter().enumerate() {
                let (_, old) = extent_of(&child.node, &out, axis).expect("placed");
                let (_, new) = extent_of(&child.node, &after, axis).expect("placed");
                let [old, new] = [old, new].map(|length| length.saturating_sub(m.lead(axis)));
                assert_eq!(new / cell * cell, sizes[index]);
                if old / cell != new / cell {
                    changed.push((index, i64::from(new / cell) - i64::from(old / cell)));
                }
            }
            assert_eq!(changed.len(), 2, "{tree:?}");
            assert_eq!(changed[0].0 + 1, changed[1].0);
            assert_eq!(changed[0].1, -changed[1].1);

            // Panes outside the split are where they were.
            let mut under = Vec::new();
            for child in &split.children {
                pane_ids(&child.node, &mut under);
            }
            for (old, new) in out.panes.iter().zip(&after.panes) {
                if !under.contains(&old.id) {
                    assert_eq!(old, new);
                }
            }
            // Nobody who had the minimum lost it.
            for &(index, _) in &changed {
                let mut panes = Vec::new();
                pane_ids(&split.children[index].node, &mut panes);
                let had_all = panes
                    .iter()
                    .all(|&p| meets_minimum(out.pane(p).expect("placed"), axis, &m));
                if had_all {
                    for &pane in &panes {
                        let place = after.pane(pane).expect("placed");
                        assert!(meets_minimum(place, axis, &m), "{tree:?} {m:?} {place:?}");
                    }
                }
            }
        }
        assert!(moved > 1000, "{moved}");
    }

    /// The bound a drag leaves positions out by: nothing below it may pass.
    #[test]
    fn no_length_below_the_lower_bound_passes() {
        let mut random = Random(0x5EED_0006);
        let mut bounded = 0;
        for _ in 0..3000 {
            let tree = random.tree();
            let m = random.metrics();
            let out = solved(&tree, 1 + random.below(3000), 1 + random.below(3000), &m);
            for axis in [Axis::Row, Axis::Column] {
                let bound = at_least(tree.root(), axis, &m, &mut out.panes.iter());
                let below = u32::try_from(bound).unwrap_or(u32::MAX);
                if below == 0 {
                    continue;
                }
                bounded += 1;
                let tried = (0..30).map(|_| random.below(below));
                for length in tried.chain([below - 1, below.saturating_sub(m.cell_along(axis))]) {
                    assert!(
                        !keeps(tree.root(), length, axis, &m, &mut out.panes.iter()),
                        "{length} passes, bound {bound}: {tree:?} {m:?}"
                    );
                }
            }
        }
        assert!(bounded > 3000, "{bounded}");
    }

    #[test]
    fn random_walks_can_always_step_back() {
        let mut random = Random(0x5EED_0003);
        let mut moved = 0;
        for _ in 0..1000 {
            let tree = random.tree();
            let m = random.pick(&[PLAIN, HEADED, PIXELS]);
            let out = solved(&tree, 3000, 2000, &m);
            let mut recent = vec![out.panes[0].id];
            for _ in 0..40 {
                let from = recent[0];
                let side = random.pick(&SIDES);
                let back = match side {
                    Side::Left => Side::Right,
                    Side::Right => Side::Left,
                    Side::Up => Side::Down,
                    Side::Down => Side::Up,
                };
                if step(&out, &mut recent, side).is_none() {
                    continue;
                }
                moved += 1;
                assert_eq!(
                    step(&out, &mut recent, back),
                    Some(from),
                    "{tree:?} {side:?}"
                );
                // Go there again and walk on.
                assert!(step(&out, &mut recent, side).is_some());
            }
        }
        assert!(moved > 5000, "{moved}");
    }

    /// Invariant 8: the cells of a grid differ by at most one cell.
    #[test]
    fn grid_cells_differ_by_at_most_one() {
        let mut random = Random(0x5EED_0004);
        for _ in 0..2000 {
            let (columns, rows) = (1 + random.below(8), 1 + random.below(8));
            let m = random.pick(&[PLAIN, HEADED, PIXELS]);
            let width = 800 + random.below(6000);
            let height = 800 + random.below(6000);
            let out = solved(&grid(columns, rows), width, height, &m);
            assert_eq!(out.panes.len() as u32, columns * rows);
            for axis in [Axis::Row, Axis::Column] {
                let cells = out
                    .panes
                    .iter()
                    .map(|pane| span(pane.body, axis).1 / m.cell_along(axis));
                let smallest = cells.clone().min().expect("a pane");
                let largest = cells.max().expect("a pane");
                assert!(largest - smallest <= 1, "{columns}x{rows} {width}x{height}");
            }
        }
    }
}
