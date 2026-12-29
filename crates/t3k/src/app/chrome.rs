//! The chrome of one window: the frame of the tab bar, those of the pane
//! headers and of the search bars, where they are, what they say and when they
//! are written anew.
//!
//! The layout places them ([`ChromeView::place`]), whatever changes what they
//! say marks them ([`ChromeView::mark`]), and the loop writes them before the
//! next frame ([`ChromeView::draw`]). A frame that still says the same stays
//! undamaged and costs no frame on screen, and nothing is done while nothing is
//! marked. What the pointer is over is answered from what was written last.
//!
//! Plain values and frames: tested without a window or a shell.

use std::ffi::OsStr;
use std::ops::Range;
use std::path::{Component, Path};
use std::time::Instant;

use t3k_core::alerts::Status;
use t3k_core::model::{PaneId, Solved, Tab, TabId, Window, Workspace};

use super::attention::{mark_of, tab_alert};
use super::title::is_direction_control;
use crate::frame::chrome::{
    self, AlertMark, Brush, ChromeLayout, EditLook, FindHit, FindLook, HeaderLook, Hit, Scale,
    TabBarLook, TabHit, TabLook, tint_rgb,
};
use crate::frame::pacing::Throttle;
use crate::frame::picture::{Item, Measure};
use crate::frame::{Frames, PaneFrame, PixelRect};

/// [`PaneFrame::key`] of the tab bar. The frame of a pane has the identifier of
/// its pane, which is never zero.
const BAR_KEY: u32 = 0;
/// Set in the key of the header of a pane, beside the identifier of the pane:
/// identifiers count up from 1 and do not come near it.
const HEADER_KEY: u32 = 1 << 31;
/// Set likewise in the key of the frame that stands in for a pane while files
/// are dragged over it.
pub(super) const DROP_KEY: u32 = 1 << 30;
/// Set likewise in the key of the search bar of a pane.
const FIND_KEY: u32 = 1 << 29;

/// The label of a pane without a name, a title or a program with a name.
const FALLBACK_LABEL: &str = "shell";

/// What the chrome shows of a pane besides what the model says about it.
#[derive(Debug, Clone, Copy, Default)]
pub struct PaneFacts<'a> {
    /// The title its program set.
    pub title: Option<&'a str>,
    /// The program that runs in it.
    pub program: Option<&'a Path>,
    /// It printed while it was not shown.
    pub unseen: bool,
    /// What the alerts of Claude Code say of it.
    pub alert: Status,
}

/// What the chrome shows that comes from neither the model nor the panes.
#[derive(Debug, Clone, Copy, Default)]
pub struct Overlay<'a> {
    /// The name being typed in place of the label of the active tab.
    pub tab_edit: Option<EditLook<'a>>,
    /// The name being typed in the header of a pane.
    pub header_edit: Option<(PaneId, EditLook<'a>)>,
    /// The focused pane while the window is the active one: it is looked at,
    /// so that it does not make its tab blink.
    pub watched: Option<PaneId>,
    /// Tabs that want the user blink.
    pub blink: bool,
    /// They are in the dimmed phase of it.
    pub dimmed: bool,
    /// The search bars of the shown panes.
    pub finds: &'a [FindSpot<'a>],
}

/// The search bar of one shown pane, as it is to be.
#[derive(Debug, Clone, Copy)]
pub struct FindSpot<'a> {
    pub pane: PaneId,
    /// The place of the pane among the shown ones.
    pub place: usize,
    pub rect: PixelRect,
    pub look: FindLook<'a>,
}

/// The search bar of one shown pane, as it was written last.
#[derive(Debug)]
pub struct Find {
    pane: PaneId,
    place: usize,
    frame: PaneFrame,
    /// What its columns of pixels are.
    hits: Vec<(Range<u32>, FindHit)>,
    /// What it says, in words and signs.
    text: String,
}

/// The part of a title that can be seen.
fn visible(text: &str) -> &str {
    text.trim_matches(|ch: char| {
        ch.is_whitespace() || ch.is_control() || is_direction_control(ch) || is_zero_width(ch)
    })
}

/// Characters that take no room and show nothing.
fn is_zero_width(ch: char) -> bool {
    matches!(ch, '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}')
}

