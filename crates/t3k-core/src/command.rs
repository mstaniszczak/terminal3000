//! Everything the user can ask for, by menu, shortcut or script, and later by
//! the control pipe. No Win32 here; the application executes the commands.

use std::fmt;

use crate::model::{MAX_GRID_SIDE, MAX_PANES, MAX_PANES_PER_TAB, Side, Tint};

/// One thing to do, without its target: that is the focused pane or an
/// identifier given alongside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    TabNew,
    TabClose,
    TabNext,
    TabPrevious,
    /// The tab at this place of the bar, from 1.
    TabGo(u8),
    TabRename,
    /// Types into all panes of the tab at once, or stops doing that.
    TabBroadcast,
    /// `None` takes the colour away.
    TabColor(Option<Tint>),
    /// Shows the colours to choose one for the tab; `tab.color` without an
    /// argument.
    TabColorMenu,
    PaneSplit(Side),
    PaneClose,
    PaneFocus(Side),
    /// Moves a divider by one cell.
    PaneResize(Side),
    PaneSwap(Side),
    /// Swaps with the next pane in reading order.
    PaneSwapNext,
    PaneMove(MoveTo),
    PaneZoom,
    PaneEqualize,
    PaneGrid {
        columns: u8,
        rows: u8,
    },
    PaneRename,
    /// `None` takes the colour away.
    PaneColor(Option<Tint>),
    /// Shows the colours to choose one for the pane; `pane.color` without an
    /// argument.
    PaneColorMenu,
    /// The quick jump slot of the pane, 1 to 9; `None` takes it away.
    PaneAssignJump(Option<u8>),
    /// Focuses the pane with this slot.
    PaneJump(u8),
    /// Focuses the next pane, of any tab and window, that wants the user.
    PaneNextWaiting,
    /// Ends what the alerts show of the focused pane.
    PaneDismiss,
    Copy,
    Paste,
    /// Opens the search bar of the pane, or takes the keys back to it.
    Search,
    ScrollPageUp,
    ScrollPageDown,
    ScrollTop,
    ScrollBottom,
    /// Makes the text of all panes a point larger, until the program ends.
    ZoomIn,
    ZoomOut,
    /// Back to the size of the settings.
    ZoomReset,
    /// Stops the copy of dropped files that runs for the pane.
    TransferCancel,
    /// Forgets which shell the user said is at the far end of the session in
    /// the pane, so that the next drop asks again.
    DropForgetShell,
    WindowNew,
    WindowClose,
    /// Closes every window, which ends the program.
    AppExit,
    MenuOpen,
    SettingsOpen,
    SettingsReload,
    /// Shows what the program is.
    HelpAbout,
}

/// Where [`Command::PaneMove`] takes a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MoveTo {
    /// To that side of its neighbour in that direction.
    Beside(Side),
    /// To the tab after or before this one.
    NextTab,
    PreviousTab,
    NewTab,
    NewWindow,
    /// To a new tab of the window after or before this one.
    NextWindow,
    PreviousWindow,
}

/// What menus, settings and shortcuts need to know about a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Info {
    /// The name in settings and scripts, such as `pane.split:right`.
    pub id: &'static str,
    /// The text of the menu item.
    pub label: &'static str,
    /// The default shortcuts, in the form
    /// [`Chord::parse`](crate::keys::Chord::parse) reads.
    pub defaults: &'static [&'static str],
}

const fn row(
    command: Command,
    id: &'static str,
    label: &'static str,
    defaults: &'static [&'static str],
) -> (Command, Info) {
    (
        command,
        Info {
            id,
            label,
            defaults,
        },
    )
}

use Command as C;

const LEFT: Side = Side::Left;
const RIGHT: Side = Side::Right;
const UP: Side = Side::Up;
const DOWN: Side = Side::Down;

const fn grid(columns: u8, rows: u8) -> Command {
    C::PaneGrid { columns, rows }
}

