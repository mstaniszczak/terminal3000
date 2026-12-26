//! The part of `dev render --self-test` about the pictures of the chrome:
//! whether shapes cover the pixels they should, interface text arrives where it
//! was laid out, and a changed picture is drawn and presented alone.

use super::selftest::{complete_both_buffers, rgb};
use super::{App, render_error};
use crate::frame::picture::{Cluster, Glyph, Item, LINE_UNITS, Measure, SUBPIXELS};
use crate::frame::{PaneFrame, PixelRect, Rgb};
use crate::render::{Image, Redraw};

const BACK: Rgb = 0x20_20_28;
const SHAPE: Rgb = 0xE0_E0_E0;
const LINE: Rgb = 0x40_C0_40;
const TEXT: Rgb = 0xFF_FF_FF;

/// The frame with the picture; the other one below it stays as it is.
const FRAME: PixelRect = PixelRect {
    x: 7,
    y: 3,
    width: 500,
    height: 90,
};
/// Top corners of 12 pixels, one bottom corner of 4 and one that is square.
const ROUNDED: PixelRect = PixelRect {
    x: 10,
    y: 10,
    width: 60,
    height: 40,
};
const RADII: [u8; 4] = [12, 12, 0, 4];

/// What the checks found, at every DPI.
pub struct Pictures {
    pub shapes: bool,
    pub text: bool,
    /// Drawing only the changed frame gives what a complete redraw does.
    pub partial: bool,
    /// Only the changed frame is presented.
    pub presents: bool,
}

impl Pictures {
    pub fn ok(&self) -> bool {
        self.shapes && self.text && self.partial && self.presents
    }
}

/// Lays `text` out from `left`, and says where the pen ends.
fn write(
    items: &mut Vec<Item>,
    font: &mut dyn Measure,
    text: &str,
    left: u32,
    baseline: i32,
    clip: (u32, u32),
) -> f32 {
    let mut at = left as f32;
    for ch in text.chars() {
        let cluster = Cluster::new(ch);
        items.push(Item::Glyph(Glyph {
            cluster,
            bold: false,
            pen: (at * SUBPIXELS as f32).round() as i32,
            baseline,
            clip,
            color: TEXT,
        }));
        at += font.text_advance(&cluster, false);
    }
    at
}

fn frames(app: &App, picture: Vec<Item>) -> Vec<PaneFrame> {
    let (width, height) = app.renderer.size();
    let mut chrome = PaneFrame::new(FRAME, 0, 0, BACK);
    chrome.picture = picture;
    let below = PixelRect {
        x: 0,
        y: 100,
        width,
        height: height.saturating_sub(100),
    };
    vec![chrome, PaneFrame::new(below, 10, 4, 0x0C_0C_0C)]
}

fn channels(colour: Rgb) -> [i32; 3] {
    [16, 8, 0].map(|shift| ((colour >> shift) & 0xFF) as i32)
}

/// How much of `over` is mixed into the background at a pixel of the frame, in
/// 1/255, by its red channel.
fn cover(image: &Image, over: Rgb, x: u32, y: u32) -> i32 {
    let (over, back) = (channels(over)[0], channels(BACK)[0]);
    let [red, _, _] = rgb(image, FRAME.x + x, FRAME.y + y);
    (i32::from(red) - back) * 255 / (over - back)
}

/// The whole of a rectangle is covered but what its corners round off, which is
/// (1 - π/4) r² each.
fn rounded_right(image: &Image) -> bool {
    let at = |x: u32, y: u32| cover(image, SHAPE, ROUNDED.x + x, ROUNDED.y + y);
    let (right, bottom) = (ROUNDED.width - 1, ROUNDED.height - 1);
    let mut covered = 0;
    for y in 0..=bottom {
        for x in 0..=right {
            covered += at(x, y);
        }
    }
    let off: f32 = RADII
        .iter()
        .map(|&radius| f32::from(radius).powi(2) * (1.0 - std::f32::consts::FRAC_PI_4))
        .sum();
    let wanted = (ROUNDED.width * ROUNDED.height) as f32 - off;
    let area = covered as f32 / 255.0;
    let outside = [(0, 0), (right, 0), (0, bottom)];
    let full = [(right, bottom), (30, 0), (0, 20), (right, 20), (30, 20)];
    // Nothing beside it, and the corners alike.
    let beside = (0..ROUNDED.height).all(|y| {
        cover(image, SHAPE, ROUNDED.x - 1, ROUNDED.y + y) == 0
            && cover(image, SHAPE, ROUNDED.x + ROUNDED.width, ROUNDED.y + y) == 0
    });
    let alike = (0..12).all(|y| (0..12).all(|x| at(x, y) == at(right - x, y)));
    let edge = (0..12).any(|x| (1..255).contains(&at(x, 2)));
    (area - wanted).abs() < 2.0
        && outside.iter().all(|&(x, y)| at(x, y) == 0)
        && full.iter().all(|&(x, y)| at(x, y) == 255)
        && beside
        && alike
        && edge
}