/// Whether the title is nothing but the path of the program of the pane, which
/// is what a console has for a title until its program sets one. The file can
/// be reached by another path than the one it was started by, as with an app
/// execution alias, so any full path to a file of that name counts.
fn is_program_path(title: &str, program: Option<&Path>) -> bool {
    let Some(program) = program else {
        return false;
    };
    let title = Path::new(visible(title));
    let same = |a: Option<&OsStr>, b: Option<&OsStr>| {
        a.zip(b).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
    };
    let named = same(title.file_name(), program.file_name())
        // A program that was named without its extension.
        || (program.extension().is_none()
            && same(title.extension(), Some(OsStr::new("exe")))
            && same(title.file_stem(), program.file_name()));
    // No name of a file or folder has a colon: one further on is the start of
    // another path, as in the title of a command that is given one.
    let one_path = title.components().all(
        |part| !matches!(part, Component::Normal(name) if name.to_string_lossy().contains(':')),
    );
    title.is_absolute() && named && one_path
}

/// What a window says of its focused pane: the title of the program, or the
/// name of the program until it has set one.
pub(super) fn window_words<'a>(title: Option<&'a str>, program: &'a Path) -> Option<&'a str> {
    title
        .filter(|title| !is_program_path(title, Some(program)))
        .filter(|title| !visible(title).is_empty())
        .or_else(|| program.file_stem()?.to_str())
}

/// What a tab or header says: the name the user gave, else the title of the
/// program, else the name of the program.
pub(super) fn label<'a>(name: Option<&'a str>, facts: &PaneFacts<'a>) -> &'a str {
    let title = facts
        .title
        .filter(|title| !is_program_path(title, facts.program));
    name.into_iter()
        .chain(title)
        .map(visible)
        .find(|text| !text.is_empty())
        .or_else(|| facts.program?.file_stem()?.to_str())
        .unwrap_or(FALLBACK_LABEL)
}

/// The header of one shown pane.
#[derive(Debug)]
pub struct Header {
    pane: PaneId,
    frame: PaneFrame,
    /// What it says, in words and signs.
    text: String,
}

impl AsRef<PaneFrame> for Header {
    fn as_ref(&self) -> &PaneFrame {
        &self.frame
    }
}

impl AsMut<PaneFrame> for Header {
    fn as_mut(&mut self) -> &mut PaneFrame {
        &mut self.frame
    }
}

/// Everything a window shows, as the renderer takes it: the tab bar, the
/// headers and the screens of the shown panes. It only borrows them.
pub struct Shown<'a, P> {
    bar: Option<&'a mut PaneFrame>,
    headers: &'a mut [Header],
    panes: &'a mut [P],
    /// The search bars, which lie over their panes.
    finds: &'a mut [Find],
    /// A frame that stands in for that of the pane at this place.
    cover: Option<(usize, &'a mut PaneFrame)>,
    /// A frame over all the others.
    top: Option<&'a mut PaneFrame>,
}

impl<'a, P> Shown<'a, P> {
    /// Shows `frame` in place of the pane at a place among the shown ones.
    pub fn covered(mut self, cover: Option<(usize, &'a mut PaneFrame)>) -> Self {
        // The bar of the covered pane is out of sight with it.
        let finds = std::mem::take(&mut self.finds);
        let hidden = cover
            .as_ref()
            .and_then(|(place, _)| finds.iter().position(|find| find.place == *place));
        self.finds = match hidden {
            Some(hidden) => {
                let last = finds.len() - 1;
                finds.swap(hidden, last);
                &mut finds[..last]
            }
            None => finds,
        };
        self.cover = cover;
        self
    }

    /// Shows `frame` over everything else. Frames are redrawn one by one, so
    /// while there is one every frame of the window has to be drawn whole.
    pub fn topped(mut self, frame: Option<&'a mut PaneFrame>) -> Self {
        self.top = frame;
        self
    }
}

impl<P: AsRef<PaneFrame> + AsMut<PaneFrame>> Frames for Shown<'_, P> {
    fn len(&self) -> usize {
        usize::from(self.bar.is_some())
            + self.headers.len()
            + self.panes.len()
            + self.finds.len()
            + usize::from(self.top.is_some())
    }

