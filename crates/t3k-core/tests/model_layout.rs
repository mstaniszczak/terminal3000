//! The tree, the solver and the workspace together, seen as the application
//! sees them: layouts are made only through [`Workspace`], and after every step
//! the properties the application relies on are checked. The seeds are fixed,
//! so every run does the same.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use t3k_core::model::{
    Axis, Metrics, Node, PaneId, PanePlace, Place, Rect, Side, Solved, Split, SplitId, TabId, Tree,
    WindowId, Workspace, can_grid, can_split, drag_divider, neighbour, nudge, solve,
};

const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Up, Side::Down];
const AXES: [Axis; 2] = [Axis::Row, Axis::Column];
/// Past this the random steps close rather than open.
const MANY_PANES: usize = 48;
const MANY_TABS: usize = 6;

/// SplitMix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        x ^ (x >> 31)
    }

    /// From 0 up to but not including `end`, which is not zero.
    fn below(&mut self, end: u32) -> u32 {
        u32::try_from(self.next() % u64::from(end)).expect("below a u32")
    }

    fn between(&mut self, from: u32, to: u32) -> u32 {
        from + self.below(to - from + 1)
    }

    fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(u32::try_from(items.len()).expect("a short list")) as usize]
    }
}

/// How one session draws: what stays the same from window to window.
#[derive(Clone, Copy)]
struct Look {
    cell: (u32, u32),
    line: u32,
    min_cells: (u16, u16),
}

const LOOKS: [Look; 4] = [
    Look {
        cell: (9, 18),
        line: 1,
        min_cells: (10, 3),
    },
    Look {
        cell: (12, 25),
        line: 2,
        min_cells: (10, 3),
    },
    Look {
        cell: (7, 15),
        line: 0,
        min_cells: (4, 2),
    },
    Look {
        cell: (1, 1),
        line: 1,
        min_cells: (10, 3),
    },
];

impl Look {
    /// The metrics of a tab of `panes` panes: headers come with the second and
    /// are higher than a cell, by no whole number of cells.
    fn metrics(&self, panes: usize) -> Metrics {
        Metrics {
            cell: self.cell,
            line: self.line,
            header: if panes > 1 {
                self.cell.1 + self.cell.1 / 4
            } else {
                0
            },
            min_cells: self.min_cells,
        }
    }

    /// An area in cells of this look: mostly roomy, sometimes so small that
    /// panes fall below the minimum or get no room at all.
    fn area(&self, rng: &mut Rng) -> Rect {
        let (columns, rows) = match rng.below(10) {
            0 => (rng.below(25), rng.below(10)),
            1..=3 => (rng.between(20, 80), rng.between(6, 30)),
            _ => (rng.between(60, 320), rng.between(20, 110)),
        };
        Rect {
            x: rng.below(4),
            y: rng.below(30),
            width: columns * self.cell.0 + rng.below(self.cell.0 + 3),
            height: rows * self.cell.1 + rng.below(self.cell.1 + 3),
        }
    }
}

fn cell_along(m: &Metrics, axis: Axis) -> u32 {
    match axis {
        Axis::Row => m.cell.0,
        Axis::Column => m.cell.1,
    }
}

/// What a child of a split along `axis` has before the cells that are shared.
fn lead(m: &Metrics, axis: Axis) -> u32 {
    match axis {
        Axis::Row => 0,
        Axis::Column => m.header,
    }
}

fn min_along(m: &Metrics, axis: Axis) -> u32 {
    u32::from(match axis {
        Axis::Row => m.min_cells.0,
        Axis::Column => m.min_cells.1,
    })
}

/// Start and length of a rectangle along an axis.
fn span(rect: Rect, axis: Axis) -> (u32, u32) {
    match axis {
        Axis::Row => (rect.x, rect.width),
        Axis::Column => (rect.y, rect.height),
    }
}

/// Whole cells of the body of a pane along an axis.
fn cells(place: &PanePlace, axis: Axis, m: &Metrics) -> u32 {
    span(place.body, axis).1 / cell_along(m, axis)
}

/// Header and body together.
fn outer(place: &PanePlace) -> Rect {
    match place.header {
        Some(header) => Rect {
            height: header.height + place.body.height,
            ..header
        },
        None => place.body,
    }
}

fn find(solved: &Solved, pane: PaneId) -> Option<&PanePlace> {
    solved.panes.iter().find(|place| place.id == pane)
}

fn laid(tree: &Tree, area: Rect, m: &Metrics) -> Solved {
    let mut out = Solved::default();
    solve(tree, area, m, None, &mut out);
    out
}

fn panes_of(node: &Node, into: &mut Vec<PaneId>) {
    match node {
        Node::Pane(pane) => into.push(*pane),
        Node::Split(split) => {
            for child in &split.children {
                panes_of(&child.node, into);
            }
        }
    }
}

fn find_split(node: &Node, id: SplitId) -> Option<&Split> {
    let Node::Split(split) = node else {
        return None;
    };
    if split.id == id {
        return Some(split);
    }
    split
        .children
        .iter()
        .find_map(|child| find_split(&child.node, id))
}

/// Where a node starts along an axis and how far it reaches.
fn extent(node: &Node, solved: &Solved, axis: Axis) -> (u32, u32) {
    let mut panes = Vec::new();
    panes_of(node, &mut panes);
    let spans = panes
        .iter()
        .map(|&pane| span(outer(find(solved, pane).expect("placed")), axis));
    let start = spans.clone().map(|(start, _)| start).min().expect("a pane");
    let end = spans
        .map(|(start, length)| start + length)
        .max()
        .expect("a pane");
    (start, end - start)
}

/// Dividers, and every pane with the axes along which it must be whole cells:
/// those where it is not in the last child of the nearest split of the axis.
fn expected(node: &Node, whole: [bool; 2], panes: &mut Vec<(PaneId, [bool; 2])>) -> usize {
    match node {
        Node::Pane(pane) => {
            panes.push((*pane, whole));
            0
        }
        Node::Split(split) => {
            let axis = AXES
                .iter()
                .position(|&axis| axis == split.axis)
                .expect("an axis");
            let count = split.children.len();
            let mut dividers = count - 1;
            for (index, child) in split.children.iter().enumerate() {
                let mut whole = whole;
                whole[axis] = index + 1 < count;
                dividers += expected(&child.node, whole, panes);
            }
            dividers
        }
    }
}

