//! What the About window says and where each part of it lies. Only plain
//! values; [`crate::platform::about`] draws them.

use crate::branding::{DESCRIPTION, PROJECT_URL};
use crate::frame::PixelRect;

/// The logo at the top of the window, a PNG.
pub const LOGO: &[u8] = include_bytes!("../../assets/logo.png");

/// The licence of the project, from which its name and holder are taken.
const LICENSE: &str = include_str!("../../../../LICENSE");

/// The logical widths of the client area and of the logo in it, and the size of
/// the button, in pixels at 96 DPI.
const CLIENT_WIDTH: u32 = 460;
const LOGO_WIDTH: u32 = 400;
/// The width of the texts, narrower than the logo so that the description wraps
/// into two lines of about the same length.
const TEXT_WIDTH: u32 = 340;
const BUTTON: (u32, u32) = (88, 28);
/// The room above, between and below the parts.
const TOP: u32 = 24;
const UNDER_LOGO: u32 = 16;
const UNDER_VERSION: u32 = 6;
const UNDER_DESCRIPTION: u32 = 14;
const UNDER_COPYRIGHT: u32 = 10;
const UNDER_LINK: u32 = 20;
const BOTTOM: u32 = 20;

/// The texts of the window, from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texts {
    pub version: String,
    pub description: &'static str,
    pub licence: &'static str,
    pub copyright: &'static str,
    pub link: &'static str,
}

impl Texts {
    /// `open_console`: whether panes get the console host in
    /// `OpenConsole.exe` rather than the one of Windows.
    pub fn new(open_console: bool) -> Self {
        let (licence, copyright) = licence_lines(LICENSE);
        let host = if open_console {
            "OpenConsole"
        } else {
            "Windows"
        };
        Self {
            version: format!(
                "Version {}, console host: {host}",
                env!("CARGO_PKG_VERSION")
            ),
            description: DESCRIPTION,
            licence,
            copyright,
            link: PROJECT_URL,
        }
    }

    /// From the top.
    pub fn lines(&self) -> [&str; 5] {
        [
            &self.version,
            self.description,
            self.licence,
            self.copyright,
            self.link,
        ]
    }
}

/// The name of the licence, its first line, and the line that names the holder
/// of the copyright; an empty text for what is not there.
fn licence_lines(license: &str) -> (&str, &str) {
    let mut lines = license.lines().map(str::trim);
    let name = lines.find(|line| !line.is_empty()).unwrap_or("");
    let holder = lines.find(|line| line.starts_with("Copyright"));
    (name, holder.unwrap_or(""))
}

/// `length` logical pixels in the physical pixels of `dpi`, rounded.
pub fn scaled(length: u32, dpi: u32) -> u32 {
    let pixels = (u64::from(length) * u64::from(dpi) + 48) / 96;
    u32::try_from(pixels).unwrap_or(u32::MAX)
}

/// The size the logo of `source` pixels is shown at.
pub fn logo_size((width, height): (u32, u32), dpi: u32) -> (u32, u32) {
    let shown = scaled(LOGO_WIDTH, dpi);
    let width = u64::from(width.max(1));
    let high = (u64::from(shown) * u64::from(height) + width / 2) / width;
    (shown, u32::try_from(high).unwrap_or(u32::MAX).max(1))
}

/// The width the description is wrapped to.
pub fn text_width(dpi: u32) -> u32 {
    scaled(TEXT_WIDTH, dpi)
}

/// What only the font can say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measures {
    /// The height of one line of text.
    pub line: u32,
    /// The height of the description, wrapped to [`text_width`].
    pub description: u32,
    pub link_width: u32,
}

/// Where each part lies in the client area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub client: (u32, u32),
    pub logo: PixelRect,
    pub version: PixelRect,
    pub description: PixelRect,
    pub licence: PixelRect,
    pub copyright: PixelRect,
    /// As wide as the link, so that only the text takes a click.
    pub link: PixelRect,
    pub button: PixelRect,
}