/// Whether any pixel of an area of the frame is not the background, and whether
/// one has more colour than white text has.
fn painted(image: &Image, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>) -> (bool, bool) {
    let back = channels(BACK);
    let (mut any, mut coloured) = (false, false);
    for y in ys {
        for x in xs.clone() {
            let pixel = rgb(image, FRAME.x + x, FRAME.y + y).map(i32::from);
            any |= pixel != back;
            coloured |= pixel[0] - pixel[2] > 80;
        }
    }
    (any, coloured)
}

fn render(app: &mut App, frames: &[PaneFrame], redraw: Redraw) -> Result<Image, String> {
    app.renderer.render(frames, redraw).map_err(render_error)?;
    app.renderer.read_back().map_err(render_error)
}

fn check(app: &mut App, found: &mut Pictures) -> Result<(), String> {
    const SPACE: u32 = 10;
    let units = |x: u32, y: u32| (x * LINE_UNITS, y * LINE_UNITS);
    let mut items = vec![
        Item::Rect {
            rect: ROUNDED,
            radii: RADII,
            color: SHAPE,
        },
        Item::Line {
            from: units(80, 20),
            to: units(100, 20),
            width: 2 * LINE_UNITS,
            color: LINE,
        },
        // A shape that does not fit is left out, not cut.
        Item::Rect {
            rect: PixelRect {
                x: FRAME.width - 4,
                ..ROUNDED
            },
            radii: [0; 4],
            color: SHAPE,
        },
    ];
    let font = app.renderer.interface().map_err(render_error)?;
    let heights = font.text_heights();
    let clip = (0, FRAME.width);
    let baseline = 80;
    let end = write(&mut items, font, "Zażółć Tab", SPACE, baseline, clip).ceil() as u32;
    let wide = end + SPACE;
    let end_wide = write(&mut items, font, "中文", wide, baseline, clip).ceil() as u32;
    let emoji = end_wide + SPACE;
    let end_emoji = write(&mut items, font, "\u{1F600}", emoji, baseline, clip).ceil() as u32;
    // Cut to two columns inside of the text.
    let cut = end_emoji + SPACE;
    let window = (cut + 5, cut + 9);
    write(&mut items, font, "mmmm", cut, baseline, window);

    let mut panes = frames(app, items);
    let rows = baseline as u32 - heights.ascent as u32..baseline as u32 + 4;
    // Colour glyphs come with the frame after the first one.
    for _ in 0..3 {
        app.wait_ready();
        app.renderer
            .render(&panes, Redraw::Damaged)
            .map_err(render_error)?;
        app.renderer.present(&mut panes, 1).map_err(render_error)?;
    }
    let image = render(app, &panes, Redraw::All)?;

    let line = |x, y| rgb(&image, FRAME.x + x, FRAME.y + y).map(i32::from) == channels(LINE);
    let blank = |xs| !painted(&image, xs, 0..FRAME.height).0;
    found.shapes &= rounded_right(&image)
        && line(90, 19)
        && line(90, 20)
        && !painted(&image, 82..98, 21..30).0
        && !painted(&image, 82..98, 5..19).0
        && blank(FRAME.width - 4..FRAME.width);
    let text = |xs| painted(&image, xs, rows.clone());
    found.text &= text(SPACE..end) != (false, false)
        && text(wide..end_wide).0
        && text(emoji..end_emoji) == (true, true)
        && !text(end + 2..wide - 2).0
        && text(window.0..window.1).0
        && !text(end_emoji + 2..window.0).0
        && !text(window.1..FRAME.width - 4).0;

    // Another picture in the same place: only it is drawn and presented.
    let changes: [fn(&mut Vec<Item>); 3] = [
        |items| items.truncate(5),
        |items| {
            items.remove(0);
        },
        Vec::clear,
    ];
    for change in changes {
        change(&mut panes[0].picture);
        panes[0].damage.mark_all();
        app.wait_ready();
        let partial = render(app, &panes, Redraw::Damaged)?;
        let full = render(app, &panes, Redraw::All)?;
        found.partial &= partial == full && partial != image;
        app.renderer
            .render(&panes, Redraw::Damaged)
            .map_err(render_error)?;
        app.renderer.present(&mut panes, 1).map_err(render_error)?;
        found.presents &= app
            .renderer
            .last_present()
            .is_some_and(|rects| rects.eq([FRAME]));
    }
    found.presents &= !app.renderer.needs_frame(&panes);
    Ok(())
}

/// Checks the pictures at the sizes of 100, 125, 150 and 200 %, and leaves the
/// window as it was.
pub fn verify(app: &mut App) -> Result<Pictures, String> {
    let original = app.dpi;
    let mut found = Pictures {
        shapes: true,
        text: true,
        partial: true,
        presents: true,
    };
    for dpi in [96, 120, 144, 192] {
        app.renderer.set_dpi(dpi).map_err(render_error)?;
        check(app, &mut found)?;
    }
    app.renderer.set_dpi(original).map_err(render_error)?;
    app.pacer.reset();
    complete_both_buffers(app)?;
    Ok(found)
}