/// One solved tree: every pane placed, in whole cells, nothing over anything
/// else and no hole besides the dividers.
fn check_solved(tree: &Tree, area: Rect, m: &Metrics, solved: &Solved, context: &str) {
    let mut panes = Vec::new();
    let dividers = expected(tree.root(), [false; 2], &mut panes);
    let placed: Vec<PaneId> = solved.panes.iter().map(|place| place.id).collect();
    assert_eq!(placed, tree.panes().collect::<Vec<_>>(), "{context}");
    assert_eq!(placed.len(), panes.len(), "{context}");
    assert_eq!(solved.dividers.len(), dividers, "{context}");

    let margin = if panes.len() > 1 { m.line } else { 0 };
    let inside = Rect {
        x: area.x + margin.min(area.width),
        y: area.y + margin.min(area.height),
        width: area.width.saturating_sub(2 * margin),
        height: area.height.saturating_sub(2 * margin),
    };
    let mut rects = Vec::new();
    for (place, &(pane, whole)) in solved.panes.iter().zip(&panes) {
        assert_eq!(place.id, pane, "{context}");
        assert_eq!(place.header.is_some(), m.header > 0, "{context}");
        if let Some(header) = place.header {
            assert_eq!(
                (header.x, header.width, header.y + header.height),
                (place.body.x, place.body.width, place.body.y),
                "{context}"
            );
            rects.push(header);
        }
        rects.push(place.body);
        for (axis, whole) in AXES.into_iter().zip(whole) {
            if whole {
                let length = span(place.body, axis).1;
                assert_eq!(length % cell_along(m, axis), 0, "{context}: {place:?}");
            }
        }
    }
    rects.extend(solved.dividers.iter().map(|divider| divider.rect));
    rects.retain(|rect| rect.width > 0 && rect.height > 0);
    if inside.width == 0 || inside.height == 0 {
        return;
    }
    let mut covered = 0;
    for (index, a) in rects.iter().enumerate() {
        assert!(
            a.x >= inside.x
                && a.y >= inside.y
                && a.x + a.width <= inside.x + inside.width
                && a.y + a.height <= inside.y + inside.height,
            "{context}: {a:?} outside {inside:?}"
        );
        covered += u64::from(a.width) * u64::from(a.height);
        for b in &rects[index + 1..] {
            assert!(
                a.x + a.width <= b.x
                    || b.x + b.width <= a.x
                    || a.y + a.height <= b.y
                    || b.y + b.height <= a.y,
                "{context}: {a:?} over {b:?}"
            );
        }
    }
    assert_eq!(
        covered,
        u64::from(inside.width) * u64::from(inside.height),
        "{context}: holes"
    );
}

/// The rule [`can_split`], [`can_grid`] and `can_move` document, judged on the
/// two layouts: `at`, the `moved` pane and the new panes have the minimum,
/// every other pane has it or at least the cells it had.
fn keeps_room(
    before: &Solved,
    after: &Solved,
    at: PaneId,
    moved: Option<PaneId>,
    m: &Metrics,
) -> bool {
    after.panes.iter().all(|now| {
        AXES.into_iter().all(|axis| {
            let needed = match find(before, now.id) {
                Some(was) if now.id != at && Some(now.id) != moved => {
                    min_along(m, axis).min(cells(was, axis, m))
                }
                _ => min_along(m, axis),
            };
            cells(now, axis, m) >= needed
        })
    })
}

/// The rule of a drag, judged on the two layouts: every pane has, along each
/// axis, the minimum or at least the cells it had.
fn nothing_lost(before: &Solved, after: &Solved, m: &Metrics) -> bool {
    before.panes.iter().all(|was| {
        let now = find(after, was.id).expect("placed");
        AXES.into_iter()
            .all(|axis| cells(now, axis, m) >= min_along(m, axis).min(cells(was, axis, m)))
    })
}

/// A divider and the layout it is moved in.
struct Dragged<'a> {
    tree: &'a Tree,
    before: &'a Solved,
    area: Rect,
    m: Metrics,
    split: SplitId,
    index: usize,
}

impl Dragged<'_> {
    fn split(&self) -> &Split {
        find_split(self.tree.root(), self.split).expect("of this tree")
    }

    /// The cells of the children of the split.
    fn children(&self) -> Vec<u32> {
        let axis = self.split().axis;
        self.split()
            .children
            .iter()
            .map(|child| {
                let length = extent(&child.node, self.before, axis).1;
                length.saturating_sub(lead(&self.m, axis)) / cell_along(&self.m, axis)
            })
            .collect()
    }

    /// Whether every pane keeps its room with `position` cells before the
    /// divider, found by laying the whole tree out.
    fn passes(&self, position: u32) -> bool {
        let cell = cell_along(&self.m, self.split().axis);
        let mut sizes = self.children();
        let pair = sizes[self.index] + sizes[self.index + 1];
        if position == 0 || position >= pair {
            return false;
        }
        sizes[self.index] = position;
        sizes[self.index + 1] = pair - position;
        if sizes.contains(&0) {
            return false;
        }
        for size in &mut sizes {
            *size *= cell;
        }
        let mut tree = self.tree.clone();
        tree.set_sizes(self.split, &sizes).expect("all above 0");
        nothing_lost(self.before, &laid(&tree, self.area, &self.m), &self.m)
    }

    /// What a move towards `target` cells has to give, by trying every
    /// position from `target` back to where the divider is and then, with
    /// `go_on`, those past `target`; `None`: it stays.
    fn reference(&self, target: u32, go_on: bool) -> Option<u32> {
        let children = self.children();
        let old = children[self.index];
        let pair = old + children[self.index + 1];
        let passes = |&at: &u32| self.passes(at);
        match target.cmp(&old) {
            Ordering::Greater => (old + 1..=target).rev().find(passes).or_else(|| {
                let mut past = target + 1..pair;
                go_on.then(|| past.find(passes)).flatten()
            }),
            Ordering::Less => (target..old).find(passes).or_else(|| {
                let mut past = 1..target;
                go_on.then(|| past.rfind(passes)).flatten()
            }),
            Ordering::Equal => None,
        }
    }

    /// Whether a position between the divider and `position` fails: the cells
    /// there are not shared monotonically.
    fn passed_over_one(&self, position: u32) -> bool {
        let old = self.children()[self.index];
        (old.min(position) + 1..old.max(position)).any(|at| !self.passes(at))
    }
}

/// The divider [`nudge`] moves for `pane` and `side`: the innermost one of the
/// axis on that side of the pane's branch, or else on the other side.
fn nudged_divider(tree: &Tree, pane: PaneId, side: Side) -> Option<(SplitId, usize)> {
    fn path<'a>(node: &'a Node, pane: PaneId, into: &mut Vec<(&'a Split, usize)>) -> bool {
        match node {
            Node::Pane(own) => *own == pane,
            Node::Split(split) => split.children.iter().enumerate().any(|(index, child)| {
                into.push((split, index));
                let found = path(&child.node, pane, into);
                if !found {
                    into.pop();
                }
                found
            }),
        }
    }
    let (axis, forward) = match side {
        Side::Left => (Axis::Row, false),
        Side::Right => (Axis::Row, true),
        Side::Up => (Axis::Column, false),
        Side::Down => (Axis::Column, true),
    };
    let mut branch = Vec::new();
    assert!(path(tree.root(), pane, &mut branch));
    let on = |after: bool| {
        branch.iter().rev().find_map(|&(split, child)| {
            if split.axis != axis {
                None
            } else if after {
                (child + 1 < split.children.len()).then_some((split.id, child))
            } else {
                child.checked_sub(1).map(|index| (split.id, index))
            }
        })
    };
    on(forward).or_else(|| on(!forward))
}