#[rustfmt::skip]
static TABLE: &[(Command, Info)] = &[
    row(C::WindowNew, "window.new", "New &window", &["Ctrl+Shift+N"]),
    row(C::WindowClose, "window.close", "&Close window", &[]),
    row(C::AppExit, "app.exit", "E&xit", &[]),

    row(C::TabNew, "tab.new", "&New tab", &["Ctrl+Shift+T"]),
    row(C::TabClose, "tab.close", "&Close tab", &["Ctrl+Shift+Q"]),
    row(C::TabNext, "tab.next", "Ne&xt tab", &["Ctrl+Tab", "Ctrl+PageDown"]),
    row(C::TabPrevious, "tab.previous", "Pre&vious tab", &["Ctrl+Shift+Tab", "Ctrl+PageUp"]),
    row(C::TabGo(1), "tab.go:1", "Tab &1", &["Ctrl+Shift+1"]),
    row(C::TabGo(2), "tab.go:2", "Tab &2", &["Ctrl+Shift+2"]),
    row(C::TabGo(3), "tab.go:3", "Tab &3", &["Ctrl+Shift+3"]),
    row(C::TabGo(4), "tab.go:4", "Tab &4", &["Ctrl+Shift+4"]),
    row(C::TabGo(5), "tab.go:5", "Tab &5", &["Ctrl+Shift+5"]),
    row(C::TabGo(6), "tab.go:6", "Tab &6", &["Ctrl+Shift+6"]),
    row(C::TabGo(7), "tab.go:7", "Tab &7", &["Ctrl+Shift+7"]),
    row(C::TabGo(8), "tab.go:8", "Tab &8", &["Ctrl+Shift+8"]),
    row(C::TabGo(9), "tab.go:9", "Tab &9", &["Ctrl+Shift+9"]),
    row(C::TabRename, "tab.rename", "&Rename tab", &["Ctrl+Shift+F2"]),
    row(C::TabBroadcast, "tab.broadcast", "Type in &all panes", &["Ctrl+Shift+A"]),
    row(C::TabColorMenu, "tab.color", "Choose tab co&lour", &[]),
    row(C::TabColor(None), "tab.color:none", "&No colour", &[]),
    row(C::TabColor(Some(Tint::Red)), "tab.color:red", "&Red", &[]),
    row(C::TabColor(Some(Tint::Orange)), "tab.color:orange", "&Orange", &[]),
    row(C::TabColor(Some(Tint::Yellow)), "tab.color:yellow", "&Yellow", &[]),
    row(C::TabColor(Some(Tint::Green)), "tab.color:green", "&Green", &[]),
    row(C::TabColor(Some(Tint::Teal)), "tab.color:teal", "&Teal", &[]),
    row(C::TabColor(Some(Tint::Blue)), "tab.color:blue", "&Blue", &[]),
    row(C::TabColor(Some(Tint::Purple)), "tab.color:purple", "&Purple", &[]),
    row(C::TabColor(Some(Tint::Pink)), "tab.color:pink", "P&ink", &[]),
    row(C::TabColor(Some(Tint::Gray)), "tab.color:gray", "Gr&ay", &[]),

    row(C::PaneSplit(RIGHT), "pane.split:right", "Split &right", &["Ctrl+Shift+E"]),
    row(C::PaneSplit(DOWN), "pane.split:down", "Split &down", &["Ctrl+Shift+O"]),
    row(C::PaneSplit(LEFT), "pane.split:left", "Split &left", &[]),
    row(C::PaneSplit(UP), "pane.split:up", "Split &up", &[]),
    row(C::PaneClose, "pane.close", "&Close pane", &["Ctrl+Shift+W"]),
    row(C::PaneFocus(LEFT), "pane.focus:left", "Focus &left", &["Alt+Left"]),
    row(C::PaneFocus(RIGHT), "pane.focus:right", "Focus &right", &["Alt+Right"]),
    row(C::PaneFocus(UP), "pane.focus:up", "Focus &up", &["Alt+Up"]),
    row(C::PaneFocus(DOWN), "pane.focus:down", "Focus &down", &["Alt+Down"]),
    row(C::PaneResize(LEFT), "pane.resize:left", "Move divider &left", &["Alt+Shift+Left"]),
    row(C::PaneResize(RIGHT), "pane.resize:right", "Move divider &right", &["Alt+Shift+Right"]),
    row(C::PaneResize(UP), "pane.resize:up", "Move divider &up", &["Alt+Shift+Up"]),
    row(C::PaneResize(DOWN), "pane.resize:down", "Move divider &down", &["Alt+Shift+Down"]),
    row(C::PaneSwap(LEFT), "pane.swap:left", "Swap &left", &[]),
    row(C::PaneSwap(RIGHT), "pane.swap:right", "Swap &right", &[]),
    row(C::PaneSwap(UP), "pane.swap:up", "Swap &up", &[]),
    row(C::PaneSwap(DOWN), "pane.swap:down", "Swap &down", &[]),
    row(C::PaneSwapNext, "pane.swap-next", "Swap with &next", &["Ctrl+Shift+S"]),
    row(C::PaneMove(MoveTo::Beside(LEFT)), "pane.move:left", "Move &left", &[]),
    row(C::PaneMove(MoveTo::Beside(RIGHT)), "pane.move:right", "Move &right", &[]),
    row(C::PaneMove(MoveTo::Beside(UP)), "pane.move:up", "Move &up", &[]),
    row(C::PaneMove(MoveTo::Beside(DOWN)), "pane.move:down", "Move &down", &[]),
    row(C::PaneMove(MoveTo::NextTab), "pane.move:next-tab", "Move to ne&xt tab", &[]),
    row(C::PaneMove(MoveTo::PreviousTab), "pane.move:previous-tab", "Move to &previous tab", &[]),
    row(C::PaneMove(MoveTo::NewTab), "pane.move:new-tab", "Move to new &tab", &[]),
    row(C::PaneMove(MoveTo::NewWindow), "pane.move:new-window", "Move to new &window", &[]),
    row(C::PaneMove(MoveTo::NextWindow), "pane.move:next-window", "Move to &next window", &[]),
    row(C::PaneMove(MoveTo::PreviousWindow), "pane.move:previous-window", "Move to pre&vious window", &[]),
    row(C::PaneZoom, "pane.zoom", "&Zoom pane", &["Ctrl+Shift+X"]),
    row(C::PaneEqualize, "pane.equalize", "&Equalize panes", &["Ctrl+Shift+B"]),
    row(grid(2, 1), "pane.grid:2x1", "Grid of 2 &columns", &[]),
    row(grid(1, 2), "pane.grid:1x2", "Grid of 2 &rows", &[]),
    row(grid(2, 2), "pane.grid:2x2", "Grid &2 x 2", &[]),
    row(grid(3, 2), "pane.grid:3x2", "Grid &3 x 2", &[]),
    row(grid(4, 2), "pane.grid:4x2", "Grid &4 x 2", &[]),
    row(C::PaneRename, "pane.rename", "Re&name pane", &["Ctrl+Shift+R"]),
    row(C::PaneColorMenu, "pane.color", "Choose pane col&our", &["Ctrl+Shift+K"]),
    row(C::PaneColor(None), "pane.color:none", "&No colour", &[]),
    row(C::PaneColor(Some(Tint::Red)), "pane.color:red", "&Red", &[]),
    row(C::PaneColor(Some(Tint::Orange)), "pane.color:orange", "&Orange", &[]),
    row(C::PaneColor(Some(Tint::Yellow)), "pane.color:yellow", "&Yellow", &[]),
    row(C::PaneColor(Some(Tint::Green)), "pane.color:green", "&Green", &[]),
    row(C::PaneColor(Some(Tint::Teal)), "pane.color:teal", "&Teal", &[]),
    row(C::PaneColor(Some(Tint::Blue)), "pane.color:blue", "&Blue", &[]),
    row(C::PaneColor(Some(Tint::Purple)), "pane.color:purple", "&Purple", &[]),
    row(C::PaneColor(Some(Tint::Pink)), "pane.color:pink", "P&ink", &[]),
    row(C::PaneColor(Some(Tint::Gray)), "pane.color:gray", "Gr&ay", &[]),
    row(C::PaneAssignJump(Some(1)), "pane.assign-jump:1", "Slot &1", &[]),
    row(C::PaneAssignJump(Some(2)), "pane.assign-jump:2", "Slot &2", &[]),
    row(C::PaneAssignJump(Some(3)), "pane.assign-jump:3", "Slot &3", &[]),
    row(C::PaneAssignJump(Some(4)), "pane.assign-jump:4", "Slot &4", &[]),
    row(C::PaneAssignJump(Some(5)), "pane.assign-jump:5", "Slot &5", &[]),
    row(C::PaneAssignJump(Some(6)), "pane.assign-jump:6", "Slot &6", &[]),
    row(C::PaneAssignJump(Some(7)), "pane.assign-jump:7", "Slot &7", &[]),
    row(C::PaneAssignJump(Some(8)), "pane.assign-jump:8", "Slot &8", &[]),
    row(C::PaneAssignJump(Some(9)), "pane.assign-jump:9", "Slot &9", &[]),
    row(C::PaneAssignJump(None), "pane.assign-jump:none", "&No slot", &[]),
    row(C::PaneJump(1), "pane.jump:1", "Jump to pane &1", &["Alt+1"]),
    row(C::PaneJump(2), "pane.jump:2", "Jump to pane &2", &["Alt+2"]),
    row(C::PaneJump(3), "pane.jump:3", "Jump to pane &3", &["Alt+3"]),
    row(C::PaneJump(4), "pane.jump:4", "Jump to pane &4", &["Alt+4"]),
    row(C::PaneJump(5), "pane.jump:5", "Jump to pane &5", &["Alt+5"]),
    row(C::PaneJump(6), "pane.jump:6", "Jump to pane &6", &["Alt+6"]),
    row(C::PaneJump(7), "pane.jump:7", "Jump to pane &7", &["Alt+7"]),
    row(C::PaneJump(8), "pane.jump:8", "Jump to pane &8", &["Alt+8"]),
    row(C::PaneJump(9), "pane.jump:9", "Jump to pane &9", &["Alt+9"]),

    row(C::PaneNextWaiting, "pane.next-waiting", "Next wa&iting pane", &["Ctrl+Shift+J"]),
    row(C::PaneDismiss, "pane.dismiss-alert", "Dismiss aler&t", &[]),

    row(C::Copy, "copy", "&Copy", &["Ctrl+Shift+C", "Ctrl+Insert"]),
    row(C::Paste, "paste", "&Paste", &["Ctrl+Shift+V", "Shift+Insert"]),
    row(C::Search, "search", "&Find", &["Ctrl+Shift+F"]),
    row(C::ScrollPageUp, "scroll.page-up", "Page &up", &["Shift+PageUp"]),
    row(C::ScrollPageDown, "scroll.page-down", "Page &down", &["Shift+PageDown"]),
    row(C::ScrollTop, "scroll.top", "Scroll to &top", &["Ctrl+Shift+Home"]),
    row(C::ScrollBottom, "scroll.bottom", "Scroll to &bottom", &["Ctrl+Shift+End"]),
    row(C::ZoomIn, "zoom.in", "Zoom &in", &["Ctrl+=", "Ctrl+NumpadAdd"]),
    // Not Ctrl+-: shells and programs undo with it.
    row(C::ZoomOut, "zoom.out", "Zoom &out", &["Ctrl+NumpadSubtract"]),
    row(C::ZoomReset, "zoom.reset", "&Reset zoom", &["Ctrl+0", "Ctrl+Numpad0"]),
    row(C::TransferCancel, "transfer.cancel", "Cancel cop&ying or sending", &[]),
    row(C::DropForgetShell, "drop.forget_shell", "As&k again about the far end", &[]),
    row(C::MenuOpen, "menu.open", "Open &menu", &["Ctrl+Shift+F10"]),
    row(C::SettingsOpen, "settings.open", "&Open settings", &[]),
    row(C::SettingsReload, "settings.reload", "&Reload settings", &[]),
    // The program puts its name into the label.
    row(C::HelpAbout, "help.about", "&About", &[]),
];

