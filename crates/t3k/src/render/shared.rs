//! The renderer of several windows: one [`Engine`] per process, holding the
//! device, the pipeline, the instance buffer and the fonts and atlas of every
//! DPI in use, and one [`Surface`] per window, holding its swap chain, target,
//! damage history and focus frame. Everything runs on the UI thread.
//!
//! A surface is opened by the engine and draws with that one only: every method
//! that takes an engine refuses another. It must be dropped before its window
//! is destroyed. After a device loss the engine is rebuilt
//! once; each surface notices and remakes its swap chain when it next draws.

use std::cell::Cell;
use std::os::windows::io::BorrowedHandle;
use std::rc::Rc;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, RECT};

use super::device::{self, Device};
use super::error::{Context, RenderError};
use super::font::{FontKey, Fonts};
use super::glyphs::{FontSet, Raster, Scratch, quad};
use super::gpu::{Flush, Image, Instance, InstanceBuffer, Pipeline, Presented, SwapChain, Target};
use super::presentation::Presentation;
use super::{BuildTimes, GlyphStats, Redraw, TextSettings};
use crate::frame::atlas::{WhenFull, when_full};
use crate::frame::compose::DRAW_BLANK;
use crate::frame::damage::Tracker;
use crate::frame::geometry::CellMetrics;
use crate::frame::grid::highlight_lines;
use crate::frame::picture::Measure;
use crate::frame::recovery::{DeviceKind, RebuildBudget, retry_on_warp};
use crate::frame::{ACCENT, Frames, PixelRect, SEPARATOR};
use crate::platform;

/// What the engine and its surfaces both see.
#[derive(Default)]
struct Shared {
    /// The number of the device in use; 0 without one.
    generation: Cell<u64>,
    /// Some surface has had a frame on screen.
    shown: Cell<bool>,
}

/// Everything that dies with the device, except what the font sets and the
/// surfaces hold.
struct Core {
    pipeline: Pipeline,
    instances: InstanceBuffer,
    kind: DeviceKind,
    level: i32,
    fallback: Option<String>,
    /// A swap chain has been made on this device, so it works.
    linked: bool,
}

impl Core {
    fn build(device: Device) -> Result<Self, RenderError> {
        let pipeline = Pipeline::new(&device.device).context("creating the pipeline")?;
        let instances =
            InstanceBuffer::new(&pipeline, 1).context("creating the instance buffer")?;
        Ok(Self {
            pipeline,
            instances,
            kind: device.kind,
            level: device.level,
            fallback: device.fallback,
            linked: false,
        })
    }

    /// Builds on `device`. A hardware device that was created but cannot make
    /// the objects is given up for WARP, as one that cannot be created is.
    fn new(device: Device) -> Result<Self, RenderError> {
        let kind = device.kind;
        let requested = device.requested;
        retry_on_warp(kind, Self::build(device), |failure: RenderError| {
            Self::build(warp_instead(requested, &failure)?)
        })
    }
}

/// A WARP device that replaces a hardware one that failed.
fn warp_instead(requested: DeviceKind, failure: &RenderError) -> Result<Device, RenderError> {
    let mut warp = device::create_device(DeviceKind::Warp)?;
    warp.requested = requested;
    warp.fallback = Some(failure.to_string());
    Ok(warp)
}

/// The part of the renderer there is one of per process.
pub struct Engine {
    /// One per DPI that a surface draws with. Declared before the device, which
    /// their textures belong to.
    sets: Vec<FontSet>,
    /// The size of the text of the panes, in points.
    points: f32,
    /// The family of the font of the panes; `None` is the built-in one.
    family: Option<String>,
    /// Counts the changes of the family, see [`FontKey::face`].
    face: u32,
    /// Why the fonts are not of that family, until it is taken, and the change
    /// of family it was last said for.
    font_failure: Option<String>,
    failed_face: Option<u32>,
    /// `None` after a failure, until a rebuild succeeds.
    core: Option<Core>,
    preferred: DeviceKind,
    tearing: bool,
    shared: Rc<Shared>,
    /// Devices built so far; numbers the generations.
    builds: u64,
    instances: Vec<Instance>,
    /// Those of the pictures, until they are put behind the others.
    overlay: Vec<Instance>,
    scratch: Scratch,
    budget: RebuildBudget,
    rebuilds: u32,
}