    fn frame(&self, index: usize) -> &PaneFrame {
        if let Some(top) = &self.top
            && index + 1 == self.len()
        {
            return top;
        }
        let index = match &self.bar {
            Some(bar) if index == 0 => return bar,
            Some(_) => index - 1,
            None => index,
        };
        match index.checked_sub(self.headers.len()) {
            Some(pane) if pane >= self.panes.len() => &self.finds[pane - self.panes.len()].frame,
            Some(pane) => match &self.cover {
                Some((place, cover)) if *place == pane => cover,
                _ => self.panes[pane].as_ref(),
            },
            None => &self.headers[index].frame,
        }
    }

    fn frame_mut(&mut self, index: usize) -> &mut PaneFrame {
        let last = index + 1 == self.len();
        if let Some(top) = &mut self.top
            && last
        {
            return top;
        }
        let index = match &mut self.bar {
            Some(bar) if index == 0 => return bar,
            Some(_) => index - 1,
            None => index,
        };
        match index.checked_sub(self.headers.len()) {
            Some(pane) if pane >= self.panes.len() => {
                &mut self.finds[pane - self.panes.len()].frame
            }
            Some(pane) => match &mut self.cover {
                Some((place, cover)) if *place == pane => cover,
                _ => self.panes[pane].as_mut(),
            },
            None => &mut self.headers[index].frame,
        }
    }
}

/// The chrome of one window.
pub struct ChromeView {
    /// Where the tab bar is, empty without one, and what its columns are.
    layout: ChromeLayout,
    bar: PaneFrame,
    /// Those of the shown panes that have one, in reading order.
    headers: Vec<Header>,
    /// The search bars of the shown panes that have one.
    finds: Vec<Find>,
    /// The active tab, the number of tabs, the width of the bar and the scale
    /// of its lengths when the active tab was last brought into view.
    revealed: Option<(TabId, usize, u32, Scale)>,
    /// The bar has the button that opens the menu.
    menu_button: bool,
    /// The part of the bar that is highlighted, being under the pointer.
    hover: Option<TabHit>,
    /// Memory for the pictures.
    scratch: Vec<Item>,
    /// The frames do not say what they should.
    dirty: bool,
    /// Only the bar does not, being in another phase of its blinking.
    bar_dirty: bool,
    /// A tab in view blinks, as the bar was written last, and the phase it was
    /// written in.
    blinks: bool,
    dimmed: bool,
    titles: Throttle,
}

impl Default for ChromeView {
    fn default() -> Self {
        Self {
            layout: ChromeLayout::default(),
            bar: chrome::chrome_frame(PixelRect::default()),
            headers: Vec::new(),
            finds: Vec::new(),
            revealed: None,
            menu_button: false,
            hover: None,
            scratch: Vec::new(),
            dirty: false,
            bar_dirty: false,
            blinks: false,
            dimmed: false,
            titles: Throttle::default(),
        }
    }
}

impl ChromeView {
    /// Takes over where the chrome is after a layout: the tab bar at `tab_bar`,
    /// empty for none, and a header wherever `solved` has one. They are to be
    /// written anew.
    pub fn place(&mut self, tab_bar: PixelRect, cell: (u32, u32), scale: Scale, solved: &Solved) {
        self.layout.scale = scale;
        let (cell_width, cell_height) = cell;
        self.layout.tab_bar = tab_bar;
        self.layout.cell_width = cell_width;
        self.layout.cell_height = cell_height;
        if tab_bar.height == 0 {
            self.layout.tabs.clear();
            self.revealed = None;
            self.hover = None;
            (self.blinks, self.dimmed) = (false, false);
        } else {
            self.bar.rect = tab_bar;
            self.bar.key = BAR_KEY;
        }
        let mut count = 0;
        for spot in &solved.panes {
            let Some(rect) = spot.header else {
                continue;
            };
            if count == self.headers.len() {
                self.headers.push(Header {
                    pane: spot.id,
                    frame: chrome::chrome_frame(rect),
                    text: String::new(),
                });
            }
            let header = &mut self.headers[count];
            header.pane = spot.id;
            header.frame.rect = rect;
            header.frame.key = HEADER_KEY | spot.id.get();
            count += 1;
        }
        self.headers.truncate(count);
        self.dirty = true;
    }

    /// The scale of the lengths of the chrome, as of the last layout.
    pub fn scale(&self) -> Scale {
        self.layout.scale
    }

