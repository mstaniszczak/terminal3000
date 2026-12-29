//! From the picture of a chrome frame to quads that are laid over its
//! background, one over the other. The glyphs share the atlas of the panes.

use std::time::Instant;

use windows::Win32::Foundation::E_FAIL;

use super::error::{Context, RenderError};
use super::glyphs::{FontSet, Lookup, Raster, coordinate, draw_color, elapsed_ms, has_shape};
use super::gpu::Instance;
use crate::frame::atlas::{Atlas, Entry, GlyphKey, Placed};
use crate::frame::damage::Tracker;
use crate::frame::picture::{Cluster, Glyph, Item, LINE_UNITS, SUBPIXELS};
use crate::frame::{PaneFrame, PixelRect, Rgb};

// Flags of one quad of the overlay; must match `shaders.hlsl`.
/// A rectangle whose corners are rounded by the four bytes of `bg`.
const OVER_RECT: u32 = 1;
/// A line from `bg` to `cursor`, each `x | y << 16`, as thick as `slot[0]`.
const OVER_LINE: u32 = 2;
/// A glyph of the atlas that brings its own colours.
const OVER_COLOR: u32 = 4;

/// `value` as an offset inside of a quad, for one half of a word.
fn half(value: u32) -> u32 {
    value.min(u32::from(u16::MAX))
}

fn packed((x, y): (u32, u32)) -> u32 {
    half(x) | half(y) << 16
}

/// The quad of `rect`, relative to the frame at `frame`. `None` if it is not
/// all inside of the frame: only shapes that a frame has room for are drawn.
fn shape(frame: PixelRect, rect: PixelRect, color: Rgb, flags: u32) -> Option<Instance> {
    let right = rect.x.checked_add(rect.width)?;
    let bottom = rect.y.checked_add(rect.height)?;
    let inside = right <= frame.width && bottom <= frame.height;
    (inside && rect.width > 0 && rect.height > 0).then(|| Instance {
        origin: [
            coordinate(frame.x.saturating_add(rect.x)),
            coordinate(frame.y.saturating_add(rect.y)),
        ],
        size: [coordinate(rect.width), coordinate(rect.height)],
        slot: [0; 2],
        fg: color,
        bg: 0,
        cursor: 0,
        flags,
    })
}

fn line(
    frame: PixelRect,
    from: (u32, u32),
    to: (u32, u32),
    width: u32,
    color: Rgb,
) -> Option<Instance> {
    // Room for half of the width and for the antialiased edge.
    let reach = width.div_ceil(2).saturating_add(LINE_UNITS);
    let first = |a: u32, b: u32| a.min(b).saturating_sub(reach) / LINE_UNITS;
    let end = |a: u32, b: u32| a.max(b).saturating_add(reach).div_ceil(LINE_UNITS);
    let (x, y) = (first(from.0, to.0), first(from.1, to.1));
    let area = PixelRect {
        x,
        y,
        width: end(from.0, to.0).min(frame.width).saturating_sub(x),
        height: end(from.1, to.1).min(frame.height).saturating_sub(y),
    };
    let local = |at: (u32, u32)| {
        packed((
            at.0.saturating_sub(x * LINE_UNITS),
            at.1.saturating_sub(y * LINE_UNITS),
        ))
    };
    let quad = shape(frame, area, color, OVER_LINE)?;
    Some(Instance {
        slot: [coordinate(width), 0],
        bg: local(from),
        cursor: local(to),
        ..quad
    })
}

/// The quad of a slot whose top left corner is at `(left, top)` of the frame,
/// cut to the frame and to the columns of `clip`.
fn slot_quad(
    frame: PixelRect,
    (left, top): (i32, i32),
    (width, height): (u32, u32),
    clip: (u32, u32),
    entry: Entry,
    color: Rgb,
) -> Option<Instance> {
    let cut = |start: i32, length: u32, from: u32, to: u32| {
        let first = i64::from(start).max(i64::from(from));
        let end = (i64::from(start) + i64::from(length)).min(i64::from(to));
        let length = u32::try_from(end - first).ok().filter(|&n| n > 0)?;
        // Where it starts in the frame and how much of the slot is cut off.
        Some((
            u32::try_from(first).ok()?,
            u32::try_from(first - i64::from(start)).ok()?,
            length,
        ))
    };
    let (x, skip_x, width) = cut(left, width, clip.0, clip.1.min(frame.width))?;
    let (y, skip_y, height) = cut(top, height, 0, frame.height)?;
    let rect = PixelRect {
        x,
        y,
        width,
        height,
    };
    let flags = if entry.color { OVER_COLOR } else { 0 };
    let quad = shape(frame, rect, color, flags)?;
    Some(Instance {
        slot: [
            entry.slot.x.saturating_add(coordinate(skip_x)),
            entry.slot.y.saturating_add(coordinate(skip_y)),
        ],
        ..quad
    })
}

