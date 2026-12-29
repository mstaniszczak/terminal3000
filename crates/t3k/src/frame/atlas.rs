//! Bookkeeping of the glyph atlas: slot packing, the glyph cache, what to do
//! when it is full, and copying ClearType coverage into a slot. No GPU types.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use super::MAX_ZERO_WIDTH;
use super::picture::{Cluster, SUBPIXELS};

/// Edge of a new atlas, in pixels.
pub const ATLAS_START: u32 = 1024;
/// Edge after its one growth.
pub const ATLAS_MAX: u32 = 2048;

/// What to do when a glyph does not fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhenFull {
    /// Start over with a bigger atlas of this edge and rebuild the frame.
    Grow(u32),
    /// Forget every glyph and rebuild the frame.
    Flush,
    /// One frame alone needs more than the atlas holds.
    Placeholder,
}

pub fn when_full(size: u32, flushed_this_frame: bool) -> WhenFull {
    if size < ATLAS_MAX {
        WhenFull::Grow(ATLAS_MAX)
    } else if flushed_this_frame {
        WhenFull::Placeholder
    } else {
        WhenFull::Flush
    }
}

/// Top left corner of a slot in atlas pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Slot {
    pub x: u16,
    pub y: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub slot: Slot,
    /// Premultiplied colour glyph instead of ClearType coverage.
    pub color: bool,
    /// Coverage of a shape the program draws itself, shown as it is: without
    /// the gamma and contrast correction of text.
    pub plain: bool,
}

/// A glyph of the interface font, in a slot of a size of its own.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub entry: Entry,
    /// Width and height of the slot, in pixels.
    pub size: (u32, u32),
    /// From the left of the slot to the pen, in pixels.
    pub lead: f32,
    /// From the top of the slot to the baseline.
    pub baseline: f32,
}

/// What identifies a rasterised glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphKey(u128);

impl GlyphKey {
    /// `zero_width` is everything attached to the character, joiners and
    /// variation selectors included: a colour glyph is drawn from the whole
    /// text, so two sequences must never share a slot. No cell holds more than
    /// [`MAX_ZERO_WIDTH`]. `style` is bit 0 bold, bit 1 italic.
    pub fn new(
        ch: char,
        zero_width: impl IntoIterator<Item = char>,
        style: u8,
        wide: bool,
    ) -> Self {
        // Scalar values need 21 bits, and U+0000 is never attached.
        let mut key = u128::from(u32::from(ch));
        key |= u128::from(wide) << 21;
        key |= u128::from(style & 3) << 22;
        for (index, mark) in zero_width.into_iter().take(MAX_ZERO_WIDTH).enumerate() {
            key |= u128::from(u32::from(mark)) << (24 + 21 * index);
        }
        Self(key)
    }

    /// A character of the interface font whose pen is `phase` of [`SUBPIXELS`]
    /// into its pixel. Kept apart from the keys of the cells.
    pub fn interface(cluster: &Cluster, bold: bool, phase: u32) -> Self {
        let Self(key) = Self::new(cluster.ch, cluster.attached(), u8::from(bold), true);
        Self(key | u128::from(phase % SUBPIXELS) << PHASE_SHIFT)
    }
}

/// Where the phase lies in a key: past the zero-width characters.
const PHASE_SHIFT: usize = 24 + 21 * MAX_ZERO_WIDTH;

// The key holds the character and every zero-width character of a cell.
const _: () = assert!(PHASE_SHIFT + 2 <= 128 && SUBPIXELS <= 4);

/// Multiplicative hash for the small integer keys; SipHash is wasted on them.
#[derive(Default)]
pub struct IntHasher(u64);

impl Hasher for IntHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(u64::from(byte));
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn write_u128(&mut self, value: u128) {
        self.write_u64(value as u64);
        self.write_u64((value >> 64) as u64);
    }
}

/// Shelves as high as their highest slot: cells, one or two wide, and what
/// [`Atlas::alloc_sized`] is asked for. The first four cells are reserved: one
/// for the blank glyph, one for the narrow placeholder box and two for the wide
/// one.
pub struct Atlas {
    size: u32,
    cell_width: u32,
    cell_height: u32,
    next_x: u32,
    next_y: u32,
    /// The height of the shelf being filled.
    shelf: u32,
    glyphs: HashMap<GlyphKey, Entry, BuildHasherDefault<IntHasher>>,
    /// Those of the interface font.
    interface: HashMap<GlyphKey, Placed, BuildHasherDefault<IntHasher>>,
    /// See [`Atlas::reserve`]; its place, width and height.
    reserved: Option<(Slot, u32, u32)>,
}

