//! The chrome around the panes: the tab bar and the pane headers, each drawn as
//! a [`PaneFrame`] of one row, what the mouse hits, and the colours. Pure
//! functions, tested without a window.

mod colors;
mod header;
mod hit;
mod place;
mod tabs;
mod text;

use std::ops::Range;

use t3k_core::model::{Axis, PaneId, Solved, SplitId, TabId, Tint};

use super::geometry::CellMetrics;
use super::{PaneFrame, PixelRect, Rgb};

/// The tab bar, its tabs and the headers without the focus or a tint, and the
/// margin of the bar.
pub const BAR_BG: Rgb = 0x1C_1C_22;
/// The buttons of the tab bar, and the text of what has no focus and no tint.
const BAR_FG: Rgb = 0x9D_9D_A9;
/// An arrow that has nothing to scroll to.
const BAR_FG_OFF: Rgb = 0x6C_6C_78;
/// The active tab and the header of the focused pane, with no tint, and their
/// text.
const ACTIVE_BG: Rgb = 0x34_34_40;
const ACTIVE_FG: Rgb = 0xFF_FF_FF;
/// The text of a tinted tab or header without the focus.
const TINT_FG: Rgb = 0xC0_C0_CA;
/// The line between two tabs that are not active.
const SEPARATOR_FG: Rgb = 0x4A_4A_56;
/// The marks for unseen output and for attention.
const UNSEEN_FG: Rgb = super::ACCENT;
const ATTENTION_FG: Rgb = 0xF0_B4_3D;
/// Left edge of what has the focus.
const MARKER_GLYPH: char = '▎';
/// The field of a name being typed, and its caret.
const EDIT_BG: Rgb = 0x00_00_00;
const EDIT_FG: Rgb = 0xFF_FF_FF;

/// What the tab bar shows of one tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabLook<'a> {
    pub id: TabId,
    pub label: &'a str,
    pub color: Option<Rgb>,
    pub active: bool,
    /// Output arrived since the tab was last shown.
    pub unseen: bool,
    /// A pane wants the user (alerts): bold, blinking. The caller blinks it by
    /// drawing with this set and cleared in turn.
    pub attention: bool,
    /// Marked `[Z]`.
    pub zoomed: bool,
}

/// What the header of a pane shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderLook<'a> {
    pub label: &'a str,
    pub color: Option<Rgb>,
    pub focused: bool,
    /// The quick jump slot.
    pub jump: Option<u8>,
    /// Bold with a `!`; blinked like [`TabLook::attention`].
    pub attention: bool,
    /// Marked `[Z]`.
    pub zoomed: bool,
}

/// What a click on the tab bar means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabHit {
    Tab(TabId),
    Close(TabId),
    New,
    /// The arrows of a bar with more tabs than fit.
    ScrollLeft,
    ScrollRight,
    /// The button that opens the menu when the menu bar is hidden.
    Menu,
    /// The bar beside the tabs.
    Empty,
}

/// A name being typed in place of the label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditLook<'a> {
    pub text: &'a str,
    /// The cells of `text` before the caret, as [`text_cells`] counts them.
    pub caret: u16,
}

/// Everything the tab bar shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabBarLook<'a> {
    /// In the order of the bar.
    pub tabs: &'a [TabLook<'a>],
    /// Stands in for the label of the active tab while it is being renamed.
    pub edit: Option<EditLook<'a>>,
    /// Shows the button that opens the menu ([`TabHit::Menu`]): the menu bar is
    /// hidden.
    pub menu_button: bool,
}

/// Where the chrome of one window is, beside what [`Solved`] says about the
/// panes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChromeLayout {
    /// The row of the tab bar; empty when there is none.
    pub tab_bar: PixelRect,
    /// The width of a cell, which turns a pixel into a column of the bar.
    pub cell_width: u32,
    /// Its height: with the width it tells which pixels of a pane no cell
    /// covers.
    pub cell_height: u32,
    /// The columns of the bar and what they are, as [`draw_tabs`] filled them.
    pub tabs: Vec<(Range<u16>, TabHit)>,
    /// The first tab shown; see [`draw_tabs`].
    pub first: usize,
}

/// What is under the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Tabs(TabHit),
    Header(PaneId),
    Divider {
        split: SplitId,
        index: usize,
        axis: Axis,
    },
    Pane(PaneId),
    Nothing,
}

