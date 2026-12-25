//! Bookkeeping of the glyph atlas: slot packing, the glyph cache and copying
//! ClearType coverage into a slot. No GPU types.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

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
}

/// Multiplicative hash for the small integer keys; SipHash is wasted on them.
#[derive(Default)]
pub struct IntHasher(u64);

impl Hasher for IntHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u32(u32::from(byte));
        }
    }

    fn write_u32(&mut self, value: u32) {
        self.0 = (self.0.rotate_left(5) ^ u64::from(value)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }
}

/// Shelves of cell height; a slot is one or two cells wide. The first slot is
/// reserved for the blank glyph and is never handed out.
pub struct Atlas {
    size: u32,
    cell_width: u32,
    cell_height: u32,
    next_x: u32,
    next_y: u32,
    glyphs: HashMap<u32, Entry, BuildHasherDefault<IntHasher>>,
}

impl Atlas {
    pub fn new(size: u32, cell_width: u32, cell_height: u32) -> Self {
        Self {
            size: size.min(u32::from(u16::MAX)),
            cell_width,
            cell_height,
            next_x: cell_width,
            next_y: 0,
            glyphs: HashMap::default(),
        }
    }

    fn key(ch: char, wide: bool) -> u32 {
        // Scalar values need 21 bits.
        u32::from(ch) | (u32::from(wide) << 21)
    }

    pub fn get(&self, ch: char, wide: bool) -> Option<Entry> {
        self.glyphs.get(&Self::key(ch, wide)).copied()
    }

    pub fn insert(&mut self, ch: char, wide: bool, entry: Entry) {
        self.glyphs.insert(Self::key(ch, wide), entry);
    }

    /// Reserves room for a glyph. `None` when the atlas is full.
    pub fn alloc(&mut self, wide: bool) -> Option<Slot> {
        let width = self.cell_width * if wide { 2 } else { 1 };
        if width > self.size {
            return None;
        }
        if self.next_x + width > self.size {
            self.next_x = 0;
            self.next_y += self.cell_height;
        }
        if self.next_y + self.cell_height > self.size {
            return None;
        }
        let slot = Slot {
            x: self.next_x as u16,
            y: self.next_y as u16,
        };
        self.next_x += width;
        Some(slot)
    }

    pub fn clear(&mut self) {
        self.next_x = self.cell_width;
        self.next_y = 0;
        self.glyphs.clear();
    }

    pub fn len(&self) -> usize {
        self.glyphs.len()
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

/// Copies the three-channel coverage of `bounds` into a `width` x `height`
/// BGRA slot, clipping it. Alpha is the largest of the channels. Returns whether
/// any covered pixel fell outside the slot.
pub fn blit_coverage(
    coverage: &[u8],
    bounds: Bounds,
    slot: &mut [u8],
    width: u32,
    height: u32,
) -> bool {
    slot.fill(0);
    let source_width = (bounds.right - bounds.left).max(0) as usize;
    let mut clipped = false;
    for (index, rgb) in coverage.chunks_exact(3).enumerate() {
        if source_width == 0 {
            break;
        }
        let x = bounds.left + (index % source_width) as i32;
        let y = bounds.top + (index / source_width) as i32;
        let alpha = rgb[0].max(rgb[1]).max(rgb[2]);
        if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
            clipped |= alpha != 0;
            continue;
        }
        let at = (y as usize * width as usize + x as usize) * 4;
        if let Some(pixel) = slot.get_mut(at..at + 4) {
            pixel.copy_from_slice(&[rgb[2], rgb[1], rgb[0], alpha]);
        }
    }
    clipped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_do_not_overlap_and_skip_the_blank_one() {
        let mut atlas = Atlas::new(64, 10, 20);
        let mut taken = vec![(0, 0, 10)];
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
        // Three shelves of 64 px, filled alternately with 10 and 20 px slots.
        assert_eq!(taken.len(), 12);
    }

    #[test]
    fn clear_reuses_space_and_forgets_glyphs() {
        let mut atlas = Atlas::new(32, 10, 20);
        let slot = atlas.alloc(false).expect("room");
        let entry = Entry { slot, color: false };
        atlas.insert('a', false, entry);
        assert_eq!(atlas.get('a', false), Some(entry));
        assert_eq!(atlas.get('a', true), None);
        assert!(atlas.alloc(false).is_some());
        assert_eq!(atlas.alloc(false), None);
        atlas.clear();
        assert_eq!(atlas.len(), 0);
        assert_eq!(atlas.get('a', false), None);
        assert_eq!(atlas.alloc(false), Some(slot));
    }

    #[test]
    fn a_slot_wider_than_the_atlas_is_refused() {
        assert_eq!(Atlas::new(16, 10, 20).alloc(true), None);
    }

    #[test]
    fn coverage_is_placed_swizzled_and_clipped() {
        let mut slot = [0xAA; 2 * 2 * 4];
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
    }
}
