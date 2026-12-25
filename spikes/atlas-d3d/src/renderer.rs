//! Turns the screen into instances, filling the atlas on the way.

use std::time::Instant;

use windows::Win32::Foundation::{HANDLE, RECT};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::core::Result;

use crate::args::Blend;
use crate::atlas::{Atlas, Entry, Slot};
use crate::content::{CURSOR, CURSOR_COL, CURSOR_ROW, Screen, Width};
use crate::damage::Damage;
use crate::emoji::Painter;
use crate::font::Fonts;
use crate::gpu::{
    ATLAS_SIZE, AtlasTexture, FLAG_BLANK, FLAG_COLOR, FLAG_WIDE, Instance, Pipeline, SwapChain,
    Target,
};

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

#[derive(Debug, Default)]
pub struct GlyphStats {
    pub rasterized: u32,
    pub fallback: u32,
    pub color: u32,
    pub missing: u32,
    /// Glyphs that lost pixels outside their cells.
    pub clipped: u32,
    pub atlas_resets: u32,
    /// Characters drawn blank because the screen needs more than the atlas holds.
    pub overflowed: u32,
    /// Time to set up Direct2D at the first colour glyph.
    pub d2d_init_ms: f64,
    /// Time spent on cache misses: choosing a fallback font, rasterising
    /// coverage and uploading it, and drawing colour glyphs.
    pub fallback_ms: f64,
    pub rasterize_ms: f64,
    pub color_ms: f64,
}

pub struct Renderer {
    pipeline: Pipeline,
    chain: SwapChain,
    atlas_texture: AtlasTexture,
    atlas: Atlas,
    pub fonts: Fonts,
    /// `None` only while resizing.
    target: Option<Target>,
    painter: Option<Painter>,
    instances: Vec<Instance>,
    slot_pixels: Vec<u8>,
    spans: Vec<(u32, u32)>,
    dirty: Vec<RECT>,
    blend: Blend,
    grid: (u32, u32),
    pub stats: GlyphStats,
}

impl Renderer {
    /// The parts are created by the caller, which times each step.
    pub fn new(pipeline: Pipeline, chain: SwapChain, fonts: Fonts, blend: Blend) -> Result<Self> {
        let atlas_texture = AtlasTexture::new(&pipeline)?;
        let atlas = Atlas::new(ATLAS_SIZE, fonts.cell.width, fonts.cell.height);
        let mut renderer = Self {
            pipeline,
            chain,
            atlas_texture,
            atlas,
            fonts,
            target: None,
            painter: None,
            instances: Vec::new(),
            slot_pixels: Vec::new(),
            spans: Vec::new(),
            dirty: Vec::new(),
            blend,
            grid: (0, 0),
            stats: GlyphStats::default(),
        };
        renderer.create_target()?;
        Ok(renderer)
    }

    fn create_target(&mut self) -> Result<()> {
        let cell = self.fonts.cell;
        let (width, height) = self.chain.size;
        self.grid = cell.grid(width, height);
        let capacity = self.grid.0 as usize * self.grid.1 as usize;
        self.instances.clear();
        self.instances.reserve(capacity);
        self.spans.reserve(self.grid.1 as usize);
        self.dirty.reserve(self.grid.1 as usize);
        self.target = Some(Target::new(
            &self.pipeline,
            &self.chain,
            (cell.width, cell.height),
            capacity,
        )?);
        Ok(())
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        Target::resize(
            self.target.take(),
            &self.pipeline,
            &mut self.chain,
            width,
            height,
        )?;
        self.create_target()
    }

    /// Takes over new font metrics after a DPI change.
    pub fn set_fonts(&mut self, fonts: Fonts) -> Result<()> {
        self.atlas = Atlas::new(ATLAS_SIZE, fonts.cell.width, fonts.cell.height);
        self.fonts = fonts;
        self.create_target()
    }

    pub fn size(&self) -> (u32, u32) {
        self.chain.size
    }

    pub fn grid(&self) -> (u32, u32) {
        self.grid
    }

    pub fn tearing(&self) -> bool {
        self.chain.tearing
    }

    pub fn adapter(&self) -> &str {
        &self.chain.adapter
    }

    pub fn waitable(&self) -> HANDLE {
        self.chain.waitable()
    }

    pub fn glyphs(&self) -> usize {
        self.atlas.len()
    }

    /// Draws the damaged rows into the back buffer without presenting it.
    pub fn render(&mut self, screen: &Screen, damage: &mut Damage) -> Result<()> {
        if !self.build(screen, damage)? {
            // The atlas filled up: start it over and build the frame again.
            self.atlas.clear();
            self.stats.atlas_resets += 1;
            if !self.build(screen, damage)? {
                self.stats.overflowed += 1;
            }
        }
        match &self.target {
            Some(target) => target.draw(
                &self.pipeline,
                &self.atlas_texture,
                &self.instances,
                damage.full(),
                self.blend,
            ),
            None => Ok(()),
        }
    }