/// The layout at `dpi` of a window whose logo is a picture of `logo` pixels.
pub fn layout(dpi: u32, logo: (u32, u32), measures: Measures) -> Layout {
    let px = |length| scaled(length, dpi);
    let width = px(CLIENT_WIDTH);
    let mut y = px(TOP);
    let mut row = |(wide, high): (u32, u32), under: u32| {
        let wide = wide.min(width);
        let rect = PixelRect {
            x: (width - wide) / 2,
            y,
            width: wide,
            height: high,
        };
        y = y.saturating_add(high).saturating_add(under);
        rect
    };
    let text = |high| (text_width(dpi), high);
    let line = measures.line;
    let logo = row(logo_size(logo, dpi), px(UNDER_LOGO));
    let version = row(text(line), px(UNDER_VERSION));
    let description = row(text(measures.description), px(UNDER_DESCRIPTION));
    let licence = row(text(line), 0);
    let copyright = row(text(line), px(UNDER_COPYRIGHT));
    let link = row((measures.link_width, line), px(UNDER_LINK));
    let button = row((px(BUTTON.0), px(BUTTON.1)), px(BOTTOM));
    Layout {
        client: (width, y),
        logo,
        version,
        description,
        licence,
        copyright,
        link,
        button,
    }
}

impl Layout {
    /// Whether the point of the client area is on the link.
    pub fn on_link(&self, x: i32, y: i32) -> bool {
        let within = |at: i32, from: u32, length: u32| {
            u32::try_from(at).is_ok_and(|at| at >= from && at - from < length)
        };
        within(x, self.link.x, self.link.width) && within(y, self.link.y, self.link.height)
    }
}

/// Where the upper left corner of a window of `size` goes so that it is over
/// the middle of `owner`, and inside `work`, the free part of the screen; if it
/// is larger than that, at its upper left. Both areas are left, top, right and
/// bottom.
pub fn centred(owner: [i32; 4], size: (i32, i32), work: [i32; 4]) -> (i32, i32) {
    let along = |from: i32, to: i32, length: i32, low: i32, high: i32| {
        let middle = from.midpoint(to);
        middle
            .saturating_sub(length / 2)
            .min(high.saturating_sub(length))
            .max(low)
    };
    (
        along(owner[0], owner[2], size.0, work[0], work[2]),
        along(owner[1], owner[3], size.1, work[1], work[3]),
    )
}

