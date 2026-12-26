//! Where the chrome goes, from the DPI and the size of the client area.

use super::super::PixelRect;

/// The reach of a divider to either side at 96 DPI, in pixels.
const SLACK: u32 = 1;
/// Heights at 96 DPI.
const TAB_BAR: u32 = 30;
const HEADER: u32 = 22;

/// Turns lengths meant for 96 DPI into pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scale(u32);

impl Default for Scale {
    fn default() -> Self {
        Self::new(96)
    }
}

impl Scale {
    /// Zero counts as 96, and nothing is larger than the DPI Windows knows.
    pub fn new(dpi: u32) -> Self {
        Self(if dpi == 0 { 96 } else { dpi.min(9600) })
    }

    pub fn dpi(self) -> u32 {
        self.0
    }

    /// `length` pixels of 96 DPI, rounded.
    pub fn px(self, length: u32) -> u32 {
        (length.saturating_mul(self.0) + 48) / 96
    }

    /// The width of a thin line.
    pub fn line(self) -> u32 {
        (self.0 / 96).max(1)
    }

    pub fn tab_bar(self) -> u32 {
        self.px(TAB_BAR)
    }

    pub fn header(self) -> u32 {
        self.px(HEADER)
    }
}

pub(super) fn tab_bar_rect(client: (u32, u32), scale: Scale) -> PixelRect {
    PixelRect {
        x: 0,
        y: 0,
        width: client.0,
        height: scale.tab_bar().min(client.1),
    }
}

pub(super) fn pane_area(client: (u32, u32), tab_bar: PixelRect) -> PixelRect {
    let y = tab_bar.height.min(client.1);
    PixelRect {
        x: 0,
        y,
        width: client.0,
        height: client.1 - y,
    }
}

pub(super) fn divider_slack(dpi: u32) -> u32 {
    SLACK.saturating_mul(dpi) / 96
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn the_bar_is_across_the_top_and_the_panes_are_right_below_it() {
        let bar = tab_bar_rect((800, 600), Scale::new(96));
        assert_eq!(bar, rect(0, 0, 800, 30));
        assert_eq!(pane_area((800, 600), bar), rect(0, 30, 800, 570));
        let none = PixelRect::default();
        assert_eq!(pane_area((800, 600), none), rect(0, 0, 800, 600));
        // A window lower than the bar.
        let bar = tab_bar_rect((5, 4), Scale::new(96));
        assert_eq!(bar.height, 4);
        assert_eq!(pane_area((5, 4), bar), rect(0, 4, 5, 0));
        assert_eq!(tab_bar_rect((0, 0), Scale::new(96)), rect(0, 0, 0, 0));
    }

    #[test]
    fn heights_and_lines_grow_with_the_dpi() {
        let sizes = |dpi| {
            let scale = Scale::new(dpi);
            (scale.tab_bar(), scale.header(), scale.line())
        };
        assert_eq!(sizes(96), (30, 22, 1));
        assert_eq!(sizes(120), (38, 28, 1));
        assert_eq!(sizes(144), (45, 33, 1));
        assert_eq!(sizes(192), (60, 44, 2));
        assert_eq!(sizes(0), sizes(96));
        assert_eq!(Scale::new(u32::MAX).px(1), 100);
    }

    #[test]
    fn the_reach_of_a_divider_grows_with_the_dpi() {
        // Rounded down: never further into a cell than that.
        assert_eq!(divider_slack(96), 1);
        assert_eq!(divider_slack(120), 1);
        assert_eq!(divider_slack(144), 1);
        assert_eq!(divider_slack(192), 2);
        assert_eq!(divider_slack(0), 0);
    }
}
