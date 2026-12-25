//! DirectWrite: the primary face, system font fallback and rasterisation of one
//! glyph into ClearType coverage.

use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{DWRITE_E_NOCOLOR, E_FAIL};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_METRICS, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_GLYPH_METRICS, DWRITE_GLYPH_OFFSET,
    DWRITE_GLYPH_RUN, DWRITE_GRID_FIT_MODE_DEFAULT, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE,
    DWRITE_TEXTURE_CLEARTYPE_3x1, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory2, IDWriteFont, IDWriteFontCollection, IDWriteFontFace, IDWriteFontFace2,
    IDWriteFontFallback, IDWriteTextAnalysisSource, IDWriteTextFormat,
};
use windows::core::{BOOL, Error, Interface, PCWSTR, Result, w};

use crate::analysis::Source;
use crate::atlas::{Bounds, blit_coverage};
use crate::layout::{Cell, FontUnits, em_pixels, fit_scale};

const FONT_POINTS: f32 = 11.0;

/// The glyph chosen for one character.
pub struct Glyph {
    face: IDWriteFontFace,
    index: u16,
    /// Em size in pixels, already shrunk to fit the slot.
    pub em: f32,
    /// Horizontal offset that centres a fallback glyph in its slot.
    origin_x: f32,
    pub fallback: bool,
    /// Has colour layers: to be drawn by Direct2D, not as coverage.
    pub color: bool,
    /// No installed font has the character.
    pub missing: bool,
}

pub struct Fonts {
    factory: IDWriteFactory2,
    collection: IDWriteFontCollection,
    primary: IDWriteFontFace,
    family_wide: PCWSTR,
    pub family: &'static str,
    em: f32,
    pub cell: Cell,
    /// Created at the first character the primary face does not have.
    fallback: Option<IDWriteFontFallback>,
    source: Box<Source>,
    coverage: Vec<u8>,
}

impl Fonts {
    pub fn new(dpi: u32) -> Result<Self> {
        // SAFETY: plain factory creation without pointers.
        let factory: IDWriteFactory2 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let mut collection: Option<IDWriteFontCollection> = None;
        // SAFETY: the out pointer refers to a live local.
        unsafe { factory.GetSystemFontCollection(&mut collection, false)? };
        let collection = collection.ok_or_else(Error::empty)?;
        let (family, family_wide, index) = find_family(&collection)?;

        // SAFETY: `index` was just returned by this collection; all out
        // pointers refer to live locals and the counts match (one glyph).
        let (primary, units) = unsafe {
            let face = collection
                .GetFontFamily(index)?
                .GetFirstMatchingFont(
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                )?
                .CreateFontFace()?;
            let mut metrics = DWRITE_FONT_METRICS::default();
            face.GetMetrics(&mut metrics);
            let code = u32::from('M');
            let mut glyph = 0u16;
            face.GetGlyphIndices(&code, 1, &mut glyph)?;
            let advance = design_advance(&face, glyph)?;
            let units = FontUnits {
                units_per_em: metrics.designUnitsPerEm,
                advance,
                ascent: metrics.ascent,
                descent: metrics.descent,
                line_gap: metrics.lineGap,
            };
            (face, units)
        };
        let em = em_pixels(FONT_POINTS, dpi);

        Ok(Self {
            factory,
            collection,
            primary,
            family_wide,
            family,
            em,
            cell: Cell::new(units, em),
            fallback: None,
            source: Source::new(),
            coverage: Vec::new(),
        })
    }

    pub fn resolve(&mut self, ch: char, wide: bool) -> Result<Glyph> {
        let room = (self.cell.width * if wide { 2 } else { 1 }) as f32;
        let code = u32::from(ch);
        let mut index = 0u16;
        // SAFETY: one code point in, one glyph index out, both live.
        unsafe { self.primary.GetGlyphIndices(&code, 1, &mut index)? };
        if index != 0 {
            return Ok(Glyph {
                face: self.primary.clone(),
                index,
                em: self.em,
                origin_x: 0.0,
                fallback: false,
                color: false,
                missing: false,
            });
        }

        let (face, scale) = self.map(ch)?;
        // SAFETY: as above.
        unsafe { face.GetGlyphIndices(&code, 1, &mut index)? };
        let mut units = DWRITE_FONT_METRICS::default();
        // SAFETY: the out pointer refers to a live local.
        unsafe { face.GetMetrics(&mut units) };
        let advance = design_advance(&face, index)? as f32 * self.em * scale
            / f32::from(units.designUnitsPerEm.max(1));
        let fit = fit_scale(advance, room);
        let mut glyph = Glyph {
            index,
            em: self.em * scale * fit,
            origin_x: ((room - advance * fit) / 2.0).round(),
            fallback: true,
            color: false,
            missing: index == 0,
            face,
        };
        // Narrow symbols such as U+23FA have text presentation: they keep the
        // cell's foreground colour even if the font offers colour layers.
        glyph.color = wide && !glyph.missing && self.has_color(&glyph)?;
        Ok(glyph)
    }