impl Atlas {
    pub fn new(size: u32, cell_width: u32, cell_height: u32) -> Self {
        let mut atlas = Self {
            size: size.min(u32::from(u16::MAX)),
            cell_width,
            cell_height,
            next_x: 0,
            next_y: 0,
            shelf: 0,
            glyphs: HashMap::default(),
            interface: HashMap::default(),
            reserved: None,
        };
        atlas.clear();
        atlas
    }

    /// The box drawn for a character the atlas has no room for.
    pub fn placeholder(&self, wide: bool) -> Slot {
        let cells = if wide { 2 } else { 1 };
        Slot {
            x: self.cell_width.saturating_mul(cells).min(self.size) as u16,
            y: 0,
        }
    }

    /// Reserves `width` x `height` pixels that stay reserved, at the same
    /// place, through [`Atlas::clear`]: for the box of the interface font, whose
    /// slots are not those of cells. To be called before anything is allocated.
    pub fn reserve(&mut self, width: u32, height: u32) -> Option<Slot> {
        let slot = self.alloc_sized(width, height)?;
        self.reserved = Some((slot, width, height));
        Some(slot)
    }

    /// What was reserved, and its width and height.
    pub fn reserved(&self) -> Option<(Slot, (u32, u32))> {
        self.reserved
            .map(|(slot, width, height)| (slot, (width, height)))
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    pub fn get(&self, key: GlyphKey) -> Option<Entry> {
        self.glyphs.get(&key).copied()
    }

    pub fn insert(&mut self, key: GlyphKey, entry: Entry) {
        self.glyphs.insert(key, entry);
    }

    pub fn get_interface(&self, key: GlyphKey) -> Option<Placed> {
        self.interface.get(&key).copied()
    }

    pub fn insert_interface(&mut self, key: GlyphKey, placed: Placed) {
        self.interface.insert(key, placed);
    }

    /// Reserves room for a glyph of a cell. `None` when the atlas is full.
    pub fn alloc(&mut self, wide: bool) -> Option<Slot> {
        let width = self.cell_width * if wide { 2 } else { 1 };
        self.alloc_sized(width, self.cell_height)
    }

    /// Reserves `width` x `height` pixels. `None` when the atlas is full.
    pub fn alloc_sized(&mut self, width: u32, height: u32) -> Option<Slot> {
        if width > self.size {
            return None;
        }
        let (x, y, shelf) = if self.next_x + width > self.size {
            (0, self.next_y + self.shelf, 0)
        } else {
            (self.next_x, self.next_y, self.shelf)
        };
        if y + height > self.size {
            return None;
        }
        (self.next_x, self.next_y, self.shelf) = (x + width, y, shelf.max(height));
        Some(Slot {
            x: x as u16,
            y: y as u16,
        })
    }

    pub fn clear(&mut self) {
        self.next_x = self.cell_width.saturating_mul(4);
        self.next_y = 0;
        // That of the reserved cells.
        self.shelf = self.cell_height;
        self.glyphs.clear();
        self.interface.clear();
        if let Some((_, width, height)) = self.reserved {
            // The first allocation again, so at the same place.
            self.reserved = None;
            self.reserve(width, height);
        }
    }

    pub fn len(&self) -> usize {
        self.glyphs.len() + self.interface.len()
    }
}

/// Where a rasterised glyph lies relative to its slot, in pixels.
#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    /// Exclusive; the number of rows follows from the coverage length.
    pub right: i32,
}

/// Adds the three-channel coverage of `bounds` to a `width` x `height` BGRA
/// slot, clipping it. Overlapping glyphs keep the larger coverage; alpha is the
/// largest of the channels. Returns whether any covered pixel fell outside.
pub fn blit_coverage(
    coverage: &[u8],
    bounds: Bounds,
    slot: &mut [u8],
    width: u32,
    height: u32,
) -> bool {
    let source_width = i64::from(bounds.right) - i64::from(bounds.left);
    let Ok(source_width) = usize::try_from(source_width) else {
        return false;
    };
    if source_width == 0 {
        return false;
    }
    let mut clipped = false;
    for (index, rgb) in coverage.as_chunks::<3>().0.iter().enumerate() {
        let x = bounds.left + (index % source_width) as i32;
        let y = bounds.top + (index / source_width) as i32;
        let alpha = rgb[0].max(rgb[1]).max(rgb[2]);
        if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
            clipped |= alpha != 0;
            continue;
        }
        let at = (y as usize * width as usize + x as usize) * 4;
        if let Some(pixel) = slot.get_mut(at..at + 4) {
            for (channel, value) in pixel.iter_mut().zip([rgb[2], rgb[1], rgb[0], alpha]) {
                *channel = (*channel).max(value);
            }
        }
    }
    clipped
}

