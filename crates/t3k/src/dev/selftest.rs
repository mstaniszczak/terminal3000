//! `dev render --self-test`: resizes and minimises the window from the program
//! and compares partial redraws, rebuilt devices and a refilled atlas against
//! complete redraws, then does the same with several windows on one device.
//! None of it activates a window.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use super::scene::Scene;
use super::{App, FocusLog, picture_test, pump, render_error, with_app};
use crate::frame::atlas::ATLAS_MAX;
use crate::frame::{Cell, CellFlags, PaneFrame, Rgb};
use crate::platform::types::WindowOptions;
use crate::platform::window::{self, Window};
use crate::render::shared::{Engine, Surface};
use crate::render::{DeviceThread, FontKey, Fonts, Image, Presented, Redraw, RenderError};

/// Frames of one partial-redraw comparison.
const STEPS: u16 = 8;
/// Screens of new glyphs after which the atlas must have grown and flushed.
const BATCHES: u32 = 40;
/// Enough turns for a resize, minimise or restore to arrive and be drawn.
const SETTLE_TURNS: u32 = 5;

/// Draws until nothing is left to do.
fn settle(app: &RefCell<App>, window: &Window) -> Result<(), String> {
    for _ in 0..SETTLE_TURNS {
        pump(app, window)?;
        with_app(app, |app| {
            app.apply_events()?;
            if app.wants_frame() {
                app.wait_ready();
                app.draw(1)?;
            }
            Ok(())
        })?;
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn redraw(app: &mut App, redraw: Redraw) -> Result<Image, String> {
    app.renderer
        .render(&app.scene.panes, redraw)
        .map_err(render_error)?;
    app.renderer.read_back().map_err(render_error)
}

fn present(app: &mut App) -> Result<(), String> {
    app.renderer
        .present(&mut app.scene.panes, 1)
        .map_err(render_error)?;
    app.pacer.presented();
    app.frames += 1;
    Ok(())
}

/// Both buffers complete and nothing pending.
pub(super) fn complete_both_buffers(app: &mut App) -> Result<(), String> {
    app.renderer.invalidate();
    for _ in 0..3 {
        app.wait_ready();
        app.draw(1)?;
    }
    Ok(())
}

/// Changes some rows and the cursor, draws only the damage, and compares the
/// back buffer with a complete redraw of the same content; several frames in a
/// row, so that each needs the damage of the one before.
pub(super) fn verify_partial(app: &mut App) -> Result<bool, String> {
    complete_both_buffers(app)?;
    let mut equal = true;
    for step in 0..STEPS {
        let index = usize::from(step) % app.scene.panes.len().max(1);
        let rows = app.scene.panes.get(index).map_or(1, PaneFrame::rows).max(1);
        // The last step changes nothing: only the previous frame's damage.
        if step + 1 < STEPS {
            let row = (3 + 5 * step) % rows;
            app.scene.change_row(index, row);
            if step == 4 {
                app.scene.change_row(index, (row + 1) % rows);
            }
        }
        if let Some(pane) = app.scene.panes.get_mut(index) {
            match step {
                2 => {
                    pane.cursor.row = (pane.cursor.row + 7) % rows;
                    pane.cursor.col = (pane.cursor.col + 3) % pane.cols().max(1);
                }
                5 => pane.cursor.visible = !pane.cursor.visible,
                _ => {}
            }
        }
        app.wait_ready();
        let partial = redraw(app, Redraw::Damaged)?;
        let full = redraw(app, Redraw::All)?;
        equal &= partial == full;
        // Planned again, so that the present reports only the damage.
        app.renderer
            .render(&app.scene.panes, Redraw::Damaged)
            .map_err(render_error)?;
        present(app)?;
    }
    Ok(equal)
}

/// Whether a device built from scratch draws the same picture.
fn verify_rebuild(app: &mut App) -> Result<bool, String> {
    complete_both_buffers(app)?;
    let before = redraw(app, Redraw::All)?;
    app.renderer.rebuild().map_err(render_error)?;
    app.pacer.reset();
    let after = redraw(app, Redraw::All)?;
    Ok(before == after && verify_partial(app)?)
}

/// What a DPI change does, without the window message.
fn verify_dpi_change(app: &mut App) -> Result<bool, String> {
    let original = app.dpi;
    let other = if original == 144 { 96 } else { 144 };
    let mut equal = true;
    for dpi in [other, original] {
        app.renderer.set_dpi(dpi).map_err(render_error)?;
        app.dpi = dpi;
        app.scene
            .layout(app.renderer.size(), app.renderer.metrics());
        equal &= verify_partial(app)?;
    }
    Ok(equal)
}

/// Whether a paint inside the modal loop draws what changed, from within the
/// window procedure.
fn verify_modal_paint(app: &RefCell<App>, window: &Window) -> Result<bool, String> {
    let before = with_app(app, |app| {
        app.scene.change_row(0, 1);
        Ok(app.frames)
    })?;
    // No borrow of the application is held: the paint handler takes its own.
    window.paint_as_in_modal_loop();
    if let Some(failure) = window.events().take_failure() {
        return Err(failure);
    }
    with_app(app, |app| {
        Ok(app.frames == before + 1 && !app.renderer.needs_frame(&app.scene.panes))
    })
}

/// Fills every pane with wide characters starting at `next`.
fn new_glyphs(panes: &mut [PaneFrame], next: &mut u32) {
    for pane in panes {
        let blank = Cell::blank(0xD0_D0_D0, pane.background);
        for row in 0..pane.rows() {
            let Some(line) = pane.row_mut(row) else {
                continue;
            };
            line.clear(blank);
            for pair in line.cells_mut().as_chunks_mut::<2>().0 {
                // CJK ideographs: more of them than any atlas holds.
                if let Some(ch) = char::from_u32(*next) {
                    pair[0].ch = ch;
                    pair[0].flags = CellFlags::WIDE;
                    pair[1].ch = ' ';
                    pair[1].flags = CellFlags::WIDE_SPACER;
                    *next += 1;
                }
            }
        }
        pane.damage.mark_all();
    }
}

/// Draws screens of new glyphs until `done`, then compares the picture drawn
/// from the full atlas with one drawn from a fresh atlas.
fn refill_atlas(
    app: &mut App,
    next: &mut u32,
    done: impl Fn(&App) -> bool,
) -> Result<bool, String> {
    for _ in 0..BATCHES {
        new_glyphs(&mut app.scene.panes, next);
        app.wait_ready();
        let used = redraw(app, Redraw::All)?;
        present(app)?;
        if done(app) {
            // The same content, after the glyphs are gone from the atlas.
            app.renderer.rebuild().map_err(render_error)?;
            app.pacer.reset();
            let fresh = redraw(app, Redraw::All)?;
            return Ok(used == fresh);
        }
    }
    Ok(false)
}

/// Whether the atlas grows once and is then flushed, and still draws the same.
fn verify_atlas(app: &mut App) -> Result<(bool, bool), String> {
    let mut next = 0x4E00;
    let growths = app.renderer.stats().atlas_growths;
    let grown = refill_atlas(app, &mut next, |app| {
        app.renderer.stats().atlas_growths > growths && app.renderer.atlas_size() == ATLAS_MAX
    })?;
    let resets = app.renderer.stats().atlas_resets;
    let flushed = refill_atlas(app, &mut next, |app| {
        app.renderer.stats().atlas_resets > resets
    })?;
    app.scene
        .layout(app.renderer.size(), app.renderer.metrics());
    Ok((grown, flushed))
}

/// Whether a glyph that cannot be made costs only itself: the frame is drawn
/// with the placeholder, it is not tried again, and a fresh device draws it.
fn verify_glyph_fault(app: &mut App) -> Result<bool, String> {
    // A character the synthetic content does not use.
    const FAULTY: char = '\u{2603}';
    complete_both_buffers(app)?;
    let failed = app.renderer.stats().failed;
    if let Some(cell) = app
        .scene
        .panes
        .first_mut()
        .and_then(|pane| pane.row_mut(1))
        .and_then(|row| row.cells_mut().first_mut())
    {
        cell.ch = FAULTY;
        cell.flags = CellFlags::default();
    }
    app.renderer.fault = Some(FAULTY);
    let broken = redraw(app, Redraw::All);
    let again = redraw(app, Redraw::All);
    app.renderer.fault = None;
    let (broken, again) = (broken?, again?);
    let reported = app.renderer.take_glyph_failure().is_some();
    let once = app.renderer.stats().failed == failed + 1;
    app.renderer.rebuild().map_err(render_error)?;
    app.pacer.reset();
    let fixed = redraw(app, Redraw::All)?;
    app.scene
        .layout(app.renderer.size(), app.renderer.metrics());
    Ok(reported && once && broken == again && broken != fixed)
}

/// What the pixels of some known glyphs show.
struct Glyphs {
    lines_join: bool,
    prompt_joins: bool,
    symbols_monochrome: bool,
    shades_plain: bool,
    /// `None` when the text settings of the system correct too little to tell
    /// corrected coverage from the plain one.
    gamma_applied: Option<bool>,
}

/// The columns and rows of one cell of the first pane, in window pixels.
fn pixels_of(app: &App, col: u16, row: u16) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
    let cell = app.renderer.metrics();
    let (x, y) = app
        .scene
        .panes
        .first()
        .map_or((0, 0), |pane| (pane.rect.x, pane.rect.y));
    let (x, y) = (
        x + u32::from(col) * cell.width,
        y + u32::from(row) * cell.height,
    );
    (x..x + cell.width, y..y + cell.height)
}

/// Red, green and blue of a pixel; black outside the image.
pub(super) fn rgb(image: &Image, x: u32, y: u32) -> [u8; 3] {
    let at = (y as usize * image.width as usize + x as usize) * 4;
    match image.pixels.get(at..at + 3) {
        Some(&[b, g, r]) if x < image.width => [r, g, b],
        _ => [0; 3],
    }
}

fn put(app: &mut App, col: u16, row: u16, ch: char, fg: Rgb, bg: Rgb) {
    if let Some(line) = app
        .scene
        .panes
        .first_mut()
        .and_then(|pane| pane.row_mut(row))
        && let Some(cell) = line.cells_mut().get_mut(usize::from(col))
    {
        *cell = Cell {
            ch,
            fg,
            bg,
            flags: CellFlags::default(),
        };
    }
}

/// How far a drawn channel may lie from the computed one.
const TOLERANCE: i32 = 2;

fn channels(colour: Rgb) -> [f32; 3] {
    [16, 8, 0].map(|shift| ((colour >> shift) & 0xFF) as f32 / 255.0)
}

/// The pixels of a cell of the first pane in `image`, row by row.
fn cell_pixels(app: &App, image: &Image, col: u16, row: u16) -> Vec<[u8; 3]> {
    let (xs, ys) = pixels_of(app, col, row);
    ys.flat_map(|y| xs.clone().map(move |x| (x, y)))
        .map(|(x, y)| rgb(image, x, y))
        .collect()
}

fn near(pixels: &[[u8; 3]], expected: &[[f32; 3]], tolerance: i32) -> bool {
    pixels.len() == expected.len()
        && pixels.iter().zip(expected).all(|(pixel, wanted)| {
            pixel.iter().zip(wanted).all(|(&value, &wanted)| {
                (i32::from(value) - (wanted * 255.0).round() as i32).abs() <= tolerance
            })
        })
}

/// Whether a font glyph is blended as the system's gamma and contrast ask, each
/// channel by its own value and the contrast by the brightness of the text. The
/// text colours have channels far from their brightness, so that mixing the two
/// up shows.
fn verify_gamma(app: &mut App) -> Result<Option<bool>, String> {
    /// A glyph with many antialiased pixels.
    const PROBE: char = '@';
    const COLOURS: [(Rgb, Rgb); 2] = [(0xF0_60_20, 0x00_00_00), (0x20_50_C0, 0xFF_FF_FF)];
    for (col, (fg, bg)) in (0..).zip(COLOURS) {
        put(app, col, 4, PROBE, fg, bg);
    }
    let image = redraw(app, Redraw::All)?;
    let coverage = app.renderer.text_coverage(PROBE).map_err(render_error)?;
    let settings = app.renderer.text_settings();

    let (mut matches, mut telling) = (true, false);
    for (col, (fg, bg)) in (0..).zip(COLOURS) {
        let (fg, bg) = (channels(fg), channels(bg));
        let luma = 0.30 * fg[0] + 0.59 * fg[1] + 0.11 * fg[2];
        let mix = |channel: usize, amount: f32| bg[channel] + (fg[channel] - bg[channel]) * amount;
        let (mut expected, mut plain) = (Vec::new(), Vec::new());
        for &[b, g, r, _] in coverage.as_chunks::<4>().0 {
            let raw = [r, g, b].map(|value| f32::from(value) / 255.0);
            expected.push(std::array::from_fn(|channel| {
                let amount = settings.corrected(raw[channel], fg[channel], luma);
                mix(channel, amount)
            }));
            plain.push(std::array::from_fn(|channel| mix(channel, raw[channel])));
        }
        let pixels = cell_pixels(app, &image, col, 4);
        matches &= near(&pixels, &expected, TOLERANCE);
        // Would the glyph drawn without any correction be noticed?
        let uncorrected: Vec<[u8; 3]> = plain
            .iter()
            .map(|pixel: &[f32; 3]| pixel.map(|value| (value * 255.0).round() as u8))
            .collect();
        telling |= !near(&uncorrected, &expected, 2 * TOLERANCE);
    }
    Ok(telling.then_some(matches))
}

/// Whether the shades are the plain mix of their two colours, a quarter, a half
/// and three quarters of the way, whatever the text settings say.
fn verify_shades(app: &mut App) -> Result<bool, String> {
    const FG: Rgb = 0xE0_90_30;
    const BG: Rgb = 0x10_20_40;
    for (col, ch) in (0..).zip(['░', '▒', '▓']) {
        put(app, col, 3, ch, FG, BG);
    }
    put(app, 3, 3, '░', BG, FG);
    let image = redraw(app, Redraw::All)?;
    let (fg, bg) = (channels(FG), channels(BG));
    let mixed = (0..).zip([0.25, 0.50, 0.75]).all(|(col, amount)| {
        let wanted: [f32; 3] = std::array::from_fn(|c| bg[c] + (fg[c] - bg[c]) * amount);
        let pixels = cell_pixels(app, &image, col, 3);
        near(&pixels, &vec![wanted; pixels.len()], 1)
    });
    // A light shade with the colours swapped is a dark shade.
    Ok(mixed && cell_pixels(app, &image, 3, 3) == cell_pixels(app, &image, 2, 3))
}

/// The colour of a segment of the prompt, and the colour beside it.
const SEGMENT: Rgb = 0x30_60_C0;
const BESIDE: Rgb = 0xC0_A0_40;

/// A row as a prompt draws it: segments that end in each kind of filled
/// separator, then the thin ones in white on black.
fn put_prompt(app: &mut App) {
    // A separator has the colour of the segment it ends; `None` is a space of
    // that colour.
    const FILLED: [Option<char>; 12] = [
        None,
        Some('\u{E0B0}'),
        None,
        Some('\u{E0B2}'),
        None,
        Some('\u{E0B6}'),
        None,
        Some('\u{E0B4}'),
        None,
        Some('\u{E0B8}'),
        Some('\u{E0BE}'),
        None,
    ];
    for (col, ch) in (0..).zip(FILLED) {
        match ch {
            Some(ch) => put(app, col, 0, ch, SEGMENT, BESIDE),
            // The space after the first separator has the other colour.
            None if col == 2 => put(app, col, 0, ' ', 0, BESIDE),
            None => put(app, col, 0, ' ', 0, SEGMENT),
        }
    }
    for (col, ch) in (12..).zip(['\u{E0B1}', '\u{E0B3}', '\u{E0B5}', '\u{E0B9}']) {
        put(app, col, 0, ch, 0xFF_FF_FF, 0);
    }
}

/// Whether the filled separators of [`put_prompt`] reach their neighbours with
/// no other colour in between and keep their shapes, and the thin ones are grey.
fn verify_prompt(app: &App, image: &Image) -> bool {
    let colour = |rgb: Rgb| [16, 8, 0].map(|shift| (rgb >> shift) as u8);
    let (segment, beside) = (colour(SEGMENT), colour(BESIDE));
    let all = |xs: std::ops::Range<u32>, mut ys: std::ops::Range<u32>| {
        ys.all(|y| xs.clone().all(|x| rgb(image, x, y) == segment))
    };
    // The left and the right column and the top and the bottom row of a cell.
    let left = |col| {
        let (xs, ys) = pixels_of(app, col, 0);
        all(xs.start..xs.start + 1, ys)
    };
    let right = |col| {
        let (xs, ys) = pixels_of(app, col, 0);
        all(xs.end - 1..xs.end, ys)
    };
    let top = |col| {
        let (xs, ys) = pixels_of(app, col, 0);
        all(xs, ys.start..ys.start + 1)
    };
    let bottom = |col| {
        let (xs, ys) = pixels_of(app, col, 0);
        all(xs, ys.end - 1..ys.end)
    };
    // Whether a corner of a cell has the colour beside the segment.
    let empty = |col, at_right: bool, at_bottom: bool| {
        let (xs, ys) = pixels_of(app, col, 0);
        let x = if at_right { xs.end - 1 } else { xs.start };
        let y = if at_bottom { ys.end - 1 } else { ys.start };
        rgb(image, x, y) == beside
    };
    let joins = right(0)
        && left(1)
        && right(3)
        && left(4)
        && right(5)
        && left(6)
        && right(6)
        && left(7)
        && right(8)
        && left(9)
        && bottom(9)
        && right(10)
        && top(10)
        && left(11);
    let shaped = empty(1, true, false)
        && empty(1, true, true)
        && empty(3, false, false)
        && empty(5, false, true)
        && empty(7, true, false)
        && empty(9, true, false)
        && empty(10, false, true);
    // The triangles end in a point that only partly covers its pixel.
    let pointed = [(1, true), (3, false)].into_iter().all(|(col, at_right)| {
        let (xs, ys) = pixels_of(app, col, 0);
        let x = if at_right { xs.end - 1 } else { xs.start };
        let tip = rgb(image, x, ys.start + (ys.end - ys.start) / 2);
        tip != segment && tip != beside
    });
    let thin = (12..16).all(|col| {
        let pixels = cell_pixels(app, image, col, 0);
        pixels.iter().all(|&[r, g, b]| r == g && g == b)
            && pixels.iter().any(|&[r, _, _]| r > 0x80)
            && pixels.contains(&[0; 3])
    });
    joins && shaped && pointed && thin
}

/// Draws known glyphs on an empty screen and looks at what arrived in the back
/// buffer: box drawing lines must run unbroken across cells, prompt separators
/// must join their segments, text symbols must be real glyphs in a mix of their
/// two colours, shades must be plain mixes and font glyphs corrected as the
/// settings say.
fn verify_glyph_pixels(app: &mut App) -> Result<Glyphs, String> {
    const WHITE: Rgb = 0xFF_FF_FF;
    const GREEN: Rgb = 0x00_FF_00;
    for pane in &mut app.scene.panes {
        let blank = Cell::blank(WHITE, pane.background);
        for row in 0..pane.rows() {
            if let Some(line) = pane.row_mut(row) {
                line.clear(blank);
            }
        }
        pane.cursor.visible = false;
    }
    for col in 0..6 {
        let ch = if col == 3 { '┼' } else { '─' };
        put(app, col, 1, ch, WHITE, 0);
    }
    for row in 1..4 {
        put(app, 8, row, '│', WHITE, 0);
    }
    // Circle for record, star, corner, warning sign; then the warning sign again
    // with the selector that makes it an emoji.
    const SYMBOLS: [char; 4] = ['\u{23FA}', '\u{273B}', '\u{23BF}', '\u{26A0}'];
    for (col, ch) in (0..).zip(SYMBOLS) {
        put(app, col, 2, ch, GREEN, 0);
    }
    put(app, 4, 2, '\u{26A0}', GREEN, 0);
    if let Some(line) = app.scene.panes.first_mut().and_then(|pane| pane.row_mut(2)) {
        line.push_zero_width(4, '\u{FE0F}');
    }
    put_prompt(app);
    // Made anew, so that a placeholder for any of them is counted.
    app.renderer.forget_glyphs();
    let before = app.renderer.stats();
    let image = redraw(app, Redraw::All)?;
    let after = app.renderer.stats();
    let real = after.rasterized > before.rasterized
        && after.failed == before.failed
        && after.missing == before.missing;

    let white = [0xFF; 3];
    let (left, row) = pixels_of(app, 0, 1);
    let (right, _) = pixels_of(app, 5, 1);
    let across = row
        .clone()
        .any(|y| (left.start..right.end).all(|x| rgb(&image, x, y) == white));
    let (column, top) = pixels_of(app, 8, 1);
    let (_, bottom) = pixels_of(app, 8, 3);
    let down = column
        .clone()
        .any(|x| (top.start..bottom.end).all(|y| rgb(&image, x, y) == white));

    // Green on black: red or blue can only come from a colour glyph.
    let only_green = |col: u16| {
        let pixels = cell_pixels(app, &image, col, 2);
        pixels.iter().all(|&[r, _, b]| r == 0 && b == 0) && pixels.iter().any(|&[_, g, _]| g > 0)
    };
    let monochrome = real
        && (0..4).all(only_green)
        && cell_pixels(app, &image, 4, 2)
            .iter()
            .any(|&[r, _, _]| r > 0);

    let prompt_joins = real && verify_prompt(app, &image);
    let shades_plain = verify_shades(app)?;
    let gamma_applied = verify_gamma(app)?;

    app.scene
        .layout(app.renderer.size(), app.renderer.metrics());
    Ok(Glyphs {
        lines_join: across && down,
        prompt_joins,
        symbols_monochrome: monochrome,
        shades_plain,
        gamma_applied,
    })
}

/// The glyph checks at the sizes of 100, 125, 150 and 200 %.
fn verify_glyphs(app: &mut App) -> Result<Glyphs, String> {
    let original = app.dpi;
    let mut all = Glyphs {
        lines_join: true,
        prompt_joins: true,
        symbols_monochrome: true,
        shades_plain: true,
        gamma_applied: None,
    };
    for dpi in [96, 120, 144, 192, original] {
        app.renderer.set_dpi(dpi).map_err(render_error)?;
        app.dpi = dpi;
        app.scene
            .layout(app.renderer.size(), app.renderer.metrics());
        let one = verify_glyph_pixels(app)?;
        all.lines_join &= one.lines_join;
        all.prompt_joins &= one.prompt_joins;
        all.symbols_monochrome &= one.symbols_monochrome;
        all.shades_plain &= one.shades_plain;
        all.gamma_applied = match one.gamma_applied {
            Some(ok) => Some(ok && all.gamma_applied.unwrap_or(true)),
            None => all.gamma_applied,
        };
    }
    Ok(all)
}

/// Frames of one partial-redraw comparison of a surface.
const SURFACE_STEPS: u16 = 4;
/// Longest wait for the swap chain of a further window.
const SURFACE_WAIT: Duration = Duration::from_millis(100);

/// A window of the test and the surface that draws its panes.
struct View {
    // Declared first: the swap chain goes before its window.
    surface: Surface,
    window: Window,
    scene: Scene,
    /// What the window is called if it is seen with the focus.
    name: &'static str,
    focus: Rc<FocusLog>,
}

/// Destroys a test window. Destroying any window of this program still asks
/// its message loop to end, which must not reach the loop of the main window.
fn destroy(window: Window) {
    drop(window);
    let mut messages = 0;
    window::pump(&mut messages);
}

fn fonts_of(dpi: u32) -> Result<Fonts, String> {
    Fonts::new(FontKey::new(dpi)).map_err(|e| format!("setting up DirectWrite failed: {e}"))
}

/// The client size that holds `cells` columns and rows at `dpi`.
fn client_of(dpi: u32, cells: (u32, u32)) -> Result<(u32, u32), String> {
    Ok(fonts_of(dpi)?.cell.client_size(cells.0, cells.1))
}

/// A renderer of its own, apart from the one of the main window.
fn new_engine(app: &App) -> Result<Engine, String> {
    let device = DeviceThread::spawn(app.options.device)?.join()?;
    Engine::new(device, fonts_of(app.dpi)?, false).map_err(render_error)
}

/// A window of this client size shown without activation, with a surface of
/// `dpi` and panes that fill it.
fn open_view(
    app: &App,
    engine: &mut Engine,
    dpi: u32,
    client: (u32, u32),
    name: &'static str,
) -> Result<View, String> {
    let options = WindowOptions {
        activate: false,
        oversize: true,
    };
    let window = Window::create(&app.class, options)?;
    window.set_client_size(client.0, client.1)?;
    window.show();
    app.focus.sample(&window, name, "shown");
    app.focus.sample(&app.window, "main", "another_shown");
    let size = window.client_size()?;
    let surface = engine
        .open(window.hwnd(), size, dpi)
        .map_err(render_error)?;
    let mut scene = Scene::new(app.options.panes);
    scene.layout(size, surface.metrics());
    Ok(View {
        surface,
        window,
        scene,
        name,
        focus: Rc::clone(&app.focus),
    })
}

fn close_view(app: &App, engine: &mut Engine, view: View) {
    view.focus.sample(&view.window, view.name, "closing");
    let View {
        surface, window, ..
    } = view;
    engine.close(surface);
    destroy(window);
    app.focus.sample(&app.window, "main", "another_destroyed");
}

/// A complete redraw of a view, read back.
fn picture(engine: &mut Engine, view: &mut View) -> Result<Image, String> {
    view.surface
        .render(engine, &view.scene.panes, Redraw::All)
        .map_err(render_error)?;
    view.surface.read_back(engine).map_err(render_error)
}

/// Draws what changed and presents it. Whether it reached the screen.
fn put_on_screen(engine: &mut Engine, view: &mut View) -> Result<bool, String> {
    if let Some(object) = view.surface.waitable() {
        window::wait_one(object, SURFACE_WAIT);
    }
    view.surface
        .render(engine, &view.scene.panes, Redraw::Damaged)
        .map_err(render_error)?;
    let presented = view
        .surface
        .present(&mut view.scene.panes, 1)
        .map_err(render_error)?;
    view.focus.sample(&view.window, view.name, "presented");
    Ok(presented == Presented::Shown)
}

/// Both buffers complete and nothing pending.
fn complete_view(engine: &mut Engine, view: &mut View) -> Result<bool, String> {
    view.surface.invalidate();
    let mut shown = true;
    for _ in 0..3 {
        shown &= put_on_screen(engine, view)?;
    }
    Ok(shown && !view.surface.needs_frame(&view.scene.panes))
}

/// What one surface alone draws into a window of this client size.
fn alone(app: &App, engine: &mut Engine, dpi: u32, client: (u32, u32)) -> Result<Image, String> {
    let mut view = open_view(app, engine, dpi, client, "alone")?;
    let shown = complete_view(engine, &mut view)?;
    let image = picture(engine, &mut view)?;
    close_view(app, engine, view);
    if shown {
        Ok(image)
    } else {
        Err("a test window did not reach the screen".to_owned())
    }
}

/// Changes a row, draws only that and compares with a complete redraw, then
/// puts it on screen.
fn partial_step(engine: &mut Engine, view: &mut View, step: u16) -> Result<bool, String> {
    let index = usize::from(step) % view.scene.panes.len().max(1);
    view.scene.change_row(index, 2 + 3 * step);
    view.surface
        .render(engine, &view.scene.panes, Redraw::Damaged)
        .map_err(render_error)?;
    let partial = view.surface.read_back(engine).map_err(render_error)?;
    let equal = partial == picture(engine, view)?;
    Ok(put_on_screen(engine, view)? && equal)
}

/// Partial redraws of two views in turn, so that the other is drawn in between.
fn partial_on_two(engine: &mut Engine, views: [&mut View; 2]) -> Result<bool, String> {
    let [first, second] = views;
    let mut equal = complete_view(engine, first)? && complete_view(engine, second)?;
    for step in 0..SURFACE_STEPS {
        for view in [&mut *first, &mut *second] {
            equal &= partial_step(engine, view, step)?;
        }
    }
    Ok(equal)
}

/// Frames with the geometry of `panes` but other content and keys, without
/// damage: the panes of another tab that have been on screen before.
fn other_tab(panes: &[PaneFrame]) -> Vec<PaneFrame> {
    (101..)
        .zip(panes)
        .map(|(key, pane)| {
            let mut other = PaneFrame::new(pane.rect, pane.cols(), pane.rows(), pane.background);
            other.key = key;
            for row in 0..other.rows() {
                if let Some(line) = other.row_mut(row) {
                    for (col, cell) in line.cells_mut().iter_mut().enumerate() {
                        if (col + usize::from(row)) % 3 == 0 {
                            cell.ch = 'B';
                            cell.fg = 0xE0_C0_40;
                        }
                    }
                }
            }
            other.damage.clear();
            other
        })
        .collect()
}

/// Whether frames that replace others of the same geometry are painted, in both
/// buffers, and whether the same frames again draw nothing.
fn verify_keys(engine: &mut Engine, view: &mut View) -> Result<(bool, bool), String> {
    for (key, pane) in (1..).zip(&mut view.scene.panes) {
        pane.key = key;
    }
    let mut repainted = complete_view(engine, view)?;
    let mut nothing = true;
    let mut hidden = other_tab(&view.scene.panes);
    // To the other tab and back.
    for _ in 0..2 {
        let before = picture(engine, view)?;
        complete_view(engine, view)?;
        std::mem::swap(&mut view.scene.panes, &mut hidden);
        repainted &= view.surface.needs_frame(&view.scene.panes);
        // The two buffers, one after the other.
        for _ in 0..2 {
            view.surface
                .render(engine, &view.scene.panes, Redraw::Damaged)
                .map_err(render_error)?;
            repainted &= engine.instances() > 0;
            let partial = view.surface.read_back(engine).map_err(render_error)?;
            let full = picture(engine, view)?;
            // The second comparison says that the first one can fail.
            repainted &= partial == full && full != before;
            repainted &= put_on_screen(engine, view)?;
        }
        nothing &= !view.surface.needs_frame(&view.scene.panes);
        view.surface
            .render(engine, &view.scene.panes, Redraw::Damaged)
            .map_err(render_error)?;
        nothing &= engine.instances() == 0;
    }
    Ok((repainted, nothing))
}

fn is_foreign<T>(result: Result<T, RenderError>) -> bool {
    matches!(result, Err(RenderError::ForeignEngine))
}

/// Whether a surface refuses an engine that did not open it, with and without a
/// swap chain, and is left as it was.
fn verify_foreign_engine(app: &App, engine: &mut Engine, view: &mut View) -> Result<bool, String> {
    let mut stranger = new_engine(app)?;
    let before = picture(engine, view)?;
    let (size, dpi) = (view.surface.size(), view.surface.dpi());
    let (surface, panes) = (&mut view.surface, &view.scene.panes);
    // Each call is made only if the ones before were refused: one that is not
    // may cross devices.
    let mut refused = is_foreign(surface.restore(&mut stranger))
        && is_foreign(surface.render(&mut stranger, panes, Redraw::All))
        && is_foreign(surface.resize(&mut stranger, (size.0 / 2, size.1 / 2)))
        && is_foreign(surface.set_dpi(&mut stranger, dpi + 48))
        && is_foreign(surface.read_back(&stranger));
    refused &= surface.is_current() && surface.size() == size && surface.dpi() == dpi;
    refused &= picture(engine, view)? == before;
    view.surface.release();
    refused &= is_foreign(view.surface.restore(&mut stranger)) && !view.surface.is_current();
    view.surface.restore(engine).map_err(render_error)?;
    Ok(refused && complete_view(engine, view)? && picture(engine, view)? == before)
}

/// Whether a surface keeps drawing right while the atlas it shares with another
/// is replaced by a bigger one and then emptied and filled again under it.
fn verify_atlas_on_two(
    app: &App,
    engine: &mut Engine,
    busy: &mut View,
    client: (u32, u32),
) -> Result<bool, String> {
    let mut quiet = open_view(app, engine, app.dpi, client, "second")?;
    let mut unharmed = complete_view(engine, busy)? && complete_view(engine, &mut quiet)?;
    let mut reference = picture(engine, &mut quiet)?;
    let start = engine.stats();
    // Growths and flushes since then that have been checked.
    let mut seen = (0, 0);
    let mut next = 0x4E00;
    for _ in 0..BATCHES {
        new_glyphs(&mut busy.scene.panes, &mut next);
        unharmed &= put_on_screen(engine, busy)?;
        let stats = engine.stats();
        let now = (
            stats.atlas_growths - start.atlas_growths,
            stats.atlas_resets - start.atlas_resets,
        );
        if now != seen {
            seen = now;
            // All of it from the atlas as it is now, then only a row.
            unharmed &= picture(engine, &mut quiet)? == reference;
            let step = u16::try_from(seen.1).unwrap_or(0);
            unharmed &= partial_step(engine, &mut quiet, step)?;
            reference = picture(engine, &mut quiet)?;
        }
        // Only the second flush comes after every slot has been used again,
        // those of the quiet surface included.
        if seen.1 >= 2 {
            break;
        }
    }
    // Without the growth and both flushes the checks above have not seen it.
    unharmed &= seen.0 >= 1 && seen.1 >= 2;
    close_view(app, engine, quiet);
    Ok(unharmed)
}

/// What the checks of several surfaces on one device found.
struct Surfaces {
    two_match: bool,
    closed_leaves_other: bool,
    rebuild: bool,
    keys_repaint: bool,
    same_draws_nothing: bool,
    two_dpis: bool,
    foreign_refused: bool,
    atlas_shared: bool,
    /// Video memory of the atlases with two DPIs in use.
    two_dpi_atlas_bytes: u64,
}

impl Surfaces {
    fn ok(&self) -> bool {
        self.two_match
            && self.closed_leaves_other
            && self.rebuild
            && self.keys_repaint
            && self.same_draws_nothing
            && self.two_dpis
            && self.foreign_refused
            && self.atlas_shared
    }
}

/// Two windows with a surface each on one device of their own, apart from the
/// window of the other checks.
fn verify_surfaces(app: &App) -> Result<Surfaces, String> {
    let dpi = app.dpi;
    let other_dpi = if dpi == 144 { 96 } else { 144 };
    let first_client = client_of(dpi, (120, 30))?;
    let second_client = client_of(dpi, (90, 22))?;
    let step = |name| app.focus.step.set(name);
    let mut engine = new_engine(app)?;

    step("two_surfaces");
    let first_alone = alone(app, &mut engine, dpi, first_client)?;
    let second_alone = alone(app, &mut engine, dpi, second_client)?;

    let mut first = open_view(app, &mut engine, dpi, first_client, "first")?;
    let mut second = open_view(app, &mut engine, dpi, second_client, "second")?;
    // The second was opened last and drawn last: the first must not have taken
    // over its size.
    let mut two_match = complete_view(&mut engine, &mut first)?
        && complete_view(&mut engine, &mut second)?
        && picture(&mut engine, &mut first)? == first_alone
        && picture(&mut engine, &mut second)? == second_alone
        && first.surface.size() != second.surface.size()
        && engine.font_sets() == 1;
    two_match &= partial_on_two(&mut engine, [&mut first, &mut second])?;

    step("rebuild");
    let before = (
        picture(&mut engine, &mut first)?,
        picture(&mut engine, &mut second)?,
    );
    let rebuilds = engine.rebuilds();
    engine.rebuild().map_err(render_error)?;
    let mut rebuild = engine.rebuilds() == rebuilds + 1
        && [&first, &second].iter().all(|view| {
            !view.surface.is_current()
                && view.surface.waitable().is_none()
                && view.surface.needs_frame(&view.scene.panes)
        });
    rebuild &= put_on_screen(&mut engine, &mut first)?
        && put_on_screen(&mut engine, &mut second)?
        && picture(&mut engine, &mut first)? == before.0
        && picture(&mut engine, &mut second)? == before.1
        && partial_on_two(&mut engine, [&mut first, &mut second])?;

    step("keys");
    let (keys_repaint, same_draws_nothing) = verify_keys(&mut engine, &mut first)?;

    step("foreign_engine");
    let foreign_refused = verify_foreign_engine(app, &mut engine, &mut first)?;

    step("close_one");
    let kept = picture(&mut engine, &mut first)?;
    close_view(app, &mut engine, second);
    let mut closed_leaves_other =
        complete_view(&mut engine, &mut first)? && picture(&mut engine, &mut first)? == kept;
    first.scene.change_row(0, 1);
    closed_leaves_other &=
        put_on_screen(&mut engine, &mut first)? && picture(&mut engine, &mut first)? != kept;

    // Two DPIs at once, each with its own metrics, fonts and atlas. The
    // references come from surfaces that have never had another DPI.
    step("two_dpis");
    let new_client = client_of(other_dpi, (90, 22))?;
    let same_window = alone(app, &mut engine, other_dpi, second_client)?;
    let new_window = alone(app, &mut engine, other_dpi, new_client)?;
    let kept = picture(&mut engine, &mut first)?;
    let mut second = open_view(app, &mut engine, dpi, second_client, "second")?;
    let mut two_dpis = complete_view(&mut engine, &mut second)? && engine.font_sets() == 1;
    // First without a resize, so that the constants alone have to follow.
    second
        .surface
        .set_dpi(&mut engine, other_dpi)
        .map_err(render_error)?;
    second
        .scene
        .layout(second.surface.size(), second.surface.metrics());
    two_dpis &= complete_view(&mut engine, &mut second)?
        && picture(&mut engine, &mut second)? == same_window
        && picture(&mut engine, &mut first)? == kept;
    // Then the window takes its new size, as after a change of DPI.
    second.window.set_client_size(new_client.0, new_client.1)?;
    let size = second.window.client_size()?;
    second
        .surface
        .resize(&mut engine, size)
        .map_err(render_error)?;
    second.scene.layout(size, second.surface.metrics());
    two_dpis &= complete_view(&mut engine, &mut second)?
        && picture(&mut engine, &mut second)? == new_window
        && picture(&mut engine, &mut first)? == kept;
    let two_dpi_atlas_bytes = engine.atlas_bytes();
    two_dpis &= engine.font_sets() == 2
        && first.surface.dpi() == dpi
        && second.surface.dpi() == other_dpi
        && first.surface.metrics() == fonts_of(dpi)?.cell
        && second.surface.metrics() == fonts_of(other_dpi)?.cell
        && first.surface.metrics() != second.surface.metrics();
    close_view(app, &mut engine, second);
    two_dpis &= engine.font_sets() == 1 && picture(&mut engine, &mut first)? == kept;

    step("atlas_on_two");
    let atlas_shared = verify_atlas_on_two(app, &mut engine, &mut first, second_client)?;
    close_view(app, &mut engine, first);

    Ok(Surfaces {
        two_match,
        closed_leaves_other,
        rebuild,
        keys_repaint,
        same_draws_nothing,
        two_dpis,
        foreign_refused,
        atlas_shared,
        two_dpi_atlas_bytes,
    })
}

/// Whether the panes cover the window as laid out for its size.
fn laid_out(app: &App, size: (u32, u32), cells: (u32, u32)) -> bool {
    let metrics = app.renderer.metrics();
    let panes = &app.scene.panes;
    let grids = panes
        .iter()
        .all(|pane| (pane.cols(), pane.rows()) == metrics.grid(pane.rect.width, pane.rect.height));
    let corner = panes.last().map(|pane| {
        (
            pane.rect.x + pane.rect.width,
            pane.rect.y + pane.rect.height,
        )
    });
    let single = panes.len() != 1
        || panes
            .first()
            .is_some_and(|pane| (u32::from(pane.cols()), u32::from(pane.rows())) == cells);
    grids && single && corner == Some(size)
}

pub(super) fn run(app: &RefCell<App>, window: &Window) -> Result<(), String> {
    let focus = with_app(app, |app| Ok(Rc::clone(&app.focus)))?;
    focus.step.set("start");
    focus.sample(window, "main", "shown");
    settle(app, window)?;
    let mut json = with_app(app, |app| app.header("self_test"))?;

    focus.step.set("resize");
    let mut resized = true;
    for (cols, rows) in [(100, 30), (200, 60), (80, 24), (120, 30)] {
        let size = with_app(app, |app| {
            Ok(app.renderer.metrics().client_size(cols, rows))
        })?;
        window.set_client_size(size.0, size.1)?;
        settle(app, window)?;
        resized &= with_app(app, |app| {
            Ok(app.renderer.size() == size
                && laid_out(app, size, (cols, rows))
                && !app.renderer.needs_frame(&app.scene.panes))
        })?;
    }
    json.raw("resize_ok", resized);

    focus.step.set("minimise");
    window.minimise();
    settle(app, window)?;
    let before = with_app(app, |app| {
        app.scene.change_row(0, 0);
        Ok(app.frames)
    })?;
    settle(app, window)?;
    let while_minimised = with_app(app, |app| Ok(app.frames))? - before;
    let minimised = window.is_minimised();
    window.show();
    focus.sample(window, "main", "restored");
    settle(app, window)?;
    let after_restore = with_app(app, |app| Ok(app.frames))? - before - while_minimised;
    json.raw("was_minimised", minimised)
        .raw("frames_while_minimised", while_minimised)
        .raw("frames_after_restore", after_restore);

    focus.step.set("modal_paint");
    let modal = verify_modal_paint(app, window)?;
    json.raw("modal_paint_draws", modal);

    with_app(app, |app| {
        focus.step.set("single_window");
        let partial = verify_partial(app)?;
        // Wide and fallback glyphs are on screen, so the checks cover them.
        let wide = app.scene.panes.iter().any(|pane| {
            pane.row(2).is_some_and(|row| {
                row.cells()
                    .iter()
                    .any(|cell| cell.flags.contains(CellFlags::WIDE))
            })
        });
        let rebuild = verify_rebuild(app)?;
        let dpi = verify_dpi_change(app)?;
        let fault = verify_glyph_fault(app)?;
        let glyphs = verify_glyphs(app)?;
        let (grown, flushed) = verify_atlas(app)?;
        let after = verify_partial(app)?;
        focus.step.set("pictures");
        let pictures = picture_test::verify(app)?;
        let surfaces = verify_surfaces(app)?;
        focus.step.set("end");
        focus.sample(window, "main", "closing");
        let ok = resized
            && while_minimised == 0
            && after_restore > 0
            && modal
            && partial
            && rebuild
            && dpi
            && fault
            && glyphs.lines_join
            && glyphs.prompt_joins
            && glyphs.symbols_monochrome
            && glyphs.shades_plain
            && glyphs.gamma_applied != Some(false)
            && grown
            && flushed
            && after
            && pictures.ok()
            && surfaces.ok()
            && !app.focus.taken();
        json.raw("partial_matches_full", partial)
            .raw("has_wide_cells", wide)
            .raw("rebuild_matches", rebuild)
            .raw("dpi_change_matches", dpi)
            .raw("glyph_fault_survived", fault)
            .raw("lines_join", glyphs.lines_join)
            .raw("prompt_joins", glyphs.prompt_joins)
            .raw("symbols_monochrome", glyphs.symbols_monochrome)
            .raw("shades_plain", glyphs.shades_plain)
            .raw("atlas_growth_matches", grown)
            .raw("atlas_flush_matches", flushed)
            .raw("partial_after_all_matches", after)
            .raw("picture_shapes", pictures.shapes)
            .raw("picture_text", pictures.text)
            .raw("picture_partial_matches_full", pictures.partial)
            .raw("picture_presents_its_frame", pictures.presents)
            .raw("two_surfaces_match", surfaces.two_match)
            .raw("closed_surface_leaves_other", surfaces.closed_leaves_other)
            .raw("two_surfaces_rebuild", surfaces.rebuild)
            .raw("swapped_keys_repaint", surfaces.keys_repaint)
            .raw("same_frames_draw_nothing", surfaces.same_draws_nothing)
            .raw("two_dpi_metrics", surfaces.two_dpis)
            .raw("two_dpi_atlas_bytes", surfaces.two_dpi_atlas_bytes)
            .raw("foreign_engine_refused", surfaces.foreign_refused)
            .raw("atlas_churn_leaves_other", surfaces.atlas_shared)
            .raw("ok", ok);
        match glyphs.gamma_applied {
            Some(applied) => json.raw("gamma_applied", applied),
            None => json.text("gamma_applied", "skipped: the settings correct nothing"),
        };
        app.finish_json(std::mem::take(&mut json))?;
        app.capture()?;
        app.done = true;
        if ok {
            Ok(())
        } else {
            Err("the self test failed; see the JSON line".to_owned())
        }
    })
}