/// Every command that has a fixed name, in the order that decides between two
/// bindings of one shortcut.
pub fn table() -> &'static [(Command, Info)] {
    TABLE
}

/// The entry of a command in [`table`]. Commands with an argument that has no
/// row of its own (a `#rrggbb` colour, a grid) have none.
pub fn info(command: Command) -> Option<&'static Info> {
    TABLE
        .iter()
        .find(|(entry, _)| *entry == command)
        .map(|(_, info)| info)
}

/// One entry of a menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    /// Label from [`info`], shortcut text from the bindings, state from
    /// [`state`].
    Command(Command),
    Separator,
    /// A nested menu with its title.
    Submenu(&'static str, &'static [MenuItem]),
}

/// One menu of the menu bar. `&` in a title marks its access key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Menu {
    pub title: &'static str,
    pub items: &'static [MenuItem],
}

use MenuItem::{Command as Item, Separator, Submenu};

const TAB_COLORS: &[MenuItem] = &[
    Item(C::TabColor(Some(Tint::Red))),
    Item(C::TabColor(Some(Tint::Orange))),
    Item(C::TabColor(Some(Tint::Yellow))),
    Item(C::TabColor(Some(Tint::Green))),
    Item(C::TabColor(Some(Tint::Teal))),
    Item(C::TabColor(Some(Tint::Blue))),
    Item(C::TabColor(Some(Tint::Purple))),
    Item(C::TabColor(Some(Tint::Pink))),
    Item(C::TabColor(Some(Tint::Gray))),
    Separator,
    Item(C::TabColor(None)),
];

const PANE_COLORS: &[MenuItem] = &[
    Item(C::PaneColor(Some(Tint::Red))),
    Item(C::PaneColor(Some(Tint::Orange))),
    Item(C::PaneColor(Some(Tint::Yellow))),
    Item(C::PaneColor(Some(Tint::Green))),
    Item(C::PaneColor(Some(Tint::Teal))),
    Item(C::PaneColor(Some(Tint::Blue))),
    Item(C::PaneColor(Some(Tint::Purple))),
    Item(C::PaneColor(Some(Tint::Pink))),
    Item(C::PaneColor(Some(Tint::Gray))),
    Separator,
    Item(C::PaneColor(None)),
];

const GO_TO_TAB: &[MenuItem] = &[
    Item(C::TabGo(1)),
    Item(C::TabGo(2)),
    Item(C::TabGo(3)),
    Item(C::TabGo(4)),
    Item(C::TabGo(5)),
    Item(C::TabGo(6)),
    Item(C::TabGo(7)),
    Item(C::TabGo(8)),
    Item(C::TabGo(9)),
];

const GRIDS: &[MenuItem] = &[
    Item(grid(2, 1)),
    Item(grid(1, 2)),
    Item(grid(2, 2)),
    Item(grid(3, 2)),
    Item(grid(4, 2)),
];

const FOCUS: &[MenuItem] = &[
    Item(C::PaneFocus(LEFT)),
    Item(C::PaneFocus(RIGHT)),
    Item(C::PaneFocus(UP)),
    Item(C::PaneFocus(DOWN)),
];

const RESIZE: &[MenuItem] = &[
    Item(C::PaneResize(LEFT)),
    Item(C::PaneResize(RIGHT)),
    Item(C::PaneResize(UP)),
    Item(C::PaneResize(DOWN)),
];

const SWAP: &[MenuItem] = &[
    Item(C::PaneSwap(LEFT)),
    Item(C::PaneSwap(RIGHT)),
    Item(C::PaneSwap(UP)),
    Item(C::PaneSwap(DOWN)),
    Separator,
    Item(C::PaneSwapNext),
];

const MOVES: &[MenuItem] = &[
    Item(C::PaneMove(MoveTo::Beside(LEFT))),
    Item(C::PaneMove(MoveTo::Beside(RIGHT))),
    Item(C::PaneMove(MoveTo::Beside(UP))),
    Item(C::PaneMove(MoveTo::Beside(DOWN))),
    Separator,
    Item(C::PaneMove(MoveTo::NextTab)),
    Item(C::PaneMove(MoveTo::PreviousTab)),
    Item(C::PaneMove(MoveTo::NewTab)),
    Item(C::PaneMove(MoveTo::NewWindow)),
    Item(C::PaneMove(MoveTo::NextWindow)),
    Item(C::PaneMove(MoveTo::PreviousWindow)),
];

const JUMPS: &[MenuItem] = &[
    Item(C::PaneJump(1)),
    Item(C::PaneJump(2)),
    Item(C::PaneJump(3)),
    Item(C::PaneJump(4)),
    Item(C::PaneJump(5)),
    Item(C::PaneJump(6)),
    Item(C::PaneJump(7)),
    Item(C::PaneJump(8)),
    Item(C::PaneJump(9)),
];

const SLOTS: &[MenuItem] = &[
    Item(C::PaneAssignJump(Some(1))),
    Item(C::PaneAssignJump(Some(2))),
    Item(C::PaneAssignJump(Some(3))),
    Item(C::PaneAssignJump(Some(4))),
    Item(C::PaneAssignJump(Some(5))),
    Item(C::PaneAssignJump(Some(6))),
    Item(C::PaneAssignJump(Some(7))),
    Item(C::PaneAssignJump(Some(8))),
    Item(C::PaneAssignJump(Some(9))),
    Separator,
    Item(C::PaneAssignJump(None)),
];

