//! From cells to quads: the fonts and the atlas of one DPI, which every window
//! of that DPI draws from, and what fills the atlas on demand.

use std::rc::Rc;
use std::time::Instant;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;

use super::emoji::Painter;
use super::error::{Context, RenderError};
use super::font::{FontKey, Fonts, Glyph};
use super::gpu::{AtlasTexture, Instance, Pipeline};
use super::presentation::{Presentation, presentation};
use super::{GlyphStats, boxdraw, powerline};
use crate::frame::atlas::{ATLAS_START, Atlas, Entry, GlyphKey, Slot, placeholder_box};
use crate::frame::compose::{self, DRAW_BLANK, DRAW_COLOR, DRAW_PLAIN, Look};
use crate::frame::damage::Tracker;
use crate::frame::geometry::{cell_rect, grid_margins};
use crate::frame::{Frames, MAX_ZERO_WIDTH, PixelRect, Rgb};

/// The GPU side of a font set; it dies with the device.
pub struct SetGpu {
    /// Declared first: it draws into the texture.
    painter: Option<Painter>,
    pub texture: AtlasTexture,
}

/// The fonts of one DPI and the atlas of their glyphs.
pub struct FontSet {
    pub fonts: Fonts,
    pub atlas: Atlas,
    /// `None` without a device, and until a window first draws with these fonts.
    pub gpu: Option<SetGpu>,
    /// Cloned into every surface that draws with this set, so that a set nobody
    /// draws with can be told apart and dropped.
    pub users: Rc<()>,
}

fn empty_atlas(fonts: &Fonts, size: u32) -> Atlas {
    Atlas::new(size, fonts.cell.width, fonts.cell.height)
}

impl FontSet {
    pub fn new(fonts: Fonts) -> Self {
        Self {
            atlas: empty_atlas(&fonts, ATLAS_START),
            fonts,
            gpu: None,
            users: Rc::new(()),
        }
    }

    pub fn key(&self) -> FontKey {
        self.fonts.key()
    }

    /// Whether a surface draws with this set.
    pub fn in_use(&self) -> bool {
        Rc::strong_count(&self.users) > 1
    }

    /// Makes the atlas texture, if there is none.
    pub fn ensure_gpu(
        &mut self,
        pipeline: &Pipeline,
        slot_pixels: &mut Vec<u8>,
    ) -> Result<(), RenderError> {
        if self.gpu.is_none() {
            self.renew(pipeline, ATLAS_START, slot_pixels)?;
        }
        Ok(())
    }

    /// Starts an empty atlas of `size`.
    pub fn renew(
        &mut self,
        pipeline: &Pipeline,
        size: u32,
        slot_pixels: &mut Vec<u8>,
    ) -> Result<(), RenderError> {
        self.gpu = None;
        let texture = AtlasTexture::new(pipeline, size).context("creating the atlas")?;
        self.atlas = empty_atlas(&self.fonts, size);
        let cell = self.fonts.cell;
        for wide in [false, true] {
            let width = cell.width * if wide { 2 } else { 1 };
            slot_pixels.resize((width * cell.height * 4) as usize, 0);
            placeholder_box(slot_pixels, width, cell.height);
            let slot = self.atlas.placeholder(wide);
            texture.upload(pipeline, slot, width, slot_pixels);
        }
        // The interface font has a box of its own, of its own size.
        let (width, height) = self.fonts.interface_slot();
        if let Some(slot) = self.atlas.reserve(width, height) {
            slot_pixels.resize((width * height * 4) as usize, 0);
            placeholder_box(slot_pixels, width, height);
            texture.upload(pipeline, slot, width, slot_pixels);
        }
        self.gpu = Some(SetGpu {
            painter: None,
            texture,
        });
        Ok(())
    }

    /// Gives up the GPU objects and with them the glyphs.
    pub fn release(&mut self) {
        self.gpu = None;
        self.atlas = empty_atlas(&self.fonts, ATLAS_START);
    }
}

/// Buffers and counters that all font sets share.
#[derive(Default)]
pub struct Scratch {
    pub slot_pixels: Vec<u8>,
    pub stats: GlyphStats,
    /// Why the latest placeholder was drawn, until someone asks.
    pub failure: Option<String>,
    /// Makes this character fail to rasterise, for the self test.
    pub fault: Option<char>,
}

/// What one frame draws glyphs with.
pub struct Raster<'a> {
    pub pipeline: &'a Pipeline,
    pub set: &'a mut FontSet,
    pub scratch: &'a mut Scratch,
    /// Colour glyphs are rasterised only once a first frame is on screen.
    pub shown: bool,
}