    /// Gives the tab bar the button that opens the menu, or takes it away.
    pub fn set_menu_button(&mut self, shown: bool) {
        if self.menu_button != shown {
            self.menu_button = shown;
            self.mark();
        }
    }

    /// Highlights the part of the bar the pointer is on, or none. What a click
    /// there would do nothing with is not highlighted.
    pub fn set_hover(&mut self, hit: Option<TabHit>) {
        let hit = hit.filter(|&hit| self.has_bar() && hit != TabHit::Empty);
        if self.hover != hit {
            self.hover = hit;
            self.mark();
        }
    }

    /// The part of the bar that is highlighted.
    pub fn hover(&self) -> Option<TabHit> {
        self.hover
    }

    fn has_bar(&self) -> bool {
        self.layout.tab_bar.height > 0
    }

    /// Whether the window has neither a tab bar nor a header.
    fn is_empty(&self) -> bool {
        !self.has_bar() && self.headers.is_empty()
    }

    /// Something that may be shown has changed.
    pub fn mark(&mut self) {
        self.dirty = true;
    }

    /// Whether a tab in view on the bar blinks.
    pub fn blinks(&self) -> bool {
        self.blinks
    }

    /// The blinking is in the phase `dimmed`: a bar that blinks and was written
    /// in the other one is to be written anew, and nothing else. Returns whether
    /// it was marked by this call.
    pub fn follow_blink(&mut self, dimmed: bool) -> bool {
        let behind = self.blinks && self.dimmed != dimmed && !self.bar_dirty;
        self.bar_dirty |= behind;
        behind
    }

    /// Brings the active tab into view when the bar is next written.
    pub fn reveal_active(&mut self) {
        self.revealed = None;
        self.dirty = true;
    }

    /// Whether [`ChromeView::draw`] has something to do.
    pub fn is_dirty(&self) -> bool {
        self.dirty || self.bar_dirty
    }

    /// A title that the chrome may show has changed. It is taken at once, or,
    /// soon after another one, a little later.
    pub fn title_changed(&mut self, now: Instant) {
        if !self.is_empty() && self.titles.changed(now) {
            self.dirty = true;
        }
    }

    /// Marks the chrome when a title that was held back is due.
    pub fn take_due_titles(&mut self, now: Instant) {
        if self.titles.take_due(now) {
            self.dirty = true;
        }
    }

    /// The moment to wake up at for a title that is held back.
    pub fn title_deadline(&self) -> Option<Instant> {
        self.titles.deadline()
    }