impl Engine {
    /// `fonts` serve the windows of their DPI; others are made on demand.
    /// `tearing` asks for tearing presents on every swap chain, for the bench.
    pub fn new(device: Device, mut fonts: Fonts, tearing: bool) -> Result<Self, RenderError> {
        let preferred = device.requested;
        let core = Core::new(device)?;
        let shared = Rc::new(Shared::default());
        shared.generation.set(1);
        let FontKey { points, face, .. } = fonts.key();
        let family = fonts.chosen().map(str::to_owned);
        let font_failure = fonts.take_failure();
        Ok(Self {
            points,
            family,
            face,
            failed_face: font_failure.is_some().then_some(face),
            font_failure,
            sets: vec![FontSet::new(fonts)],
            core: Some(core),
            preferred,
            tearing,
            shared,
            builds: 1,
            instances: Vec::new(),
            overlay: Vec::new(),
            scratch: Scratch::default(),
            budget: RebuildBudget::default(),
            rebuilds: 0,
        })
    }

    /// The fonts a window at this DPI draws with.
    fn key_at(&self, dpi: u32) -> FontKey {
        FontKey {
            dpi,
            points: self.points,
            face: self.face,
        }
    }

    /// Sets the size of the text of the panes and returns whether it is another
    /// one. A surface draws as before until [`Surface::refit`]; what is opened
    /// or asked about from now on has the new size.
    pub fn set_text_size(&mut self, points: u32) -> bool {
        let points = points as f32;
        let changed = points != self.points;
        self.points = points;
        changed
    }

    /// Sets the family of the font of the panes, `None` for the built-in one,
    /// and returns whether it is another one. It is taken over as another size
    /// is, see [`Engine::set_text_size`].
    pub fn set_font_family(&mut self, family: Option<&str>) -> bool {
        if family == self.family.as_deref() {
            return false;
        }
        self.family = family.map(str::to_owned);
        self.face = self.face.wrapping_add(1);
        true
    }

    /// The cells at a DPI, whose fonts are made if nothing draws with them yet.
    pub fn cell_at(&mut self, dpi: u32) -> Result<CellMetrics, RenderError> {
        let key = self.key_at(dpi);
        self.select(key)?;
        Ok(self.set(key)?.fonts.cell)
    }

    /// The interface font at a DPI, for laying out its text. It is loaded when it
    /// is first asked for something, once for all windows of that DPI.
    pub fn interface(&mut self, dpi: u32) -> Result<&mut dyn Measure, RenderError> {
        let key = self.key_at(dpi);
        if self.set(key).is_err() {
            self.select(key)?;
        }
        Ok(&mut self.set_mut(key)?.fonts)
    }

    /// Makes the surface of a window with a client area of `size` pixels. The
    /// surface must be dropped before the window is destroyed.
    pub fn open(&mut self, hwnd: HWND, size: (u32, u32), dpi: u32) -> Result<Surface, RenderError> {
        self.open_timed(hwnd, size, dpi, &mut BuildTimes::default())
    }

    /// Like [`Engine::open`], noting when the swap chain was made.
    pub(super) fn open_timed(
        &mut self,
        hwnd: HWND,
        size: (u32, u32),
        dpi: u32,
        times: &mut BuildTimes,
    ) -> Result<Surface, RenderError> {
        let key = self.key_at(dpi);
        let users = self.select(key)?;
        let set = self.set(key)?;
        let (cell, settings) = (set.fonts.cell, set.fonts.settings);
        let link = self.link(hwnd, size, key, times)?;
        Ok(Surface {
            link: Some(link),
            hwnd,
            size,
            key,
            cell,
            settings,
            users,
            shared: Rc::clone(&self.shared),
            tracker: Tracker::new(),
            highlight: None,
            rects: Vec::new(),
            dirty: Vec::new(),
            presented: false,
        })
    }

    /// Drops a surface, which releases its swap chain, and the fonts and atlas
    /// that no other surface draws with. The window can be destroyed afterwards.
    pub fn close(&mut self, surface: Surface) {
        drop(surface);
        self.trim(None);
    }

