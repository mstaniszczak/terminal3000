//! The chrome around the panes: the tab bar, the pane headers and the dock, and
//! the zones that stand in for a pane while files are dragged over it, each drawn
//! as the picture of a [`PaneFrame`] without cells, what the mouse hits, and the
//! colours. Pure functions, tested without a window: the interface font is
//! given as a [`Measure`].

mod alert;
mod colors;
mod dock;
mod drop_zones;
mod find;
mod header;
mod hint;
mod hit;
mod place;
mod tabs;
mod text;

use std::ops::Range;

use t3k_core::model::{Axis, PaneId, Solved, SplitId, TabId, Tint};

pub use alert::AlertMark;
#[expect(unused_imports, reason = "the application has no dock yet")]
pub use dock::{DockHit, DockKind, DockLayout, DockLook, DockRow, dock_width, draw_dock};
pub use drop_zones::{Offer, TOO_SMALL, Zone, Zones, deceives};
pub use find::{
    FindHit, FindLook, bar_rect, covered_rows, draw_find, rows_under, stands_at_bottom,
};
pub use hint::{Hint, sentence as no_copy_sentence};
pub use place::Scale;

use super::picture::{Item, Measure};
use super::{PaneFrame, PixelRect, Rgb};
use text::Canvas;

/// The tab bar and the headers without the focus or a tint.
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
/// A tab or button under the pointer, and its text.
const HOVER_BG: Rgb = 0x28_28_31;
const HOVER_FG: Rgb = 0xD6_D6_DE;
/// The line between two tabs that have no shape of their own.
const SEPARATOR_FG: Rgb = 0x4A_4A_56;
/// The marks for unseen output and for attention.
const UNSEEN_FG: Rgb = super::ACCENT;
const ATTENTION_FG: Rgb = 0xF0_B4_3D;
/// The mark of a turn that ended in an error, and of one whose answer has not
/// been looked at.
const FAILED_FG: Rgb = 0xFF_7B_72;
const DONE_FG: Rgb = 0x6C_CB_5F;
/// The mark of a tab that types into all its panes: on no tab or header of any
/// tint, as it has its own box.
const BROADCAST_BG: Rgb = 0xC4_2B_1C;
const BROADCAST_FG: Rgb = 0xFF_FF_FF;
/// The field of a name being typed, and its caret.
const EDIT_BG: Rgb = 0x00_00_00;
const EDIT_FG: Rgb = 0xFF_FF_FF;
/// Behind the selected text of a field.
const SELECTED_BG: Rgb = 0x26_4F_78;

/// What the tab bar shows of one tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabLook<'a> {
    pub id: TabId,
    pub label: &'a str,
    pub color: Option<Rgb>,
    pub active: bool,
    /// Output arrived since the tab was last shown.
    pub unseen: bool,
    /// What the alerts of its panes say. A title that wants the user is bold
    /// and coloured.
    pub alert: AlertMark,
    /// The other phase of a blinking tab: bold in the colour of the text, the
    /// mark without its box. The caller blinks it by drawing with this set and
    /// cleared in turn.
    pub dimmed: bool,
    /// Marked with a Z.
    pub zoomed: bool,
    /// Types into all its panes: marked with `ALL`.
    pub broadcast: bool,
}

/// What the header of a pane shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderLook<'a> {
    pub label: &'a str,
    pub color: Option<Rgb>,
    pub focused: bool,
    /// The quick jump slot.
    pub jump: Option<u8>,
    /// What the alerts of the pane say: bold with a `!` where it wants the
    /// user, or a dot. A header does not blink.
    pub alert: AlertMark,
    /// Marked with a Z.
    pub zoomed: bool,
    /// Gets what is typed into any pane of its tab: marked with `ALL`.
    pub broadcast: bool,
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
    /// The bytes of `text` before the caret.
    pub caret: usize,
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
    /// What is under the pointer. It changes how things look, never where they
    /// are.
    pub hover: Option<TabHit>,
}