    /// Writes the tab bar and the headers of `window`, if anything marked them
    /// since the last time. `facts` tells about a pane, `font` is that of the
    /// interface.
    pub fn draw<'a>(
        &mut self,
        window: &'a Window,
        workspace: &'a Workspace,
        facts: impl Fn(PaneId) -> PaneFacts<'a>,
        overlay: &Overlay<'_>,
        font: &mut dyn Measure,
    ) {
        let all = std::mem::take(&mut self.dirty);
        if !std::mem::take(&mut self.bar_dirty) && !all {
            return;
        }
        let Some(active) = window.tabs.iter().find(|tab| tab.id == window.active) else {
            return;
        };
        if self.has_bar() {
            self.draw_bar(window, &facts, overlay, font);
        }
        if !all {
            return;
        }
        self.draw_finds(overlay.finds, font);
        let mut brush = Brush {
            font,
            scratch: &mut self.scratch,
        };
        let scale = self.layout.scale;
        for header in &mut self.headers {
            draw_header(
                header, active, workspace, &facts, overlay, scale, &mut brush,
            );
        }
    }

    fn draw_finds(&mut self, spots: &[FindSpot<'_>], font: &mut dyn Measure) {
        self.finds.truncate(spots.len());
        let scale = self.layout.scale;
        let mut brush = Brush {
            font,
            scratch: &mut self.scratch,
        };
        for (number, spot) in spots.iter().enumerate() {
            if number == self.finds.len() {
                let mut frame = chrome::chrome_frame(spot.rect);
                frame.floats = true;
                self.finds.push(Find {
                    pane: spot.pane,
                    place: spot.place,
                    frame,
                    hits: Vec::new(),
                    text: String::new(),
                });
            }
            let find = &mut self.finds[number];
            (find.pane, find.place) = (spot.pane, spot.place);
            find.frame.rect = spot.rect;
            find.frame.key = FIND_KEY | spot.pane.get();
            chrome::draw_find(
                &mut find.frame,
                &spot.look,
                scale,
                &mut find.hits,
                &mut find.text,
                &mut brush,
            );
        }
    }

    /// What is on a search bar at a point of the client area, and whose it is.
    pub fn find_hit(&self, x: i32, y: i32) -> Option<(PaneId, FindHit)> {
        let (x, y) = (u32::try_from(x).ok()?, u32::try_from(y).ok()?);
        self.finds.iter().find_map(|find| {
            let rect = find.frame.rect;
            let column = x
                .checked_sub(rect.x)
                .filter(|&column| column < rect.width)?;
            y.checked_sub(rect.y).filter(|&row| row < rect.height)?;
            let hit = find.hits.iter().find(|(range, _)| range.contains(&column));
            Some((find.pane, hit.map_or(FindHit::Status, |&(_, hit)| hit)))
        })
    }

    /// Where the search bar of a pane is and what it says, if it has one.
    pub fn find_view(&self, pane: PaneId) -> Option<(PixelRect, &str)> {
        let find = self.finds.iter().find(|find| find.pane == pane)?;
        Some((find.frame.rect, &find.text))
    }

    /// Where the columns of a part of the search bar of a pane are.
    pub fn find_area(&self, pane: PaneId, part: FindHit) -> Option<PixelRect> {
        let find = self.finds.iter().find(|find| find.pane == pane)?;
        let (range, _) = find.hits.iter().find(|&&(_, hit)| hit == part)?;
        let rect = find.frame.rect;
        Some(PixelRect {
            x: rect.x + range.start,
            width: range.end - range.start,
            ..rect
        })
    }

    fn draw_bar<'a>(
        &mut self,
        window: &'a Window,
        facts: &impl Fn(PaneId) -> PaneFacts<'a>,
        overlay: &Overlay<'_>,
        font: &mut dyn Measure,
    ) {
        // Only when something changed, so the list is made each time.
        // No memory is taken for this one while no tab blinks.
        let mut blinking = Vec::new();
        let looks: Vec<TabLook<'_>> = window
            .tabs
            .iter()
            .map(|tab| {
                let active = tab.id == window.active;
                let (alert, blinks) = alert_of(tab, facts, overlay);
                if blinks {
                    blinking.push(tab.id);
                }
                TabLook {
                    id: tab.id,
                    label: label(tab.name.as_deref(), &facts(tab.focus)),
                    color: tab.color.map(tint_rgb),
                    active,
                    unseen: !active && tab.tree.panes().any(|pane| facts(pane).unseen),
                    alert,
                    dimmed: blinks && overlay.dimmed,
                    zoomed: tab.zoomed.is_some(),
                    broadcast: tab.broadcast,
                }
            })
            .collect();
        let look = TabBarLook {
            tabs: &looks,
            edit: overlay.tab_edit,
            menu_button: self.menu_button,
            hover: self.hover,
        };
        let width = self.layout.tab_bar.width;
        let scale = self.layout.scale;
        // Only when another tab is active, tabs came or went, the bar got
        // narrower or its tabs another size: otherwise it stays where it was
        // scrolled to.
        let moved = self.revealed.is_none_or(|(tab, count, before, scaled)| {
            tab != window.active || count != looks.len() || width < before || scaled != scale
        });
        if moved {
            chrome::reveal_tab(&look, width, scale, &mut self.layout.first);
        }
        self.revealed = Some((window.active, looks.len(), width, scale));
        let mut brush = Brush {
            font,
            scratch: &mut self.scratch,
        };
        chrome::draw_tabs(&mut self.bar, &look, &mut self.layout, &mut brush);
        // Only what is in view blinks: nothing else needs the clock.
        self.blinks = self
            .layout
            .tabs
            .iter()
            .any(|&(_, hit)| matches!(hit, TabHit::Tab(id) if blinking.contains(&id)));
        self.dimmed = overlay.dimmed;
    }

    /// The frames of the window, those of `panes`, the shown ones, last.
    pub fn with<'a, P>(&'a mut self, panes: &'a mut [P]) -> Shown<'a, P> {
        let bar = self.has_bar().then_some(&mut self.bar);
        Shown {
            bar,
            headers: &mut self.headers,
            panes,
            finds: &mut self.finds,
            cover: None,
            top: None,
        }
    }

    /// How many frames of [`ChromeView::with`] come before those of the panes.
    pub fn frames_before_panes(&self) -> usize {
        usize::from(self.has_bar()) + self.headers.len()
    }

    /// What is at a point of the client area, see [`chrome::hit_test`]; `dpi`
    /// decides how far a divider reaches.
    pub fn hit(&self, solved: &Solved, x: i32, y: i32, dpi: u32) -> Hit {
        chrome::hit_test(&self.layout, solved, x, y, chrome::divider_slack(dpi))
    }

    /// Scrolls the tab bar by `tabs` tabs, towards the end if positive. Drawing
    /// it keeps it from going past either end.
    pub fn scroll(&mut self, tabs: i32) {
        if !self.has_bar() {
            return;
        }
        let tabs = isize::try_from(tabs).unwrap_or(0);
        let first = self.layout.first.saturating_add_signed(tabs);
        if first != self.layout.first {
            self.layout.first = first;
            self.mark();
        }
    }

    /// The first tab the bar shows, counted from 0, as it was drawn last.
    pub fn first_tab(&self) -> usize {
        self.layout.first
    }

    /// Where the parts of the bar that are any of `hits` lie, as they were
    /// written last; `None` while none of them is in view.
    pub fn bar_area(&self, hits: &[TabHit]) -> Option<PixelRect> {
        let bar = self.tab_bar()?;
        let parts = self
            .layout
            .tabs
            .iter()
            .filter(|(_, hit)| hits.contains(hit))
            .map(|(range, _)| range);
        let start = parts.clone().map(|range| range.start).min()?;
        let end = parts.map(|range| range.end).max()?;
        Some(PixelRect {
            x: bar.x + start,
            width: end - start,
            ..bar
        })
    }

    /// Where the tab bar is, if there is one.
    pub fn tab_bar(&self) -> Option<PixelRect> {
        self.has_bar().then_some(self.layout.tab_bar)
    }

    /// What the tab bar says, if there is one.
    pub fn tab_bar_text(&self) -> Option<String> {
        self.has_bar().then(|| self.layout.bar_text.clone())
    }

    /// What the header of a pane says, if it has one.
    pub fn header_text(&self, pane: PaneId) -> Option<String> {
        self.headers
            .iter()
            .find(|header| header.pane == pane)
            .map(|header| header.text.clone())
    }

    /// Whether the header of a pane is shown.
    pub fn has_header(&self, pane: PaneId) -> bool {
        self.headers.iter().any(|header| header.pane == pane)
    }
}