/// What one run has been through, to know that the checks were not idle.
#[derive(Debug, Default)]
struct Tally {
    steps: u32,
    operations: u32,
    allowed: u32,
    refused: u32,
    /// Refused although `at` and the new panes had their minimum.
    refused_for_another: u32,
    /// Allowed although a pane was below the minimum before.
    allowed_beside_small: u32,
    drags: u32,
    drags_limited: u32,
    /// Drags and nudges that went past a position which does not pass.
    passed_over: u32,
    /// Drags and nudges asked for, whether or not anything moved.
    asked: u32,
    nudges: u32,
    nudges_undone: u32,
    /// Nudges that went farther than asked.
    nudges_past: u32,
    /// Answers about moves within a tab, and about moves into another one.
    moves_within: [u32; 2],
    moves_into: [u32; 2],
    /// Moves that change no tree, and so need no room.
    moves_of_nothing: u32,
    moves_of_focus: u32,
    connected: u32,
    zoomed: u32,
}

impl Tally {
    /// Checks one answer of `can_split` or `can_grid` against the layout the
    /// operation really gives.
    fn answer(
        &mut self,
        answer: bool,
        before: &Solved,
        after: &Solved,
        at: PaneId,
        m: &Metrics,
        context: &str,
    ) {
        assert_eq!(
            answer,
            keeps_room(before, after, at, None, m),
            "{context}\nbefore {before:?}\nafter {after:?}\n{m:?}"
        );
        let small = |place: &PanePlace| {
            AXES.into_iter()
                .any(|axis| cells(place, axis, m) < min_along(m, axis))
        };
        if answer {
            self.allowed += 1;
            self.allowed_beside_small += u32::from(before.panes.iter().any(small));
        } else {
            self.refused += 1;
            let targets_fit = after
                .panes
                .iter()
                .filter(|now| now.id == at || find(before, now.id).is_none())
                .all(|now| !small(now));
            self.refused_for_another += u32::from(targets_fit);
        }
    }
}

struct Session {
    ws: Workspace,
    rng: Rng,
    look: Look,
    areas: BTreeMap<WindowId, Rect>,
    tally: Tally,
    context: String,
}

impl Session {
    fn new(seed: u64, look: Look) -> Self {
        Self {
            ws: Workspace::new(),
            rng: Rng(seed),
            look,
            areas: BTreeMap::new(),
            tally: Tally::default(),
            context: format!("seed {seed}"),
        }
    }

    fn tabs(&self) -> Vec<TabId> {
        self.ws
            .windows()
            .iter()
            .flat_map(|window| window.tabs.iter().map(|tab| tab.id))
            .collect()
    }

    fn panes(&self) -> Vec<PaneId> {
        self.ws
            .windows()
            .iter()
            .flat_map(|window| window.tabs.iter().flat_map(|tab| tab.tree.panes()))
            .collect()
    }

    fn tree(&self, tab: TabId) -> &Tree {
        &self.ws.tab(tab).expect("a tab").tree
    }

    fn area_of(&mut self, tab: TabId) -> Rect {
        let window = self
            .ws
            .windows()
            .iter()
            .find(|window| window.tabs.iter().any(|own| own.id == tab))
            .expect("its window")
            .id;
        let (look, rng) = (self.look, &mut self.rng);
        *self.areas.entry(window).or_insert_with(|| look.area(rng))
    }

    /// Gives every split of a tab arbitrary sizes.
    fn any_sizes(&mut self, tab: TabId) {
        let mut pending = vec![self.tree(tab).root().clone()];
        while let Some(node) = pending.pop() {
            if let Node::Split(split) = node {
                let sizes: Vec<u32> = split
                    .children
                    .iter()
                    .map(|_| self.rng.between(1, 40))
                    .collect();
                self.ws.set_sizes(tab, split.id, &sizes).expect("fits");
                pending.extend(split.children.into_iter().map(|child| child.node));
            }
        }
    }

    /// The layout of a tab without zoom, which the questions take.
    fn layout(&mut self, tab: TabId) -> (Rect, Metrics, Solved) {
        let area = self.area_of(tab);
        let tree = self.tree(tab);
        let m = self.look.metrics(tree.panes().count());
        (area, m, laid(tree, area, &m))
    }

    fn some_pane(&mut self) -> PaneId {
        let panes = self.panes();
        self.rng.pick(&panes)
    }

    fn some_tab(&mut self) -> TabId {
        let tabs = self.tabs();
        self.rng.pick(&tabs)
    }

    fn some_window(&mut self) -> WindowId {
        let windows: Vec<WindowId> = self.ws.windows().iter().map(|window| window.id).collect();
        self.rng.pick(&windows)
    }

    fn new_id(&mut self) -> PaneId {
        self.ws.new_pane_id().expect("far from the limit")
    }

    fn open_window(&mut self) {
        let pane = self.new_id();
        self.ws.open_window(pane).expect("opens");
    }

    /// Asks, splits through the workspace, and compares.
    fn split(&mut self, at: PaneId, side: Side) {
        let (_, tab) = self.ws.locate(at).expect("there");
        let (area, _, before) = self.layout(tab);
        let m = self.look.metrics(before.panes.len() + 1);
        let answer = can_split(&before, at, side, &m);
        let new = self.new_id();
        if self.ws.split(at, side, new).is_ok() {
            let after = laid(self.tree(tab), area, &m);
            let context = format!("{}: split {at} {side:?}", self.context);
            self.tally.answer(answer, &before, &after, at, &m, &context);
        }
    }

    /// Asks, makes the grid through the workspace, and compares.
    fn grid(&mut self, at: PaneId, columns: u8, rows: u8) {
        let (_, tab) = self.ws.locate(at).expect("there");
        let (area, _, before) = self.layout(tab);
        let count = usize::from(columns) * usize::from(rows) - 1;
        let m = self.look.metrics(before.panes.len() + count);
        let answer = can_grid(&before, at, columns, rows, &m);
        let new: Vec<PaneId> = (0..count).map(|_| self.new_id()).collect();
        if self.ws.grid(at, columns, rows, &new).is_ok() {
            let after = laid(self.tree(tab), area, &m);
            let context = format!("{}: grid {at} {columns}x{rows}", self.context);
            self.tally.answer(answer, &before, &after, at, &m, &context);
        }
    }

