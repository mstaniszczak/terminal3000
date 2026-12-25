//! Draws pane snapshots into windows: a swap chain per window, a glyph atlas
//! per DPI, and only the rows that changed. [`shared`] holds the pair for
//! several windows; [`Renderer`] is that pair for the application's one window.

mod analysis;
mod blend;
mod boxdraw;
mod device;
mod diagnostics;
mod emoji;
mod error;
mod fit;
mod font;
mod glyphs;
mod gpu;
mod presentation;
pub mod shared;

use std::os::windows::io::BorrowedHandle;

use windows::Win32::Foundation::HWND;

pub use blend::TextSettings;
pub use device::{Device, DeviceThread, lean};
pub use diagnostics::last_input_age_ms;
pub use error::RenderError;
pub use font::{FontKey, Fonts};
pub use gpu::{Image, Presented};

use shared::{Engine, Surface};

use crate::frame::geometry::CellMetrics;
use crate::frame::recovery::DeviceKind;
use crate::frame::{PaneFrame, PixelRect};
use crate::win32;

#[derive(Debug, Default, Clone, Copy)]
pub struct GlyphStats {
    pub rasterized: u32,
    pub fallback: u32,
    pub color: u32,
    pub missing: u32,
    /// Glyphs that lost pixels outside their cells.
    pub clipped: u32,
    pub atlas_growths: u32,
    /// Times the full atlas was flushed.
    pub atlas_resets: u32,
    /// Placeholder boxes drawn because one frame did not fit into the atlas.
    pub overflowed: u32,
    /// Placeholder boxes drawn because a glyph could not be made.
    pub failed: u32,
    /// Colour glyphs put off until after the first frame.
    pub deferred_color: u32,
    /// Time to set up Direct2D at the first colour glyph.
    pub d2d_init_ms: f64,
    /// Time spent on cache misses: choosing a fallback font, rasterising
    /// coverage and uploading it, and drawing colour glyphs.
    pub fallback_ms: f64,
    pub rasterize_ms: f64,
    pub color_ms: f64,
}

/// When each part of the renderer was ready, in 100 ns units of system time.
#[derive(Debug, Default, Clone, Copy)]
pub struct BuildTimes {
    pub swapchain: u64,
    pub shaders: u64,
    pub atlas: u64,
}

/// What a frame redraws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redraw {
    /// What changed, in this frame or the one before it.
    Damaged,
    /// Everything, to compare a partial redraw against.
    All,
}

/// One window: an [`Engine`] and its only [`Surface`].
pub struct Renderer {
    /// Declared first: the swap chain goes before the device.
    surface: Surface,
    engine: Engine,
    /// Makes this character fail to rasterise, for the self test.
    pub fault: Option<char>,
}

impl Renderer {
    pub fn new(
        device: Device,
        hwnd: HWND,
        size: (u32, u32),
        fonts: Fonts,
        tearing: bool,
    ) -> Result<(Self, BuildTimes), RenderError> {
        let mut times = BuildTimes::default();
        let dpi = fonts.key().dpi;
        let mut engine = Engine::new(device, fonts, tearing)?;
        times.shaders = win32::ticks_now();
        let surface = engine.open_timed(hwnd, size, dpi, &mut times)?;
        times.atlas = win32::ticks_now();
        let renderer = Self {
            surface,
            engine,
            fault: None,
        };
        Ok((renderer, times))
    }

    /// Takes over a new client size. Without a device only the size is kept,
    /// for the rebuild.
    pub fn resize(&mut self, size: (u32, u32)) -> Result<(), RenderError> {
        self.surface.resize(&mut self.engine, size)
    }

    /// Takes over the font set of another DPI, with or without a device.
    pub fn set_dpi(&mut self, dpi: u32) -> Result<(), RenderError> {
        self.surface.set_dpi(&mut self.engine, dpi)
    }

    /// Gives up every GPU object, after a failure.
    pub fn discard(&mut self) {
        self.surface.release();
        self.engine.discard();
    }

    /// Whether there is nothing to draw with until a rebuild.
    pub fn is_broken(&self) -> bool {
        self.engine.is_broken() || !self.surface.is_current()
    }

    /// Builds every GPU object anew, as after a device loss. Runs on the
    /// calling thread: there is nothing to draw with until it is done. On
    /// failure the renderer is left without them.
    pub fn rebuild(&mut self) -> Result<(), RenderError> {
        self.discard();
        let result = self
            .engine
            .rebuild()
            .and_then(|()| self.surface.restore(&mut self.engine));
        if result.is_err() {
            self.discard();
        }
        result
    }