/// What a tab shows of the alerts of its panes, and whether it blinks.
fn alert_of<'a>(
    tab: &Tab,
    facts: &impl Fn(PaneId) -> PaneFacts<'a>,
    overlay: &Overlay<'_>,
) -> (AlertMark, bool) {
    let panes = tab.tree.panes().map(|pane| (pane, facts(pane).alert));
    let (mark, wanting) = tab_alert(panes, overlay.watched);
    (mark, wanting && overlay.blink)
}

/// Writes one header. Its pane is in `tab`, the active one.
fn draw_header<'a>(
    header: &mut Header,
    tab: &Tab,
    workspace: &'a Workspace,
    facts: &impl Fn(PaneId) -> PaneFacts<'a>,
    overlay: &Overlay<'_>,
    scale: Scale,
    brush: &mut Brush<'_>,
) {
    let pane = header.pane;
    let entry = workspace.pane(pane);
    let look = HeaderLook {
        label: label(entry.and_then(|entry| entry.name.as_deref()), &facts(pane)),
        color: entry.and_then(|entry| entry.color).map(tint_rgb),
        focused: tab.focus == pane,
        jump: entry.and_then(|entry| entry.jump),
        alert: mark_of(facts(pane).alert),
        zoomed: tab.zoomed == Some(pane),
        broadcast: tab.broadcast,
    };
    let edit = overlay
        .header_edit
        .as_ref()
        .filter(|(edited, _)| *edited == pane)
        .map(|(_, edit)| edit);
    chrome::draw_header(
        &mut header.frame,
        &look,
        edit,
        scale,
        &mut header.text,
        brush,
    );
}

#[cfg(test)]
mod tests;