    /// Asks the system which font has `ch`. Falls back to the primary face,
    /// whose glyph 0 then shows as the missing-glyph box.
    fn map(&mut self, ch: char) -> Result<(IDWriteFontFace, f32)> {
        let fallback = match &self.fallback {
            Some(fallback) => fallback.clone(),
            None => {
                // SAFETY: plain object creation.
                let fallback = unsafe { self.factory.GetSystemFontFallback()? };
                self.fallback.insert(fallback).clone()
            }
        };
        let length = self.source.set(ch);
        let raw = self.source.as_raw();
        // SAFETY: `raw` points at a COM-compatible object that lives as long as
        // `self`; the borrowed interface does not outlive this function.
        let source = unsafe { IDWriteTextAnalysisSource::from_raw_borrowed(&raw) }
            .ok_or_else(Error::empty)?;
        let mut mapped = 0;
        let mut font: Option<IDWriteFont> = None;
        let mut scale = 1.0;
        // SAFETY: the source covers `length` units, the family name is a static
        // string and the out pointers refer to live locals.
        unsafe {
            fallback.MapCharacters(
                source,
                0,
                length,
                &self.collection,
                self.family_wide,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                &mut mapped,
                &mut font,
                &mut scale,
            )?;
        }
        match font {
            // SAFETY: creates a face for the font just returned.
            Some(font) => Ok((unsafe { font.CreateFontFace()? }, scale)),
            None => Ok((self.primary.clone(), 1.0)),
        }
    }

    fn has_color(&self, glyph: &Glyph) -> Result<bool> {
        let Ok(face) = glyph.face.cast::<IDWriteFontFace2>() else {
            return Ok(false);
        };
        // SAFETY: a getter on a live face.
        if !unsafe { face.IsColorFont() }.as_bool() {
            return Ok(false);
        }
        let layers = with_glyph_run(glyph, |run| {
            // SAFETY: the run and the arrays it points to are live for the call.
            unsafe {
                self.factory.TranslateColorGlyphRun(
                    0.0,
                    0.0,
                    run,
                    None,
                    DWRITE_MEASURING_MODE_NATURAL,
                    None,
                    0,
                )
            }
        });
        match layers {
            Ok(_) => Ok(true),
            Err(error) if error.code() == DWRITE_E_NOCOLOR => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Writes the glyph into `slot`, a BGRA buffer of `width` x cell height.
    /// Returns whether part of the glyph did not fit.
    pub fn rasterize(&mut self, glyph: &Glyph, width: u32, slot: &mut [u8]) -> Result<bool> {
        let baseline = self.cell.baseline as f32;
        let analysis = with_glyph_run(glyph, |run| {
            // SAFETY: the run and the arrays it points to are live for the call.
            unsafe {
                self.factory.CreateGlyphRunAnalysis(
                    run,
                    None,
                    DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
                    DWRITE_MEASURING_MODE_NATURAL,
                    DWRITE_GRID_FIT_MODE_DEFAULT,
                    DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE,
                    glyph.origin_x,
                    baseline,
                )
            }
        })?;
        // SAFETY: a getter on a live analysis.
        let rect = unsafe { analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_CLEARTYPE_3x1)? };
        let area =
            (rect.right - rect.left).max(0) as usize * (rect.bottom - rect.top).max(0) as usize;
        self.coverage.clear();
        self.coverage.resize(area * 3, 0);
        if area != 0 {
            // SAFETY: the buffer has exactly three bytes per pixel of `rect`.
            unsafe {
                analysis.CreateAlphaTexture(
                    DWRITE_TEXTURE_CLEARTYPE_3x1,
                    &rect,
                    &mut self.coverage,
                )?;
            }
        }
        let bounds = Bounds {
            left: rect.left,
            top: rect.top,
            right: rect.right,
        };
        Ok(blit_coverage(
            &self.coverage,
            bounds,
            slot,
            width,
            self.cell.height,
        ))
    }

    /// Text format for drawing a colour glyph into a slot with Direct2D.
    pub fn color_format(&self, em: f32) -> Result<IDWriteTextFormat> {
        // SAFETY: the name and locale are NUL-terminated static strings.
        unsafe {
            let format = self.factory.CreateTextFormat(
                self.family_wide,
                &self.collection,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                em,
                w!("en-us"),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            format.SetLineSpacing(
                DWRITE_LINE_SPACING_METHOD_UNIFORM,
                self.cell.height as f32,
                self.cell.baseline as f32,
            )?;
            Ok(format)
        }
    }
}

fn design_advance(face: &IDWriteFontFace, glyph: u16) -> Result<u32> {
    let mut metrics = DWRITE_GLYPH_METRICS::default();
    // SAFETY: one glyph index in, one metrics struct out, both live.
    unsafe { face.GetDesignGlyphMetrics(&glyph, 1, &mut metrics, false)? };
    Ok(metrics.advanceWidth)
}

/// Calls `action` with a glyph run holding just `glyph`.
fn with_glyph_run<T>(glyph: &Glyph, action: impl FnOnce(&DWRITE_GLYPH_RUN) -> T) -> T {
    let advance = 0.0f32;
    let offset = DWRITE_GLYPH_OFFSET::default();
    let mut run = DWRITE_GLYPH_RUN {
        fontFace: ManuallyDrop::new(Some(glyph.face.clone())),
        fontEmSize: glyph.em,
        glyphCount: 1,
        glyphIndices: &glyph.index,
        glyphAdvances: &advance,
        glyphOffsets: &offset,
        isSideways: false.into(),
        bidiLevel: 0,
    };
    let result = action(&run);
    // SAFETY: the field was initialised above and is not used again.
    unsafe { ManuallyDrop::drop(&mut run.fontFace) };
    result
}

fn find_family(collection: &IDWriteFontCollection) -> Result<(&'static str, PCWSTR, u32)> {
    let candidates = [
        ("Cascadia Mono", w!("Cascadia Mono")),
        ("Consolas", w!("Consolas")),
    ];
    for (name, wide) in candidates {
        let mut index = 0;
        let mut exists = BOOL::default();
        // SAFETY: the name is NUL-terminated and both out pointers are live.
        unsafe { collection.FindFamilyName(wide, &mut index, &mut exists)? };
        if exists.as_bool() {
            return Ok((name, wide, index));
        }
    }
    Err(Error::new(
        E_FAIL,
        "neither Cascadia Mono nor Consolas is installed",
    ))
}