    /// Every side and two grids of one pane, tried on copies of the tree.
    fn ask(&mut self, tab: TabId, at: PaneId) {
        let (area, _, before) = self.layout(tab);
        let tree = self.tree(tab).clone();
        let id = |raw: u32| PaneId::new(1_000_000 + raw).expect("not zero");
        for side in SIDES {
            let mut copy = tree.clone();
            if copy.split(at, side, id(0)).is_err() {
                continue;
            }
            let m = self.look.metrics(before.panes.len() + 1);
            let context = format!("{}: would split {at} {side:?} of {tree:?}", self.context);
            let after = laid(&copy, area, &m);
            self.tally.answer(
                can_split(&before, at, side, &m),
                &before,
                &after,
                at,
                &m,
                &context,
            );
        }
        for _ in 0..2 {
            let columns = u8::try_from(self.rng.between(1, 4)).expect("small");
            let rows = u8::try_from(self.rng.between(1, 4)).expect("small");
            let new: Vec<PaneId> = (1..u32::from(columns) * u32::from(rows)).map(id).collect();
            let mut copy = tree.clone();
            if copy.grid(at, columns, rows, &new).is_err() {
                continue;
            }
            let m = self.look.metrics(before.panes.len() + new.len());
            let context = format!(
                "{}: would grid {at} {columns}x{rows} of {tree:?}",
                self.context
            );
            let after = laid(&copy, area, &m);
            self.tally.answer(
                can_grid(&before, at, columns, rows, &m),
                &before,
                &after,
                at,
                &m,
                &context,
            );
        }
    }

    /// Asks whether `pane` has the room to move beside a pane or into a tab,
    /// and compares with what [`Workspace::move_pane`] does to a copy.
    fn ask_move(&mut self, pane: PaneId, to: Place) {
        let (_, from) = self.ws.locate(pane).expect("there");
        let (tab, at) = match to {
            Place::Beside { pane, .. } => (self.ws.locate(pane).expect("there").1, pane),
            Place::Tab(tab) => (tab, self.ws.tab(tab).expect("a tab").focus),
            Place::NewTab(_) | Place::NewWindow => return,
        };
        let (area, _, before) = self.layout(tab);
        let arrives = tab != from;
        let m = self.look.metrics(before.panes.len() + usize::from(arrives));
        let answer = self.ws.can_move(pane, to, &before, &m);
        let context = format!(
            "{}: would move {pane} to {to:?}: {:?} {area:?} {m:?}",
            self.context,
            self.tree(tab)
        );
        let mut copy = self.ws.clone();
        if copy.move_pane(pane, to).is_err() {
            assert!(!answer, "{context}");
            return;
        }
        let tree = &copy.tab(tab).expect("still there").tree;
        if tree == self.tree(tab) {
            assert!(answer, "{context}");
            self.tally.moves_of_nothing += 1;
            return;
        }
        let after = laid(tree, area, &m);
        assert_eq!(
            answer,
            keeps_room(&before, &after, at, Some(pane), &m),
            "{context}\nbefore {before:?}\nafter {after:?}"
        );
        let tally = if arrives {
            &mut self.tally.moves_into
        } else {
            &mut self.tally.moves_within
        };
        tally[usize::from(answer)] += 1;
    }

    /// A move of some pane beside a pane of `tab`, and one into it.
    fn ask_moves(&mut self, tab: TabId) {
        let panes: Vec<PaneId> = self.tree(tab).panes().collect();
        for pane in [self.rng.pick(&panes), self.some_pane()] {
            let place = Place::Beside {
                pane: self.rng.pick(&panes),
                side: self.rng.pick(&SIDES),
            };
            self.ask_move(pane, place);
        }
        let pane = self.some_pane();
        self.ask_move(pane, Place::Tab(tab));
    }

    /// Checks what [`Workspace::set_sizes`] with `sizes` gives: every child of
    /// the split has exactly those cells, the divider is where they put it, and
    /// setting them again changes nothing. Returns the new layout.
    fn set_and_check(
        &mut self,
        tab: TabId,
        split: SplitId,
        index: usize,
        sizes: &[u32],
        context: &str,
    ) -> Solved {
        self.ws
            .set_sizes(tab, split, sizes)
            .expect("fits the split");
        self.tally.operations += 1;
        let (_, m, after) = self.layout(tab);
        let found = find_split(self.tree(tab).root(), split).expect("still there");
        let axis = found.axis;
        let cell = cell_along(&m, axis);
        let extents: Vec<(u32, u32)> = found
            .children
            .iter()
            .map(|child| extent(&child.node, &after, axis))
            .collect();
        assert_eq!(extents.len(), sizes.len(), "{context}");
        for (child, (&(_, length), &size)) in extents.iter().zip(sizes).enumerate() {
            let length = length.saturating_sub(lead(&m, axis));
            let length = if child + 1 == sizes.len() {
                length / cell * cell
            } else {
                length
            };
            assert_eq!(length, size, "{context}: child {child} of {sizes:?}");
        }
        let divider = after
            .dividers
            .iter()
            .find(|divider| divider.split == split && divider.index == index)
            .expect("the divider");
        let before_it: u32 = sizes[..=index].iter().sum();
        let few = u32::try_from(index).expect("few");
        let lines = few * m.line + (few + 1) * lead(&m, axis);
        assert_eq!(
            span(divider.rect, axis).0,
            extents[0].0 + before_it + lines,
            "{context}"
        );
        let again = self
            .ws
            .set_sizes(tab, split, sizes)
            .expect("fits the split");
        assert_eq!(again, Default::default(), "{context}");
        after
    }

    /// Compares one drag or nudge with the reference and checks the result:
    /// the rule for every pane, no drift. `new` is what was returned.
    fn check_moved(
        &mut self,
        tab: TabId,
        dragged: &Dragged<'_>,
        target: u32,
        go_on: bool,
        new: Option<&[u32]>,
        context: &str,
    ) -> Option<Solved> {
        self.tally.asked += 1;
        let cell = cell_along(&dragged.m, dragged.split().axis);
        let after = new.map(|sizes| {
            let after = self.set_and_check(tab, dragged.split, dragged.index, sizes, context);
            assert!(
                nothing_lost(dragged.before, &after, &dragged.m),
                "{context}: a pane lost room: {sizes:?}\nbefore {:?}\nafter {after:?}",
                dragged.before
            );
            after
        });
        let position = new.map(|sizes| sizes[dragged.index] / cell);
        let old = dragged.children()[dragged.index];
        assert_eq!(
            position,
            dragged.reference(target, go_on),
            "{context}: from {old} towards {target}"
        );
        if let Some(position) = position {
            self.tally.passed_over += u32::from(dragged.passed_over_one(position));
        }
        after
    }

