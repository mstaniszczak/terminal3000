//! The interface font: Segoe UI for the tab bar and the headers of panes, with
//! the same fallbacks as the text of a pane. It is loaded when the first text of
//! it is measured, so a window without a tab bar or header never asks for it.
//!
//! Its glyphs go into slots of the atlas as large as two cells of the panes at
//! their default size. It is smaller than that font, so every glyph has room
//! there with some to spare around it. The size the panes are drawn in changes
//! nothing here.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::rc::Rc;

use windows::Win32::Graphics::DirectWrite::{DWRITE_FONT_METRICS, IDWriteFontFace};
use windows::core::{HSTRING, Result, h};

use super::super::presentation::{Presentation, presentation};
use super::{Fonts, Glyph, MAPPED_LIMIT, create_face, glyph_index, optional_face};
use crate::frame::atlas::{GlyphKey, IntHasher};
use crate::frame::geometry::{em_pixels, fit_scale};
use crate::frame::picture::{Cluster, Measure, SUBPIXELS, TextHeights};

const POINTS: f32 = 9.0;
const FAMILY: &HSTRING = h!("Segoe UI");
/// Room left of the pen in a slot, as a share of the em: for what a glyph has
/// left of it, and for the fringe of its antialiasing.
const LEAD: f32 = 1.0 / 8.0;

pub(super) struct Interface {
    /// Regular and bold, the latter made at its first use.
    regular: IDWriteFontFace,
    bold: Option<IDWriteFontFace>,
    em: f32,
    heights: TextHeights,
    /// From the top of a slot to the baseline, in whole pixels.
    baseline: f32,
    /// From the left of a slot to the pen, in whole pixels.
    lead: f32,
    advances: HashMap<GlyphKey, f32, BuildHasherDefault<IntHasher>>,
}

/// A glyph of the interface font, placed in a slot of
/// [`Fonts::interface_slot`].
pub struct Placed {
    pub glyph: Glyph,
    /// From the left of the slot to the pen, without the part of a pixel the
    /// glyph was asked for.
    pub lead: f32,
    /// From the top of the slot to the baseline.
    pub baseline: f32,
}

impl Interface {
    fn new(fonts: &Fonts) -> Result<Self> {
        let regular = match optional_face(&fonts.collection, FAMILY, 0)? {
            Some(face) => face,
            None => create_face(&fonts.collection, fonts.built_in_index, 0)?,
        };
        let mut metrics = DWRITE_FONT_METRICS::default();
        // SAFETY: the out pointer refers to a live local.
        unsafe { regular.GetMetrics(&mut metrics) };
        let em = em_pixels(POINTS, fonts.key.dpi);
        let scale = em / f32::from(metrics.designUnitsPerEm.max(1));
        let heights = TextHeights {
            capital: f32::from(metrics.capHeight) * scale,
            ascent: f32::from(metrics.ascent) * scale,
            descent: f32::from(metrics.descent) * scale,
        };
        let spare = fonts.interface_slot().1 as f32 - heights.ascent - heights.descent;
        Ok(Self {
            regular,
            bold: None,
            em,
            heights,
            baseline: (heights.ascent + spare / 2.0).round(),
            lead: (em * LEAD).ceil(),
            advances: HashMap::default(),
        })
    }
}

impl Fonts {
    /// The em of the interface font, in pixels. The size of the panes has no
    /// part in it.
    pub fn interface_em(&self) -> f32 {
        em_pixels(POINTS, self.key.dpi)
    }

    fn interface(&mut self) -> Result<&mut Interface> {
        if self.interface.is_none() {
            self.interface = Some(Interface::new(self)?);
        }
        self.interface
            .as_mut()
            .ok_or_else(windows::core::Error::empty)
    }

    fn interface_face(&mut self, bold: bool) -> Result<IDWriteFontFace> {
        let known = {
            let own = self.interface()?;
            if bold {
                own.bold.clone()
            } else {
                Some(own.regular.clone())
            }
        };
        if let Some(face) = known {
            return Ok(face);
        }
        let face = match optional_face(&self.collection, FAMILY, 1)? {
            Some(face) => face,
            None => create_face(&self.collection, self.built_in_index, 1)?,
        };
        Ok(self.interface()?.bold.insert(face).clone())
    }