/// What was found in the atlas for a character, or put into it.
pub enum Lookup<T> {
    Ready(T),
    Deferred,
    Full,
}

/// The characters of one cell.
#[derive(Clone, Copy)]
struct Cluster<'a> {
    ch: char,
    zero_width: &'a [(u16, char)],
}

impl Cluster<'_> {
    fn attached(&self) -> impl Iterator<Item = char> {
        self.zero_width.iter().map(|&(_, ch)| ch)
    }

    /// The zero-width characters that are drawn over a plain glyph: joiners,
    /// variation selectors and tags have no shape of their own.
    fn marks(&self) -> impl Iterator<Item = char> {
        self.attached().filter(|&ch| has_shape(ch))
    }
}

/// Whether a zero-width character has a shape of its own.
pub fn has_shape(ch: char) -> bool {
    !matches!(
        ch,
        '\u{34F}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2060}'..='\u{2064}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// Draws a colour glyph into a slot `width` pixels wide with Direct2D, which is
/// set up at the first one. `text` is the base and the zero-width characters of
/// its cell, so that the selector, keycap and tag sequences shape as one. Skin
/// tone modifiers and what follows a joiner have a width of their own: the
/// terminal puts them into cells of their own, and they are drawn apart.
#[expect(
    clippy::too_many_arguments,
    reason = "the parts of one font set, borrowed apart"
)]
pub fn draw_color(
    pipeline: &Pipeline,
    gpu: &mut SetGpu,
    fonts: &Fonts,
    stats: &mut GlyphStats,
    glyph: &Glyph,
    slot: Slot,
    width: u32,
    text: impl Iterator<Item = char>,
) -> Result<(), RenderError> {
    let painter = match &mut gpu.painter {
        Some(painter) => painter,
        none => {
            let start = Instant::now();
            let painter = Painter::new(&pipeline.device, &gpu.texture.texture)
                .context("setting up Direct2D")?;
            stats.d2d_init_ms += elapsed_ms(start);
            none.insert(painter)
        }
    };
    let start = Instant::now();
    let format = fonts
        .color_format(glyph)
        .context("creating a text format")?;
    let rect = D2D_RECT_F {
        left: f32::from(slot.x),
        top: f32::from(slot.y),
        right: f32::from(slot.x) + width as f32,
        bottom: f32::from(slot.y) + glyph.height() as f32,
    };
    // Each character is at most two units.
    let mut units = [0u16; 2 * (1 + MAX_ZERO_WIDTH)];
    let mut length = 0;
    for ch in text {
        if let Some(room) = units.get_mut(length..length + ch.len_utf16()) {
            length += ch.encode_utf16(room).len();
        }
    }
    painter
        .draw(&units[..length], &format, rect)
        .context("drawing a colour glyph")?;
    stats.color_ms += elapsed_ms(start);
    Ok(())
}

pub fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

pub fn coordinate(value: u32) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

/// A quad over `area` with an empty atlas slot.
pub fn quad(area: PixelRect, fg: Rgb, bg: Rgb, flags: u32) -> Instance {
    Instance {
        origin: [coordinate(area.x), coordinate(area.y)],
        size: [coordinate(area.width), coordinate(area.height)],
        slot: [0; 2],
        fg,
        bg,
        cursor: 0,
        flags,
    }
}

