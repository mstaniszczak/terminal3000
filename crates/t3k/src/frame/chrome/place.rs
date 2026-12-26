//! Where the chrome goes, from the size of a cell and of the client area.

use super::super::geometry::CellMetrics;
use super::super::{PaneFrame, PixelRect};
use super::BAR_BG;

/// The reach of a divider to either side at 96 DPI, in pixels.
const SLACK: u32 = 1;

pub(super) fn tab_bar_rect(client: (u32, u32), cell: CellMetrics) -> PixelRect {
    PixelRect {
        x: 0,
        y: 0,
        width: client.0,
        height: cell.height.min(client.1),
    }
}

pub(super) fn pane_area(
    client: (u32, u32),
    tab_bar: PixelRect,
    line: u32,
    framed: bool,
) -> PixelRect {
    let below = if tab_bar.height == 0 {
        0
    } else if framed {
        tab_bar.height
    } else {
        tab_bar.height.saturating_add(line)
    };
    let y = below.min(client.1);
    PixelRect {
        x: 0,
        y,
        width: client.0,
        height: client.1 - y,
    }
}

pub(super) fn columns(width: u32, cell_width: u32) -> u16 {
    let columns = width.checked_div(cell_width).unwrap_or(0);
    u16::try_from(columns).unwrap_or(u16::MAX)
}

pub(super) fn chrome_frame(rect: PixelRect, cell_width: u32) -> PaneFrame {
    PaneFrame::new(rect, columns(rect.width, cell_width), 1, BAR_BG)
}

pub(super) fn fit_chrome_frame(frame: &mut PaneFrame, rect: PixelRect, cell_width: u32) {
    if frame.cols() != columns(rect.width, cell_width) || frame.rows() != 1 {
        let (visible, key) = (frame.visible, frame.key);
        *frame = chrome_frame(rect, cell_width);
        frame.visible = visible;
        frame.key = key;
    } else {
        frame.rect = rect;
    }
}

pub(super) fn divider_slack(dpi: u32) -> u32 {
    SLACK.saturating_mul(dpi) / 96
}

#[cfg(test)]
mod tests {
    use super::super::super::geometry::{FontUnits, em_pixels};
    use super::*;

    /// Cells of Cascadia Mono at 96 DPI: 9 x 18.
    fn cell() -> CellMetrics {
        let units = FontUnits {
            units_per_em: 2048,
            advance: 1200,
            ascent: 1900,
            descent: 480,
            line_gap: 0,
            underline_position: -200,
            underline_thickness: 100,
            strikeout_position: 600,
            strikeout_thickness: 100,
        };
        CellMetrics::new(units, em_pixels(11.0, 96), 96)
    }

    fn rect(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn the_bar_is_one_cell_high_and_the_panes_are_below_it() {
        let bar = tab_bar_rect((800, 600), cell());
        assert_eq!(bar, rect(0, 0, 800, 18));
        // A line of its own below the bar, unless the panes bring one.
        assert_eq!(pane_area((800, 600), bar, 1, false), rect(0, 19, 800, 581));
        assert_eq!(pane_area((800, 600), bar, 1, true), rect(0, 18, 800, 582));
        let none = PixelRect::default();
        assert_eq!(pane_area((800, 600), none, 1, false), rect(0, 0, 800, 600));
        // A window lower than the bar.
        let bar = tab_bar_rect((5, 4), cell());
        assert_eq!(bar.height, 4);
        assert_eq!(pane_area((5, 4), bar, 1, false), rect(0, 4, 5, 0));
        assert_eq!(tab_bar_rect((0, 0), cell()), rect(0, 0, 0, 0));
    }

    #[test]
    fn a_chrome_frame_is_replaced_only_when_its_columns_change() {
        let mut frame = chrome_frame(rect(0, 0, 95, 18), 9);
        assert_eq!((frame.cols(), frame.rows()), (10, 1));
        frame.damage.clear();
        fit_chrome_frame(&mut frame, rect(0, 40, 98, 18), 9);
        assert_eq!(frame.rect, rect(0, 40, 98, 18));
        assert!(frame.damage.is_empty());
        frame.visible = false;
        frame.key = 7;
        fit_chrome_frame(&mut frame, rect(0, 0, 99, 18), 9);
        assert_eq!(frame.cols(), 11);
        assert!(frame.damage.is_all() && !frame.visible);
        // The new frame is still the same one to the damage tracker.
        assert_eq!(frame.key, 7);
        assert_eq!(columns(100, 0), 0);
        assert_eq!(columns(u32::MAX, 1), u16::MAX);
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