    /// The glyph of a character in the interface font, in a slot of its own,
    /// with the pen `phase` of [`SUBPIXELS`] into its pixel; and how far it moves
    /// the pen.
    pub fn interface_glyph(
        &mut self,
        cluster: &Cluster,
        bold: bool,
        phase: u32,
    ) -> Result<(Placed, f32)> {
        let (em, baseline, lead) = {
            let own = self.interface()?;
            (own.em, own.baseline, own.lead)
        };
        let ch = cluster.ch;
        let style = u8::from(bold);
        let looks = presentation(ch, cluster.attached());
        if looks != Presentation::Text
            && let Some(found) = self.interface_emoji(ch, looks, em, baseline)?
        {
            return Ok(found);
        }
        let face = self.interface_face(bold)?;
        let index = glyph_index(&face, ch)?;
        let own = index != 0;
        let (face, scale, index) = if own {
            (face, 1.0, index)
        } else {
            self.fallback_face(ch, style)?
        };
        let em = em * scale;
        let advance = self.advance(&face, index, em)?;
        let (room, height) = self.interface_slot();
        let fit = fit_scale(advance, room as f32 - 2.0 * lead);
        let glyph = Glyph {
            face,
            index,
            em: em * fit,
            origin_x: lead + phase as f32 / SUBPIXELS as f32,
            baseline,
            height,
            mark_x: None,
            family: Rc::clone(&self.family_wide),
            fallback: !own,
            color: false,
            missing: index == 0,
        };
        Ok((
            Placed {
                glyph,
                lead,
                baseline,
            },
            advance * fit,
        ))
    }

    /// The colour glyph of `ch` in the middle of its slot, if a font has one.
    fn interface_emoji(
        &mut self,
        ch: char,
        looks: Presentation,
        em: f32,
        baseline: f32,
    ) -> Result<Option<(Placed, f32)>> {
        let Some(face) = self.emoji_face() else {
            return Ok(None);
        };
        let index = glyph_index(&face, ch)?;
        if index == 0 {
            return Ok(None);
        }
        // A keycap is as wide as the keycap ten, not as its digit.
        let sized_by = match looks {
            Presentation::Keycap => match glyph_index(&face, '\u{1F51F}')? {
                0 => index,
                ten => ten,
            },
            _ => index,
        };
        let (width, height) = self.interface_slot();
        let room = width as f32;
        let advance = self.advance(&face, sized_by, em)?;
        let fit = fit_scale(advance, room);
        let glyph = Glyph {
            face,
            index,
            em: em * fit,
            origin_x: 0.0,
            baseline,
            height,
            mark_x: Some(room / 2.0),
            family: Rc::clone(&self.emoji_wide),
            fallback: true,
            color: true,
            missing: false,
        };
        if looks != Presentation::Keycap && !self.has_color(&glyph)? {
            return Ok(None);
        }
        let advance = advance * fit;
        let lead = (room - advance) / 2.0;
        Ok(Some((
            Placed {
                glyph,
                lead,
                baseline,
            },
            advance,
        )))
    }

    fn measure(&mut self, cluster: &Cluster, bold: bool) -> Result<f32> {
        let key = GlyphKey::interface(cluster, bold, 0);
        if let Some(&advance) = self.interface()?.advances.get(&key) {
            return Ok(advance);
        }
        let (_, advance) = self.interface_glyph(cluster, bold, 0)?;
        let advances = &mut self.interface()?.advances;
        if advances.len() >= MAPPED_LIMIT {
            advances.clear();
        }
        advances.insert(key, advance);
        Ok(advance)
    }
}

/// A font that cannot be asked leaves its reason in the failure of the fonts and
/// is laid out by its size alone.
impl Measure for Fonts {
    fn text_heights(&mut self) -> TextHeights {
        match self.interface() {
            Ok(own) => own.heights,
            Err(error) => {
                self.failure = Some(format!("the interface font cannot be used: {error}"));
                let em = em_pixels(POINTS, self.key.dpi);
                TextHeights {
                    capital: em * 0.7,
                    ascent: em,
                    descent: em * 0.25,
                }
            }
        }
    }