/// Puts BGRA pixels with premultiplied alpha onto a white ground, which leaves
/// them opaque.
pub fn over_white(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let through = 255 - pixel[3];
        for channel in &mut pixel[..3] {
            *channel = channel.saturating_add(through);
        }
        pixel[3] = 255;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOGO: (u32, u32) = (800, 154);

    fn measures(dpi: u32) -> Measures {
        Measures {
            line: scaled(16, dpi),
            description: scaled(32, dpi),
            link_width: scaled(300, dpi),
        }
    }

    fn parts(layout: &Layout) -> [PixelRect; 7] {
        [
            layout.logo,
            layout.version,
            layout.description,
            layout.licence,
            layout.copyright,
            layout.link,
            layout.button,
        ]
    }

    #[test]
    fn the_parts_lie_one_under_another_inside_the_client_area() {
        for dpi in [96, 120, 144, 192] {
            let layout = layout(dpi, LOGO, measures(dpi));
            let (width, height) = layout.client;
            for part in parts(&layout) {
                assert!(part.width > 0 && part.height > 0, "{dpi}: {part:?}");
                assert!(part.x + part.width <= width, "{dpi}: {part:?}");
                assert!(part.y + part.height <= height, "{dpi}: {part:?}");
                // Centred, to a pixel.
                assert!(part.x.abs_diff(width - part.x - part.width) <= 1);
            }
            for pair in parts(&layout).windows(2) {
                assert!(pair[0].y + pair[0].height <= pair[1].y, "{dpi}: {pair:?}");
            }
        }
    }

    #[test]
    fn everything_grows_with_the_dpi_and_the_logo_keeps_its_shape() {
        assert_eq!(logo_size(LOGO, 96), (400, 77));
        assert_eq!(logo_size(LOGO, 120), (500, 96));
        assert_eq!(logo_size(LOGO, 144), (600, 116));
        // The picture as it is.
        assert_eq!(logo_size(LOGO, 192), LOGO);
        for dpi in [96, 120, 144, 192] {
            let layout = layout(dpi, LOGO, measures(dpi));
            assert_eq!(layout.client.0, scaled(CLIENT_WIDTH, dpi));
            assert_eq!(layout.button.width, scaled(BUTTON.0, dpi));
            assert_eq!(
                (layout.logo.width, layout.logo.height),
                logo_size(LOGO, dpi)
            );
        }
        // Nothing to divide by, and nothing to overflow.
        assert_eq!(logo_size((0, 0), 96), (400, 1));
        assert_eq!(scaled(u32::MAX, u32::MAX), u32::MAX);
    }

    #[test]
    fn a_link_wider_than_the_window_stays_inside() {
        let wide = Measures {
            link_width: u32::MAX,
            ..measures(96)
        };
        let layout = layout(96, LOGO, wide);
        assert_eq!((layout.link.x, layout.link.width), (0, layout.client.0));
    }

    #[test]
    fn only_the_text_of_the_link_takes_the_click() {
        let layout = layout(144, LOGO, measures(144));
        let link = layout.link;
        let (left, top) = (link.x as i32, link.y as i32);
        let (right, bottom) = (left + link.width as i32, top + link.height as i32);
        for (x, y) in [(left, top), (right - 1, bottom - 1), (left + 5, top + 5)] {
            assert!(layout.on_link(x, y), "{x} {y}");
        }
        for (x, y) in [
            (left - 1, top),
            (right, top),
            (left, top - 1),
            (left, bottom),
            (-1, -1),
            (i32::MIN, i32::MAX),
        ] {
            assert!(!layout.on_link(x, y), "{x} {y}");
        }
    }

    #[test]
    fn the_texts_are_the_version_the_description_the_licence_and_the_link() {
        let texts = Texts::new(false);
        assert_eq!(
            Texts::new(true).version,
            concat!(
                "Version ",
                env!("CARGO_PKG_VERSION"),
                ", console host: OpenConsole"
            )
        );
        assert_eq!(
            texts.lines(),
            [
                concat!(
                    "Version ",
                    env!("CARGO_PKG_VERSION"),
                    ", console host: Windows"
                ),
                DESCRIPTION,
                "MIT License",
                "Copyright (c) 2026 Marcin Staniszczak",
                PROJECT_URL,
            ]
        );
    }

    #[test]
    fn the_licence_is_read_whatever_ends_its_lines() {
        let text = "\r\nMIT License\r\n\r\nCopyright (c) 2000 A Person\r\n\r\nPermission\r\n";
        assert_eq!(
            licence_lines(text),
            ("MIT License", "Copyright (c) 2000 A Person")
        );
        assert_eq!(licence_lines(""), ("", ""));
        assert_eq!(licence_lines("Only a name"), ("Only a name", ""));
    }

    #[test]
    fn the_window_is_centred_over_its_owner_and_stays_on_the_screen() {
        let work = [0, 0, 1920, 1040];
        let size = (460, 400);
        assert_eq!(centred([100, 100, 1100, 700], size, work), (370, 200));
        // Past the right and the lower edge.
        assert_eq!(centred([1700, 900, 2500, 1500], size, work), (1460, 640));
        // A minimised owner is far off the screen.
        let minimised = [-32_000, -32_000, -31_840, -31_972];
        assert_eq!(centred(minimised, size, work), (0, 0));
        // A monitor to the left of the first, and a screen that is too small.
        let left = [-1920, 0, 0, 1040];
        assert_eq!(centred([-1920, 0, -1800, 100], size, left), (-1920, 0));
        assert_eq!(centred([0, 0, 100, 100], size, [0, 0, 300, 200]), (0, 0));
    }

    #[test]
    fn pixels_are_put_on_white() {
        // Opaque, clear and half of black, premultiplied.
        let mut pixels = [10, 20, 30, 255, 0, 0, 0, 0, 0, 0, 0, 128, 9, 9];
        over_white(&mut pixels);
        assert_eq!(
            pixels,
            [
                10, 20, 30, 255, 255, 255, 255, 255, 127, 127, 127, 255, 9, 9
            ]
        );
    }
}
