//! The tree of rows and columns of one tab.
//!
//! **Normal form**, kept by every operation: a split has at least two children,
//! every weight is above zero, no child of a split is a split of the same axis
//! (its children are pulled into the parent, with the weights rescaled), every
//! pane is in the tree exactly once and no two splits have the same
//! [`SplitId`].
//!
//! Sizes are integer **weights**, not pixels and not fractions. Only the user
//! changes them (split, divider, equalize); resizing the window never does, so
//! a window made smaller and larger again shows the same layout.
//!
//! The weights of a split are also kept **reduced** (they have no common
//! divisor), so that trees with the same proportions compare equal, and they
//! add up to at most 2^20: larger ones are scaled down, which moves a share by
//! about a millionth at most (a weight that would become zero stays 1). So no
//! sequence of operations can overflow them.

use std::fmt;
use std::iter;

use super::{Ids, PaneId, SplitId};
use crate::layout;

/// Most columns and most rows of [`Tree::grid`].
pub const MAX_GRID_SIDE: u8 = 8;
/// Most panes of one tree, which is one tab.
pub const MAX_PANES_PER_TAB: usize = 64;

/// Most that the weights of one split add up to.
const MAX_WEIGHT_SUM: u32 = 1 << 20;

/// The share of the new pane of a split that halves, in percent.
pub(super) const HALF: u8 = 50;

/// How the children of a split lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Axis {
    /// Side by side.
    Row,
    /// One below the other.
    Column,
}

/// A direction on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Pane(PaneId),
    Split(Split),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    pub id: SplitId,
    pub axis: Axis,
    /// Left to right or top to bottom.
    pub children: Vec<Child>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Child {
    /// The share of the split along its axis, relative to its siblings.
    pub weight: u32,
    pub node: Node,
}

/// Why a tree was not changed. A failed operation leaves the tree as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeError {
    NoSuchPane,
    NoSuchSplit,
    /// The pane to add is in the tree already.
    Duplicate,
    /// Something is smaller than it may be; see the operation.
    TooSmall,
    /// More panes, columns or rows than allowed.
    TooMany,
}

impl fmt::Display for TreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoSuchPane => "no such pane",
            Self::NoSuchSplit => "no such split",
            Self::Duplicate => "the pane is there already",
            Self::TooSmall => "too small",
            Self::TooMany => "too many panes",
        })
    }
}

impl std::error::Error for TreeError {}

/// The panes of one tab. It is never empty.
///
/// Two trees are equal when their nodes are: the same shape, weights,
/// identifiers and panes.
#[derive(Debug, Clone)]
pub struct Tree {
    root: Node,
    /// Where new splits get their identifiers.
    splits: Ids<SplitId>,
}

impl PartialEq for Tree {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
    }
}

impl Eq for Tree {}

/// The highest split identifier of a node and below, 0 for none.
fn highest_split(node: &Node) -> u32 {
    match node {
        Node::Pane(_) => 0,
        Node::Split(split) => split
            .children
            .iter()
            .map(|child| highest_split(&child.node))
            .fold(split.id.get(), u32::max),
    }
}

fn holds(node: &Node, pane: PaneId) -> bool {
    match node {
        Node::Pane(own) => *own == pane,
        Node::Split(split) => split.children.iter().any(|child| holds(&child.node, pane)),
    }
}

/// The number of panes of a node and below.
fn count(node: &Node) -> usize {
    match node {
        Node::Pane(_) => 1,
        Node::Split(split) => split.children.iter().map(|child| count(&child.node)).sum(),
    }
}

fn leaf_mut(node: &mut Node, pane: PaneId) -> Option<&mut Node> {
    match node {
        Node::Pane(own) => (*own == pane).then_some(node),
        Node::Split(split) => split
            .children
            .iter_mut()
            .find_map(|child| leaf_mut(&mut child.node, pane)),
    }
}

fn split_mut(node: &mut Node, id: SplitId) -> Option<&mut Split> {
    let Node::Split(split) = node else {
        return None;
    };
    if split.id == id {
        return Some(split);
    }
    split
        .children
        .iter_mut()
        .find_map(|child| split_mut(&mut child.node, id))
}

/// The axis a pane on the `side` of another one shares with it, and whether it
/// comes before it there.
fn place(side: Side) -> (Axis, bool) {
    match side {
        Side::Left => (Axis::Row, true),
        Side::Right => (Axis::Row, false),
        Side::Up => (Axis::Column, true),
        Side::Down => (Axis::Column, false),
    }
}

/// Whether a split of `axis` here or below has the two panes of `pair` as
/// neighbouring children, in this order.
fn adjacent(node: &Node, axis: Axis, pair: [PaneId; 2]) -> bool {
    let Node::Split(split) = node else {
        return false;
    };
    let here = split.axis == axis
        && split
            .children
            .windows(2)
            .any(|two| two[0].node == Node::Pane(pair[0]) && two[1].node == Node::Pane(pair[1]));
    here || split
        .children
        .iter()
        .any(|child| adjacent(&child.node, axis, pair))
}

/// Puts another pane, or the same one, at every leaf.
fn rename(node: &mut Node, to: &impl Fn(PaneId) -> PaneId) {
    match node {
        Node::Pane(pane) => *pane = to(*pane),
        Node::Split(split) => {
            for child in &mut split.children {
                rename(&mut child.node, to);
            }
        }
    }
}