/// Where the chrome of one window is, beside what [`Solved`] says about the
/// panes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChromeLayout {
    /// Where the tab bar is; empty when there is none.
    pub tab_bar: PixelRect,
    pub scale: Scale,
    /// The size of a cell, which tells which pixels of a pane no cell covers.
    pub cell_width: u32,
    pub cell_height: u32,
    /// The columns of pixels of the bar and what they are, in order and all of
    /// them, as [`draw_tabs`] filled them.
    pub tabs: Vec<(Range<u32>, TabHit)>,
    /// The first tab shown; see [`draw_tabs`].
    pub first: usize,
    /// What the bar says, in words and signs.
    pub bar_text: String,
}

/// What pictures are made with.
pub struct Brush<'a> {
    pub font: &'a mut dyn Measure,
    /// Memory for the picture being composed, kept from one to the next.
    pub scratch: &'a mut Vec<Item>,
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

/// Makes the picture of the tab bar in `frame` and marks it if it differs from
/// the one before. `layout` gives the bar its scale and learns where each thing
/// that can be clicked is and what the bar says.
///
/// Tabs shrink down to 72 pixels at 96 DPI; past that the bar scrolls and shows
/// arrows. [`ChromeLayout::first`] is the index of the first tab shown. The
/// window owns it: a click on an arrow changes it by one, and [`reveal_tab`]
/// moves it when the active tab changes. This function only limits it to what
/// makes sense (no empty room at the end while tabs are hidden at the start) and
/// never moves it to follow the active tab, or the arrows would not work.
pub fn draw_tabs(
    frame: &mut PaneFrame,
    look: &TabBarLook<'_>,
    layout: &mut ChromeLayout,
    brush: &mut Brush<'_>,
) {
    brush.scratch.clear();
    layout.bar_text.clear();
    let mut canvas = Canvas {
        items: brush.scratch,
        font: brush.font,
        scale: layout.scale,
        words: &mut layout.bar_text,
    };
    let size = (frame.rect.width, frame.rect.height);
    tabs::draw(&mut canvas, size, look, &mut layout.first, &mut layout.tabs);
    text::show(frame, brush.scratch);
}

/// Moves `first` just far enough that the active tab of `look` is shown whole
/// in a bar `width` pixels wide. Called when another tab becomes active, and
/// when the bar gets narrower.
pub fn reveal_tab(look: &TabBarLook<'_>, width: u32, scale: Scale, first: &mut usize) {
    tabs::reveal(look, width, scale, first);
}

/// Makes the picture of the header of a pane in `frame` and marks it if it
/// differs from the one before. `words` is replaced with what it says.
pub fn draw_header(
    frame: &mut PaneFrame,
    look: &HeaderLook<'_>,
    edit: Option<&EditLook<'_>>,
    scale: Scale,
    words: &mut String,
    brush: &mut Brush<'_>,
) {
    brush.scratch.clear();
    words.clear();
    let mut canvas = Canvas {
        items: brush.scratch,
        font: brush.font,
        scale,
        words,
    };
    let size = (frame.rect.width, frame.rect.height);
    header::draw(&mut canvas, size, look, edit);
    text::show(frame, brush.scratch);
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

/// Black or white, whichever reads better on `color`.
pub fn black_or_white(color: Rgb) -> Rgb {
    colors::black_or_white(color)
}

/// The grey that stands out most from both colours.
pub fn grey_apart_from(one: Rgb, other: Rgb) -> Rgb {
    colors::grey_apart_from(one, other)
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

/// The cells `text` takes in a grid: wide characters two, combining marks,
/// controls and direction marks none.
pub fn text_cells(text: &str) -> u16 {
    u16::try_from(text::cells(text)).unwrap_or(u16::MAX)
}

/// The rectangle of the tab bar: across the top of the client area.
pub fn tab_bar_rect(client: (u32, u32), scale: Scale) -> PixelRect {
    place::tab_bar_rect(client, scale)
}

/// What is left of the client area for [`solve`](t3k_core::model::solve) below
/// `tab_bar` (an empty one for no bar), whose lower edge is a line of its own.
pub fn pane_area(client: (u32, u32), tab_bar: PixelRect) -> PixelRect {
    place::pane_area(client, tab_bar)
}

/// A frame without cells for a tab bar or a header at `rect`.
pub fn chrome_frame(rect: PixelRect) -> PaneFrame {
    PaneFrame::new(rect, 0, 0, BAR_BG)
}

/// The `slack` of [`hit_test`] at this DPI: 1 pixel at 96.
pub fn divider_slack(dpi: u32) -> u32 {
    place::divider_slack(dpi)
}