    /// Drags a divider of the tab; with `outermost`, one of the root split,
    /// whose sides hold the most.
    fn drag(&mut self, tab: TabId, outermost: bool) {
        let (area, m, before) = self.layout(tab);
        let root = match self.tree(tab).root() {
            Node::Split(split) => split.id,
            Node::Pane(_) => return,
        };
        let dividers: Vec<_> = before
            .dividers
            .iter()
            .filter(|divider| !outermost || divider.split == root)
            .collect();
        let count = u32::try_from(dividers.len()).expect("few");
        let divider = *dividers[self.rng.below(count) as usize];
        let tree = self.tree(tab).clone();
        let dragged = Dragged {
            tree: &tree,
            before: &before,
            area,
            m,
            split: divider.split,
            index: divider.index,
        };
        let split = dragged.split();
        let axis = split.axis;
        let cell = cell_along(&m, axis);
        let at = span(divider.rect, axis).0;
        let to = match self.rng.below(4) {
            0 => self.rng.below(4000),
            _ => (at + self.rng.below(16 * cell + 1)).saturating_sub(8 * cell),
        };
        let context = format!(
            "{}: drag divider {} of {} to {to}: {tree:?} {area:?} {m:?}",
            self.context, divider.index, divider.split
        );
        let children = dragged.children();
        let (start, _) = extent(&split.children[divider.index].node, &before, axis);
        let old = children[divider.index];
        let pair = old + children[divider.index + 1];
        let start = start + lead(&m, axis);
        let target = ((to.saturating_sub(start) + cell / 2) / cell).min(pair);

        let sizes = drag_divider(&tree, &before, divider.split, divider.index, to, &m);
        if let Some(sizes) = &sizes {
            // Towards the target and not past it.
            let new = sizes[divider.index] / cell;
            assert!(
                new >= old.min(target) && new <= old.max(target),
                "{context}: {old} -> {new}, asked {target}"
            );
        }
        self.tally.drags_limited += u32::from(
            sizes
                .as_ref()
                .map_or(old, |sizes| sizes[divider.index] / cell)
                != target,
        );
        let moved = self.check_moved(tab, &dragged, target, false, sizes.as_deref(), &context);
        let Some(after) = moved else {
            // Nothing moved; `check_moved` has compared that with the reference.
            return;
        };
        self.tally.drags += 1;
        // The same drag again, and a drag to where the divider is now.
        let tree = self.tree(tab);
        assert_eq!(
            drag_divider(tree, &after, divider.split, divider.index, to, &m),
            None,
            "{context}: again"
        );
        let there = after
            .dividers
            .iter()
            .find(|own| own.split == divider.split && own.index == divider.index)
            .expect("the divider");
        let there = span(there.rect, axis).0;
        assert_eq!(
            drag_divider(tree, &after, divider.split, divider.index, there, &m),
            None,
            "{context}: in place"
        );
    }

    fn nudge(&mut self, tab: TabId) {
        let (area, m, before) = self.layout(tab);
        let panes: Vec<PaneId> = self.tree(tab).panes().collect();
        let pane = self.rng.pick(&panes);
        let side = self.rng.pick(&SIDES);
        let count = i32::try_from(self.rng.between(1, 6)).expect("small");
        let by = if self.rng.below(2) == 0 {
            count
        } else {
            -count
        };
        let tree = self.tree(tab).clone();
        let result = nudge(&tree, &before, pane, side, by, &m);
        let Some((split, index)) = nudged_divider(&tree, pane, side) else {
            assert_eq!(result, None);
            return;
        };
        let dragged = Dragged {
            tree: &tree,
            before: &before,
            area,
            m,
            split,
            index,
        };
        let context = format!(
            "{}: nudge {pane} {side:?} {by}: {tree:?} {area:?} {m:?}",
            self.context
        );
        let children = dragged.children();
        let old = children[index];
        let pair = old + children[index + 1];
        let forward = matches!(side, Side::Right | Side::Down);
        let step = if forward { by } else { -by };
        let target = old.saturating_add_signed(step).min(pair);
        let cell = cell_along(&m, dragged.split().axis);
        let sizes = result.map(|(own, sizes)| {
            assert_eq!(own, split, "{context}");
            sizes
        });
        let all_fit = before.panes.iter().all(|place| {
            AXES.into_iter()
                .all(|axis| cells(place, axis, &m) >= min_along(&m, axis))
        });
        let moved = self.check_moved(tab, &dragged, target, true, sizes.as_deref(), &context);
        let Some(after) = moved else {
            return;
        };
        self.tally.nudges += 1;
        let moved = sizes.map_or(0, |sizes| (sizes[index] / cell).abs_diff(old));
        self.tally.nudges_past += u32::from(moved > target.abs_diff(old));
        // Back again, when the step was not cut short: the same layout.
        if moved == by.unsigned_abs() && all_fit {
            let tree = self.tree(tab);
            let (same, back) = nudge(tree, &after, pane, side, -by, &m).expect("moves back");
            assert_eq!(same, split, "{context}");
            let returned = self.set_and_check(tab, split, index, &back, &context);
            assert_eq!(returned, before, "{context}: back");
            self.tally.nudges_undone += 1;
        }
    }

    /// Moves the focus of a tab there and back.
    fn move_focus(&mut self, tab: TabId) {
        let (_, _, solved) = self.layout(tab);
        let panes: Vec<PaneId> = self.tree(tab).panes().collect();
        let from = self.rng.pick(&panes);
        let side = self.rng.pick(&SIDES);
        let back = match side {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
            Side::Up => Side::Down,
            Side::Down => Side::Up,
        };
        self.ws.focus(from).expect("there");
        let recent = |session: &Self| session.ws.tab(tab).expect("a tab").recent().to_vec();
        let Some(to) = neighbour(&solved, from, side, &recent(self)) else {
            return;
        };
        self.ws.focus(to).expect("there");
        self.tally.operations += 2;
        self.tally.moves_of_focus += 1;
        assert_eq!(
            neighbour(&solved, to, back, &recent(self)),
            Some(from),
            "{}: from {from} {side:?}: {:?}",
            self.context,
            self.tree(tab)
        );
    }

    /// Every pane can be reached from every other by moving the focus: all are
    /// reached from the first one, and the first one from all.
    fn check_connected(&mut self, tab: TabId) {
        let (_, _, solved) = self.layout(tab);
        let flat = |place: &PanePlace| outer(place).width == 0 || outer(place).height == 0;
        if solved.panes.len() < 2 || solved.panes.iter().any(flat) {
            return;
        }
        let mut forward: BTreeMap<PaneId, Vec<PaneId>> = BTreeMap::new();
        let mut backward: BTreeMap<PaneId, Vec<PaneId>> = BTreeMap::new();
        for place in &solved.panes {
            for side in SIDES {
                if let Some(to) = neighbour(&solved, place.id, side, &[place.id]) {
                    forward.entry(place.id).or_default().push(to);
                    backward.entry(to).or_default().push(place.id);
                }
            }
        }
        let first = solved.panes[0].id;
        for edges in [&forward, &backward] {
            let mut seen = BTreeSet::from([first]);
            let mut pending = vec![first];
            while let Some(pane) = pending.pop() {
                for &next in edges.get(&pane).into_iter().flatten() {
                    if seen.insert(next) {
                        pending.push(next);
                    }
                }
            }
            assert_eq!(
                seen.len(),
                solved.panes.len(),
                "{}: {:?}\n{solved:?}",
                self.context,
                self.tree(tab)
            );
        }
        self.tally.connected += 1;
    }