    /// Whether there is no device until a rebuild.
    pub fn is_broken(&self) -> bool {
        self.core.is_none()
    }

    /// Gives up the device and every GPU object of the engine, after a failure.
    /// The surfaces become stale; [`Surface::release`] lets go of their swap
    /// chains, which otherwise happens when they next draw.
    pub fn discard(&mut self) {
        for set in &mut self.sets {
            set.release();
        }
        if let Some(core) = self.core.take() {
            core.pipeline.clear_and_flush();
        }
        self.shared.generation.set(0);
    }

    /// Builds the device and its objects anew, as after a device loss. Runs on
    /// the calling thread: there is nothing to draw with until it is done. On
    /// failure the engine is left without them. Every surface is stale after it
    /// and has to draw again.
    pub fn rebuild(&mut self) -> Result<(), RenderError> {
        self.discard();
        let device = device::create_device(self.preferred)?;
        let core = Core::new(device)?;
        self.install(core);
        self.rebuilds += 1;
        Ok(())
    }

    /// Whether to rebuild after `error`: it means the device is gone, and this
    /// has not happened too often. To be asked once per loss, however many
    /// surfaces there are.
    pub(super) fn may_recover(&mut self, error: &RenderError) -> bool {
        error.is_device_lost() && self.budget.allow(Instant::now())
    }

    /// Why the panes are not drawn in the family that was chosen, the first
    /// time fonts are made without it.
    pub fn take_font_failure(&mut self) -> Option<String> {
        self.font_failure.take()
    }

    /// Why a placeholder was drawn since the last call.
    pub fn take_glyph_failure(&mut self) -> Option<String> {
        self.scratch.failure.take()
    }

    /// Makes this character fail to rasterise, for the self test.
    pub(super) fn set_fault(&mut self, fault: Option<char>) {
        self.scratch.fault = fault;
    }

    pub fn stats(&self) -> GlyphStats {
        self.scratch.stats
    }

    pub fn rebuilds(&self) -> u32 {
        self.rebuilds
    }

    /// The device in use: its kind, feature level, and why it is not the
    /// preferred one.
    pub fn device(&self) -> Option<(DeviceKind, i32, Option<&str>)> {
        self.core
            .as_ref()
            .map(|core| (core.kind, core.level, core.fallback.as_deref()))
    }

    /// Quads of the latest frame any surface rendered; zero means that nothing
    /// but possibly a clear was drawn. For the self test.
    pub fn instances(&self) -> usize {
        self.instances.len()
    }

    /// How many sets of fonts and atlas are held, one per DPI.
    pub fn font_sets(&self) -> usize {
        self.sets.len()
    }

    /// Video memory of the atlas textures in bytes.
    pub fn atlas_bytes(&self) -> u64 {
        self.sets
            .iter()
            .filter(|set| set.gpu.is_some())
            .map(|set| u64::from(set.atlas.size()).pow(2) * 4)
            .sum()
    }

    fn set(&self, key: FontKey) -> Result<&FontSet, RenderError> {
        self.sets
            .iter()
            .find(|set| set.key() == key)
            .ok_or(RenderError::NoDevice)
    }

    fn set_mut(&mut self, key: FontKey) -> Result<&mut FontSet, RenderError> {
        self.sets
            .iter_mut()
            .find(|set| set.key() == key)
            .ok_or(RenderError::NoDevice)
    }

    /// The fonts of `key`, made if no surface has drawn with them, and the token
    /// that keeps them. Sets nobody else uses are dropped.
    fn select(&mut self, key: FontKey) -> Result<Rc<()>, RenderError> {
        if self.set(key).is_err() {
            let mut fonts =
                Fonts::with_family(key, self.family.as_deref()).context("rebuilding the fonts")?;
            // Every size and DPI finds the same: once is enough to say it.
            if let Some(failure) = fonts.take_failure()
                && self.failed_face != Some(self.face)
            {
                self.failed_face = Some(self.face);
                self.font_failure = Some(failure);
            }
            self.sets.push(FontSet::new(fonts));
        }
        let users = Rc::clone(&self.set(key)?.users);
        self.trim(Some(key));
        Ok(users)
    }