    /// Rebuilds after `error` if it means the device is gone, and not too often.
    /// Returns the error otherwise. The next frame redraws everything.
    pub fn recover(&mut self, error: RenderError) -> Result<(), RenderError> {
        if !self.engine.may_recover(&error) {
            return Err(error);
        }
        self.rebuild()
    }

    /// Why a placeholder was drawn since the last call.
    pub fn take_glyph_failure(&mut self) -> Option<String> {
        self.engine.take_glyph_failure()
    }

    /// Asks whether the window can be seen again.
    pub fn test_occlusion(&self) -> Result<Presented, RenderError> {
        self.surface.test_occlusion()
    }

    pub fn size(&self) -> (u32, u32) {
        self.surface.size()
    }

    pub fn metrics(&self) -> CellMetrics {
        self.surface.metrics()
    }

    pub fn font_family(&self) -> &'static str {
        self.engine.family(self.surface.key())
    }

    /// The system settings the text is blended by.
    pub fn text_settings(&self) -> TextSettings {
        self.surface.text_settings()
    }

    pub fn stats(&self) -> GlyphStats {
        self.engine.stats()
    }

    /// Edge of the atlas in pixels.
    pub fn atlas_size(&self) -> u32 {
        self.engine.atlas_of(self.surface.key()).0
    }

    pub fn atlas_glyphs(&self) -> usize {
        self.engine.atlas_of(self.surface.key()).1
    }

    pub fn rebuilds(&self) -> u32 {
        self.engine.rebuilds()
    }

    /// The device in use: its kind, feature level, adapter, and why it is not
    /// the preferred one.
    pub fn device(&self) -> Option<(DeviceKind, i32, &str, Option<&str>)> {
        let (kind, level, fallback) = self.engine.device()?;
        Some((kind, level, self.surface.adapter()?, fallback))
    }

    pub fn tearing(&self) -> bool {
        self.surface.tearing()
    }

    /// The object that is signalled when the swap chain can take a frame.
    pub fn waitable(&self) -> Option<BorrowedHandle<'_>> {
        self.surface.waitable()
    }

    /// The content of the window is unknown, for example before it was shown.
    pub fn invalidate(&mut self) {
        self.surface.invalidate();
    }

    /// Empties the atlas, so that every glyph of the next frame is made and
    /// counted anew; for the self test.
    pub fn forget_glyphs(&mut self) {
        self.engine.forget_glyphs(self.surface.key());
        self.surface.invalidate();
    }

    /// The coverage the atlas holds for a character of the primary font in one
    /// cell, BGRA; for the self test.
    pub fn text_coverage(&mut self, ch: char) -> Result<Vec<u8>, RenderError> {
        self.engine.text_coverage(self.surface.key(), ch)
    }

    /// Marks a pane by the lines around it. They are only painted by complete
    /// frames, so a change redraws everything.
    pub fn set_highlight(&mut self, pane: Option<PixelRect>) {
        self.surface.set_highlight(pane);
    }

    /// Whether something waits to be drawn.
    pub fn needs_frame<F: AsRef<PaneFrame> + AsMut<PaneFrame>>(&self, panes: &[F]) -> bool {
        self.surface.needs_frame(panes)
    }

    /// Whether the pane at `index` has something that waits to be drawn.
    pub fn pane_needs_frame<F: AsRef<PaneFrame> + AsMut<PaneFrame>>(
        &self,
        panes: &[F],
        index: usize,
    ) -> bool {
        self.surface.pane_needs_frame(panes, index)
    }

    /// Draws into the back buffer without presenting it.
    pub fn render<F: AsRef<PaneFrame> + AsMut<PaneFrame>>(
        &mut self,
        panes: &[F],
        redraw: Redraw,
    ) -> Result<(), RenderError> {
        self.engine.set_fault(self.fault);
        self.surface.render(&mut self.engine, panes, redraw)
    }

    /// Presents what `render` drew and clears the damage of the snapshots.
    pub fn present<F: AsRef<PaneFrame> + AsMut<PaneFrame>>(
        &mut self,
        panes: &mut [F],
        sync_interval: u32,
    ) -> Result<Presented, RenderError> {
        self.surface.present(panes, sync_interval)
    }

    /// Copies the back buffer to the CPU.
    pub fn read_back(&self) -> Result<Image, RenderError> {
        self.surface.read_back(&self.engine)
    }
}
