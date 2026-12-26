//! The document model: windows, tabs, and the tree of rows and columns that
//! holds the panes of a tab. It knows panes only by their identifiers; the
//! shells, screens and windows belong to the application.
//!
//! [`Pane`] here is what the model remembers about a pane, not the live
//! [`Pane`](crate::Pane) of the crate root.

mod ids;
mod rect;
mod solve;
mod tint;
mod tree;
mod workspace;

pub use ids::{Id, Ids, PaneId, ParseIdError, SplitId, TabId, WindowId};
pub use rect::Rect;
pub use solve::{
    DividerPlace, Metrics, PanePlace, Solved, can_grid, can_move, can_split, can_split_share,
    drag_divider, neighbour, nudge, solve,
};
pub use tint::{ParseTintError, Tint};
pub use tree::{
    Axis, BuiltPanes, Child, MAX_GRID_SIDE, MAX_PANES_PER_TAB, Node, Side, Split, Tree, TreeError,
};
pub use workspace::{
    Effects, JumpTaken, MAX_PANES, ModelError, OpenedTab, OpenedWindow, Opening, Pane, PaneFacts,
    Place, Tab, Window, WindowFacts, Workspace,
};