    /// What holds for every tab after every step.
    fn check_all(&mut self) {
        for tab in self.tabs() {
            let (area, m, solved) = self.layout(tab);
            check_solved(self.tree(tab), area, &m, &solved, &self.context);

            let zoomed = self.ws.tab(tab).expect("a tab").zoomed;
            if let Some(pane) = zoomed {
                let tree = self.tree(tab);
                let mut shown = Solved::default();
                solve(tree, area, &m, Some(pane), &mut shown);
                assert_eq!(shown.panes.len(), 1, "{}", self.context);
                assert_eq!(outer(&shown.panes[0]), area, "{}", self.context);
                assert!(shown.dividers.is_empty(), "{}", self.context);
                for side in SIDES {
                    assert_eq!(nudge(tree, &shown, pane, side, 1, &m), None);
                    assert_eq!(neighbour(&shown, pane, side, &[pane]), None);
                }
                for divider in &solved.dividers {
                    let (split, index) = (divider.split, divider.index);
                    assert_eq!(drag_divider(tree, &shown, split, index, 0, &m), None);
                }
                self.tally.zoomed += 1;
            }
        }
    }

    /// The window of a tab is made another size and back.
    fn resize_and_back(&mut self, tab: TabId) {
        let (area, m, first) = self.layout(tab);
        let tree = self.tree(tab).clone();
        let mut out = first.clone();
        for _ in 0..3 {
            let other = self.look.area(&mut self.rng);
            solve(self.tree(tab), other, &m, None, &mut out);
            check_solved(&tree, other, &m, &out, &self.context);
        }
        solve(self.tree(tab), area, &m, None, &mut out);
        assert_eq!(out, first, "{}", self.context);
        assert_eq!(self.tree(tab), &tree, "{}", self.context);
    }

    /// One change of the workspace, or a window of another size.
    fn operate(&mut self) {
        if self.ws.windows().is_empty() {
            self.open_window();
            return;
        }
        let crowded = self.panes().len() >= MANY_PANES;
        let choice = self.rng.below(40);
        match choice {
            0..=9 if !crowded => {
                let (at, side) = (self.some_pane(), self.rng.pick(&SIDES));
                self.split(at, side);
            }
            10..=11 if !crowded => {
                let at = self.some_pane();
                let columns = u8::try_from(self.rng.between(1, 3)).expect("small");
                let rows = u8::try_from(self.rng.between(1, 3)).expect("small");
                self.grid(at, columns, rows);
            }
            12 if !crowded && self.tabs().len() < MANY_TABS => {
                let (window, pane) = (self.some_window(), self.new_id());
                let activate = self.rng.below(2) == 0;
                self.ws.open_tab(window, pane, activate).expect("opens");
            }
            13 if !crowded && self.ws.windows().len() < 3 => self.open_window(),
            // Closing, also in place of opening when there is enough open.
            0..=17 => {
                let pane = self.some_pane();
                self.ws.close_pane(pane).expect("there");
            }
            18 if self.rng.below(3) == 0 => {
                let tab = self.some_tab();
                self.ws.close_tab(tab).expect("there");
            }
            19 if self.rng.below(5) == 0 => {
                let window = self.some_window();
                self.ws.close_window(window).expect("there");
            }
            20..=21 => {
                let (a, b) = (self.some_pane(), self.some_pane());
                self.ws.swap(a, b).expect("both there");
            }
            22..=24 => {
                let (pane, side) = (self.some_pane(), self.rng.pick(&SIDES));
                let place = match self.rng.below(6) {
                    0..=2 => Place::Beside {
                        pane: self.some_pane(),
                        side,
                    },
                    3 => Place::Tab(self.some_tab()),
                    4 => Place::NewTab(self.some_window()),
                    _ => Place::NewWindow,
                };
                // A tab is never too full here.
                self.ws.move_pane(pane, place).expect("moves");
            }
            25 => {
                let (tab, window) = (self.some_tab(), self.some_window());
                let index = self.rng.below(4) as usize;
                self.ws.move_tab(tab, window, index).expect("both there");
            }
            26..=28 => {
                let pane = self.some_pane();
                self.ws.toggle_zoom(pane).expect("there");
            }
            29 => {
                let tab = self.some_tab();
                self.ws.equalize(tab).expect("there");
            }
            _ => {
                let window = self.some_window();
                let area = self.look.area(&mut self.rng);
                self.areas.insert(window, area);
            }
        }
    }

    fn step(&mut self, number: u32) {
        self.context = format!("{}, step {number}", self.context_seed());
        self.operate();
        self.tally.steps += 1;
        self.tally.operations += 1;
        if self.ws.windows().is_empty() {
            return;
        }
        self.check_all();
        let tab = self.some_tab();
        self.resize_and_back(tab);
        let tab = self.some_tab();
        for _ in 0..2 {
            let panes: Vec<PaneId> = self.tree(tab).panes().collect();
            let at = self.rng.pick(&panes);
            self.ask(tab, at);
        }
        let tab = self.some_tab();
        self.ask_moves(tab);
        let tab = self.some_tab();
        self.check_connected(tab);
        for _ in 0..2 {
            let tab = self.some_tab();
            self.move_focus(tab);
        }
        let tab = self.some_tab();
        self.drag(tab, false);
        let tab = self.some_tab();
        self.nudge(tab);
        self.check_all();
    }

    fn context_seed(&self) -> &str {
        self.context.split(',').next().unwrap_or_default()
    }
}