/// Writes the tab bar into `frame`, which is one row, and marks what changed.
/// `hits` is replaced with the columns of each thing that can be clicked; they
/// cover the whole row in order.
///
/// Tabs shrink down to 8 columns; past that the bar scrolls and shows `‹` and
/// `›`. `first` is the index of the first tab shown. The window owns it: a
/// click on an arrow changes it by one, and [`reveal_tab`] moves it when the
/// active tab changes. This function only limits it to what makes sense (no
/// empty room at the end while tabs are hidden at the start) and never moves
/// it to follow the active tab, or the arrows would not work.
///
/// While a name is typed the frame's cursor is the caret. A bar that looks the
/// same as before is left undamaged; nothing is allocated once `hits` has grown
/// to the size the bar needs.
pub fn draw_tabs(
    frame: &mut PaneFrame,
    look: &TabBarLook<'_>,
    first: &mut usize,
    hits: &mut Vec<(Range<u16>, TabHit)>,
) {
    tabs::draw(frame, look, first, hits);
}

/// Moves `first` just far enough that the active tab of `look` is shown whole
/// in a bar of `columns` cells. Called when another tab becomes active, and
/// when the bar gets narrower.
pub fn reveal_tab(look: &TabBarLook<'_>, columns: u16, first: &mut usize) {
    tabs::reveal(look, columns, first);
}

/// Writes the header of a pane into `frame`, which is one row, and marks what
/// changed. The frame's background becomes the colour of the header, and its
/// cursor the caret while a name is typed.
pub fn draw_header(frame: &mut PaneFrame, look: &HeaderLook<'_>, edit: Option<&EditLook<'_>>) {
    header::draw(frame, look, edit);
}

/// What is at a point of the client area. A divider is hit on its line, up to
/// `slack` pixels to either side of it, and in what a pane or header that ends
/// at it has left past its last whole cell; the tab bar comes before it.
pub fn hit_test(chrome: &ChromeLayout, solved: &Solved, x: i32, y: i32, slack: u32) -> Hit {
    hit::test(chrome, solved, x, y, slack)
}

/// The default background of a pane of this colour: `paper` mixed 12 % towards
/// `tint`. The screen of a pane gets its tint through
/// [`Screen::set_tint`](super::terminal::Screen::set_tint).
pub fn tinted_paper(paper: Rgb, tint: Rgb) -> Rgb {
    colors::tinted_paper(paper, tint)
}

/// The background and the text colour of a header or tab, `focused` for the
/// header of the focused pane and for the active tab. A tint colours the
/// background, strongly with the focus and faintly without; the text stays
/// readable on any colour.
pub fn header_colors(color: Option<Rgb>, focused: bool) -> (Rgb, Rgb) {
    colors::header_colors(color, focused)
}

/// A colour of the model as the renderer takes it.
pub fn tint_rgb(tint: Tint) -> Rgb {
    let (red, green, blue) = tint.rgb();
    u32::from_be_bytes([0, red, green, blue])
}

/// The cells `text` takes in the chrome, for [`EditLook::caret`]: wide
/// characters two, combining marks, controls and direction marks none.
pub fn text_cells(text: &str) -> u16 {
    u16::try_from(text::cells(text)).unwrap_or(u16::MAX)
}

/// The rectangle of the tab bar: one cell high, across the client area.
pub fn tab_bar_rect(client: (u32, u32), cell: CellMetrics) -> PixelRect {
    place::tab_bar_rect(client, cell)
}

/// What is left of the client area for [`solve`](t3k_core::model::solve) below
/// `tab_bar` (an empty one for no bar). A line of `line` pixels separates the
/// two; `framed` says that the layout brings it along, which `solve` does when
/// it places more than one pane.
pub fn pane_area(client: (u32, u32), tab_bar: PixelRect, line: u32, framed: bool) -> PixelRect {
    place::pane_area(client, tab_bar, line, framed)
}

/// A frame of one row for a tab bar or a header at `rect`. What is right of the
/// last whole cell is margin.
pub fn chrome_frame(rect: PixelRect, cell_width: u32) -> PaneFrame {
    place::chrome_frame(rect, cell_width)
}

/// Moves a chrome frame to `rect`. It is replaced by a blank one, to be drawn
/// again, only when the number of its columns changes.
pub fn fit_chrome_frame(frame: &mut PaneFrame, rect: PixelRect, cell_width: u32) {
    place::fit_chrome_frame(frame, rect, cell_width);
}

/// The `slack` of [`hit_test`] at this DPI: 1 pixel at 96.
pub fn divider_slack(dpi: u32) -> u32 {
    place::divider_slack(dpi)
}