/// Draws a hollow box with full coverage into a `width` x `height` BGRA slot.
pub fn placeholder_box(slot: &mut [u8], width: u32, height: u32) {
    slot.fill(0);
    let (right, bottom) = (width.saturating_sub(2), height.saturating_sub(3));
    for (index, pixel) in slot.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let index = index as u32;
        let (x, y) = (index % width.max(1), index / width.max(1));
        let within = (1..=right).contains(&x) && (2..=bottom).contains(&y);
        if within && (x == 1 || x == right || y == 2 || y == bottom) {
            pixel.fill(0xFF);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(ch: char) -> GlyphKey {
        GlyphKey::new(ch, [], 0, false)
    }

    #[test]
    fn slots_do_not_overlap_and_skip_the_reserved_ones() {
        let mut atlas = Atlas::new(64, 10, 20);
        let mut taken = vec![
            (0, 0, 10),
            (u32::from(atlas.placeholder(false).x), 0, 10),
            (u32::from(atlas.placeholder(true).x), 0, 20),
        ];
        for (index, &(x, _, width)) in taken.iter().enumerate() {
            assert!(
                taken[index + 1..]
                    .iter()
                    .all(|&(next, _, _)| x + width <= next)
            );
        }
        let mut wide = false;
        while let Some(slot) = atlas.alloc(wide) {
            let width = if wide { 20 } else { 10 };
            let (x, y) = (u32::from(slot.x), u32::from(slot.y));
            assert!(x + width <= 64 && y + 20 <= 64);
            for &(ox, oy, ow) in &taken {
                assert!(
                    x + width <= ox || ox + ow <= x || y != oy,
                    "overlap at {x},{y}"
                );
            }
            taken.push((x, y, width));
            wide = !wide;
        }
        // Three shelves of 64 px, filled alternately with 10 and 20 px slots,
        // and the reserved ones.
        assert_eq!(taken.len(), 12);
    }

    #[test]
    fn what_is_reserved_stays_through_a_clear() {
        let mut atlas = Atlas::new(96, 10, 20);
        assert_eq!(atlas.reserved(), None);
        let slot = atlas.reserve(18, 36).expect("room");
        for _ in 0..2 {
            assert_eq!(atlas.reserved(), Some((slot, (18, 36))));
            // What follows lies beside it or below it.
            while let Some(other) = atlas.alloc(false) {
                let beside = u32::from(other.x) >= u32::from(slot.x) + 18
                    || u32::from(other.x) + 10 <= u32::from(slot.x);
                assert!(beside || u32::from(other.y) >= 36, "{other:?}");
            }
            atlas.clear();
        }
        // What does not fit is not reserved.
        assert_eq!(Atlas::new(96, 10, 20).reserve(97, 1), None);
    }

    #[test]
    fn clear_reuses_space_and_forgets_glyphs() {
        let mut atlas = Atlas::new(40, 10, 20);
        let slot = atlas.alloc(false).expect("room");
        let entry = Entry {
            slot,
            color: false,
            plain: true,
        };
        atlas.insert(key('a'), entry);
        assert_eq!(atlas.get(key('a')), Some(entry));
        while atlas.alloc(false).is_some() {}
        atlas.clear();
        assert_eq!(atlas.len(), 0);
        assert_eq!(atlas.get(key('a')), None);
        assert_eq!(atlas.alloc(false), Some(slot));
    }

    /// Slots of the interface font can be higher and wider than cells: a shelf
    /// is as high as the highest of its slots, and the next one starts below.
    #[test]
    fn slots_of_other_heights_do_not_overlap() {
        // Cells smaller and larger than what is asked for beside them.
        for (width, height) in [(3, 7), (9, 30)] {
            let mut atlas = Atlas::new(96, width, height);
            let mut taken = vec![(0, 0, 4 * width, height)];
            for turn in 0.. {
                let (w, h) = match turn % 3 {
                    0 => (width, height),
                    1 => (20, 16),
                    _ => (2 * width, height),
                };
                let slot = match turn % 3 {
                    1 => atlas.alloc_sized(w, h),
                    other => atlas.alloc(other == 2),
                };
                let Some(slot) = slot else {
                    break;
                };
                let (x, y) = (u32::from(slot.x), u32::from(slot.y));
                assert!(x + w <= 96 && y + h <= 96, "{x},{y} {w}x{h}");
                for &(ox, oy, ow, oh) in &taken {
                    assert!(
                        x + w <= ox || ox + ow <= x || y + h <= oy || oy + oh <= y,
                        "{x},{y} {w}x{h} over {ox},{oy} {ow}x{oh}"
                    );
                }
                taken.push((x, y, w, h));
            }
            assert!(taken.len() > 8, "{}", taken.len());
        }
    }

    #[test]
    fn a_slot_wider_than_the_atlas_is_refused() {
        assert_eq!(Atlas::new(16, 10, 20).alloc(true), None);
    }

    #[test]
    fn keys_tell_glyphs_apart() {
        let base = key('e');
        let others = [
            key('f'),
            GlyphKey::new('e', [], 1, false),
            GlyphKey::new('e', [], 2, false),
            GlyphKey::new('e', [], 0, true),
            GlyphKey::new('e', ['\u{301}'], 0, false),
            GlyphKey::new('e', ['\u{301}', '\u{302}'], 0, false),
            GlyphKey::new('e', ['\u{302}', '\u{301}'], 0, false),
            // Regression: sequences that differ only past the second character
            // or only in invisible ones shared a slot.
            GlyphKey::new('e', ['\u{301}', '\u{302}', '\u{303}'], 0, false),
            GlyphKey::new('e', ['\u{301}', '\u{302}', '\u{304}'], 0, false),
            GlyphKey::new('e', ['\u{301}', '\u{302}', '\u{303}', '\u{304}'], 0, false),
            GlyphKey::new('e', ['\u{200D}'], 0, false),
            GlyphKey::new('e', ['\u{FE0F}'], 0, false),
            GlyphKey::new('\u{10FFFF}', ['\u{10FFFF}'; 4], 3, true),
        ];
        for (index, other) in others.iter().enumerate() {
            assert_ne!(*other, base);
            assert!(others[index + 1..].iter().all(|next| next != other));
        }
    }

    #[test]
    fn the_interface_font_has_keys_and_a_table_of_its_own() {
        let mut accented = Cluster::new('e');
        accented.attach('\u{301}');
        let plain = Cluster::new('e');
        let keys = [
            GlyphKey::interface(&plain, false, 0),
            GlyphKey::interface(&plain, false, 1),
            GlyphKey::interface(&plain, false, 3),
            GlyphKey::interface(&plain, true, 0),
            GlyphKey::interface(&accented, false, 0),
            GlyphKey::interface(&accented, false, 3),
        ];
        for (index, key) in keys.iter().enumerate() {
            assert!(keys[index + 1..].iter().all(|next| next != key));
        }
        let mut atlas = Atlas::new(64, 10, 20);
        let placed = Placed {
            entry: Entry {
                slot: Slot::default(),
                color: false,
                plain: false,
            },
            size: (20, 20),
            lead: 2.0,
            baseline: 14.0,
        };
        atlas.insert_interface(keys[0], placed);
        assert_eq!(atlas.get_interface(keys[0]), Some(placed));
        assert_eq!((atlas.get(keys[0]), atlas.len()), (None, 1));
        atlas.clear();
        assert_eq!((atlas.get_interface(keys[0]), atlas.len()), (None, 0));
    }

    #[test]
    fn grows_once_then_flushes_once_a_frame() {
        assert_eq!(when_full(ATLAS_START, false), WhenFull::Grow(ATLAS_MAX));
        assert_eq!(when_full(ATLAS_START, true), WhenFull::Grow(ATLAS_MAX));
        assert_eq!(when_full(ATLAS_MAX, false), WhenFull::Flush);
        assert_eq!(when_full(ATLAS_MAX, true), WhenFull::Placeholder);
    }

    #[test]
    fn coverage_is_placed_swizzled_and_clipped() {
        let mut slot = [0; 2 * 2 * 4];
        let bounds = Bounds {
            left: 1,
            top: 1,
            right: 3,
        };
        // Two pixels: the second one lies right of the 2 px slot.
        let clipped = blit_coverage(&[10, 20, 30, 1, 0, 0], bounds, &mut slot, 2, 2);
        assert!(clipped);
        assert_eq!(&slot[12..16], &[30, 20, 10, 30]);
        assert!(slot[..12].iter().all(|&byte| byte == 0));
        // Empty coverage outside the slot does not count as clipped.
        assert!(!blit_coverage(
            &[10, 20, 30, 0, 0, 0],
            bounds,
            &mut slot,
            2,
            2
        ));
        // A mark laid over keeps the larger value of each channel.
        blit_coverage(&[40, 5, 5, 0, 0, 0], bounds, &mut slot, 2, 2);
        assert_eq!(&slot[12..16], &[30, 20, 40, 40]);
    }

    #[test]
    fn the_placeholder_is_a_hollow_box() {
        let (width, height) = (8, 12);
        let mut slot = vec![1; (width * height * 4) as usize];
        placeholder_box(&mut slot, width, height);
        let at = |x: u32, y: u32| slot[((y * width + x) * 4) as usize];
        assert_eq!((at(1, 2), at(6, 9), at(1, 5)), (0xFF, 0xFF, 0xFF));
        assert_eq!((at(0, 0), at(3, 5), at(7, 11)), (0, 0, 0));
        // Degenerate slots must not panic.
        placeholder_box(&mut [0; 4], 1, 1);
        placeholder_box(&mut [], 0, 0);
    }
}