impl Raster<'_> {
    /// Fills `instances` with the cells and backgrounds that `tracker` plans to
    /// redraw and `overlay` with the pictures that go over them. Returns false if a
    /// glyph did not fit into the atlas and `placeholder` does not allow a box
    /// instead.
    pub fn build<F: Frames + ?Sized>(
        &mut self,
        panes: &F,
        tracker: &mut Tracker,
        instances: &mut Vec<Instance>,
        overlay: &mut Vec<Instance>,
        placeholder: bool,
    ) -> Result<bool, RenderError> {
        instances.clear();
        overlay.clear();
        let cell = self.set.fonts.cell;
        for index in 0..panes.len() {
            let pane = panes.frame(index);
            let rect = pane.rect;
            let grid = (pane.cols(), pane.rows());
            // The cells paint their own background, so only what no cell covers
            // is filled: no pixel is shaded twice.
            if tracker.fill(index) {
                for margin in grid_margins(&cell, rect, grid).into_iter().flatten() {
                    instances.push(quad(margin, pane.background, pane.background, DRAW_BLANK));
                }
                if !self.picture(index, pane, tracker, overlay, placeholder)? {
                    return Ok(false);
                }
            }
            let light = compose::is_light(pane.background);
            for row in 0..pane.rows() {
                if !tracker.redraw(index, usize::from(row)) {
                    continue;
                }
                let Some(line) = pane.row(row) else {
                    continue;
                };
                let cells = line.cells();
                for (col, content) in (0..grid.0).zip(cells) {
                    let at = usize::from(col);
                    let Some(look) = compose::look(cells, at, row, &pane.cursor, light) else {
                        continue;
                    };
                    let Some(area) = cell_rect(&cell, rect, grid, col, row, look.wide) else {
                        continue;
                    };
                    let cluster = Cluster {
                        ch: content.ch,
                        zero_width: line.zero_width(col),
                    };
                    let mut instance = quad(area, look.fg, look.bg, look.flags);
                    instance.cursor = look.cursor;
                    let blank = (cluster.ch == ' ' || cluster.ch.is_control())
                        && cluster.zero_width.is_empty();
                    if blank {
                        instance.flags |= DRAW_BLANK;
                    } else {
                        match self.glyph(cluster, &look)? {
                            Lookup::Ready(entry) => {
                                instance.slot = [entry.slot.x, entry.slot.y];
                                instance.flags |= if entry.color { DRAW_COLOR } else { 0 };
                                instance.flags |= if entry.plain { DRAW_PLAIN } else { 0 };
                            }
                            Lookup::Deferred => {
                                tracker.defer(index, usize::from(row));
                                instance.flags |= DRAW_BLANK;
                            }
                            Lookup::Full if placeholder => {
                                self.scratch.stats.overflowed += 1;
                                let at = self.set.atlas.placeholder(look.wide);
                                instance.slot = [at.x, at.y];
                            }
                            Lookup::Full => return Ok(false),
                        }
                    }
                    instances.push(instance);
                }
            }
        }
        Ok(true)
    }

    /// The atlas entry of a cell, rasterising it on first use. A glyph that
    /// cannot be made gets the placeholder, unless the device is gone.
    fn glyph(&mut self, cluster: Cluster<'_>, look: &Look) -> Result<Lookup<Entry>, RenderError> {
        let key = GlyphKey::new(cluster.ch, cluster.attached(), look.style, look.wide);
        if let Some(entry) = self.set.atlas.get(key) {
            return Ok(Lookup::Ready(entry));
        }
        let made = self.make_glyph(key, cluster, look);
        if let Some(failure) = self.set.fonts.take_failure() {
            self.scratch.failure = Some(failure);
        }
        match made {
            Err(error) if !error.is_fatal_to_frame() => {
                self.scratch.stats.failed += 1;
                self.scratch.failure = Some(format!(
                    "U+{:04X} cannot be drawn: {error}",
                    u32::from(cluster.ch)
                ));
                // Remembered, so that it is not tried again in every frame.
                let entry = Entry {
                    slot: self.set.atlas.placeholder(look.wide),
                    color: false,
                    plain: false,
                };
                self.set.atlas.insert(key, entry);
                Ok(Lookup::Ready(entry))
            }
            made => made,
        }
    }

    fn make_glyph(
        &mut self,
        key: GlyphKey,
        cluster: Cluster<'_>,
        look: &Look,
    ) -> Result<Lookup<Entry>, RenderError> {
        if self.scratch.fault == Some(cluster.ch) {
            Err(windows::core::Error::from_hresult(E_FAIL)).context("an injected fault")?;
        }
        // Box drawing and the Powerline characters are drawn from the cell
        // size whatever the fonts have, unless something lies on them.
        if (boxdraw::covers(cluster.ch) || powerline::covers(cluster.ch))
            && cluster.marks().next().is_none()
        {
            return self.make_shape(key, cluster.ch, look.wide);
        }
        let presentation: Presentation = presentation(cluster.ch, cluster.attached());
        let start = Instant::now();
        let FontSet {
            fonts, atlas, gpu, ..
        } = &mut *self.set;
        let stats = &mut self.scratch.stats;
        let glyph = fonts
            .resolve(cluster.ch, look.style, look.wide, presentation)
            .context("choosing a font")?;
        if glyph.fallback {
            stats.fallback_ms += elapsed_ms(start);
        }
        // The first frame must not wait for Direct2D and the emoji font.
        if glyph.color && !self.shown {
            stats.deferred_color += 1;
            return Ok(Lookup::Deferred);
        }
        let Some(slot) = atlas.alloc(look.wide) else {
            return Ok(Lookup::Full);
        };
        let gpu = gpu.as_mut().ok_or(RenderError::NoDevice)?;
        let width = fonts.cell.width * if look.wide { 2 } else { 1 };
        let height = fonts.cell.height;
        if glyph.color {
            let text = std::iter::once(cluster.ch).chain(cluster.attached());
            draw_color(self.pipeline, gpu, fonts, stats, &glyph, slot, width, text)?;
        } else {
            let start = Instant::now();
            let slot_pixels = &mut self.scratch.slot_pixels;
            slot_pixels.clear();
            slot_pixels.resize((width * height * 4) as usize, 0);
            let mut clipped = fonts
                .rasterize(&glyph, width, slot_pixels)
                .context("rasterising a glyph")?;
            for mark in cluster.marks() {
                let found = fonts.mark(&glyph, mark, look.style, fonts.em());
                if let Some(mark) = found.context("finding a mark")? {
                    clipped |= fonts
                        .rasterize(&mark, width, slot_pixels)
                        .context("rasterising a mark")?;
                } else {
                    stats.missing += 1;
                }
            }
            stats.clipped += u32::from(clipped);
            fonts.settings.apply_cleartype_level(slot_pixels);
            gpu.texture.upload(self.pipeline, slot, width, slot_pixels);
            stats.rasterize_ms += elapsed_ms(start);
        }
        stats.fallback += u32::from(glyph.fallback);
        stats.color += u32::from(glyph.color);
        stats.missing += u32::from(glyph.missing);
        Ok(self.insert(
            key,
            Entry {
                slot,
                color: glyph.color,
                plain: false,
            },
        ))
    }

    /// A box drawing character, block element or Powerline character, without
    /// any font.
    fn make_shape(
        &mut self,
        key: GlyphKey,
        ch: char,
        wide: bool,
    ) -> Result<Lookup<Entry>, RenderError> {
        let Some(slot) = self.set.atlas.alloc(wide) else {
            return Ok(Lookup::Full);
        };
        let gpu = self.set.gpu.as_ref().ok_or(RenderError::NoDevice)?;
        let start = Instant::now();
        let width = self.set.fonts.cell.width * if wide { 2 } else { 1 };
        let height = self.set.fonts.cell.height;
        let slot_pixels = &mut self.scratch.slot_pixels;
        slot_pixels.clear();
        slot_pixels.resize((width * height * 4) as usize, 0);
        if powerline::covers(ch) {
            powerline::draw(ch, slot_pixels, width, height);
        } else {
            boxdraw::draw(ch, slot_pixels, width, height);
        }
        gpu.texture.upload(self.pipeline, slot, width, slot_pixels);
        self.scratch.stats.rasterize_ms += elapsed_ms(start);
        Ok(self.insert(
            key,
            Entry {
                slot,
                color: false,
                plain: true,
            },
        ))
    }

    /// Remembers a glyph that was just put into the atlas.
    fn insert(&mut self, key: GlyphKey, entry: Entry) -> Lookup<Entry> {
        self.scratch.stats.rasterized += 1;
        self.set.atlas.insert(key, entry);
        Lookup::Ready(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Joiners, selectors and tags have no shape of their own: rasterised over
    /// their base they would show as boxes.
    #[test]
    fn only_zero_width_characters_with_a_shape_are_marks() {
        let shapeless = [
            '\u{34F}',
            '\u{180B}',
            '\u{180F}',
            '\u{200B}',
            '\u{200D}',
            '\u{200F}',
            '\u{2060}',
            '\u{2064}',
            '\u{FE00}',
            '\u{FE0F}',
            '\u{FEFF}',
            '\u{E0000}',
            '\u{E007F}',
            '\u{E0FFF}',
        ];
        // Combining marks, and the neighbours of the ranges above.
        let shaped = [
            '\u{301}',
            '\u{20E3}',
            '\u{3099}',
            '\u{34E}',
            '\u{350}',
            '\u{180A}',
            '\u{1810}',
            '\u{200A}',
            '\u{2010}',
            '\u{205F}',
            '\u{2065}',
            '\u{FDFF}',
            '\u{FE10}',
            '\u{E1000}',
        ];
        let attached: Vec<(u16, char)> =
            shapeless.iter().chain(&shaped).map(|&ch| (0, ch)).collect();
        let cluster = Cluster {
            ch: 'e',
            zero_width: &attached,
        };
        assert_eq!(cluster.marks().collect::<Vec<_>>(), shaped);
        // The atlas key and colour glyphs still get all of them.
        assert_eq!(cluster.attached().count(), shapeless.len() + shaped.len());
    }
}