#[test]
fn layouts_made_through_the_workspace_hold_together() {
    let mut total = Tally::default();
    for (seed, look) in (1..).zip(LOOKS.iter().cycle().take(8)) {
        let mut session = Session::new(seed, *look);
        for number in 0..450 {
            session.step(number);
        }
        let tally = session.tally;
        total.steps += tally.steps;
        total.operations += tally.operations;
        total.allowed += tally.allowed;
        total.refused += tally.refused;
        total.refused_for_another += tally.refused_for_another;
        total.allowed_beside_small += tally.allowed_beside_small;
        total.drags += tally.drags;
        total.drags_limited += tally.drags_limited;
        total.passed_over += tally.passed_over;
        total.asked += tally.asked;
        total.nudges += tally.nudges;
        total.nudges_undone += tally.nudges_undone;
        total.moves_of_focus += tally.moves_of_focus;
        total.connected += tally.connected;
        total.zoomed += tally.zoomed;
        total.nudges_past += tally.nudges_past;
        total.moves_of_nothing += tally.moves_of_nothing;
        for answer in 0..2 {
            total.moves_within[answer] += tally.moves_within[answer];
            total.moves_into[answer] += tally.moves_into[answer];
        }
    }
    println!("{total:?}");
    // The checks above mean nothing if the cases did not come up.
    assert!(total.allowed > 5000 && total.refused > 5000, "{total:?}");
    assert!(total.allowed_beside_small > 100, "{total:?}");
    assert!(total.drags > 300 && total.drags_limited > 100, "{total:?}");
    assert!(total.nudges > 300 && total.nudges_undone > 100, "{total:?}");
    assert!(total.moves_of_focus > 1000, "{total:?}");
    assert!(total.connected > 500 && total.zoomed > 100, "{total:?}");
    assert!(total.moves_within.iter().all(|&n| n > 200), "{total:?}");
    assert!(total.moves_into.iter().all(|&n| n > 200), "{total:?}");
    assert!(total.moves_of_nothing > 50, "{total:?}");
}

/// Two tabs in windows with about the minimum for their panes: here a move
/// often takes a cell from a pane it does not touch.
#[test]
fn the_answers_about_moves_are_exact_in_tight_windows() {
    let mut total = Tally::default();
    for seed in 500..650 {
        let mut session = Session::new(seed, LOOKS[(seed % 3) as usize]);
        session.open_window();
        let window = session.ws.windows()[0].id;
        let large = Rect {
            x: 0,
            y: 0,
            width: 4000,
            height: 3000,
        };
        session.areas.insert(window, large);
        let other = session.new_id();
        session.ws.open_tab(window, other, false).expect("opens");
        for _ in 0..session.rng.between(1, 8) {
            let (at, side) = (session.some_pane(), session.rng.pick(&SIDES));
            session.split(at, side);
        }
        session.tally = Tally::default();
        if seed % 2 == 0 {
            for tab in session.tabs() {
                session.any_sizes(tab);
            }
        }
        for _ in 0..6 {
            let panes = u32::try_from(session.panes().len()).expect("few");
            let m = session.look.metrics(2);
            let across = m.cell.0 * u32::from(m.min_cells.0);
            let down = m.cell.1 * (u32::from(m.min_cells.1) + 1);
            let (columns, rows) = (session.rng.between(2, panes + 2), session.rng.between(1, 5));
            let area = Rect {
                width: columns * across + session.rng.below(3 * m.cell.0),
                height: rows * down + session.rng.below(3 * m.cell.1),
                ..large
            };
            session.areas.insert(window, area);
            for tab in session.tabs() {
                session.ask_moves(tab);
                session.ask_moves(tab);
            }
        }
        total.moves_of_nothing += session.tally.moves_of_nothing;
        for answer in 0..2 {
            total.moves_within[answer] += session.tally.moves_within[answer];
            total.moves_into[answer] += session.tally.moves_into[answer];
        }
    }
    println!("{total:?}");
    assert!(total.moves_within.iter().all(|&n| n > 500), "{total:?}");
    assert!(total.moves_into.iter().all(|&n| n > 500), "{total:?}");
    assert!(total.moves_of_nothing > 100, "{total:?}");
}

/// Rows and columns that are just about full: here the extra divider of a
/// split takes a cell from a pane that is not being split.
#[test]
fn the_answers_are_exact_in_tight_windows() {
    let mut total = Tally::default();
    for seed in 100..400 {
        let mut session = Session::new(seed, LOOKS[(seed % 3) as usize]);
        session.open_window();
        // A layout in a large window...
        let window = session.ws.windows()[0].id;
        let large = Rect {
            x: 0,
            y: 0,
            width: 4000,
            height: 3000,
        };
        session.areas.insert(window, large);
        for _ in 0..session.rng.between(1, 7) {
            let (at, side) = (session.some_pane(), session.rng.pick(&SIDES));
            session.split(at, side);
        }
        session.tally = Tally::default();
        // ... with any weights, as dragging in other windows leaves them ...
        let tab = session.some_tab();
        if seed % 2 == 0 {
            session.any_sizes(tab);
        }
        // ... then asked about in windows with about the minimum for each.
        for _ in 0..8 {
            let panes = u32::try_from(session.tree(tab).panes().count()).expect("few");
            let m = session.look.metrics(2);
            let across = m.cell.0 * u32::from(m.min_cells.0);
            let down = m.cell.1 * (u32::from(m.min_cells.1) + 1);
            let (columns, rows) = (session.rng.between(2, panes + 2), session.rng.between(1, 5));
            let area = Rect {
                width: columns * across + session.rng.below(3 * m.cell.0),
                height: rows * down + session.rng.below(3 * m.cell.1),
                ..large
            };
            session.areas.insert(window, area);
            for at in session.tree(tab).panes().collect::<Vec<_>>() {
                session.ask(tab, at);
            }
        }
        total.allowed += session.tally.allowed;
        total.refused += session.tally.refused;
        total.refused_for_another += session.tally.refused_for_another;
        total.allowed_beside_small += session.tally.allowed_beside_small;
    }
    println!("{total:?}");
    assert!(total.allowed > 5000 && total.refused > 5000, "{total:?}");
    assert!(total.refused_for_another > 50, "{total:?}");
    assert!(total.allowed_beside_small > 100, "{total:?}");
}