fn gcd(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Divides the weights by their greatest common divisor.
fn reduce(weights: &mut [u128]) {
    let divisor = weights.iter().fold(0, |a, &b| gcd(a, b)).max(1);
    for weight in weights {
        *weight /= divisor;
    }
}

fn widened(children: &[Child]) -> Vec<u128> {
    children
        .iter()
        .map(|child| u128::from(child.weight))
        .collect()
}

/// Gives `children` the weights `weights`, one each, in the form every
/// operation keeps: reduced, and adding up to at most [`MAX_WEIGHT_SUM`].
fn reweight(children: &mut [Child], mut weights: Vec<u128>) {
    reduce(&mut weights);
    let sum: u128 = weights.iter().sum();
    let limit = u128::from(MAX_WEIGHT_SUM);
    if sum > limit {
        // Leaves room for the weights that have to be raised back to 1.
        let room = limit.saturating_sub(weights.len() as u128);
        for weight in &mut weights {
            *weight = (*weight * room / sum).max(1);
        }
        reduce(&mut weights);
    }
    for (child, weight) in children.iter_mut().zip(weights) {
        child.weight = u32::try_from(weight).unwrap_or(u32::MAX);
    }
}

/// Pulls the children of every child split of the same axis into `split`, so
/// that each keeps its share.
fn pull_up(split: &mut Split) {
    let axis = split.axis;
    while let Some(at) = split
        .children
        .iter()
        .position(|child| matches!(&child.node, Node::Split(inner) if inner.axis == axis))
    {
        let outer = split.children.remove(at);
        if let Node::Split(inner) = outer.node {
            let inner_sum: u128 = widened(&inner.children).iter().sum();
            let mut weights = widened(&split.children);
            for weight in &mut weights {
                *weight *= inner_sum;
            }
            let outer_weight = u128::from(outer.weight);
            weights.splice(
                at..at,
                widened(&inner.children)
                    .into_iter()
                    .map(|weight| weight * outer_weight),
            );
            split.children.splice(at..at, inner.children);
            reweight(&mut split.children, weights);
        }
    }
}

/// Brings a node and everything below it back into normal form.
fn normalize(node: &mut Node) {
    let Node::Split(split) = node else {
        return;
    };
    for child in &mut split.children {
        normalize(&mut child.node);
    }
    pull_up(split);
    if split.children.len() == 1 {
        if let Some(only) = split.children.pop() {
            *node = only.node;
        }
    } else {
        let weights = widened(&split.children);
        reweight(&mut split.children, weights);
    }
}

fn leaf(pane: PaneId) -> Child {
    Child {
        weight: 1,
        node: Node::Pane(pane),
    }
}

/// Makes `new` the sibling of the child `index` of `split`, with `percent` of
/// what that child had; the child keeps the rest.
fn share(split: &mut Split, index: usize, new: PaneId, before: bool, percent: u8) {
    let mut weights = widened(&split.children);
    let had = weights[index];
    for weight in &mut weights {
        *weight *= 100;
    }
    weights[index] = had * (100 - u128::from(percent));
    let place = if before { index } else { index + 1 };
    weights.insert(place, had * u128::from(percent));
    split.children.insert(place, leaf(new));
    reweight(&mut split.children, weights);
}

/// The part of [`Tree::split_with`] below `node`; `Ok(false)` if `at` is not
/// there.
fn insert(
    node: &mut Node,
    at: PaneId,
    (axis, before): (Axis, bool),
    new: PaneId,
    percent: u8,
    splits: &mut Ids<SplitId>,
) -> Result<bool, TreeError> {
    match node {
        Node::Pane(pane) if *pane == at => {
            let id = splits.allocate().ok_or(TreeError::TooMany)?;
            let mut children = vec![leaf(at), leaf(new)];
            if before {
                children.reverse();
            }
            let percent = u128::from(percent);
            let mut weights = vec![100 - percent, percent];
            if before {
                weights.reverse();
            }
            reweight(&mut children, weights);
            *node = Node::Split(Split { id, axis, children });
            Ok(true)
        }
        Node::Pane(_) => Ok(false),
        Node::Split(split) => {
            if split.axis == axis
                && let Some(index) = split
                    .children
                    .iter()
                    .position(|child| child.node == Node::Pane(at))
            {
                share(split, index, new, before, percent);
                return Ok(true);
            }
            for child in &mut split.children {
                if insert(&mut child.node, at, (axis, before), new, percent, splits)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }
}

/// The most splits inside one another in a node and below.
fn depth(node: &Node) -> usize {
    match node {
        Node::Pane(_) => 0,
        Node::Split(split) => {
            let below = split.children.iter().map(|child| depth(&child.node)).max();
            1 + below.unwrap_or(0)
        }
    }
}

/// The panes of a tree being built, in reading order, each with what the
/// layout says about it.
pub type BuiltPanes<'a> = Vec<(PaneId, &'a layout::PaneSpec)>;

/// The node of `spec`, inside `depth` splits, not yet in normal form.
fn grow<'a>(
    spec: &'a layout::Node,
    depth: usize,
    ids: &mut dyn FnMut() -> Option<PaneId>,
    splits: &mut Ids<SplitId>,
    panes: &mut BuiltPanes<'a>,
) -> Result<Node, TreeError> {
    match spec {
        layout::Node::Pane(pane) => {
            if panes.len() >= MAX_PANES_PER_TAB {
                return Err(TreeError::TooMany);
            }
            let id = ids().ok_or(TreeError::TooMany)?;
            if panes.iter().any(|&(own, _)| own == id) {
                return Err(TreeError::Duplicate);
            }
            panes.push((id, pane));
            Ok(Node::Pane(id))
        }
        layout::Node::Split { axis, children } => {
            if children.is_empty() {
                return Err(TreeError::TooSmall);
            }
            // Also bounds the recursion.
            if depth >= layout::MAX_DEPTH {
                return Err(TreeError::TooMany);
            }
            let id = splits.allocate().ok_or(TreeError::TooMany)?;
            let children = children
                .iter()
                .map(|child| {
                    if child.size == 0 {
                        return Err(TreeError::TooSmall);
                    }
                    Ok(Child {
                        weight: child.size,
                        node: grow(&child.node, depth + 1, ids, splits, panes)?,
                    })
                })
                .collect::<Result<_, _>>()?;
            Ok(Node::Split(Split {
                id,
                axis: *axis,
                children,
            }))
        }
    }
}

/// The weights as the sizes of a layout file: as they are where they fit, else
/// scaled down to [`layout::MAX_WEIGHT`], none to zero, and reduced, so that a
/// tree built from them gives the same sizes again.
fn file_sizes(children: &[Child]) -> impl Iterator<Item = u32> {
    let most = u128::from(layout::MAX_WEIGHT);
    let mut sizes = widened(children);
    let largest = sizes.iter().copied().max().unwrap_or(1);
    if largest > most {
        for size in &mut sizes {
            *size = ((*size * most + largest / 2) / largest).max(1);
        }
        reduce(&mut sizes);
    }
    sizes
        .into_iter()
        .map(|size| u32::try_from(size).unwrap_or(layout::MAX_WEIGHT))
}

fn describe(node: &Node, pane: &mut dyn FnMut(PaneId) -> layout::PaneSpec) -> layout::Node {
    match node {
        Node::Pane(id) => layout::Node::Pane(Box::new(pane(*id))),
        Node::Split(split) => layout::Node::Split {
            axis: split.axis,
            children: split
                .children
                .iter()
                .zip(file_sizes(&split.children))
                .map(|(child, size)| layout::Child {
                    size,
                    node: describe(&child.node, pane),
                })
                .collect(),
        },
    }
}

/// Equal parts of a split along `axis`; a single node stays as it is.
fn line(axis: Axis, mut nodes: Vec<Node>, splits: &mut Ids<SplitId>) -> Result<Node, TreeError> {
    if nodes.len() == 1
        && let Some(only) = nodes.pop()
    {
        return Ok(only);
    }
    Ok(Node::Split(Split {
        id: splits.allocate().ok_or(TreeError::TooMany)?,
        axis,
        children: nodes
            .into_iter()
            .map(|node| Child { weight: 1, node })
            .collect(),
    }))
}

/// Takes the leaf `pane` out of the split that holds it, which may leave that
/// split with one child.
fn take_out(node: &mut Node, pane: PaneId) -> bool {
    let Node::Split(split) = node else {
        return false;
    };
    if let Some(index) = split
        .children
        .iter()
        .position(|child| child.node == Node::Pane(pane))
    {
        split.children.remove(index);
        return true;
    }
    split
        .children
        .iter_mut()
        .any(|child| take_out(&mut child.node, pane))
}

fn equalize_below(node: &mut Node) {
    if let Node::Split(split) = node {
        for child in &mut split.children {
            child.weight = 1;
            equalize_below(&mut child.node);
        }
    }
}

impl Tree {
    /// A tree of one pane.
    pub fn new(pane: PaneId) -> Self {
        Self {
            root: Node::Pane(pane),
            splits: Ids::new(),
        }
    }

    /// A tree built from nodes: the copy that [`can_split`](super::can_split)
    /// measures, and trees written by hand in tests. The caller guarantees the
    /// normal form; nothing is checked.
    pub(super) fn from_root(root: Node) -> Tree {
        let splits = Ids::starting_after(highest_split(&root));
        Tree { root, splits }
    }

    /// The tree a layout describes, in normal form, its sizes as weights.
    /// `ids` gives one new identifier for each pane. Also returns the panes in
    /// reading order, each with what the layout says about it.
    ///
    /// Errors: `TooMany` past [`MAX_PANES_PER_TAB`], past the nesting a layout
    /// may have or when `ids` has no more; `TooSmall` for a split without
    /// children or a size of 0; `Duplicate` if `ids` repeats itself.
    pub fn build<'a>(
        spec: &'a layout::Node,
        ids: &mut dyn FnMut() -> Option<PaneId>,
    ) -> Result<(Tree, BuiltPanes<'a>), TreeError> {
        let mut splits = Ids::new();
        let mut panes = Vec::new();
        let mut root = grow(spec, 0, ids, &mut splits, &mut panes)?;
        normalize(&mut root);
        Ok((Tree { root, splits }, panes))
    }

    /// The most splits inside one another: 0 for a tree of one pane.
    pub(super) fn depth(&self) -> usize {
        depth(&self.root)
    }

    /// The tree as a layout describes it; `pane` says what each leaf is.
    pub(super) fn describe(
        &self,
        pane: &mut dyn FnMut(PaneId) -> layout::PaneSpec,
    ) -> layout::Node {
        describe(&self.root, pane)
    }

    pub fn root(&self) -> &Node {
        &self.root
    }

    /// The panes in reading order: the children of a split in their order, each
    /// one completely before the next.
    pub fn panes(&self) -> impl Iterator<Item = PaneId> + '_ {
        // What is still to be visited, the next one last.
        let mut pending = vec![&self.root];
        std::iter::from_fn(move || {
            loop {
                match pending.pop()? {
                    Node::Pane(pane) => return Some(*pane),
                    Node::Split(split) => {
                        pending.extend(split.children.iter().rev().map(|child| &child.node));
                    }
                }
            }
        })
    }

    /// Puts `new` on the `side` of `at`: `Left` and `Right` in a row, `Up` and
    /// `Down` in a column.
    ///
    /// Along the axis of the parent of `at`, `new` becomes its sibling and the
    /// two share the weight `at` had, half each (scale the weights of the split
    /// where that cannot be done in whole numbers above zero). Across it, or
    /// when `at` is the root, the leaf is replaced by a new split with the
    /// weights 1 : 1.
    ///
    /// Removing `new` again gives back the tree as it was, except after a split
    /// along the axis of the parent: shape, order and split identifiers are
    /// those of before, but `at` keeps only its half, as [`Tree::remove`]
    /// shares the other one among all siblings.
    ///
    /// Errors: `NoSuchPane` for `at`, `Duplicate` for `new`, `TooMany` past
    /// [`MAX_PANES_PER_TAB`] (or when split identifiers are used up). Whether
    /// the panes would be too small on screen is for
    /// [`can_split`](super::can_split), before this.
    pub fn split(&mut self, at: PaneId, side: Side, new: PaneId) -> Result<(), TreeError> {
        self.split_with(at, side, new, HALF)
    }

    /// [`split`](Self::split) with `new` getting `percent` of what `at` had and
    /// `at` keeping the rest. `TooSmall` for a share outside 1 to 99.
    pub fn split_with(
        &mut self,
        at: PaneId,
        side: Side,
        new: PaneId,
        percent: u8,
    ) -> Result<(), TreeError> {
        if !(1..=99).contains(&percent) {
            return Err(TreeError::TooSmall);
        }
        if !holds(&self.root, at) {
            return Err(TreeError::NoSuchPane);
        }
        if holds(&self.root, new) {
            return Err(TreeError::Duplicate);
        }
        if count(&self.root) >= MAX_PANES_PER_TAB {
            return Err(TreeError::TooMany);
        }
        self.put_share(at, side, new, percent)
    }

    /// What [`split`](Self::split) does once it has checked its arguments, for
    /// a copy that is only measured: it has no limit on the number of panes.
    /// The caller makes sure that `new` is not in the tree.
    pub(super) fn put_beside(
        &mut self,
        at: PaneId,
        side: Side,
        new: PaneId,
    ) -> Result<(), TreeError> {
        self.put_share(at, side, new, HALF)
    }

    /// [`put_beside`](Self::put_beside) with a share of 1 to 99 percent, which
    /// the caller has made sure of.
    pub(super) fn put_share(
        &mut self,
        at: PaneId,
        side: Side,
        new: PaneId,
        percent: u8,
    ) -> Result<(), TreeError> {
        // Fails only for want of an identifier, before anything is changed.
        insert(
            &mut self.root,
            at,
            place(side),
            new,
            percent,
            &mut self.splits,
        )?;
        Ok(())
    }

    /// Replaces the leaf `at` with `columns` x `rows` equal cells. `at` stays
    /// the first cell; the panes of `new` fill the others in reading order, so
    /// `new` holds exactly `columns * rows - 1` identifiers. The result is a
    /// column of rows (a single row or column when the other side is 1), in
    /// normal form.
    ///
    /// Errors: `NoSuchPane` for `at`; `Duplicate` for a pane of `new` that is
    /// there already or given twice; `TooSmall` for 0 columns or rows or too
    /// few identifiers; `TooMany` past [`MAX_GRID_SIDE`], past
    /// [`MAX_PANES_PER_TAB`] or for too many identifiers.
    pub fn grid(
        &mut self,
        at: PaneId,
        columns: u8,
        rows: u8,
        new: &[PaneId],
    ) -> Result<(), TreeError> {
        if !holds(&self.root, at) {
            return Err(TreeError::NoSuchPane);
        }
        if columns == 0 || rows == 0 {
            return Err(TreeError::TooSmall);
        }
        if columns > MAX_GRID_SIDE || rows > MAX_GRID_SIDE {
            return Err(TreeError::TooMany);
        }
        let others = usize::from(columns) * usize::from(rows) - 1;
        if new.len() < others {
            return Err(TreeError::TooSmall);
        }
        if new.len() > others || count(&self.root) + new.len() > MAX_PANES_PER_TAB {
            return Err(TreeError::TooMany);
        }
        for (index, &pane) in new.iter().enumerate() {
            if holds(&self.root, pane) || new[..index].contains(&pane) {
                return Err(TreeError::Duplicate);
            }
        }

        self.put_grid(at, columns, new)
    }

    /// What [`grid`](Self::grid) does once it has checked its arguments, for a
    /// copy that is only measured: it has no limit on the number of panes. The
    /// caller makes sure that `columns` is not zero and that `new` holds one
    /// less than the cells of the grid, none of them in the tree.
    pub(super) fn put_grid(
        &mut self,
        at: PaneId,
        columns: u8,
        new: &[PaneId],
    ) -> Result<(), TreeError> {
        let panes: Vec<PaneId> = iter::once(at).chain(new.iter().copied()).collect();
        let mut splits = self.splits.clone();
        let rows = panes
            .chunks(usize::from(columns))
            .map(|row| {
                let cells = row.iter().map(|&pane| Node::Pane(pane)).collect();
                line(Axis::Row, cells, &mut splits)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let block = line(Axis::Column, rows, &mut splits)?;
        let place = leaf_mut(&mut self.root, at).ok_or(TreeError::NoSuchPane)?;
        *place = block;
        self.splits = splits;
        normalize(&mut self.root);
        Ok(())
    }

    /// Whether `pane` is the sibling right next to `target` on its `side`, in
    /// a split of that axis: where [`split`](Self::split) would put it.
    pub(super) fn is_beside(&self, pane: PaneId, target: PaneId, side: Side) -> bool {
        let (axis, before) = place(side);
        let pair = if before {
            [pane, target]
        } else {
            [target, pane]
        };
        adjacent(&self.root, axis, pair)
    }

    /// Takes `pane` out. Its weight goes, so its siblings grow in proportion; a
    /// split left with one child is replaced by that child (and pulled into its
    /// parent if the axes now match).
    ///
    /// `Ok(true)`: removed, panes remain. `Ok(false)`: `pane` was the only one.
    /// The tree cannot be empty, so it is left as it was and the caller drops
    /// it.
    pub fn remove(&mut self, pane: PaneId) -> Result<bool, TreeError> {
        if self.root == Node::Pane(pane) {
            return Ok(false);
        }
        if !take_out(&mut self.root, pane) {
            return Err(TreeError::NoSuchPane);
        }
        normalize(&mut self.root);
        Ok(true)
    }

    /// Exchanges the places of two panes of this tree; weights stay with the
    /// places. Swapping a pane with itself does nothing.
    pub fn swap(&mut self, a: PaneId, b: PaneId) -> Result<(), TreeError> {
        if !holds(&self.root, a) || !holds(&self.root, b) {
            return Err(TreeError::NoSuchPane);
        }
        rename(&mut self.root, &|pane| {
            if pane == a {
                b
            } else if pane == b {
                a
            } else {
                pane
            }
        });
        Ok(())
    }

    /// Puts `new` where `old` is, for a swap across tabs. `Duplicate` if `new`
    /// is in this tree already.
    pub fn replace(&mut self, old: PaneId, new: PaneId) -> Result<(), TreeError> {
        if !holds(&self.root, old) {
            return Err(TreeError::NoSuchPane);
        }
        if holds(&self.root, new) {
            return Err(TreeError::Duplicate);
        }
        rename(&mut self.root, &|pane| if pane == old { new } else { pane });
        Ok(())
    }

    /// Gives the children of every split equal weights.
    pub fn equalize(&mut self) {
        equalize_below(&mut self.root);
    }

    /// Sets the weights of the children of `split`, in their order. A dragged
    /// divider writes the pixel sizes of all of them as
    /// [`drag_divider`](super::drag_divider) returns them: without the dividers
    /// between the children. They are stored reduced (see the module), so
    /// 300 and 100 read back as 3 and 1.
    ///
    /// Errors: `NoSuchSplit`; `TooSmall` for a zero or for a number of sizes
    /// other than the number of children.
    pub fn set_sizes(&mut self, split: SplitId, sizes: &[u32]) -> Result<(), TreeError> {
        let split = split_mut(&mut self.root, split).ok_or(TreeError::NoSuchSplit)?;
        if sizes.len() != split.children.len() || sizes.contains(&0) {
            return Err(TreeError::TooSmall);
        }
        let weights = sizes.iter().map(|&size| u128::from(size)).collect();
        reweight(&mut split.children, weights);
        Ok(())
    }
}

/// Panics unless the tree is in normal form, reduced weights included.
#[cfg(test)]
pub(super) fn assert_normal_form(tree: &Tree) {
    fn walk(node: &Node, parent: Option<Axis>, panes: &mut Vec<PaneId>, splits: &mut Vec<u32>) {
        match node {
            Node::Pane(pane) => panes.push(*pane),
            Node::Split(split) => {
                assert!(split.children.len() >= 2, "{node:?}");
                assert_ne!(parent, Some(split.axis), "{node:?}");
                assert!(split.children.iter().all(|c| c.weight > 0), "{node:?}");
                let weights = widened(&split.children);
                assert_eq!(weights.iter().fold(0, |a, &b| gcd(a, b)), 1, "{node:?}");
                assert!(weights.iter().sum::<u128>() <= u128::from(MAX_WEIGHT_SUM));
                splits.push(split.id.get());
                for child in &split.children {
                    walk(&child.node, Some(split.axis), panes, splits);
                }
            }
        }
    }

    let (mut panes, mut splits) = (Vec::new(), Vec::new());
    walk(&tree.root, None, &mut panes, &mut splits);
    assert_eq!(panes, tree.panes().collect::<Vec<_>>());
    assert!(panes.len() <= MAX_PANES_PER_TAB);
    let total = panes.len();
    panes.sort_unstable();
    panes.dedup();
    assert_eq!(panes.len(), total, "a pane twice: {tree:?}");
    let total = splits.len();
    splits.sort_unstable();
    splits.dedup();
    assert_eq!(splits.len(), total, "a split identifier twice: {tree:?}");
    // The next identifier is above all that are in use.
    if let Some(next) = tree.splits.clone().allocate() {
        assert!(splits.iter().all(|&id| id < next.get()), "{tree:?}");
    }
}

/// A small deterministic generator (SplitMix64) for the property tests of the
/// model.
#[cfg(test)]
pub(super) struct Rng(pub(super) u64);

#[cfg(test)]
impl Rng {
    pub(super) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }

    /// From 0 up to but not including `end`, which is not zero.
    pub(super) fn below(&mut self, end: usize) -> usize {
        usize::try_from(self.next() % end as u64).expect("below a usize")
    }

    pub(super) fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Up, Side::Down];

    fn pane(raw: u32) -> PaneId {
        PaneId::new(raw).expect("not zero")
    }

    fn split_id(raw: u32) -> SplitId {
        SplitId::new(raw).expect("not zero")
    }

    fn split(id: u32, axis: Axis, nodes: Vec<Node>) -> Node {
        weighted(id, axis, nodes.into_iter().map(|node| (1, node)).collect())
    }

    fn weighted(id: u32, axis: Axis, children: Vec<(u32, Node)>) -> Node {
        Node::Split(Split {
            id: split_id(id),
            axis,
            children: children
                .into_iter()
                .map(|(weight, node)| Child { weight, node })
                .collect(),
        })
    }

    fn p(raw: u32) -> Node {
        Node::Pane(pane(raw))
    }

    fn order(tree: &Tree) -> Vec<u32> {
        tree.panes().map(PaneId::get).collect()
    }

    fn weights(node: &Node) -> Vec<u32> {
        match node {
            Node::Pane(_) => Vec::new(),
            Node::Split(split) => split.children.iter().map(|c| c.weight).collect(),
        }
    }

    /// The tree without its weights.
    fn shape(node: &Node) -> Node {
        let mut node = node.clone();
        equalize_below(&mut node);
        node
    }

    /// Runs an operation that has to fail and checks that nothing moved, the
    /// allocator of split identifiers included.
    fn refused<T: fmt::Debug>(
        tree: &mut Tree,
        error: TreeError,
        operation: impl FnOnce(&mut Tree) -> Result<T, TreeError>,
    ) {
        let before = format!("{tree:?}");
        assert_eq!(operation(tree).expect_err("has to fail"), error);
        assert_eq!(format!("{tree:?}"), before);
    }

    /// 1 with `count - 1` further panes in one row.
    fn row(count: u32) -> Tree {
        let mut tree = Tree::new(pane(1));
        for raw in 2..=count {
            tree.split(pane(raw - 1), Side::Right, pane(raw))
                .expect("room");
        }
        tree
    }

    #[test]
    fn a_new_tree_is_one_pane() {
        let tree = Tree::new(pane(7));
        assert_eq!(tree.root(), &Node::Pane(pane(7)));
        assert_eq!(tree.panes().collect::<Vec<_>>(), [pane(7)]);
    }

    #[test]
    fn panes_come_in_reading_order() {
        let p = |raw| Node::Pane(pane(raw));
        let tree = Tree::from_root(split(
            1,
            Axis::Row,
            vec![
                split(
                    5,
                    Axis::Column,
                    vec![p(4), split(2, Axis::Row, vec![p(9), p(1)])],
                ),
                p(3),
                split(3, Axis::Column, vec![p(8), p(2)]),
            ],
        ));
        assert_eq!(
            tree.panes().map(PaneId::get).collect::<Vec<_>>(),
            [4, 9, 1, 3, 8, 2]
        );
        // Identifiers of further splits do not collide with those given.
        let mut splits = tree.splits.clone();
        assert_eq!(splits.allocate(), SplitId::new(6));
    }

    #[test]
    fn splitting_the_root_makes_a_split_on_the_side_asked_for() {
        for (side, axis, expected) in [
            (Side::Left, Axis::Row, [2, 1]),
            (Side::Right, Axis::Row, [1, 2]),
            (Side::Up, Axis::Column, [2, 1]),
            (Side::Down, Axis::Column, [1, 2]),
        ] {
            let mut tree = Tree::new(pane(1));
            tree.split(pane(1), side, pane(2)).expect("splits");
            assert_eq!(
                tree.root(),
                &split(1, axis, vec![p(expected[0]), p(expected[1])]),
                "{side:?}"
            );
        }
    }

    #[test]
    fn splitting_along_the_parent_adds_a_sibling_with_half_the_weight() {
        let mut tree = Tree::from_root(weighted(1, Axis::Row, vec![(3, p(1)), (1, p(2))]));
        tree.split(pane(1), Side::Right, pane(3)).expect("splits");
        // 3 cannot be halved: everything is doubled.
        assert_eq!(order(&tree), [1, 3, 2]);
        assert_eq!(weights(tree.root()), [3, 3, 2]);
        tree.split(pane(2), Side::Left, pane(4)).expect("splits");
        assert_eq!(order(&tree), [1, 3, 4, 2]);
        assert_eq!(weights(tree.root()), [3, 3, 1, 1]);
        assert_normal_form(&tree);
    }

    #[test]
    fn splitting_across_the_parent_nests_a_split_in_its_place() {
        let mut tree = Tree::from_root(weighted(1, Axis::Row, vec![(3, p(1)), (2, p(2))]));
        tree.split(pane(1), Side::Down, pane(3)).expect("splits");
        assert_eq!(
            tree.root(),
            &weighted(
                1,
                Axis::Row,
                vec![(3, split(2, Axis::Column, vec![p(1), p(3)])), (2, p(2))],
            )
        );
        assert_normal_form(&tree);
    }

    #[test]
    fn split_errors_change_nothing() {
        let mut tree = row(2);
        refused(&mut tree, TreeError::NoSuchPane, |t| {
            t.split(pane(9), Side::Right, pane(3))
        });
        refused(&mut tree, TreeError::Duplicate, |t| {
            t.split(pane(1), Side::Down, pane(2))
        });
        refused(&mut tree, TreeError::Duplicate, |t| {
            t.split(pane(1), Side::Down, pane(1))
        });

        let mut full = row(MAX_PANES_PER_TAB as u32);
        assert_eq!(full.panes().count(), MAX_PANES_PER_TAB);
        assert_normal_form(&full);
        for side in SIDES {
            refused(&mut full, TreeError::TooMany, |t| {
                t.split(pane(1), side, pane(1000))
            });
        }

        let mut used_up = row(2);
        used_up.splits = Ids::starting_after(u32::MAX);
        refused(&mut used_up, TreeError::TooMany, |t| {
            t.split(pane(2), Side::Down, pane(3))
        });
        // A sibling needs no identifier.
        used_up
            .split(pane(2), Side::Right, pane(3))
            .expect("no new split");
    }

    #[test]
    fn a_grid_is_a_column_of_rows_with_the_pane_first() {
        let mut tree = Tree::new(pane(1));
        let new: Vec<PaneId> = (2..=6).map(pane).collect();
        tree.grid(pane(1), 3, 2, &new).expect("3 x 2");
        assert_eq!(order(&tree), [1, 2, 3, 4, 5, 6]);
        let Node::Split(column) = tree.root() else {
            panic!("a split");
        };
        assert_eq!(column.axis, Axis::Column);
        assert_eq!(column.children.len(), 2);
        for child in &column.children {
            assert!(matches!(&child.node, Node::Split(row)
                if row.axis == Axis::Row && row.children.len() == 3));
        }
        assert_normal_form(&tree);
    }

    #[test]
    fn a_grid_of_one_row_or_column_is_a_single_split() {
        for (columns, rows, axis) in [(3, 1, Axis::Row), (1, 3, Axis::Column)] {
            let mut tree = Tree::new(pane(1));
            tree.grid(pane(1), columns, rows, &[pane(2), pane(3)])
                .expect("a line");
            assert_eq!(tree.root(), &split(1, axis, vec![p(1), p(2), p(3)]));
        }
        let mut tree = row(2);
        let before = tree.clone();
        tree.grid(pane(1), 1, 1, &[]).expect("nothing to add");
        assert_eq!(tree, before);
    }

    #[test]
    fn a_grid_along_the_parent_is_pulled_into_it() {
        // In a row, one row of cells joins the row and keeps the share of `at`.
        let mut tree = Tree::from_root(weighted(1, Axis::Row, vec![(2, p(1)), (1, p(2))]));
        tree.grid(pane(1), 3, 1, &[pane(3), pane(4)])
            .expect("a line");
        assert_eq!(order(&tree), [1, 3, 4, 2]);
        assert_eq!(weights(tree.root()), [2, 2, 2, 3]);
        assert_normal_form(&tree);

        // In a column, the rows of the grid join the column.
        let mut tree = Tree::from_root(weighted(1, Axis::Column, vec![(1, p(1)), (1, p(2))]));
        tree.grid(pane(1), 2, 2, &[pane(3), pane(4), pane(5)])
            .expect("2 x 2");
        assert_eq!(order(&tree), [1, 3, 4, 5, 2]);
        assert_eq!(weights(tree.root()), [1, 1, 2]);
        assert_normal_form(&tree);
    }

    #[test]
    fn grid_errors_change_nothing() {
        let ids = |range: std::ops::Range<u32>| range.map(pane).collect::<Vec<_>>();
        let mut tree = row(2);
        for (at, columns, rows, new, error) in [
            (9, 2, 1, ids(3..4), TreeError::NoSuchPane),
            (1, 0, 2, ids(3..4), TreeError::TooSmall),
            (1, 2, 0, ids(3..4), TreeError::TooSmall),
            (1, 9, 1, ids(3..11), TreeError::TooMany),
            (1, 1, 9, ids(3..11), TreeError::TooMany),
            (1, 2, 2, ids(3..5), TreeError::TooSmall),
            (1, 2, 2, ids(3..7), TreeError::TooMany),
            (1, 2, 2, ids(2..5), TreeError::Duplicate),
            (
                1,
                2,
                2,
                vec![pane(3), pane(4), pane(3)],
                TreeError::Duplicate,
            ),
            // 2 panes and 63 more.
            (1, 8, 8, ids(3..66), TreeError::TooMany),
        ] {
            refused(&mut tree, error, |t| t.grid(pane(at), columns, rows, &new));
        }

        let mut used_up = row(2);
        // Enough for one row of the grid, not for all of it.
        used_up.splits = Ids::starting_after(u32::MAX - 1);
        refused(&mut used_up, TreeError::TooMany, |t| {
            t.grid(pane(1), 2, 2, &ids(3..6))
        });

        let mut largest = Tree::new(pane(1));
        largest
            .grid(pane(1), 8, 8, &ids(2..65))
            .expect("64 panes fit");
        assert_eq!(largest.panes().count(), MAX_PANES_PER_TAB);
        assert_normal_form(&largest);
    }

    #[test]
    fn removing_gives_the_weight_to_the_siblings_in_proportion() {
        let mut tree = Tree::from_root(weighted(
            1,
            Axis::Row,
            vec![(2, p(1)), (5, p(2)), (4, p(3))],
        ));
        assert_eq!(tree.remove(pane(2)), Ok(true));
        assert_eq!(order(&tree), [1, 3]);
        assert_eq!(weights(tree.root()), [1, 2]);
        assert_eq!(tree.remove(pane(1)), Ok(true));
        assert_eq!(tree.root(), &p(3));
    }

    #[test]
    fn removing_pulls_a_split_of_the_same_axis_into_its_parent() {
        // A row of 1 and a column of (a row of 2 : 3) over 4.
        let inner = weighted(3, Axis::Row, vec![(2, p(2)), (3, p(3))]);
        let column = weighted(2, Axis::Column, vec![(1, inner), (1, p(4))]);
        let mut tree = Tree::from_root(weighted(1, Axis::Row, vec![(2, p(1)), (3, column)]));
        assert_eq!(tree.remove(pane(4)), Ok(true));
        // 2 : 3 * 2/5 : 3 * 3/5.
        assert_eq!(
            tree.root(),
            &weighted(1, Axis::Row, vec![(10, p(1)), (6, p(2)), (9, p(3))])
        );
        assert_normal_form(&tree);
    }

    #[test]
    fn the_last_pane_stays_and_an_unknown_one_is_an_error() {
        let mut tree = Tree::new(pane(1));
        let before = format!("{tree:?}");
        assert_eq!(tree.remove(pane(1)), Ok(false));
        assert_eq!(format!("{tree:?}"), before);
        refused(&mut tree, TreeError::NoSuchPane, |t| t.remove(pane(2)));
        let mut tree = row(3);
        refused(&mut tree, TreeError::NoSuchPane, |t| t.remove(pane(9)));
    }

    #[test]
    fn a_split_and_the_removal_of_the_new_pane_give_back_the_tree() {
        // Across the parent, and at the root: the very same tree.
        let mut tree = Tree::from_root(weighted(1, Axis::Row, vec![(3, p(1)), (2, p(2))]));
        for side in [Side::Up, Side::Down] {
            let before = tree.clone();
            tree.split(pane(1), side, pane(3)).expect("splits");
            assert_eq!(tree.remove(pane(3)), Ok(true));
            assert_eq!(tree, before);
        }
        // Along the parent: the shape, but `at` keeps its half.
        for side in [Side::Left, Side::Right] {
            let mut tree = Tree::from_root(weighted(1, Axis::Row, vec![(3, p(1)), (2, p(2))]));
            let before = tree.clone();
            tree.split(pane(1), side, pane(3)).expect("splits");
            assert_eq!(tree.remove(pane(3)), Ok(true));
            assert_eq!(shape(tree.root()), shape(before.root()));
            assert_eq!(weights(tree.root()), [3, 4]);
        }
    }

    #[test]
    fn swapping_moves_panes_and_leaves_the_weights() {
        let column = split(2, Axis::Column, vec![p(2), p(3)]);
        let mut tree = Tree::from_root(weighted(1, Axis::Row, vec![(3, p(1)), (2, column)]));
        let before = tree.clone();
        tree.swap(pane(1), pane(3)).expect("both there");
        assert_eq!(order(&tree), [3, 2, 1]);
        assert_eq!(weights(tree.root()), [3, 2]);
        tree.swap(pane(1), pane(3)).expect("both there");
        assert_eq!(tree, before);
        tree.swap(pane(2), pane(2)).expect("nothing to do");
        assert_eq!(tree, before);
        for (a, b) in [(1, 9), (9, 1), (9, 9)] {
            refused(&mut tree, TreeError::NoSuchPane, |t| {
                t.swap(pane(a), pane(b))
            });
        }
    }

    #[test]
    fn replacing_puts_a_new_pane_in_the_place() {
        let mut tree = row(3);
        tree.replace(pane(2), pane(8)).expect("replaces");
        assert_eq!(order(&tree), [1, 8, 3]);
        refused(&mut tree, TreeError::NoSuchPane, |t| {
            t.replace(pane(2), pane(9))
        });
        refused(&mut tree, TreeError::Duplicate, |t| {
            t.replace(pane(1), pane(3))
        });
        refused(&mut tree, TreeError::Duplicate, |t| {
            t.replace(pane(1), pane(1))
        });
    }

    #[test]
    fn equalize_gives_every_split_equal_weights() {
        let inner = weighted(2, Axis::Column, vec![(7, p(2)), (2, p(3))]);
        let mut tree = Tree::from_root(weighted(1, Axis::Row, vec![(5, p(1)), (3, inner)]));
        tree.equalize();
        assert_eq!(
            tree.root(),
            &split(
                1,
                Axis::Row,
                vec![p(1), split(2, Axis::Column, vec![p(2), p(3)])]
            )
        );
        let mut one = Tree::new(pane(1));
        one.equalize();
        assert_eq!(one.root(), &p(1));
    }

    #[test]
    fn set_sizes_stores_the_sizes_reduced() {
        let mut tree = row(3);
        tree.set_sizes(split_id(1), &[600, 300, 150])
            .expect("three sizes");
        assert_eq!(weights(tree.root()), [4, 2, 1]);
        assert_normal_form(&tree);

        tree.set_sizes(split_id(1), &[u32::MAX, u32::MAX, 1])
            .expect("any size above zero");
        let stored = weights(tree.root());
        assert_eq!(stored[0], stored[1]);
        assert_eq!(stored[2], 1);
        assert_normal_form(&tree);
    }

    #[test]
    fn set_sizes_errors_change_nothing() {
        let mut tree = row(3);
        refused(&mut tree, TreeError::NoSuchSplit, |t| {
            t.set_sizes(split_id(9), &[1, 1, 1])
        });
        for sizes in [&[][..], &[1, 1], &[1, 1, 1, 1], &[1, 0, 1]] {
            refused(&mut tree, TreeError::TooSmall, |t| {
                t.set_sizes(split_id(1), sizes)
            });
        }
        let mut one = Tree::new(pane(1));
        refused(&mut one, TreeError::NoSuchSplit, |t| {
            t.set_sizes(split_id(1), &[1])
        });
    }

    #[test]
    fn weights_do_not_grow_without_end() {
        // Each round doubles the weight of the sibling relative to `at`.
        let mut tree = row(2);
        for _ in 0..200 {
            tree.split(pane(1), Side::Right, pane(3)).expect("splits");
            tree.remove(pane(3)).expect("removes");
            assert_normal_form(&tree);
        }
        assert_eq!(weights(tree.root())[0], 1);

        // Each round pulls a split with large weights into its parent.
        let mut tree = row(2);
        for round in 0..100_u32 {
            tree.split(pane(1), Side::Down, pane(3)).expect("across");
            tree.split(pane(3), Side::Right, pane(4)).expect("along");
            let next = tree.splits.clone().allocate().expect("identifiers left");
            tree.set_sizes(split_id(next.get() - 1), &[u32::MAX - round, 7])
                .expect("the split just made");
            tree.remove(pane(1)).expect("removes");
            assert_normal_form(&tree);
            tree.swap(pane(3), pane(4)).expect("both there");
            tree.replace(pane(3), pane(1)).expect("renames");
            tree.remove(pane(4)).expect("removes");
            assert_normal_form(&tree);
        }
    }

    /// The splits of a node and below, each with its number of children.
    fn splits_of(node: &Node, into: &mut Vec<(SplitId, usize)>) {
        if let Node::Split(split) = node {
            into.push((split.id, split.children.len()));
            for child in &split.children {
                splits_of(&child.node, into);
            }
        }
    }

    /// Random operations; after every one the normal form holds.
    #[test]
    fn random_operations_keep_the_normal_form() {
        for seed in [1, 2, 3, 0x5EED] {
            let mut rng = Rng(seed);
            let mut tree = Tree::new(pane(1));
            let mut next = 1_u32;
            let (mut sizings, mut sized) = (0, 0);
            for _ in 0..3000 {
                let panes: Vec<PaneId> = tree.panes().collect();
                // Mostly a pane that is there, sometimes one that is not.
                let some = |rng: &mut Rng| {
                    if rng.below(12) == 0 {
                        pane(1_000_000)
                    } else {
                        rng.pick(&panes)
                    }
                };
                let at = some(&mut rng);
                let before = format!("{tree:?}");
                let done = match rng.below(9) {
                    0 | 1 => {
                        next += 1;
                        let side = rng.pick(&SIDES);
                        let old = tree.clone();
                        let done = tree.split(at, side, pane(next));
                        if done.is_ok() {
                            assert_normal_form(&tree);
                            let mut back = tree.clone();
                            assert_eq!(back.remove(pane(next)), Ok(true));
                            assert_normal_form(&back);
                            assert_eq!(shape(back.root()), shape(old.root()));
                            // A new split leaves no trace in the weights.
                            if tree.splits.clone().allocate() != old.splits.clone().allocate() {
                                assert_eq!(back, old);
                            }
                        }
                        done
                    }
                    2 => {
                        let columns = rng.below(4) as u8;
                        let rows = rng.below(4) as u8;
                        let needed = (usize::from(columns) * usize::from(rows)).saturating_sub(1);
                        let new: Vec<PaneId> = (0..needed)
                            .map(|_| {
                                next += 1;
                                pane(next)
                            })
                            .collect();
                        tree.grid(at, columns, rows, &new)
                    }
                    3 | 4 => tree.remove(at).map(|_| ()),
                    5 => {
                        let other = some(&mut rng);
                        let old = tree.clone();
                        let done = tree.swap(at, other);
                        if done.is_ok() {
                            let mut back = tree.clone();
                            assert_eq!(back.swap(at, other), Ok(()));
                            assert_eq!(back, old);
                        }
                        done
                    }
                    6 => {
                        next += 1;
                        tree.replace(at, pane(next))
                    }
                    7 => {
                        if rng.below(4) == 0 {
                            tree.equalize();
                        }
                        Ok(())
                    }
                    _ => {
                        let mut splits = Vec::new();
                        splits_of(&tree.root, &mut splits);
                        // Mostly a split of the tree with a size per child.
                        let (id, count) = if splits.is_empty() || rng.below(12) == 0 {
                            (split_id(1_000_000), 2)
                        } else {
                            rng.pick(&splits)
                        };
                        let mut sizes: Vec<u32> =
                            (0..count).map(|_| 1 + rng.below(3000) as u32).collect();
                        if rng.below(10) == 0 {
                            sizes.pop();
                        }
                        let done = tree.set_sizes(id, &sizes);
                        sizings += 1;
                        sized += u32::from(done.is_ok());
                        done
                    }
                };
                if done.is_err() {
                    assert_eq!(format!("{tree:?}"), before, "seed {seed}");
                }
                assert_normal_form(&tree);
            }
            assert!(sizings > 200, "seed {seed}: {sizings}");
            assert!(
                sized * 10 > sizings * 7,
                "seed {seed}: {sized} of {sizings}"
            );
        }
    }

    #[test]
    fn a_share_is_given_to_the_new_pane_on_every_side() {
        for (side, expected) in [
            (Side::Right, [7, 3]),
            (Side::Down, [7, 3]),
            (Side::Left, [3, 7]),
            (Side::Up, [3, 7]),
        ] {
            let mut tree = Tree::new(pane(1));
            tree.split_with(pane(1), side, pane(2), 30).expect("splits");
            assert_eq!(weights(tree.root()), expected, "{side:?}");
            let first = if expected[0] == 3 { 2 } else { 1 };
            assert_eq!(order(&tree)[0], first, "{side:?}");
        }
    }

    #[test]
    fn a_share_along_the_parent_takes_from_the_pane_split_only() {
        let mut tree = Tree::from_root(weighted(1, Axis::Row, vec![(1, p(1)), (1, p(2))]));
        tree.split_with(pane(1), Side::Left, pane(3), 20)
            .expect("splits");
        assert_eq!(order(&tree), [3, 1, 2]);
        assert_eq!(weights(tree.root()), [1, 4, 5]);
        assert_normal_form(&tree);
    }

    #[test]
    fn a_share_outside_1_to_99_is_refused() {
        let mut tree = Tree::new(pane(1));
        for percent in [0, 100, 255] {
            refused(&mut tree, TreeError::TooSmall, |tree| {
                tree.split_with(pane(1), Side::Right, pane(2), percent)
            });
        }
    }

    fn spec_split(axis: Axis, children: Vec<(u32, layout::Node)>) -> layout::Node {
        layout::Node::Split {
            axis,
            children: children
                .into_iter()
                .map(|(size, node)| layout::Child { size, node })
                .collect(),
        }
    }

    fn spec_pane() -> layout::Node {
        layout::Node::Pane(Box::default())
    }

    fn built(spec: &layout::Node) -> Result<Tree, TreeError> {
        let mut ids = Ids::<PaneId>::new();
        Tree::build(spec, &mut || ids.allocate()).map(|(tree, _)| tree)
    }

    #[test]
    fn a_built_tree_is_in_normal_form() {
        // A row in a row is pulled up, a split of one child disappears.
        let inner = spec_split(Axis::Row, vec![(1, spec_pane()), (3, spec_pane())]);
        let single = spec_split(Axis::Column, vec![(7, spec_pane())]);
        let spec = spec_split(Axis::Row, vec![(4, inner), (4, single)]);
        let tree = built(&spec).expect("builds");
        assert_normal_form(&tree);
        assert_eq!(order(&tree), [1, 2, 3]);
        assert_eq!(weights(tree.root()), [1, 3, 4]);
    }

    #[test]
    fn what_cannot_be_a_tree_is_not_built() {
        let empty = spec_split(Axis::Row, Vec::new());
        assert_eq!(built(&empty), Err(TreeError::TooSmall));
        let zero = spec_split(Axis::Row, vec![(0, spec_pane()), (1, spec_pane())]);
        assert_eq!(built(&zero), Err(TreeError::TooSmall));
        let many = (0..=MAX_PANES_PER_TAB).map(|_| (1, spec_pane())).collect();
        assert_eq!(built(&spec_split(Axis::Row, many)), Err(TreeError::TooMany));
        let deep = (0..=layout::MAX_DEPTH).fold(spec_pane(), |inner, _| {
            spec_split(Axis::Row, vec![(1, inner)])
        });
        assert_eq!(built(&deep), Err(TreeError::TooMany));
        let one = spec_pane();
        assert_eq!(
            Tree::build(&one, &mut || None).map(|(tree, _)| tree),
            Err(TreeError::TooMany)
        );
    }

    #[test]
    fn weights_too_large_for_a_file_are_scaled_down() {
        let tree = Tree::from_root(weighted(
            1,
            Axis::Row,
            vec![(1, p(1)), (500_000, p(2)), (250_000, p(3))],
        ));
        let described = tree.describe(&mut |_| layout::PaneSpec::default());
        let layout::Node::Split { children, .. } = described else {
            panic!("not a split");
        };
        let sizes: Vec<u32> = children.iter().map(|child| child.size).collect();
        assert_eq!(sizes, [1, layout::MAX_WEIGHT, layout::MAX_WEIGHT / 2]);
        // Rounding may leave a common divisor, which is taken out.
        let tree = Tree::from_root(weighted(
            1,
            Axis::Row,
            vec![(100_001, p(1)), (50_000, p(2))],
        ));
        let described = tree.describe(&mut |_| layout::PaneSpec::default());
        let layout::Node::Split { children, .. } = described else {
            panic!("not a split");
        };
        let sizes: Vec<u32> = children.iter().map(|child| child.size).collect();
        assert_eq!(sizes, [2, 1]);
    }

    #[test]
    fn a_share_leaves_the_siblings_in_their_proportions() {
        for (side, expected, at) in [
            (Side::Right, [6, 7, 3, 4], [1, 2, 4, 3]),
            (Side::Left, [6, 3, 7, 4], [1, 4, 2, 3]),
        ] {
            let children = vec![(3, p(1)), (5, p(2)), (2, p(3))];
            let mut tree = Tree::from_root(weighted(1, Axis::Row, children));
            tree.split_with(pane(2), side, pane(4), 30).expect("splits");
            assert_eq!(weights(tree.root()), expected, "{side:?}");
            assert_eq!(order(&tree), at, "{side:?}");
            // 3 : 2 as before, and 7 + 3 where 5 of 10 were.
            assert_eq!(expected[0] * 2, expected[3] * 3);
            assert_eq!(expected[1] + expected[2], expected[0] + expected[3]);
            assert_normal_form(&tree);
        }
    }
}