static MENUS: &[Menu] = &[
    Menu {
        title: "File",
        items: &[
            Item(C::WindowNew),
            Item(C::WindowClose),
            Separator,
            Item(C::SettingsOpen),
            Item(C::SettingsReload),
            Separator,
            Item(C::AppExit),
        ],
    },
    Menu {
        title: "Edit",
        items: &[Item(C::Copy), Item(C::Paste), Separator, Item(C::Search)],
    },
    Menu {
        title: "View",
        items: &[
            Item(C::ZoomIn),
            Item(C::ZoomOut),
            Item(C::ZoomReset),
            Separator,
            Item(C::ScrollPageUp),
            Item(C::ScrollPageDown),
            Item(C::ScrollTop),
            Item(C::ScrollBottom),
        ],
    },
    Menu {
        title: "Tab",
        items: &[
            Item(C::TabNew),
            Item(C::TabClose),
            Item(C::TabRename),
            Submenu("Tab co&lour", TAB_COLORS),
            Item(C::TabBroadcast),
            Separator,
            Item(C::TabNext),
            Item(C::TabPrevious),
            Submenu("&Go to tab", GO_TO_TAB),
        ],
    },
    Menu {
        title: "Pane",
        items: &[
            Item(C::PaneSplit(RIGHT)),
            Item(C::PaneSplit(DOWN)),
            Item(C::PaneSplit(LEFT)),
            Item(C::PaneSplit(UP)),
            Submenu("&Grid", GRIDS),
            Separator,
            Item(C::PaneClose),
            Item(C::PaneZoom),
            Item(C::PaneEqualize),
            Item(C::PaneRename),
            Submenu("Pane col&our", PANE_COLORS),
            Item(C::TransferCancel),
            Item(C::DropForgetShell),
            Separator,
            Submenu("&Focus", FOCUS),
            Submenu("Re&size", RESIZE),
            Submenu("S&wap", SWAP),
            Submenu("&Move", MOVES),
            Separator,
            Submenu("&Jump to pane", JUMPS),
            Submenu("&Assign jump slot", SLOTS),
            Separator,
            Item(C::PaneNextWaiting),
            Item(C::PaneDismiss),
        ],
    },
    Menu {
        title: "Help",
        items: &[Item(C::HelpAbout)],
    },
];

const MOVE_TO_TAB: &[MenuItem] = &[
    Item(C::PaneMove(MoveTo::NextTab)),
    Item(C::PaneMove(MoveTo::PreviousTab)),
];

const TAB_CONTEXT: &[MenuItem] = &[
    Item(C::TabRename),
    Submenu("Tab co&lour", TAB_COLORS),
    Separator,
    Item(C::TabNew),
    Item(C::TabClose),
];

const PANE_CONTEXT: &[MenuItem] = &[
    Item(C::PaneRename),
    Submenu("Pane col&our", PANE_COLORS),
    Separator,
    Item(C::PaneSplit(RIGHT)),
    Item(C::PaneSplit(DOWN)),
    Item(C::PaneZoom),
    Submenu("&Move", MOVE_TO_TAB),
    Separator,
    Item(C::PaneClose),
];

/// The entries of the menu of one tab or of one pane, opened on the tab or on
/// the header of the pane.
pub fn context_menu(for_tab: bool) -> &'static [MenuItem] {
    if for_tab { TAB_CONTEXT } else { PANE_CONTEXT }
}

/// The menu bar, left to right. The native menu is built from this and from
/// nothing else, so a command that is not here is not in the menu.
pub fn menus() -> &'static [Menu] {
    MENUS
}

/// The entries of the menus that choose a colour for a pane and for a tab
/// ([`Command::PaneColorMenu`], [`Command::TabColorMenu`]): the palette and
/// "no colour".
pub fn color_menu(for_tab: bool) -> &'static [MenuItem] {
    if for_tab { TAB_COLORS } else { PANE_COLORS }
}

fn side_name(side: Side) -> &'static str {
    match side {
        Side::Left => "left",
        Side::Right => "right",
        Side::Up => "up",
        Side::Down => "down",
    }
}

fn color_name(color: Option<Tint>) -> String {
    color.map_or_else(|| "none".to_owned(), |tint| tint.to_string())
}

/// `CxR`, each side one digit from 1 to [`MAX_GRID_SIDE`].
fn parse_grid(text: &str) -> Option<Command> {
    let side = |text: &str| match text.as_bytes() {
        &[digit @ b'1'..=b'9'] => Some(digit - b'0').filter(|&n| n <= MAX_GRID_SIDE),
        _ => None,
    };
    let (columns, rows) = text.split_once('x')?;
    Some(grid(side(columns)?, side(rows)?))
}

impl Command {
    /// Reads a name such as `tab.new`, `tab.go:3` or `pane.split:right`: the
    /// command, and after a colon its argument. Names are case sensitive.
    ///
    /// Arguments: a side is `left`, `right`, `up`, `down`; a colour is a
    /// palette name or `#rrggbb`, and `none` takes it away (`pane.color:none`),
    /// while `pane.color` and `tab.color` without an argument open the menu of
    /// colours; a slot is `1` to `9`, and `pane.assign-jump:none` takes it
    /// away; a grid is `pane.grid:2x3`, columns by rows; a move is
    /// `pane.move:left` (and the other sides), `pane.move:next-tab`,
    /// `pane.move:previous-tab`, `pane.move:new-tab`, `pane.move:new-window`,
    /// `pane.move:next-window`, `pane.move:previous-window`.
    pub fn parse(id: &str) -> Result<Self, CommandError> {
        if let Some((command, _)) = TABLE.iter().find(|(_, info)| info.id == id) {
            return Ok(*command);
        }
        let (name, argument) = match id.split_once(':') {
            Some((name, argument)) => (name, Some(argument)),
            None => (id, None),
        };
        // What has no row of its own.
        let free = match (name, argument) {
            ("tab.color", Some(color)) => color.parse().ok().map(|tint| Self::TabColor(Some(tint))),
            ("pane.color", Some(color)) => {
                color.parse().ok().map(|tint| Self::PaneColor(Some(tint)))
            }
            ("pane.grid", Some(size)) => parse_grid(size),
            _ => None,
        };
        if let Some(command) = free {
            return Ok(command);
        }
        let known = name == "pane.grid"
            || TABLE
                .iter()
                .any(|(_, info)| info.id.split(':').next() == Some(name));
        Err(match argument {
            _ if !known => CommandError::Unknown(id.to_owned()),
            None => CommandError::MissingArgument(id.to_owned()),
            Some(_) => CommandError::InvalidArgument(id.to_owned()),
        })
    }