/// Rows of three or more inside a column inside a row, and the same turned,
/// with any weights, in windows about as tight as the minimum: there the cells
/// are not shared monotonically.
#[test]
fn drags_in_nested_layouts_keep_every_pane() {
    let mut total = Tally::default();
    for seed in 0..600 {
        let look = LOOKS[(seed % 4) as usize];
        let mut session = Session::new(seed, look);
        session.open_window();
        let turned = seed / 4 % 2 == 1;
        let (along, across) = if turned {
            (Side::Down, Side::Right)
        } else {
            (Side::Right, Side::Down)
        };
        let window = session.ws.windows()[0].id;
        session.areas.insert(
            window,
            Rect {
                x: 0,
                y: 0,
                width: 4000,
                height: 3000,
            },
        );
        let first = session.some_pane();
        session.split(first, along);
        session.split(first, across);
        let mut line = vec![first];
        for _ in 0..session.rng.between(2, 4) {
            let last = line[line.len() - 1];
            session.split(last, along);
            line.push(session.ws.tab(session.tabs()[0]).expect("a tab").focus);
        }
        // Now and then one level deeper, or something in the other side.
        if session.rng.below(3) == 0 {
            let at = session.rng.pick(&line);
            session.split(at, across);
            session.split(at, along);
            session.split(at, along);
        }
        for _ in 0..session.rng.between(0, 2) {
            let (at, side) = (session.some_pane(), session.rng.pick(&SIDES));
            session.split(at, side);
        }
        session.tally = Tally::default();
        let tab = session.some_tab();
        for number in 0..24 {
            session.context = format!("seed {seed}, move {number}");
            if number % 8 == 0 {
                session.any_sizes(tab);
                let (width, height) = (look.cell.0, look.cell.1);
                let columns = session.rng.between(3, 9) * u32::from(look.min_cells.0);
                let rows = session.rng.between(2, 8) * (u32::from(look.min_cells.1) + 1);
                let area = Rect {
                    x: 0,
                    y: 0,
                    width: columns * width + session.rng.below(3 * width),
                    height: rows * height + session.rng.below(3 * height),
                };
                session.areas.insert(window, area);
            }
            if session.rng.below(3) == 0 {
                session.nudge(tab);
            } else {
                let outermost = session.rng.below(2) == 0;
                session.drag(tab, outermost);
            }
        }
        total.asked += session.tally.asked;
        total.drags += session.tally.drags;
        total.drags_limited += session.tally.drags_limited;
        total.nudges += session.tally.nudges;
        total.passed_over += session.tally.passed_over;
        total.nudges_past += session.tally.nudges_past;
    }
    println!("{total:?}");
    assert!(total.asked > 4000, "{total:?}");
    assert!(total.drags > 1000 && total.nudges > 500, "{total:?}");
    assert!(total.drags_limited > 1000, "{total:?}");
    assert!(total.passed_over > 20, "{total:?}");
    assert!(total.nudges_past > 0, "{total:?}");
}

/// Cells of one pixel without headers, for the layouts below.
const PIXELS: Metrics = Metrics {
    cell: (1, 1),
    line: 1,
    header: 0,
    min_cells: (10, 3),
};

/// Panes side by side with the weights `row`, above one pane, all of that
/// beside one more pane, with the weights `outer`. Returns the tree, the split
/// of the two sides and the first panes.
fn nested_row(row: &[u32], outer: [u32; 2]) -> (Tree, SplitId, Vec<PaneId>) {
    let mut ws = Workspace::new();
    let first = ws.new_pane_id().expect("room");
    let (_, tab) = ws.open_window(first).expect("opens");
    let add = |ws: &mut Workspace, at, side| {
        let new = ws.new_pane_id().expect("room");
        ws.split(at, side, new).expect("splits");
        new
    };
    add(&mut ws, first, Side::Right);
    add(&mut ws, first, Side::Down);
    let mut panes = vec![first];
    for _ in 1..row.len() {
        let last = panes[panes.len() - 1];
        panes.push(add(&mut ws, last, Side::Right));
    }
    let root = ws.tab(tab).expect("a tab").tree.root().clone();
    let Node::Split(sides) = root else {
        panic!("two sides");
    };
    let Node::Split(column) = &sides.children[0].node else {
        panic!("a column");
    };
    let Node::Split(line) = &column.children[0].node else {
        panic!("a row");
    };
    ws.set_sizes(tab, line.id, row).expect("sizes");
    ws.set_sizes(tab, sides.id, &outer).expect("sizes");
    let tree = ws.tab(tab).expect("a tab").tree.clone();
    (tree, sides.id, panes)
}

/// The layout of [`nested_row`] in a window `width` wide.
fn wide(tree: &Tree, width: u32) -> Solved {
    let area = Rect {
        x: 0,
        y: 0,
        width,
        height: 40,
    };
    laid(tree, area, &PIXELS)
}

/// The layout after `sizes` were set.
fn applied(tree: &Tree, split: SplitId, sizes: &[u32], width: u32) -> (Tree, Solved) {
    let mut tree = tree.clone();
    tree.set_sizes(split, sizes).expect("fits the split");
    let solved = wide(&tree, width);
    (tree, solved)
}

fn columns(solved: &Solved) -> Vec<u32> {
    solved.panes.iter().map(|place| place.body.width).collect()
}

/// The third pane has 10 columns and the fourth 5. One column more for their
/// side shares the row out as 11, 12, 9, 5 instead of 10, 11, 10, 5; the
/// second column more gives 11, 12, 9, 5 up for 11, 12, 10, 5. A mouse passes
/// the first position on its way; a key goes to the second at once.
#[test]
fn a_drag_takes_no_pane_below_the_minimum() {
    let (tree, split, panes) = nested_row(&[21, 23, 19, 10], [11, 8]);
    let before = wide(&tree, 71);
    assert_eq!(columns(&before), [10, 11, 10, 5, 39, 29]);
    assert_eq!(drag_divider(&tree, &before, split, 0, 41, &PIXELS), None);
    let sizes = drag_divider(&tree, &before, split, 0, 42, &PIXELS).expect("moves");
    assert_eq!(sizes, [41, 27]);
    let (_, after) = applied(&tree, split, &sizes, 71);
    assert_eq!(columns(&after), [11, 12, 10, 5, 41, 27]);
    // The keyboard: one cell goes on to where two cells go.
    let below = tree
        .panes()
        .nth(panes.len())
        .expect("the pane below the row");
    let by = |cells| nudge(&tree, &before, below, Side::Right, cells, &PIXELS);
    assert_eq!(by(1), Some((split, sizes.clone())));
    assert_eq!(by(2), Some((split, sizes)));
}

/// Of the positions back from the one asked for, 43 does not pass and 42 does:
/// the answer is 42 at once, not 44 first and 42 on the next move of the mouse.
#[test]
fn a_second_identical_drag_changes_nothing() {
    let (tree, split, _) = nested_row(&[7, 13, 10], [32, 45]);
    let before = wide(&tree, 176);
    let sizes = drag_divider(&tree, &before, split, 0, 40, &PIXELS).expect("moves");
    assert_eq!(sizes, [42, 131]);
    let (tree, after) = applied(&tree, split, &sizes, 176);
    assert_eq!(drag_divider(&tree, &after, split, 0, 40, &PIXELS), None);
}

/// The second pane has 4 columns, below the minimum. One column more for its
/// side would leave it 3.
#[test]
fn a_pane_that_is_too_small_already_does_not_get_smaller() {
    let (tree, split, _) = nested_row(&[30, 9, 17], [69, 56]);
    let before = wide(&tree, 45);
    assert_eq!(columns(&before), [11, 4, 6, 23, 19]);
    assert_eq!(drag_divider(&tree, &before, split, 0, 25, &PIXELS), None);
    let sizes = drag_divider(&tree, &before, split, 0, 26, &PIXELS).expect("moves");
    assert_eq!(sizes, [25, 17]);
    let (_, after) = applied(&tree, split, &sizes, 45);
    assert_eq!(columns(&after), [12, 4, 7, 25, 17]);
}