/// The box shown for a glyph of the interface font that there is no room for or
/// that cannot be made: the one the atlas has reserved for it. An atlas without
/// one gives the box of a wide cell, cut to the slot of the interface font, so
/// that large text in the panes does not make it large.
fn interface_box(atlas: &Atlas, cell: (u32, u32), slot: (u32, u32), baseline: u32) -> Placed {
    let (place, size) = atlas.reserved().unwrap_or_else(|| {
        let size = ((cell.0 * 2).min(slot.0), cell.1.min(slot.1));
        (atlas.placeholder(true), size)
    });
    Placed {
        entry: Entry {
            slot: place,
            color: false,
            plain: false,
        },
        size,
        lead: 0.0,
        baseline: baseline.min(size.1) as f32,
    }
}

impl Raster<'_> {
    /// Adds the picture of the frame at `index` to `overlay`. Returns false if a
    /// glyph did not fit into the atlas and `placeholder` does not allow a box
    /// instead.
    pub fn picture(
        &mut self,
        index: usize,
        pane: &PaneFrame,
        tracker: &mut Tracker,
        overlay: &mut Vec<Instance>,
        placeholder: bool,
    ) -> Result<bool, RenderError> {
        let frame = pane.rect;
        for item in &pane.picture {
            match *item {
                Item::Rect { rect, radii, color } => {
                    let quad = shape(frame, rect, color, OVER_RECT);
                    overlay.extend(quad.map(|quad| Instance {
                        bg: u32::from_le_bytes(radii),
                        ..quad
                    }));
                }
                Item::Line {
                    from,
                    to,
                    width,
                    color,
                } => overlay.extend(line(frame, from, to, width, color)),
                Item::Glyph(glyph) => {
                    let placed = match self.interface_glyph(&glyph)? {
                        Lookup::Ready(placed) => placed,
                        Lookup::Deferred => {
                            tracker.defer_all(index);
                            continue;
                        }
                        Lookup::Full if placeholder => {
                            self.scratch.stats.overflowed += 1;
                            self.interface_placeholder()
                        }
                        Lookup::Full => return Ok(false),
                    };
                    // A colour glyph starts at a whole pixel; the others were
                    // made for the part of a pixel they start at.
                    let left = if placed.entry.color {
                        (glyph.pen as f32 / SUBPIXELS as f32 - placed.lead).round() as i32
                    } else {
                        glyph.pen.div_euclid(SUBPIXELS as i32) - placed.lead as i32
                    };
                    overlay.extend(slot_quad(
                        frame,
                        (left, glyph.baseline.saturating_sub(placed.baseline as i32)),
                        placed.size,
                        glyph.clip,
                        placed.entry,
                        glyph.color,
                    ));
                }
            }
        }
        Ok(true)
    }

    fn interface_placeholder(&self) -> Placed {
        let fonts = &self.set.fonts;
        let cell = (fonts.cell.width, fonts.cell.height);
        let (slot, baseline) = (fonts.interface_slot(), fonts.interface_baseline());
        interface_box(&self.set.atlas, cell, slot, baseline)
    }

    /// The atlas entry of a character of the interface font, rasterising it on
    /// first use. As for the cells, one that cannot be made gets the placeholder
    /// unless the device is gone.
    fn interface_glyph(&mut self, glyph: &Glyph) -> Result<Lookup<Placed>, RenderError> {
        let phase = glyph.pen.rem_euclid(SUBPIXELS as i32).unsigned_abs();
        let key = GlyphKey::interface(&glyph.cluster, glyph.bold, phase);
        if let Some(placed) = self.set.atlas.get_interface(key) {
            return Ok(Lookup::Ready(placed));
        }
        let made = self.make_interface_glyph(&glyph.cluster, glyph.bold, phase);
        if let Some(failure) = self.set.fonts.take_failure() {
            self.scratch.failure = Some(failure);
        }
        let placed = match made {
            Ok(Lookup::Ready(placed)) => {
                self.scratch.stats.rasterized += 1;
                placed
            }
            Err(error) if !error.is_fatal_to_frame() => {
                self.scratch.stats.failed += 1;
                self.scratch.failure = Some(format!(
                    "U+{:04X} cannot be drawn: {error}",
                    u32::from(glyph.cluster.ch)
                ));
                self.interface_placeholder()
            }
            other => return other,
        };
        self.set.atlas.insert_interface(key, placed);
        Ok(Lookup::Ready(placed))
    }

    fn make_interface_glyph(
        &mut self,
        cluster: &Cluster,
        bold: bool,
        phase: u32,
    ) -> Result<Lookup<Placed>, RenderError> {
        if self.scratch.fault == Some(cluster.ch) {
            Err(windows::core::Error::from_hresult(E_FAIL)).context("an injected fault")?;
        }
        let FontSet {
            fonts, atlas, gpu, ..
        } = &mut *self.set;
        let stats = &mut self.scratch.stats;
        let (placed, _) = fonts
            .interface_glyph(cluster, bold, phase)
            .context("choosing an interface font")?;
        let glyph = &placed.glyph;
        // The first frame must not wait for Direct2D and the emoji font.
        if glyph.color && !self.shown {
            stats.deferred_color += 1;
            return Ok(Lookup::Deferred);
        }
        let (width, height) = fonts.interface_slot();
        let Some(slot) = atlas.alloc_sized(width, height) else {
            return Ok(Lookup::Full);
        };
        let gpu = gpu.as_mut().ok_or(RenderError::NoDevice)?;
        if glyph.color {
            let text = std::iter::once(cluster.ch).chain(cluster.attached());
            draw_color(self.pipeline, gpu, fonts, stats, glyph, slot, width, text)?;
        } else {
            let start = Instant::now();
            let slot_pixels = &mut self.scratch.slot_pixels;
            slot_pixels.clear();
            slot_pixels.resize((width * height * 4) as usize, 0);
            let mut clipped = fonts
                .rasterize(glyph, width, slot_pixels)
                .context("rasterising a glyph")?;
            for mark in cluster.attached().filter(|&ch| has_shape(ch)) {
                let found = fonts.mark(glyph, mark, u8::from(bold), fonts.interface_em());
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
        Ok(Lookup::Ready(Placed {
            entry: Entry {
                slot,
                color: glyph.color,
                plain: false,
            },
            size: (width, height),
            lead: placed.lead,
            baseline: placed.baseline,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::atlas::Slot;

    const FRAME: PixelRect = PixelRect {
        x: 100,
        y: 40,
        width: 200,
        height: 30,
    };

    fn rect(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    /// At 72 points a cell is many times the slot of the interface font.
    #[test]
    fn the_box_of_the_interface_font_does_not_grow_with_the_cells() {
        let (cell, slot) = ((56, 112), (18, 18));
        let mut atlas = Atlas::new(1024, cell.0, cell.1);
        let bare = interface_box(&atlas, cell, slot, 14);
        assert_eq!((bare.size, bare.baseline), (slot, 14.0));
        let place = atlas.reserve(slot.0, slot.1).expect("room");
        let own = interface_box(&atlas, cell, slot, 14);
        assert_eq!(
            (own.entry.slot, own.size, own.baseline),
            (place, slot, 14.0)
        );
        // Cells smaller than the slot: the box that was made for them.
        let small = Atlas::new(1024, 5, 10);
        let cut = interface_box(&small, (5, 10), slot, 14);
        assert_eq!((cut.size, cut.baseline), ((10, 10), 10.0));
    }

    #[test]
    fn a_shape_is_placed_in_its_frame_or_not_drawn() {
        let quad = shape(FRAME, rect(10, 5, 20, 25), 7, OVER_RECT).expect("inside");
        assert_eq!((quad.origin, quad.size), ([110, 45], [20, 25]));
        assert!(shape(FRAME, rect(190, 0, 11, 5), 7, 0).is_none());
        assert!(shape(FRAME, rect(0, 6, 5, 25), 7, 0).is_none());
        assert!(shape(FRAME, rect(0, 0, 0, 5), 7, 0).is_none());
        assert!(shape(FRAME, rect(u32::MAX, 0, 5, 5), 7, 0).is_none());
    }

    /// The box of a line has a pixel to spare around it, and its ends are given
    /// from the corner of the box.
    #[test]
    fn a_line_brings_room_for_its_edge() {
        let at = |x: u32, y: u32| (x * LINE_UNITS, y * LINE_UNITS);
        let quad = line(FRAME, at(20, 10), at(28, 18), 2 * LINE_UNITS, 7).expect("inside");
        assert_eq!((quad.origin, quad.size), ([118, 48], [12, 12]));
        assert_eq!(quad.bg, (2 * LINE_UNITS) | ((2 * LINE_UNITS) << 16));
        assert_eq!(quad.cursor, (10 * LINE_UNITS) | ((10 * LINE_UNITS) << 16));
        assert_eq!(quad.slot[0], 32);
        // Upwards, and at the corner of the frame.
        let quad = line(FRAME, at(0, 4), at(4, 0), LINE_UNITS, 7).expect("inside");
        assert_eq!(quad.origin, [100, 40]);
        assert_eq!(quad.bg, (4 * LINE_UNITS) << 16);
    }

    #[test]
    fn a_slot_is_cut_to_the_frame_and_its_clip() {
        let entry = Entry {
            slot: Slot { x: 50, y: 60 },
            color: false,
            plain: false,
        };
        let cut = |at, clip| {
            slot_quad(FRAME, at, (18, 20), clip, entry, 7)
                .map(|quad| (quad.origin, quad.size, quad.slot))
        };
        let all = (0, 200);
        assert_eq!(cut((10, 5), all), Some(([110, 45], [18, 20], [50, 60])));
        assert_eq!(cut((-4, -3), all), Some(([100, 40], [14, 17], [54, 63])));
        assert_eq!(cut((10, 5), (12, 20)), Some(([112, 45], [8, 20], [52, 60])));
        assert_eq!(cut((190, 20), all), Some(([290, 60], [10, 10], [50, 60])));
        for at in [(-18, 0), (200, 0), (0, -20), (0, 30), (i32::MIN, i32::MAX)] {
            assert_eq!(cut(at, all), None, "{at:?}");
        }
        assert_eq!(cut((10, 5), (30, 20)), None);
    }
}