    fn text_advance(&mut self, cluster: &Cluster, bold: bool) -> f32 {
        self.measure(cluster, bold).unwrap_or_else(|error| {
            self.failure = Some(format!(
                "U+{:04X} cannot be measured: {error}",
                u32::from(cluster.ch)
            ));
            em_pixels(POINTS, self.key.dpi) / 2.0
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::FontKey;
    use super::*;

    fn fonts(dpi: u32) -> Fonts {
        Fonts::new(FontKey::new(dpi)).expect("DirectWrite")
    }

    fn width(fonts: &mut Fonts, text: &str) -> f32 {
        text.chars()
            .map(|ch| fonts.text_advance(&Cluster::new(ch), false))
            .sum()
    }

    #[test]
    fn the_font_is_loaded_when_it_is_first_measured() {
        let mut fonts = fonts(96);
        assert!(fonts.interface.is_none());
        let heights = fonts.text_heights();
        assert!(fonts.interface.is_some());
        // Segoe UI of 12 pixels: capitals of 0.7 em, a line of 1.33 em.
        assert!((heights.capital - 8.4).abs() < 0.2, "{heights:?}");
        assert!((heights.ascent + heights.descent - 16.0).abs() < 0.2);
        assert!(fonts.take_failure().is_none());
    }

    #[test]
    fn text_is_proportional_and_grows_with_the_dpi() {
        let mut fonts = fonts(96);
        assert!(width(&mut fonts, "iiii") * 2.0 < width(&mut fonts, "mmmm"));
        let narrow = width(&mut fonts, "zażółć gęślą jaźń");
        let mut double = self::fonts(192);
        let wide = width(&mut double, "zażółć gęślą jaźń");
        assert!((wide - narrow * 2.0).abs() < 0.5, "{narrow} {wide}");
        // Measured once.
        let known = fonts.interface().expect("loaded").advances.len();
        width(&mut fonts, "zażółć gęślą jaźń");
        assert_eq!(fonts.interface().expect("loaded").advances.len(), known);
    }

    #[test]
    fn what_the_font_lacks_comes_from_others_and_fits_its_slot() {
        for dpi in [96, 120, 144, 192] {
            let mut fonts = fonts(dpi);
            let (width, height) = fonts.interface_slot();
            assert_eq!((width, height), (fonts.cell.width * 2, fonts.cell.height));
            for ch in ['中', '한', 'W', 'j', 'Ź', '…', '\u{1F600}', '✳', '⠂', '﷽'] {
                let (placed, advance) = fonts
                    .interface_glyph(&Cluster::new(ch), false, 3)
                    .expect("a glyph");
                assert!(!placed.glyph.missing, "{ch}");
                assert!(advance > 0.0 && advance <= width as f32, "{ch} {advance}");
                assert_eq!(placed.glyph.color, ch == '\u{1F600}', "{ch}");
                if placed.glyph.color {
                    continue;
                }
                let mut slot = vec![0; (width * height * 4) as usize];
                let clipped = fonts
                    .rasterize(&placed.glyph, width, &mut slot)
                    .expect("rasterised");
                assert!(slot.iter().any(|&value| value > 0), "{ch}");
                // The widest ligature of Unicode may lose some of its fringe.
                assert!(!clipped || ch == '﷽', "{ch} at {dpi}");
            }
        }
    }

    /// The tab bar and the headers stay as they are whatever the size of the
    /// panes is: the same slot and the same pixels in it.
    #[test]
    fn the_size_of_the_panes_does_not_change_the_interface_font() {
        let drawn = |points: f32| {
            let mut fonts = Fonts::new(FontKey {
                points,
                ..FontKey::new(144)
            })
            .expect("DirectWrite");
            let (width, height) = fonts.interface_slot();
            let heights = fonts.text_heights();
            let glyphs: Vec<_> = ['W', 'g', 'Ź', '中', '✳']
                .into_iter()
                .map(|ch| {
                    let cluster = Cluster::new(ch);
                    let (placed, advance) =
                        fonts.interface_glyph(&cluster, true, 1).expect("a glyph");
                    let mut slot = vec![0; (width * height * 4) as usize];
                    fonts
                        .rasterize(&placed.glyph, width, &mut slot)
                        .expect("rasterised");
                    (advance, placed.lead, placed.baseline, slot)
                })
                .collect();
            // Marks over a letter, some of which Segoe UI leaves to other
            // fonts.
            let (base, _) = fonts
                .interface_glyph(&Cluster::new('a'), false, 0)
                .expect("a glyph");
            let full = fonts.interface_em();
            let mut borrowed = 0;
            let marks: Vec<_> = ['\u{301}', '\u{20D7}', '\u{20DD}', '\u{1DC4}', '\u{A67C}']
                .into_iter()
                .map(|mark| {
                    let found = fonts.mark(&base.glyph, mark, 0, full);
                    found.expect("looked up").map(|mark| {
                        borrowed += u32::from(mark.fallback && !base.glyph.fallback);
                        let mut slot = vec![0; (width * height * 4) as usize];
                        fonts
                            .rasterize(&mark, width, &mut slot)
                            .expect("rasterised");
                        slot
                    })
                })
                .collect();
            assert!(borrowed > 0, "no mark from another font");
            (width, height, heights, glyphs, marks)
        };
        let usual = drawn(11.0);
        for points in [6.0, 30.0, 72.0] {
            assert_eq!(drawn(points), usual, "{points}");
        }
    }
}