    /// Drops the sets that no surface draws with, except `keep`.
    fn trim(&mut self, keep: Option<FontKey>) {
        let before = self.sets.len();
        self.sets
            .retain(|set| set.in_use() || Some(set.key()) == keep);
        if self.sets.len() != before
            && let Some(core) = &self.core
        {
            core.pipeline.clear_and_flush();
        }
    }

    fn install(&mut self, core: Core) {
        self.core = Some(core);
        self.builds += 1;
        self.shared.generation.set(self.builds);
    }

    /// The swap chain and target of a window. A hardware device that has never
    /// made a swap chain and fails to is given up for WARP.
    fn link(
        &mut self,
        hwnd: HWND,
        size: (u32, u32),
        key: FontKey,
        times: &mut BuildTimes,
    ) -> Result<Link, RenderError> {
        let kind = match &self.core {
            Some(core) if !core.linked => core.kind,
            // A device that works is not replaced for one window.
            Some(_) => DeviceKind::Warp,
            None => return Err(RenderError::NoDevice),
        };
        let first = self.try_link(hwnd, size, key, times);
        retry_on_warp(kind, first, |failure| {
            let warp = warp_instead(self.preferred, &failure)?;
            self.discard();
            let core = Core::build(warp)?;
            self.install(core);
            self.try_link(hwnd, size, key, times)
        })
    }

    fn try_link(
        &mut self,
        hwnd: HWND,
        size: (u32, u32),
        key: FontKey,
        times: &mut BuildTimes,
    ) -> Result<Link, RenderError> {
        let tearing = self.tearing;
        let generation = self.shared.generation.get();
        let Self {
            sets,
            core,
            scratch,
            ..
        } = self;
        let core = core.as_mut().ok_or(RenderError::NoDevice)?;
        let set = sets
            .iter_mut()
            .find(|set| set.key() == key)
            .ok_or(RenderError::NoDevice)?;
        // Before the chain, so that it is dropped after it if a step fails.
        let flush = core.pipeline.flusher();
        let chain = SwapChain::new(&core.pipeline.device, hwnd, size, tearing)
            .context("creating the swap chain")?;
        times.swapchain = platform::ticks_now();
        set.ensure_gpu(&core.pipeline, &mut scratch.slot_pixels)?;
        let target = Target::new(&core.pipeline, &chain, set.fonts.cell, set.fonts.settings)
            .context("creating the render target")?;
        core.linked = true;
        Ok(Link {
            target: Some(target),
            chain,
            _flush: flush,
            generation,
        })
    }

    /// The coverage the atlas holds for a character of the primary font in one
    /// cell, BGRA; for the self test.
    pub(super) fn text_coverage(&mut self, key: FontKey, ch: char) -> Result<Vec<u8>, RenderError> {
        let fonts = &mut self.set_mut(key)?.fonts;
        let cell = fonts.cell;
        let glyph = fonts
            .resolve(ch, 0, false, Presentation::Text)
            .context("choosing a font")?;
        let mut slot = vec![0; (cell.width * cell.height * 4) as usize];
        fonts
            .rasterize(&glyph, cell.width, &mut slot)
            .context("rasterising a glyph")?;
        fonts.settings.apply_cleartype_level(&mut slot);
        Ok(slot)
    }

    pub(super) fn family(&self, key: FontKey) -> &str {
        self.set(key).map_or("", |set| &set.fonts.family)
    }

    /// The family of the font a window draws its panes in.
    pub fn family_of(&self, surface: &Surface) -> &str {
        self.family(surface.key)
    }

    /// Edge of the atlas of a DPI in pixels, and how many glyphs it holds.
    pub(super) fn atlas_of(&self, key: FontKey) -> (u32, usize) {
        self.set(key)
            .map_or((0, 0), |set| (set.atlas.size(), set.atlas.len()))
    }

    /// Empties the atlas of a DPI; for the self test.
    pub(super) fn forget_glyphs(&mut self, key: FontKey) {
        if let Ok(set) = self.set_mut(key) {
            set.atlas.clear();
        }
    }
}