    /// The name [`Command::parse`] reads.
    pub fn id(&self) -> String {
        let fixed = match *self {
            Self::TabNew => "tab.new",
            Self::TabClose => "tab.close",
            Self::TabNext => "tab.next",
            Self::TabPrevious => "tab.previous",
            Self::TabGo(place) => return format!("tab.go:{place}"),
            Self::TabRename => "tab.rename",
            Self::TabBroadcast => "tab.broadcast",
            Self::TabColor(color) => return format!("tab.color:{}", color_name(color)),
            Self::TabColorMenu => "tab.color",
            Self::PaneSplit(side) => return format!("pane.split:{}", side_name(side)),
            Self::PaneClose => "pane.close",
            Self::PaneFocus(side) => return format!("pane.focus:{}", side_name(side)),
            Self::PaneResize(side) => return format!("pane.resize:{}", side_name(side)),
            Self::PaneSwap(side) => return format!("pane.swap:{}", side_name(side)),
            Self::PaneSwapNext => "pane.swap-next",
            Self::PaneMove(MoveTo::Beside(side)) => {
                return format!("pane.move:{}", side_name(side));
            }
            Self::PaneMove(MoveTo::NextTab) => "pane.move:next-tab",
            Self::PaneMove(MoveTo::PreviousTab) => "pane.move:previous-tab",
            Self::PaneMove(MoveTo::NewTab) => "pane.move:new-tab",
            Self::PaneMove(MoveTo::NewWindow) => "pane.move:new-window",
            Self::PaneMove(MoveTo::NextWindow) => "pane.move:next-window",
            Self::PaneMove(MoveTo::PreviousWindow) => "pane.move:previous-window",
            Self::PaneZoom => "pane.zoom",
            Self::PaneEqualize => "pane.equalize",
            Self::PaneGrid { columns, rows } => return format!("pane.grid:{columns}x{rows}"),
            Self::PaneRename => "pane.rename",
            Self::PaneColor(color) => return format!("pane.color:{}", color_name(color)),
            Self::PaneColorMenu => "pane.color",
            Self::PaneAssignJump(Some(slot)) => return format!("pane.assign-jump:{slot}"),
            Self::PaneAssignJump(None) => "pane.assign-jump:none",
            Self::PaneJump(slot) => return format!("pane.jump:{slot}"),
            Self::PaneNextWaiting => "pane.next-waiting",
            Self::PaneDismiss => "pane.dismiss-alert",
            Self::Copy => "copy",
            Self::Paste => "paste",
            Self::Search => "search",
            Self::ScrollPageUp => "scroll.page-up",
            Self::ScrollPageDown => "scroll.page-down",
            Self::ScrollTop => "scroll.top",
            Self::ScrollBottom => "scroll.bottom",
            Self::ZoomIn => "zoom.in",
            Self::ZoomOut => "zoom.out",
            Self::ZoomReset => "zoom.reset",
            Self::TransferCancel => "transfer.cancel",
            Self::DropForgetShell => "drop.forget_shell",
            Self::WindowNew => "window.new",
            Self::WindowClose => "window.close",
            Self::AppExit => "app.exit",
            Self::MenuOpen => "menu.open",
            Self::SettingsOpen => "settings.open",
            Self::SettingsReload => "settings.reload",
            Self::HelpAbout => "help.about",
        };
        fixed.to_owned()
    }
}

/// Why a text is not a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// No command has this name.
    Unknown(String),
    /// The command needs an argument.
    MissingArgument(String),
    /// The command takes no argument, or not this one.
    InvalidArgument(String),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(id) => write!(f, "unknown command '{id}'"),
            Self::MissingArgument(id) => write!(f, "command '{id}' needs an argument"),
            Self::InvalidArgument(id) => write!(f, "invalid argument in command '{id}'"),
        }
    }
}

impl std::error::Error for CommandError {}

/// How a command is to be shown in a menu.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct State {
    /// A disabled command does nothing; a menu shows it greyed out. Where the
    /// key of its shortcut goes then is for the caller to decide.
    pub enabled: bool,
    pub checked: bool,
}

/// The commands that cannot run for want of room on screen, or because the tab
/// a pane would move to is full: the splits, the grids and the moves beside a
/// pane or into another tab. Empty by default. Working out an answer lays a tab
/// out, so the caller adds only those among the commands it is about to ask
/// [`state`] about, by [`can_split`](crate::model::can_split),
/// [`can_grid`](crate::model::can_grid) and
/// [`Workspace::can_move`](crate::model::Workspace::can_move).
///
/// This is for showing a menu. A command the user asks for is better run
/// without it: the command then fails with the reason, which a disabled one
/// cannot give.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoRoom {
    /// One bit for each split and each move that takes room.
    places: u16,
    /// Bit `(rows - 1) * MAX_GRID_SIDE + columns - 1` for each grid.
    grids: u64,
}

const _: () = assert!(MAX_GRID_SIDE as u32 * MAX_GRID_SIDE as u32 <= u64::BITS);

impl NoRoom {
    /// Notes that `command` does not fit. A command that takes no room, and a
    /// grid of a size there is none of, is not noted.
    pub fn add(&mut self, command: Command) {
        let (places, grids) = Self::bits(command);
        self.places |= places;
        self.grids |= grids;
    }

    pub fn contains(&self, command: Command) -> bool {
        let (places, grids) = Self::bits(command);
        self.places & places != 0 || self.grids & grids != 0
    }

    /// The bit of a command in `places` or in `grids`.
    fn bits(command: Command) -> (u16, u64) {
        let side = |side| match side {
            Side::Left => 0,
            Side::Right => 1,
            Side::Up => 2,
            Side::Down => 3,
        };
        let place = match command {
            Command::PaneSplit(to) => side(to),
            Command::PaneMove(MoveTo::Beside(to)) => 4 + side(to),
            Command::PaneMove(MoveTo::NextTab) => 8,
            Command::PaneMove(MoveTo::PreviousTab) => 9,
            Command::PaneGrid { columns, rows } => {
                let sides = 1..=MAX_GRID_SIDE;
                if !sides.contains(&columns) || !sides.contains(&rows) {
                    return (0, 0);
                }
                let bit = (rows - 1) * MAX_GRID_SIDE + (columns - 1);
                return (0, 1 << bit);
            }
            _ => return (0, 0),
        };
        (1 << place, 0)
    }
}

/// What [`state`] decides by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Context {
    /// Tabs of the window.
    pub tabs: usize,
    /// Windows of the process.
    pub windows: usize,
    pub panes_in_tab: usize,
    pub zoomed: bool,
    /// What is typed goes to all panes of the tab.
    pub broadcast: bool,
    /// The focused pane shows the alternate screen, which has no history.
    pub alt_screen: bool,
    /// Dropped files are being copied for the focused pane.
    pub copying: bool,
    /// The focused pane remembers which shell is at the far end of its remote
    /// session.
    pub far_end: bool,
    /// The quick jump slots in use: bit `n` for slot `n`, 1 to 9.
    pub jumps: u16,
    /// The colour of the tab, for the check mark of [`Command::TabColor`].
    pub tab_color: Option<Tint>,
    /// The colour of the focused pane, for [`Command::PaneColor`].
    pub pane_color: Option<Tint>,
    /// The quick jump slot of the focused pane, for
    /// [`Command::PaneAssignJump`].
    pub jump: Option<u8>,
    /// The panes of the whole process. With it, [`state`] applies the limits on
    /// the panes of a tab ([`MAX_PANES_PER_TAB`], counted by
    /// [`panes_in_tab`](Self::panes_in_tab)) and of the process
    /// ([`MAX_PANES`]); without it neither. For menus, like
    /// [`no_room`](Self::no_room).
    pub panes_open: Option<usize>,
    /// What does not fit; see [`NoRoom`] for when to fill it.
    pub no_room: NoRoom,
}