    /// Fills `instances`. Returns false if a glyph did not fit into the atlas.
    fn build(&mut self, screen: &Screen, damage: &Damage) -> Result<bool> {
        self.instances.clear();
        let mut complete = true;
        let rows = screen.rows.min(self.grid.1 as usize);
        let cols = screen.cols.min(self.grid.0 as usize);
        for row in (0..rows).filter(|&row| damage.redraw(row)) {
            let cells = &screen.row(row)[..cols];
            for (col, cell) in cells.iter().enumerate() {
                if cell.width == Width::Spacer {
                    continue;
                }
                let wide = cell.width == Width::Wide;
                let under_cursor =
                    row == CURSOR_ROW && (col == CURSOR_COL || (wide && col + 1 == CURSOR_COL));
                let (fg, bg) = if under_cursor {
                    (cell.bg, CURSOR)
                } else {
                    (cell.fg, cell.bg)
                };
                let mut flags = if wide { FLAG_WIDE } else { 0 };
                let mut slot = Slot::default();
                if cell.ch == ' ' {
                    flags |= FLAG_BLANK;
                } else {
                    match self.glyph(cell.ch, wide)? {
                        Some(entry) => {
                            slot = entry.slot;
                            flags |= if entry.color { FLAG_COLOR } else { 0 };
                        }
                        None => {
                            complete = false;
                            flags |= FLAG_BLANK;
                        }
                    }
                }
                self.instances.push(Instance {
                    cell: [col as u16, row as u16],
                    slot: [slot.x, slot.y],
                    fg,
                    bg,
                    flags,
                });
            }
        }
        Ok(complete)
    }

    /// The atlas entry of a character, rasterising it on first use.
    fn glyph(&mut self, ch: char, wide: bool) -> Result<Option<Entry>> {
        if let Some(entry) = self.atlas.get(ch, wide) {
            return Ok(Some(entry));
        }
        let start = Instant::now();
        let glyph = self.fonts.resolve(ch, wide)?;
        if glyph.fallback {
            self.stats.fallback_ms += elapsed_ms(start);
        }
        let Some(slot) = self.atlas.alloc(wide) else {
            return Ok(None);
        };
        let width = self.fonts.cell.width * if wide { 2 } else { 1 };
        let height = self.fonts.cell.height;
        if glyph.color {
            let painter = match &mut self.painter {
                Some(painter) => painter,
                none => {
                    let start = Instant::now();
                    let painter =
                        Painter::new(self.pipeline.device(), &self.atlas_texture.texture)?;
                    self.stats.d2d_init_ms = elapsed_ms(start);
                    none.insert(painter)
                }
            };
            let start = Instant::now();
            let format = self.fonts.color_format(glyph.em)?;
            let rect = D2D_RECT_F {
                left: f32::from(slot.x),
                top: f32::from(slot.y),
                right: f32::from(slot.x) + width as f32,
                bottom: f32::from(slot.y) + height as f32,
            };
            painter.draw(ch, &format, rect)?;
            self.stats.color_ms += elapsed_ms(start);
        } else {
            let start = Instant::now();
            self.slot_pixels.resize((width * height * 4) as usize, 0);
            let clipped = self.fonts.rasterize(&glyph, width, &mut self.slot_pixels)?;
            self.stats.clipped += u32::from(clipped);
            self.atlas_texture
                .upload(&self.pipeline, slot, width, &self.slot_pixels);
            self.stats.rasterize_ms += elapsed_ms(start);
        }
        self.stats.rasterized += 1;
        self.stats.fallback += u32::from(glyph.fallback);
        self.stats.color += u32::from(glyph.color);
        self.stats.missing += u32::from(glyph.missing);
        let entry = Entry {
            slot,
            color: glyph.color,
        };
        self.atlas.insert(ch, wide, entry);
        Ok(Some(entry))
    }

    /// Presents what `render` drew and advances the damage history.
    pub fn present(&mut self, damage: &mut Damage, sync_interval: u32) -> Result<()> {
        damage.present_spans(&mut self.spans);
        let height = self.fonts.cell.height;
        let (width, limit) = self.chain.size;
        self.dirty.clear();
        self.dirty
            .extend(self.spans.iter().map(|&(first, end)| RECT {
                left: 0,
                top: (first * height).min(limit) as i32,
                right: width as i32,
                bottom: (end * height).min(limit) as i32,
            }));
        self.chain.present(sync_interval, &mut self.dirty)?;
        damage.commit();
        Ok(())
    }

    pub fn read_back(&self) -> Result<(u32, u32, Vec<u8>)> {
        match &self.target {
            Some(target) => target.read_back(&self.pipeline),
            None => Ok((0, 0, Vec::new())),
        }
    }
}