/// The swap chain of a window and its target, on one device.
struct Link {
    /// `None` after a resize that failed.
    target: Option<Target>,
    chain: SwapChain,
    /// Declared last: flushes once the two above are released, which the chain
    /// has to be before another is made for the same window.
    _flush: Flush,
    generation: u64,
}

/// The part of the renderer there is one of per window.
pub struct Surface {
    /// `None` after a failure or [`Surface::release`].
    link: Option<Link>,
    hwnd: HWND,
    size: (u32, u32),
    key: FontKey,
    cell: CellMetrics,
    settings: TextSettings,
    /// Keeps the fonts and atlas of this DPI in the engine.
    users: Rc<()>,
    shared: Rc<Shared>,
    tracker: Tracker,
    /// The pane whose surrounding lines are drawn in the accent colour.
    highlight: Option<PixelRect>,
    rects: Vec<PixelRect>,
    dirty: Vec<RECT>,
    /// Whether the last present was shown, so that `dirty` says what it
    /// covered.
    presented: bool,
}

impl Surface {
    /// Refuses an engine other than the one that opened this surface: what one
    /// device made must not reach the context of another, and generation numbers
    /// of two engines say nothing about each other.
    fn check_engine(&self, engine: &Engine) -> Result<(), RenderError> {
        if Rc::ptr_eq(&self.shared, &engine.shared) {
            Ok(())
        } else {
            Err(RenderError::ForeignEngine)
        }
    }

    /// The link, if it belongs to the device in use and can be drawn into.
    fn current(&self) -> Option<(&Link, &Target)> {
        let link = self
            .link
            .as_ref()
            .filter(|link| link.generation == self.shared.generation.get())?;
        Some((link, link.target.as_ref()?))
    }

    /// Whether there is a swap chain to draw into without making one first.
    pub fn is_current(&self) -> bool {
        self.current().is_some()
    }

    /// Makes the swap chain anew if it is missing or its device is gone. The
    /// next frame redraws everything. [`Surface::render`] does this itself.
    pub fn restore(&mut self, engine: &mut Engine) -> Result<(), RenderError> {
        self.check_engine(engine)?;
        if self.is_current() {
            return Ok(());
        }
        // The old chain goes before the new one can be made.
        self.release();
        let link = engine.link(self.hwnd, self.size, self.key, &mut BuildTimes::default())?;
        self.link = Some(link);
        Ok(())
    }

    /// Releases the swap chain, after a failure.
    pub fn release(&mut self) {
        self.link = None;
        self.tracker.invalidate();
    }

    /// Takes over a new client size. Without a swap chain of the current device
    /// only the size is kept, for the next one.
    pub fn resize(&mut self, engine: &mut Engine, size: (u32, u32)) -> Result<(), RenderError> {
        self.check_engine(engine)?;
        self.size = size;
        self.tracker.invalidate();
        let (Some(link), Some(core)) = (self.link.as_mut(), engine.core.as_ref()) else {
            return Ok(());
        };
        if link.generation != self.shared.generation.get() {
            return Ok(());
        }
        Target::resize(link.target.take(), &core.pipeline, &mut link.chain, size)
            .context("resizing the swap chain")?;
        self.retarget(engine)
    }

    /// A new target for the chain, with the constants of the current fonts.
    fn retarget(&mut self, engine: &Engine) -> Result<(), RenderError> {
        let (Some(link), Some(core)) = (self.link.as_mut(), engine.core.as_ref()) else {
            return Ok(());
        };
        link.target = Some(
            Target::new(&core.pipeline, &link.chain, self.cell, self.settings)
                .context("creating the render target")?,
        );
        Ok(())
    }

    /// Takes over the text size and the font family of the engine, as [`Surface::set_dpi`] takes
    /// over another DPI.
    pub fn refit(&mut self, engine: &mut Engine) -> Result<(), RenderError> {
        self.set_dpi(engine, self.key.dpi)
    }