/// Whether the panes `command` opens are more than the tab or the process still
/// take.
fn over_a_limit(command: Command, context: &Context) -> bool {
    let Some(open) = context.panes_open else {
        return false;
    };
    // The new panes, and whether they join the tab.
    let (new, in_tab) = match command {
        Command::PaneSplit(_) => (1, true),
        Command::PaneGrid { columns, rows } => (
            (usize::from(columns) * usize::from(rows)).saturating_sub(1),
            true,
        ),
        Command::TabNew | Command::WindowNew => (1, false),
        _ => return false,
    };
    new > 0
        && (open.saturating_add(new) > MAX_PANES
            || in_tab && context.panes_in_tab.saturating_add(new) > MAX_PANES_PER_TAB)
}

/// Whether a command can do something here, and whether its menu item has a
/// check mark.
///
/// Disabled are the commands that have nothing to do here and, as far as the
/// context tells of it, those that cannot be done for want of room
/// ([`Context::no_room`]) or because of a limit on the panes
/// ([`Context::panes_open`]). Without these two a split of a pane that is too
/// small is enabled and fails when it is run, with a message.
pub fn state(command: Command, context: &Context) -> State {
    let several_tabs = context.tabs > 1;
    let several_panes = context.panes_in_tab > 1;
    let enabled = match command {
        Command::TabNext | Command::TabPrevious => several_tabs,
        Command::TabGo(place) => several_tabs && place > 0 && usize::from(place) <= context.tabs,
        Command::PaneFocus(_)
        | Command::PaneResize(_)
        | Command::PaneSwap(_)
        | Command::PaneSwapNext
        | Command::PaneZoom
        | Command::PaneEqualize
        | Command::TabBroadcast => several_panes,
        Command::PaneMove(MoveTo::Beside(_) | MoveTo::NewTab) => several_panes,
        Command::PaneMove(MoveTo::NextTab | MoveTo::PreviousTab) => several_tabs,
        // The only pane of the only tab is a window of its own already.
        Command::PaneMove(MoveTo::NewWindow) => several_panes || several_tabs,
        // Even the only pane of a window may go; its window closes.
        Command::PaneMove(MoveTo::NextWindow | MoveTo::PreviousWindow) => context.windows > 1,
        Command::PaneJump(slot) => (1..=9).contains(&slot) && context.jumps & (1 << slot) != 0,
        Command::ScrollPageUp
        | Command::ScrollPageDown
        | Command::ScrollTop
        | Command::ScrollBottom => !context.alt_screen,
        Command::TransferCancel => context.copying,
        Command::DropForgetShell => context.far_end,
        Command::TabNew
        | Command::TabClose
        | Command::TabRename
        | Command::TabColor(_)
        | Command::TabColorMenu
        | Command::PaneSplit(_)
        | Command::PaneClose
        | Command::PaneGrid { .. }
        | Command::PaneRename
        | Command::PaneColor(_)
        | Command::PaneColorMenu
        | Command::PaneAssignJump(_)
        | Command::Copy
        | Command::Paste
        | Command::Search
        | Command::WindowNew
        | Command::WindowClose
        | Command::AppExit
        | Command::MenuOpen
        | Command::SettingsOpen
        | Command::SettingsReload
        | Command::HelpAbout
        // At the end of the range they do nothing.
        | Command::ZoomIn
        | Command::ZoomOut
        | Command::ZoomReset
        // With nothing to do they do nothing.
        | Command::PaneNextWaiting
        | Command::PaneDismiss => true,
    };
    let enabled = enabled && !context.no_room.contains(command) && !over_a_limit(command, context);
    let checked = match command {
        Command::PaneZoom => context.zoomed,
        Command::TabBroadcast => context.broadcast,
        Command::TabColor(color) => color == context.tab_color,
        Command::PaneColor(color) => color == context.pane_color,
        Command::PaneAssignJump(slot) => slot == context.jump,
        _ => false,
    };
    State { enabled, checked }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;

    const SIDES: [Side; 4] = [LEFT, RIGHT, UP, DOWN];

    #[test]
    fn every_command_of_the_table_round_trips() {
        let mut commands = HashSet::new();
        let mut ids = HashSet::new();
        for &(command, info) in table() {
            assert_eq!(command.id(), info.id);
            assert_eq!(Command::parse(info.id), Ok(command), "{}", info.id);
            assert_eq!(super::info(command), Some(&info));
            assert!(commands.insert(command), "{} twice", info.id);
            assert!(ids.insert(info.id), "{} twice", info.id);
        }
    }

    #[test]
    fn every_argument_form_round_trips() {
        let mut commands = vec![
            C::TabColorMenu,
            C::PaneColorMenu,
            C::TabColor(None),
            C::PaneColor(None),
            C::TabColor(Some(Tint::Custom(0, 0xAB, 0xFF))),
            C::PaneColor(Some(Tint::Custom(0xD1, 0x34, 0x38))),
            C::PaneAssignJump(None),
            C::PaneMove(MoveTo::NextTab),
            C::PaneMove(MoveTo::PreviousTab),
            C::PaneMove(MoveTo::NewTab),
            C::PaneMove(MoveTo::NewWindow),
            C::PaneMove(MoveTo::NextWindow),
            C::PaneMove(MoveTo::PreviousWindow),
        ];
        for side in SIDES {
            commands.extend([
                C::PaneSplit(side),
                C::PaneFocus(side),
                C::PaneResize(side),
                C::PaneSwap(side),
                C::PaneMove(MoveTo::Beside(side)),
            ]);
        }
        for slot in 1..=9 {
            commands.extend([
                C::TabGo(slot),
                C::PaneJump(slot),
                C::PaneAssignJump(Some(slot)),
            ]);
        }
        for columns in 1..=MAX_GRID_SIDE {
            for rows in 1..=MAX_GRID_SIDE {
                commands.push(grid(columns, rows));
            }
        }
        for name in Tint::names() {
            let tint = name.parse().ok();
            assert!(tint.is_some());
            commands.extend([C::TabColor(tint), C::PaneColor(tint)]);
        }
        for command in commands {
            let id = command.id();
            assert_eq!(Command::parse(&id), Ok(command), "{id}");
        }
        assert_eq!(
            Command::parse("pane.color:#AbCdEf"),
            Ok(C::PaneColor(Some(Tint::Custom(0xAB, 0xCD, 0xEF))))
        );
        assert_eq!(Command::parse("pane.grid:2x3"), Ok(grid(2, 3)));
    }

    #[test]
    fn texts_that_are_no_command_are_told_apart() {
        type Kind = fn(String) -> CommandError;
        let cases: &[(Kind, &[&str])] = &[
            (
                CommandError::Unknown,
                &[
                    "",
                    ":",
                    "tab",
                    "tab.nw",
                    "Tab.new",
                    "tab.new ",
                    " tab.new",
                    "pane.split-right",
                    "nope:1",
                    "tab.go.1",
                ],
            ),
            (
                CommandError::MissingArgument,
                &[
                    "tab.go",
                    "pane.split",
                    "pane.focus",
                    "pane.resize",
                    "pane.swap",
                    "pane.move",
                    "pane.grid",
                    "pane.jump",
                    "pane.assign-jump",
                ],
            ),
            (
                CommandError::InvalidArgument,
                &[
                    "tab.new:",
                    "tab.new:1",
                    "copy:all",
                    "tab.go:",
                    "tab.go:0",
                    "tab.go:10",
                    "tab.go:01",
                    "tab.go:+1",
                    "pane.split:top",
                    "pane.split:Right",
                    "pane.split:right:left",
                    "pane.jump:none",
                    "pane.assign-jump:0",
                    "pane.grid:",
                    "pane.grid:2",
                    "pane.grid:0x2",
                    "pane.grid:9x1",
                    "pane.grid:1x9",
                    "pane.grid:02x2",
                    "pane.grid:2X2",
                    "pane.grid:2x2x2",
                    "pane.grid:-1x2",
                    "pane.grid:999999999999x2",
                    "pane.color:",
                    "pane.color:grey",
                    "pane.color:#12345",
                    "tab.color:#gggggg",
                    "pane.move:next",
                    "pane.swap:next",
                ],
            ),
        ];
        for (kind, texts) in cases {
            for text in *texts {
                assert_eq!(
                    Command::parse(text),
                    Err(kind((*text).to_owned())),
                    "{text:?}"
                );
            }
        }
    }

    /// Every command reachable through the items.
    fn walk(items: &[MenuItem], found: &mut Vec<Command>) {
        for item in items {
            match *item {
                Item(command) => found.push(command),
                Separator => {}
                Submenu(_, items) => walk(items, found),
            }
        }
    }

    #[test]
    fn the_menu_holds_every_command_but_the_menus_themselves() {
        let mut found = Vec::new();
        for menu in menus() {
            walk(menu.items, &mut found);
        }
        let unique: HashSet<_> = found.iter().copied().collect();
        assert_eq!(unique.len(), found.len(), "a command is there twice");
        let absent: Vec<_> = table()
            .iter()
            .filter(|(command, _)| !unique.contains(command))
            .map(|(_, info)| info.id)
            .collect();
        // The colour submenus stand for the first two; the third opens the
        // menu itself.
        assert_eq!(absent, ["tab.color", "pane.color", "menu.open"]);
        assert!(found.iter().all(|&command| info(command).is_some()));
    }

    #[test]
    fn exit_ends_the_file_menu_and_has_no_default_shortcut() {
        let file = menus().iter().find(|menu| menu.title == "File");
        let items = file.expect("a File menu").items;
        assert!(items.ends_with(&[Separator, Item(C::AppExit)]));
        assert_eq!(Command::parse("app.exit"), Ok(Command::AppExit));
        assert!(info(Command::AppExit).expect("a row").defaults.is_empty());
    }

    fn access_key(text: &str) -> char {
        let mut parts = text.split('&');
        parts.next();
        let key = parts.next().and_then(|rest| rest.chars().next());
        assert_eq!(parts.next(), None, "two access keys in {text:?}");
        match key {
            Some(key) => key.to_ascii_lowercase(),
            None => panic!("no access key in {text:?}"),
        }
    }

    fn unique_keys(items: &[MenuItem]) {
        let mut keys = HashMap::new();
        for item in items {
            let text = match *item {
                Item(command) => info(command).map_or("", |info| info.label),
                Separator => continue,
                Submenu(title, items) => {
                    unique_keys(items);
                    title
                }
            };
            if let Some(other) = keys.insert(access_key(text), text) {
                panic!("{other:?} and {text:?} share an access key");
            }
        }
    }

    #[test]
    fn find_stands_in_the_edit_menu_with_its_shortcut() {
        let edit = menus().iter().find(|menu| menu.title == "Edit");
        let items = edit.map(|menu| menu.items).unwrap_or_default();
        assert_eq!(
            items,
            [Item(C::Copy), Item(C::Paste), Separator, Item(C::Search)]
        );
        let info = info(C::Search).expect("in the table");
        assert_eq!((info.id, info.label), ("search", "&Find"));
        assert_eq!(info.defaults, ["Ctrl+Shift+F"]);
        assert_eq!(Command::parse("search"), Ok(C::Search));
    }

    #[test]
    fn access_keys_are_unique_in_each_menu() {
        for menu in menus() {
            // The bar is not opened by Alt and a letter, so it shows none.
            assert!(!menu.title.contains('&'), "{}", menu.title);
            unique_keys(menu.items);
        }
        unique_keys(color_menu(false));
        unique_keys(color_menu(true));
        unique_keys(context_menu(false));
        unique_keys(context_menu(true));
    }

    #[test]
    fn the_colour_menus_hold_the_palette_and_no_colour() {
        for for_tab in [false, true] {
            let mut found = Vec::new();
            walk(color_menu(for_tab), &mut found);
            let wrap = if for_tab { C::TabColor } else { C::PaneColor };
            let mut expected: Vec<_> = Tint::names()
                .iter()
                .map(|name| wrap(name.parse().ok()))
                .collect();
            expected.push(wrap(None));
            assert_eq!(found, expected);
        }
    }

    /// Two windows, two tabs, two panes, nothing special.
    fn busy() -> Context {
        Context {
            windows: 2,
            tabs: 2,
            panes_in_tab: 2,
            jumps: 1 << 3,
            copying: true,
            far_end: true,
            ..Context::default()
        }
    }

    #[test]
    fn cancelling_a_copy_is_enabled_only_while_one_runs() {
        let idle = Context {
            copying: false,
            far_end: false,
            ..busy()
        };
        assert!(!state(C::TransferCancel, &idle).enabled);
        assert!(state(C::TransferCancel, &busy()).enabled);
        assert!(!state(C::DropForgetShell, &idle).enabled);
        assert!(state(C::DropForgetShell, &busy()).enabled);
    }

    fn disabled(context: &Context) -> Vec<String> {
        table()
            .iter()
            .filter(|(command, _)| !state(*command, context).enabled)
            .map(|(_, info)| info.id.to_owned())
            .collect()
    }

    #[test]
    fn what_has_nothing_to_do_is_disabled() {
        let unassigned = [1, 2, 4, 5, 6, 7, 8, 9].map(|n| format!("pane.jump:{n}"));
        let mut expected: Vec<String> = (3..=9).map(|n| format!("tab.go:{n}")).collect();
        expected.extend(unassigned.clone());
        assert_eq!(disabled(&busy()), expected);

        let one_tab = Context { tabs: 1, ..busy() };
        let ids = disabled(&one_tab);
        for id in [
            "tab.next",
            "tab.previous",
            "tab.go:1",
            "pane.move:next-tab",
            "pane.move:previous-tab",
        ] {
            assert!(ids.iter().any(|i| i == id), "{id}");
        }
        assert!(!ids.iter().any(|i| i == "pane.move:new-window"));

        let one_pane = Context {
            panes_in_tab: 1,
            ..busy()
        };
        let ids = disabled(&one_pane);
        for id in [
            "pane.focus:left",
            "pane.resize:up",
            "pane.swap:down",
            "pane.swap-next",
            "pane.zoom",
            "pane.equalize",
            "tab.broadcast",
            "pane.move:right",
            "pane.move:new-tab",
        ] {
            assert!(ids.iter().any(|i| i == id), "{id}");
        }
        for id in ["pane.split:right", "pane.close", "pane.move:new-window"] {
            assert!(!ids.iter().any(|i| i == id), "{id}");
        }

        let alone = Context {
            tabs: 1,
            panes_in_tab: 1,
            ..Context::default()
        };
        assert!(!state(C::PaneMove(MoveTo::NewWindow), &alone).enabled);

        // A move to another window needs one, and nothing else.
        for to in [MoveTo::NextWindow, MoveTo::PreviousWindow] {
            let command = C::PaneMove(to);
            for (windows, enabled) in [(0, false), (1, false), (2, true), (3, true)] {
                let in_busy = Context { windows, ..busy() };
                let in_alone = Context { windows, ..alone };
                assert_eq!(state(command, &in_busy).enabled, enabled, "{windows}");
                assert_eq!(state(command, &in_alone).enabled, enabled, "{windows}");
            }
        }

        let alternate = Context {
            alt_screen: true,
            ..busy()
        };
        for command in [
            C::ScrollPageUp,
            C::ScrollPageDown,
            C::ScrollTop,
            C::ScrollBottom,
        ] {
            assert!(!state(command, &alternate).enabled);
            assert!(state(command, &busy()).enabled);
        }
    }

    /// Every command that takes room, as it is named.
    fn taking_room() -> Vec<Command> {
        let mut all = vec![
            C::PaneMove(MoveTo::NextTab),
            C::PaneMove(MoveTo::PreviousTab),
        ];
        for side in SIDES {
            all.extend([C::PaneSplit(side), C::PaneMove(MoveTo::Beside(side))]);
        }
        for columns in 1..=MAX_GRID_SIDE {
            for rows in 1..=MAX_GRID_SIDE {
                all.push(grid(columns, rows));
            }
        }
        all
    }

    #[test]
    fn what_has_no_room_is_disabled_one_command_at_a_time() {
        let all = taking_room();
        for &refused in &all {
            let mut no_room = NoRoom::default();
            no_room.add(refused);
            let context = Context { no_room, ..busy() };
            for &command in &all {
                assert_eq!(
                    state(command, &context).enabled,
                    command != refused,
                    "{refused:?}: {command:?}"
                );
            }
        }
    }

    #[test]
    fn a_command_that_takes_no_room_is_never_noted() {
        let mut no_room = NoRoom::default();
        for command in [
            C::PaneMove(MoveTo::NewTab),
            C::PaneMove(MoveTo::NewWindow),
            C::PaneMove(MoveTo::NextWindow),
            C::PaneMove(MoveTo::PreviousWindow),
            C::PaneZoom,
            C::PaneResize(LEFT),
            C::TabNew,
            grid(0, 1),
            grid(1, 0),
            grid(9, 1),
            grid(u8::MAX, u8::MAX),
        ] {
            no_room.add(command);
            assert!(!no_room.contains(command), "{command:?}");
        }
        assert_eq!(no_room, NoRoom::default());
    }

    #[test]
    fn a_full_tab_takes_no_split_and_no_grid() {
        let in_tab = |panes_in_tab, panes_open| Context {
            panes_in_tab,
            panes_open,
            ..busy()
        };
        let enabled = |command, context: &Context| state(command, context).enabled;
        let full = in_tab(MAX_PANES_PER_TAB, Some(MAX_PANES_PER_TAB));
        for command in [C::PaneSplit(RIGHT), C::PaneSplit(UP), grid(2, 1)] {
            assert!(!enabled(command, &full), "{command:?}");
        }
        // A grid of one cell adds nothing; a new tab does not add to this one.
        assert!(enabled(grid(1, 1), &full));
        assert!(enabled(C::TabNew, &full));
        assert!(enabled(C::PaneMove(MoveTo::Beside(LEFT)), &full));
        // Room for three more.
        let nearly = in_tab(MAX_PANES_PER_TAB - 3, Some(MAX_PANES_PER_TAB));
        assert!(enabled(grid(2, 2), &nearly));
        assert!(!enabled(grid(3, 2), &nearly));
        assert!(!enabled(grid(u8::MAX, u8::MAX), &nearly));
        // Without the count of the process no limit is applied.
        assert!(enabled(
            C::PaneSplit(RIGHT),
            &in_tab(MAX_PANES_PER_TAB, None)
        ));
    }

    #[test]
    fn a_full_process_takes_no_new_pane_anywhere() {
        let with = |panes_open| Context {
            panes_open: Some(panes_open),
            ..busy()
        };
        let enabled = |command, open| state(command, &with(open)).enabled;
        for command in [C::TabNew, C::WindowNew, C::PaneSplit(DOWN), grid(2, 1)] {
            assert!(enabled(command, MAX_PANES - 1), "{command:?}");
            assert!(!enabled(command, MAX_PANES), "{command:?}");
            assert!(!enabled(command, usize::MAX), "{command:?}");
        }
        assert!(!enabled(grid(2, 2), MAX_PANES - 2));
        // What opens nothing goes on.
        for command in [C::PaneClose, C::PaneZoom, C::PaneMove(MoveTo::NewTab)] {
            assert!(enabled(command, MAX_PANES), "{command:?}");
        }
    }

    #[test]
    fn a_divider_can_be_moved_and_equalized_under_a_zoom() {
        let zoomed = Context {
            zoomed: true,
            ..busy()
        };
        let alone = Context {
            panes_in_tab: 1,
            ..busy()
        };
        let mut commands = SIDES.map(C::PaneResize).to_vec();
        commands.push(C::PaneEqualize);
        for command in commands {
            assert!(state(command, &zoomed).enabled, "{command:?}");
            assert!(!state(command, &alone).enabled, "{command:?}");
        }
    }

    #[test]
    fn out_of_range_numbers_are_disabled_without_a_panic() {
        let context = Context {
            jumps: u16::MAX,
            tabs: usize::MAX,
            ..Context::default()
        };
        for number in [0, 10, 15, 16, 200, u8::MAX] {
            assert!(!state(C::PaneJump(number), &context).enabled, "{number}");
        }
        assert!(!state(C::TabGo(0), &context).enabled);
    }

    #[test]
    fn check_marks_follow_the_context() {
        let context = Context {
            zoomed: true,
            broadcast: true,
            tab_color: Some(Tint::Blue),
            pane_color: None,
            jump: Some(3),
            ..busy()
        };
        let checked: Vec<_> = table()
            .iter()
            .filter(|(command, _)| state(*command, &context).checked)
            .map(|(_, info)| info.id)
            .collect();
        assert_eq!(
            checked,
            [
                "tab.broadcast",
                "tab.color:blue",
                "pane.zoom",
                "pane.color:none",
                "pane.assign-jump:3"
            ]
        );
    }
}