    /// Takes over the fonts of another DPI, with or without a device. If they
    /// cannot be made the old ones stay in use; a failure after that leaves the
    /// surface without a swap chain to draw into, which the next frame remakes.
    pub fn set_dpi(&mut self, engine: &mut Engine, dpi: u32) -> Result<(), RenderError> {
        self.check_engine(engine)?;
        let key = engine.key_at(dpi);
        if key == self.key {
            return Ok(());
        }
        let users = engine.select(key)?;
        let set = engine.set(key)?;
        (self.cell, self.settings) = (set.fonts.cell, set.fonts.settings);
        self.key = key;
        self.users = users;
        // Only now does nobody use the old set, if no other surface does.
        engine.trim(Some(key));
        self.tracker.invalidate();
        if !self.is_current() {
            return Ok(());
        }
        // Its constants are those of the old cells.
        if let Some(link) = self.link.as_mut() {
            link.target = None;
        }
        let Engine {
            sets,
            core,
            scratch,
            ..
        } = engine;
        let core = core.as_ref().ok_or(RenderError::NoDevice)?;
        let set = sets.iter_mut().find(|set| set.key() == key);
        set.ok_or(RenderError::NoDevice)?
            .ensure_gpu(&core.pipeline, &mut scratch.slot_pixels)?;
        self.retarget(engine)
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn dpi(&self) -> u32 {
        self.key.dpi
    }

    pub(super) fn key(&self) -> FontKey {
        self.key
    }

    pub fn metrics(&self) -> CellMetrics {
        self.cell
    }

    /// The system settings the text is blended by.
    pub fn text_settings(&self) -> TextSettings {
        self.settings
    }

    /// The object that is signalled when the swap chain can take a frame. `None`
    /// if [`Surface::render`] has to make a chain first: do not wait then.
    pub fn waitable(&self) -> Option<BorrowedHandle<'_>> {
        self.current().map(|(link, _)| link.chain.waitable())
    }

    /// The name of the adapter of the swap chain.
    pub fn adapter(&self) -> Option<&str> {
        self.current().map(|(link, _)| link.chain.adapter.as_str())
    }

    pub fn tearing(&self) -> bool {
        self.current().is_some_and(|(link, _)| link.chain.tearing)
    }

    /// The content of the window is unknown, for example before it was shown.
    pub fn invalidate(&mut self) {
        self.tracker.invalidate();
    }

    /// Marks a pane by the lines around it. They are only painted by complete
    /// frames, so a change redraws everything.
    pub fn set_highlight(&mut self, pane: Option<PixelRect>) {
        if pane != self.highlight {
            self.highlight = pane;
            self.tracker.invalidate();
        }
    }

    /// Whether something waits to be drawn. Also true when the swap chain has to
    /// be made anew, as after a rebuild.
    pub fn needs_frame<F: Frames + ?Sized>(&self, panes: &F) -> bool {
        !self.is_current() || self.tracker.needs_frame(panes)
    }

    /// Like [`Surface::needs_frame`], for the changes of one pane.
    pub fn pane_needs_frame<F: Frames + ?Sized>(&self, panes: &F, index: usize) -> bool {
        !self.is_current() || self.tracker.pane_needs_frame(panes, index)
    }

    /// Draws into the back buffer without presenting it, making the swap chain
    /// first if needed.
    pub fn render<F: Frames + ?Sized>(
        &mut self,
        engine: &mut Engine,
        panes: &F,
        redraw: Redraw,
    ) -> Result<(), RenderError> {
        // Refuses a foreign engine before anything else.
        self.restore(engine)?;
        let Engine {
            sets,
            core,
            instances,
            overlay,
            scratch,
            ..
        } = engine;
        let core = core.as_mut().ok_or(RenderError::NoDevice)?;
        let set = sets
            .iter_mut()
            .find(|set| set.key() == self.key)
            .ok_or(RenderError::NoDevice)?;
        set.ensure_gpu(&core.pipeline, &mut scratch.slot_pixels)?;
        let mut raster = Raster {
            pipeline: &core.pipeline,
            set,
            scratch,
            shown: self.shared.shown.get(),
        };
        self.tracker.plan(panes, redraw == Redraw::All);
        let mut flushed = false;
        loop {
            let next = when_full(raster.set.atlas.size(), flushed);
            let placeholder = next == WhenFull::Placeholder;
            if raster.build(panes, &mut self.tracker, instances, overlay, placeholder)? {
                break;
            }
            match next {
                WhenFull::Grow(size) => {
                    raster.scratch.stats.atlas_growths += 1;
                    raster
                        .set
                        .renew(raster.pipeline, size, &mut raster.scratch.slot_pixels)?;
                }
                WhenFull::Flush => {
                    raster.scratch.stats.atlas_resets += 1;
                    raster.set.atlas.clear();
                    flushed = true;
                }
                WhenFull::Placeholder => break,
            }
        }
        let clear = self.tracker.full().then_some(SEPARATOR);
        if clear.is_some()
            && let Some(pane) = self.highlight
        {
            for line in highlight_lines(pane, self.size).into_iter().flatten() {
                instances.push(quad(line, ACCENT, ACCENT, DRAW_BLANK));
            }
        }
        let cells = instances.len();
        instances.append(overlay);
        let atlas = &set.gpu.as_ref().ok_or(RenderError::NoDevice)?.texture;
        if instances.len() > core.instances.capacity() {
            core.instances = InstanceBuffer::new(&core.pipeline, instances.len())
                .context("growing the instance buffer")?;
        }
        core.instances
            .write(&core.pipeline, instances)
            .context("uploading the instances")?;
        let (_, target) = self.current().ok_or(RenderError::NoDevice)?;
        target
            .draw(
                &core.pipeline,
                atlas,
                &core.instances,
                0..cells,
                cells..instances.len(),
                clear,
            )
            .context("setting up the overlay")
    }

    /// Presents what `render` drew and clears the damage of the snapshots.
    pub fn present<F: Frames + ?Sized>(
        &mut self,
        panes: &mut F,
        sync_interval: u32,
    ) -> Result<Presented, RenderError> {
        self.presented = false;
        self.tracker.dirty_rects(self.cell.height, &mut self.rects);
        let generation = self.shared.generation.get();
        let link = self
            .link
            .as_ref()
            .filter(|link| link.generation == generation)
            .ok_or(RenderError::NoDevice)?;
        let (width, height) = link.chain.size;
        self.dirty.clear();
        self.dirty.extend(self.rects.iter().filter_map(|rect| {
            let right = rect.x.saturating_add(rect.width).min(width);
            let bottom = rect.y.saturating_add(rect.height).min(height);
            (rect.x < right && rect.y < bottom).then_some(RECT {
                left: rect.x as i32,
                top: rect.y as i32,
                right: right as i32,
                bottom: bottom as i32,
            })
        }));
        let presented = link
            .chain
            .present(sync_interval, &mut self.dirty)
            .context("presenting")?;
        match presented {
            Presented::Shown => {
                self.presented = true;
                self.tracker.presented(panes);
                self.shared.shown.set(true);
            }
            // Whether the buffers were flipped is unknown.
            Presented::Occluded => self.tracker.invalidate(),
        }
        Ok(presented)
    }

    /// What the last present covered, in pixels: its dirty rectangles, or none
    /// of them if it was of the whole window. `None` before the first present,
    /// and after one that was not shown.
    pub fn last_present(&self) -> Option<impl Iterator<Item = PixelRect> + '_> {
        let rects = self.dirty.iter().map(|rect| PixelRect {
            x: rect.left.unsigned_abs(),
            y: rect.top.unsigned_abs(),
            width: (rect.right - rect.left).unsigned_abs(),
            height: (rect.bottom - rect.top).unsigned_abs(),
        });
        self.presented.then_some(rects)
    }

    /// Asks whether the window can be seen again.
    pub fn test_occlusion(&self) -> Result<Presented, RenderError> {
        let (link, _) = self.current().ok_or(RenderError::NoDevice)?;
        link.chain
            .test()
            .context("asking whether the window is covered")
    }

    /// Copies the back buffer to the CPU.
    pub fn read_back(&self, engine: &Engine) -> Result<Image, RenderError> {
        self.check_engine(engine)?;
        let (_, target) = self.current().ok_or(RenderError::NoDevice)?;
        let core = engine.core.as_ref().ok_or(RenderError::NoDevice)?;
        target
            .read_back(&core.pipeline)
            .context("reading the back buffer")
    }
}
