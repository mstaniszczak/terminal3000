//! DirectWrite: the faces of the primary family, system font fallback and
//! rasterisation of glyphs into ClearType coverage. Nothing here depends on the
//! GPU device.

mod interface;

use std::collections::HashMap;
use std::mem::ManuallyDrop;

use windows::Win32::Foundation::{DWRITE_E_NOCOLOR, E_FAIL};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_METRICS, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE,
    DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_GLYPH_METRICS, DWRITE_GLYPH_OFFSET,
    DWRITE_GLYPH_RUN, DWRITE_GRID_FIT_MODE_DEFAULT, DWRITE_LINE_SPACING_METHOD_UNIFORM,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_RENDERING_MODE_NATURAL_SYMMETRIC,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE,
    DWRITE_TEXTURE_CLEARTYPE_3x1, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
    IDWriteFactory2, IDWriteFont, IDWriteFontCollection, IDWriteFontFace, IDWriteFontFace2,
    IDWriteFontFallback, IDWriteTextAnalysisSource, IDWriteTextFormat,
};
use windows::core::{BOOL, Error, HSTRING, Interface, PCWSTR, Result, h, w};

use t3k_core::text_size::DEFAULT_FONT_SIZE;

use super::analysis::Source;
use super::blend::TextSettings;
use super::fit::{self, Ink};
use super::presentation::Presentation;
use crate::frame::atlas::{Bounds, blit_coverage};
use crate::frame::geometry::{CellMetrics, FontUnits, em_pixels, fit_scale};

/// The size of the text of the panes without a setting.
const FONT_POINTS: f32 = DEFAULT_FONT_SIZE as f32;

/// The first fallback for text the primary family lacks. The system's own choice
/// for symbols such as U+23FA is the emoji font, whose outlines are not them.
const SYMBOL_FAMILY: &HSTRING = h!("Segoe UI Symbol");
const EMOJI_FAMILY: &HSTRING = h!("Segoe UI Emoji");

/// Remembered fallback choices; forgotten all at once when there are more, so
/// that output cannot grow the map without bound.
const MAPPED_LIMIT: usize = 4096;

/// What a set of metrics and glyphs belongs to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FontKey {
    pub dpi: u32,
    pub points: f32,
}

impl FontKey {
    pub fn new(dpi: u32) -> Self {
        Self {
            dpi,
            points: FONT_POINTS,
        }
    }
}

/// The glyph chosen for one character.
#[derive(Clone)]
pub struct Glyph {
    face: IDWriteFontFace,
    index: u16,
    /// Em size in pixels, already shrunk to fit the slot.
    em: f32,
    /// Where the pen is put, from the left and the top edge of the slot.
    origin_x: f32,
    baseline: f32,
    /// The height of the slot it is made for.
    height: u32,
    /// Where combining marks are centred, if not over the middle of the advance.
    mark_x: Option<f32>,
    /// The family Direct2D is asked for when it draws a colour glyph.
    family: PCWSTR,
    pub fallback: bool,
    /// Has colour layers: to be drawn by Direct2D, not as coverage.
    pub color: bool,
    /// No installed font has the character.
    pub missing: bool,
}

impl Glyph {
    /// The height of the slot it is made for.
    pub fn height(&self) -> u32 {
        self.height
    }
}

pub struct Fonts {
    factory: IDWriteFactory2,
    collection: IDWriteFontCollection,
    family_index: u32,
    family_wide: PCWSTR,
    pub family: &'static str,
    key: FontKey,
    em: f32,
    pub cell: CellMetrics,
    /// The cells of the default size at this DPI, which the slots of the
    /// interface font are measured by: its text keeps its size and its room
    /// whatever the size of the panes is.
    interface_cell: CellMetrics,
    /// How the system wants text blended, read when the fonts are made.
    pub settings: TextSettings,
    /// Regular, bold, italic, bold italic; each made at its first use.
    faces: [Option<IDWriteFontFace>; 4],
    /// The same for the symbol and the emoji family; `Some(None)` when the
    /// family is not installed.
    symbols: [Option<Option<IDWriteFontFace>>; 4],
    emoji: Option<Option<IDWriteFontFace>>,
    /// Why the latest of those two could not be loaded, until someone asks.
    failure: Option<String>,
    /// Created at the first character the primary face does not have.
    fallback: Option<IDWriteFontFallback>,
    /// Font and scale the system chose, per character and style.
    mapped: HashMap<(char, u8), (IDWriteFontFace, f32)>,
    source: Box<Source>,
    coverage: Vec<u8>,
    /// The font of the tab bar and the headers; loaded at its first use.
    interface: Option<interface::Interface>,
}

fn weight_and_style(style: u8) -> (DWRITE_FONT_WEIGHT, DWRITE_FONT_STYLE) {
    let weight = if style & 1 != 0 {
        DWRITE_FONT_WEIGHT_BOLD
    } else {
        DWRITE_FONT_WEIGHT_NORMAL
    };
    let slant = if style & 2 != 0 {
        DWRITE_FONT_STYLE_ITALIC
    } else {
        DWRITE_FONT_STYLE_NORMAL
    };
    (weight, slant)
}

/// The face of a family that may not be installed.
fn optional_face(
    collection: &IDWriteFontCollection,
    name: &HSTRING,
    style: u8,
) -> Result<Option<IDWriteFontFace>> {
    let mut index = 0;
    let mut exists = BOOL::default();
    // SAFETY: an HSTRING owns its NUL-terminated text, borrowed for the call;
    // both out pointers are live.
    unsafe { collection.FindFamilyName(name, &mut index, &mut exists)? };
    if exists.as_bool() {
        create_face(collection, index, style).map(Some)
    } else {
        Ok(None)
    }
}

/// Loads an optional family at its first use. One that cannot be loaded is done
/// without, like one that is not installed, and not asked for again; the reason
/// is left in `failure`.
fn load_once<T: Clone>(
    slot: &mut Option<Option<T>>,
    failure: &mut Option<String>,
    family: &HSTRING,
    load: impl FnOnce() -> Result<Option<T>>,
) -> Option<T> {
    slot.get_or_insert_with(|| {
        load().unwrap_or_else(|error| {
            *failure = Some(format!(
                "the font {} cannot be loaded: {error}",
                family.to_string_lossy()
            ));
            None
        })
    })
    .clone()
}

/// Code points that mean whatever the font in use says: the private use area and
/// planes 15 and 16.
fn is_private_use(ch: char) -> bool {
    matches!(ch, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{10FFFF}')
}

/// The DirectWrite settings of the primary monitor.
fn text_settings(factory: &IDWriteFactory2) -> Result<TextSettings> {
    // SAFETY: plain object creation and getters on the live object.
    unsafe {
        let params = factory.CreateRenderingParams()?;
        Ok(TextSettings {
            gamma: params.GetGamma(),
            contrast: params.GetEnhancedContrast(),
            cleartype_level: params.GetClearTypeLevel(),
        })
    }
}

fn create_face(
    collection: &IDWriteFontCollection,
    family: u32,
    style: u8,
) -> Result<IDWriteFontFace> {
    let (weight, slant) = weight_and_style(style);
    // SAFETY: `family` was returned by this collection. DirectWrite simulates
    // a style the family lacks.
    unsafe {
        collection
            .GetFontFamily(family)?
            .GetFirstMatchingFont(weight, DWRITE_FONT_STRETCH_NORMAL, slant)?
            .CreateFontFace()
    }
}

impl Fonts {
    pub fn new(key: FontKey) -> Result<Self> {
        // SAFETY: plain factory creation without pointers.
        let factory: IDWriteFactory2 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let mut collection: Option<IDWriteFontCollection> = None;
        // SAFETY: the out pointer refers to a live local.
        unsafe { factory.GetSystemFontCollection(&mut collection, false)? };
        let collection = collection.ok_or_else(Error::empty)?;
        let (family, family_wide, family_index) = find_family(&collection)?;
        let primary = create_face(&collection, family_index, 0)?;

        let mut metrics = DWRITE_FONT_METRICS::default();
        // SAFETY: the out pointer refers to a live local.
        unsafe { primary.GetMetrics(&mut metrics) };
        let advance = design_metrics(&primary, glyph_index(&primary, 'M')?)?.advanceWidth;
        let units = FontUnits {
            units_per_em: metrics.designUnitsPerEm,
            advance,
            ascent: metrics.ascent,
            descent: metrics.descent,
            line_gap: metrics.lineGap,
            underline_position: metrics.underlinePosition,
            underline_thickness: metrics.underlineThickness,
            strikeout_position: metrics.strikethroughPosition,
            strikeout_thickness: metrics.strikethroughThickness,
        };
        let em = em_pixels(key.points, key.dpi);

        Ok(Self {
            settings: text_settings(&factory)?,
            factory,
            collection,
            family_index,
            family_wide,
            family,
            key,
            em,
            cell: CellMetrics::new(units, em, key.dpi),
            interface_cell: CellMetrics::new(units, em_pixels(FONT_POINTS, key.dpi), key.dpi),
            faces: [Some(primary), None, None, None],
            symbols: [const { None }; 4],
            emoji: None,
            failure: None,
            fallback: None,
            mapped: HashMap::new(),
            source: Source::new(),
            coverage: Vec::new(),
            interface: None,
        })
    }

    pub fn key(&self) -> FontKey {
        self.key
    }

    fn face(&mut self, style: u8) -> Result<IDWriteFontFace> {
        let slot = &mut self.faces[usize::from(style & 3)];
        match slot {
            Some(face) => Ok(face.clone()),
            None => {
                let face = create_face(&self.collection, self.family_index, style)?;
                Ok(slot.insert(face).clone())
            }
        }
    }

    fn symbol_face(&mut self, style: u8) -> Option<IDWriteFontFace> {
        let collection = &self.collection;
        load_once(
            &mut self.symbols[usize::from(style & 3)],
            &mut self.failure,
            SYMBOL_FAMILY,
            || optional_face(collection, SYMBOL_FAMILY, style),
        )
    }

    fn emoji_face(&mut self) -> Option<IDWriteFontFace> {
        let collection = &self.collection;
        load_once(&mut self.emoji, &mut self.failure, EMOJI_FAMILY, || {
            optional_face(collection, EMOJI_FAMILY, 0)
        })
    }

    /// Why a font was done without, since the last call.
    pub fn take_failure(&mut self) -> Option<String> {
        self.failure.take()
    }

    /// The em of the text of the panes, in pixels.
    pub fn em(&self) -> f32 {
        self.em
    }

    /// Width and height in pixels of the slot of a glyph of the interface font.
    pub fn interface_slot(&self) -> (u32, u32) {
        (self.interface_cell.width * 2, self.interface_cell.height)
    }

    /// From the top of such a slot to the line its box stands on.
    pub fn interface_baseline(&self) -> u32 {
        self.interface_cell.baseline
    }

    /// The width in pixels of the slot of a glyph.
    fn room(&self, wide: bool) -> f32 {
        (self.cell.width * if wide { 2 } else { 1 }) as f32
    }

    /// The glyph of `ch`. Text comes from the primary family, else from the
    /// symbol family (never for private use), else from the font the system
    /// chooses; emoji from the emoji font, as long as it really has colours for
    /// `ch`.
    pub fn resolve(
        &mut self,
        ch: char,
        style: u8,
        wide: bool,
        presentation: Presentation,
    ) -> Result<Glyph> {
        if presentation != Presentation::Text
            && let Some(glyph) = self.emoji_glyph(ch, style, wide, presentation)?
        {
            return Ok(glyph);
        }
        let face = self.face(style)?;
        let index = glyph_index(&face, ch)?;
        if index != 0 {
            return Ok(Glyph {
                face,
                index,
                em: self.em,
                origin_x: 0.0,
                baseline: self.cell.baseline as f32,
                height: self.cell.height,
                mark_x: None,
                family: self.family_wide,
                fallback: false,
                color: false,
                missing: false,
            });
        }
        self.fallback_glyph(ch, style, wide)
    }

    /// The colour glyph of `ch`, if a font has one.
    fn emoji_glyph(
        &mut self,
        ch: char,
        style: u8,
        wide: bool,
        presentation: Presentation,
    ) -> Result<Option<Glyph>> {
        let emoji_family = PCWSTR(EMOJI_FAMILY.as_ptr());
        if let Some(face) = self.emoji_face()
            && let Some(glyph) =
                self.color_glyph(face, 1.0, emoji_family, ch, wide, presentation)?
        {
            return Ok(Some(glyph));
        }
        let (face, scale) = self.map(ch, style)?;
        // Whatever this font is, it has to show colours of its own.
        let family = self.family_wide;
        self.color_glyph(face, scale, family, ch, wide, Presentation::Emoji)
    }

    /// `None` when `face` would not draw `ch` in colour. A keycap is made of
    /// several characters, so the glyph of its base alone says nothing.
    fn color_glyph(
        &self,
        face: IDWriteFontFace,
        scale: f32,
        family: PCWSTR,
        ch: char,
        wide: bool,
        presentation: Presentation,
    ) -> Result<Option<Glyph>> {
        let index = glyph_index(&face, ch)?;
        if index == 0 {
            return Ok(None);
        }
        let room = self.room(wide);
        let em = self.em * scale;
        // A keycap is drawn as one emoji, far wider than its base: size it by
        // the keycap ten, which every emoji font with keycaps has.
        let sized_by = match presentation {
            Presentation::Keycap => match glyph_index(&face, '\u{1F51F}')? {
                0 => index,
                ten => ten,
            },
            _ => index,
        };
        let advance = self.advance(&face, sized_by, em)?;
        let fit = fit_scale(advance, room);
        let mut baseline = self.cell.baseline as f32;
        // Squeezed into one cell it is small: keep it at the height of the
        // full-sized one instead of letting it sink to the baseline.
        if !wide && fit < 1.0 {
            let ink = self.ink(&face, sized_by, em)?;
            baseline = (baseline - (ink.top + ink.bottom) / 2.0 * (1.0 - fit)).round();
        }
        let glyph = Glyph {
            index,
            em: em * fit,
            origin_x: ((room - advance * fit) / 2.0).round(),
            baseline,
            height: self.cell.height,
            mark_x: Some(room / 2.0),
            family,
            fallback: true,
            color: true,
            missing: false,
            face,
        };
        let colored = presentation == Presentation::Keycap || self.has_color(&glyph)?;
        Ok(colored.then_some(glyph))
    }

    /// A monochrome glyph from outside the primary family, fitted into its slot.
    fn fallback_glyph(&mut self, ch: char, style: u8, wide: bool) -> Result<Glyph> {
        let (face, scale, index) = self.fallback_face(ch, style)?;
        let room = self.room(wide);
        let em = self.em * scale;
        let advance = self.advance(&face, index, em)?;
        // Braille patterns are one grid of dots: fitting each by its own ink
        // would move the dots from pattern to pattern, as in a spinner.
        let braille = ('\u{2800}'..='\u{28FF}').contains(&ch);
        let placement = if index == 0 || braille {
            let fit = fit_scale(advance, room);
            fit::Placement {
                scale: fit,
                origin_x: ((room - advance * fit) / 2.0).round(),
                baseline: self.cell.baseline as f32,
            }
        } else {
            fit::place(
                advance,
                self.ink(&face, index, em)?,
                room,
                self.cell.height as f32,
                self.cell.baseline as f32,
            )
        };
        Ok(Glyph {
            index,
            em: em * placement.scale,
            origin_x: placement.origin_x,
            baseline: placement.baseline,
            height: self.cell.height,
            mark_x: Some(room / 2.0),
            family: self.family_wide,
            fallback: true,
            color: false,
            missing: index == 0,
            face,
        })
    }

    /// The face that draws a character the primary family lacks, its size factor
    /// and its glyph, which is 0 when no font has the character.
    fn fallback_face(&mut self, ch: char, style: u8) -> Result<(IDWriteFontFace, f32, u16)> {
        // The symbol font has icons of its own at hundreds of private use code
        // points, which are not what a program writing them means.
        if !is_private_use(ch)
            && let Some(face) = self.symbol_face(style)
        {
            let index = glyph_index(&face, ch)?;
            if index != 0 {
                return Ok((face, 1.0, index));
            }
        }
        let (face, scale) = self.map(ch, style)?;
        let index = glyph_index(&face, ch)?;
        Ok((face, scale, index))
    }

    /// The glyph of a zero-width character, placed to lie over `base`: from the
    /// face of `base` if it has it, else from a fallback font. `None` when no
    /// font has it. No shaping is done. `full` is the em of the font that
    /// `base` belongs to, of which it may be a shrunk one.
    pub fn mark(&mut self, base: &Glyph, ch: char, style: u8, full: f32) -> Result<Option<Glyph>> {
        let index = glyph_index(&base.face, ch)?;
        let (face, index, em, fallback) = if index != 0 {
            (base.face.clone(), index, base.em, base.fallback)
        } else {
            let (face, scale, index) = self.fallback_face(ch, style)?;
            if index == 0 {
                return Ok(None);
            }
            // Shrunk as much as the base was.
            let em = full * scale * (base.em / full).min(1.0);
            (face, index, em, true)
        };
        // Fonts disagree on where the pen is for a combining glyph, so its ink
        // is centred over the base instead. The height is the font's, as far as
        // the cell allows.
        let ink = self.ink(&face, index, em)?;
        let centre = match base.mark_x {
            Some(centre) => centre,
            None => base.origin_x + self.advance(&base.face, base.index, base.em)? / 2.0,
        };
        let origin_x = (centre - (ink.left + ink.right) / 2.0).round();
        let height = base.height as f32;
        Ok(Some(Glyph {
            index,
            em,
            origin_x,
            baseline: fit::keep_inside(base.baseline, ink.top, ink.bottom, height),
            fallback,
            missing: false,
            face,
            ..base.clone()
        }))
    }

    /// The box a glyph paints, in pixels at this em size.
    fn ink(&self, face: &IDWriteFontFace, glyph: u16, em: f32) -> Result<Ink> {
        let metrics = design_metrics(face, glyph)?;
        let scaled = |design: i32| self.scaled(face, design as f32, em);
        let advance_width = i32::try_from(metrics.advanceWidth).unwrap_or(i32::MAX);
        let advance_height = i32::try_from(metrics.advanceHeight).unwrap_or(i32::MAX);
        let top = metrics
            .verticalOriginY
            .saturating_sub(metrics.topSideBearing);
        let bottom = metrics
            .verticalOriginY
            .saturating_sub(advance_height)
            .saturating_add(metrics.bottomSideBearing);
        Ok(Ink {
            left: scaled(metrics.leftSideBearing),
            right: scaled(advance_width.saturating_sub(metrics.rightSideBearing)),
            top: scaled(top),
            bottom: scaled(bottom),
        })
    }

    /// A horizontal length in design units of `face`, in pixels.
    fn scaled(&self, face: &IDWriteFontFace, design: f32, em: f32) -> f32 {
        let mut units = DWRITE_FONT_METRICS::default();
        // SAFETY: the out pointer refers to a live local.
        unsafe { face.GetMetrics(&mut units) };
        design * em / f32::from(units.designUnitsPerEm.max(1))
    }

    fn advance(&self, face: &IDWriteFontFace, glyph: u16, em: f32) -> Result<f32> {
        let advance = design_metrics(face, glyph)?.advanceWidth;
        Ok(self.scaled(face, advance as f32, em))
    }

    /// Asks the system which font has `ch`. Falls back to the primary face,
    /// whose glyph 0 then shows as the missing-glyph box.
    fn map(&mut self, ch: char, style: u8) -> Result<(IDWriteFontFace, f32)> {
        if let Some(found) = self.mapped.get(&(ch, style)) {
            return Ok(found.clone());
        }
        let fallback = match &self.fallback {
            Some(fallback) => fallback.clone(),
            None => {
                // SAFETY: plain object creation.
                let fallback = unsafe { self.factory.GetSystemFontFallback()? };
                self.fallback.insert(fallback).clone()
            }
        };
        let (weight, slant) = weight_and_style(style);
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
                weight,
                slant,
                DWRITE_FONT_STRETCH_NORMAL,
                &mut mapped,
                &mut font,
                &mut scale,
            )?;
        }
        let found = match font {
            // SAFETY: creates a face for the font just returned.
            Some(font) => (unsafe { font.CreateFontFace()? }, scale),
            None => (self.face(style)?, 1.0),
        };
        if self.mapped.len() >= MAPPED_LIMIT {
            self.mapped.clear();
        }
        self.mapped.insert((ch, style), found.clone());
        Ok(found)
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

    /// Adds the glyph to `slot`, a BGRA buffer of `width` x the height the
    /// glyph was made for, which is the cell height for those of the panes.
    /// Returns whether part of the glyph did not fit.
    pub fn rasterize(&mut self, glyph: &Glyph, width: u32, slot: &mut [u8]) -> Result<bool> {
        let baseline = glyph.baseline;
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
            glyph.height,
        ))
    }

    /// Text format for drawing a colour glyph into a slot with Direct2D.
    pub fn color_format(&self, glyph: &Glyph) -> Result<IDWriteTextFormat> {
        // SAFETY: the name and locale are NUL-terminated static strings.
        unsafe {
            let format = self.factory.CreateTextFormat(
                glyph.family,
                &self.collection,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                glyph.em,
                w!("en-us"),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            format.SetLineSpacing(
                DWRITE_LINE_SPACING_METHOD_UNIFORM,
                glyph.height as f32,
                glyph.baseline,
            )?;
            Ok(format)
        }
    }
}

fn glyph_index(face: &IDWriteFontFace, ch: char) -> Result<u16> {
    let code = u32::from(ch);
    let mut index = 0u16;
    // SAFETY: one code point in, one glyph index out, both live.
    unsafe { face.GetGlyphIndices(&code, 1, &mut index)? };
    Ok(index)
}

fn design_metrics(face: &IDWriteFontFace, glyph: u16) -> Result<DWRITE_GLYPH_METRICS> {
    let mut metrics = DWRITE_GLYPH_METRICS::default();
    // SAFETY: one glyph index in, one metrics struct out, both live.
    unsafe { face.GetDesignGlyphMetrics(&glyph, 1, &mut metrics, false)? };
    Ok(metrics)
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

/// DirectWrite needs no window or GPU; these tests need Cascadia Mono or
/// Consolas, as the program does.
#[cfg(test)]
mod tests {
    use super::*;

    fn draw(fonts: &mut Fonts, glyphs: &[&Glyph]) -> Vec<u8> {
        let cell = fonts.cell;
        let mut slot = vec![0; (cell.width * cell.height * 4) as usize];
        for glyph in glyphs {
            fonts
                .rasterize(glyph, cell.width, &mut slot)
                .expect("rasterised");
        }
        slot
    }

    fn ink(slot: &[u8]) -> u64 {
        slot.iter().map(|&value| u64::from(value)).sum()
    }

    fn text(fonts: &mut Fonts, ch: char, style: u8, wide: bool) -> Glyph {
        fonts
            .resolve(ch, style, wide, Presentation::Text)
            .expect("a glyph")
    }

    /// The glyph rasterised with room to spare on every side, for measuring how
    /// much of it the slot cuts off.
    fn ink_in_room(fonts: &mut Fonts, glyph: &Glyph, width: u32) -> u64 {
        let cell = fonts.cell;
        let mut slot = vec![0; (width * 3 * cell.height * 4) as usize];
        let shifted = Glyph {
            origin_x: glyph.origin_x + width as f32,
            ..glyph.clone()
        };
        fonts
            .rasterize(&shifted, width * 3, &mut slot)
            .expect("rasterised");
        ink(&slot)
    }

    fn family(glyph: &Glyph) -> String {
        // SAFETY: a glyph only ever names a NUL-terminated static string.
        unsafe { glyph.family.to_string() }.expect("a name")
    }

    /// The family a face of the system collection belongs to.
    fn family_of(fonts: &Fonts, face: &IDWriteFontFace) -> String {
        // SAFETY: getters on live objects; the buffer has room for the name
        // and its terminator.
        unsafe {
            let font = fonts.collection.GetFontFromFontFace(face).expect("a font");
            let family = font.GetFontFamily().expect("a family");
            let names = family.GetFamilyNames().expect("names");
            let length = names.GetStringLength(0).expect("a length") as usize;
            let mut buffer = vec![0; length + 1];
            names.GetString(0, &mut buffer).expect("a name");
            String::from_utf16_lossy(&buffer[..length])
        }
    }

    /// Regression: Powerline separators were drawn as the stars, checkboxes and
    /// arrows that Segoe UI Symbol keeps at the same code points.
    #[test]
    fn private_use_characters_are_not_taken_from_the_symbol_font() {
        let mut fonts = Fonts::new(FontKey::new(96)).expect("a font");
        let symbols = fonts.symbol_face(0).expect("Segoe UI Symbol");
        // Without a glyph of its own there, the test would prove nothing.
        assert_ne!(glyph_index(&symbols, '\u{E0B0}').expect("looked up"), 0);
        for ch in [
            '\u{E000}',
            '\u{E0A0}',
            '\u{E0B0}',
            '\u{E0B2}',
            '\u{E0D4}',
            '\u{F8FF}',
            '\u{F0000}',
            '\u{10FFFD}',
        ] {
            let glyph = text(&mut fonts, ch, 0, false);
            let from = family_of(&fonts, &glyph.face);
            assert_ne!(from, "Segoe UI Symbol", "{ch:?}");
        }
        // It still is the first choice for other symbols.
        let dot = text(&mut fonts, '\u{23FA}', 0, false);
        assert_eq!(family_of(&fonts, &dot.face), "Segoe UI Symbol");
    }

    #[test]
    fn an_optional_font_that_fails_to_load_is_not_asked_for_again() {
        let (mut slot, mut failure) = (None, None);
        let family = h!("Some Family");
        let found: Option<u8> = load_once(&mut slot, &mut failure, family, || {
            Err(Error::from_hresult(E_FAIL))
        });
        assert_eq!(found, None);
        assert!(
            failure
                .take()
                .is_some_and(|text| text.contains("Some Family"))
        );
        let again = load_once(&mut slot, &mut failure, family, || Ok(Some(1)));
        assert_eq!((again, failure), (None, None));
    }

    /// Regression: a symbol or emoji font that failed to load turned every
    /// character the primary family lacks into a placeholder.
    #[test]
    fn without_the_symbol_and_emoji_fonts_the_system_finds_the_glyph() {
        let mut fonts = Fonts::new(FontKey::new(96)).expect("a font");
        fonts.symbols = [const { Some(None) }; 4];
        fonts.emoji = Some(None);
        for presentation in [Presentation::Text, Presentation::Emoji] {
            let glyph = fonts
                .resolve('\u{23FA}', 0, false, presentation)
                .expect("a glyph");
            assert!(glyph.fallback && !glyph.missing, "{presentation:?}");
        }
    }

    /// Regression: these were drawn by the emoji font, as buttons, or shrunk to
    /// fit their advance and came out small.
    #[test]
    fn symbols_of_claude_code_are_text_and_fill_their_cell() {
        for dpi in [96, 120, 144, 192] {
            let mut fonts = Fonts::new(FontKey::new(dpi)).expect("a font");
            let cell = fonts.cell;
            for ch in [
                '\u{23FA}', '\u{23BF}', '\u{273B}', '\u{273D}', '\u{2722}', '\u{2733}', '\u{2736}',
                '\u{276F}', '\u{2713}', '\u{2717}', '\u{26A0}', '\u{2192}',
            ] {
                let glyph = text(&mut fonts, ch, 0, false);
                assert!(!glyph.color && !glyph.missing, "{ch:?}");
                let slot = draw(&mut fonts, &[&glyph]);
                let whole = ink_in_room(&mut fonts, &glyph, cell.width);
                // At most the faint fringe of ClearType is cut off.
                assert!(ink(&slot) * 100 >= whole * 95, "{ch:?} at dpi {dpi}");
                assert_eq!(family(&glyph), fonts.family);
            }
            // The dot is round and as wide as the cell allows.
            let dot = text(&mut fonts, '\u{23FA}', 0, false);
            let size = fonts.ink(&dot.face, dot.index, dot.em).expect("metrics");
            assert!(
                size.right - size.left >= 0.85 * cell.width as f32,
                "dpi {dpi}"
            );
        }
    }

    #[test]
    fn an_emoji_is_in_colour_only_when_the_presentation_asks_for_it() {
        let mut fonts = Fonts::new(FontKey::new(96)).expect("a font");
        for (ch, wide) in [('\u{2705}', true), ('\u{26A0}', false), ('\u{263A}', false)] {
            let mono = text(&mut fonts, ch, 0, wide);
            assert!(!mono.color, "{ch:?}");
            let colored = fonts
                .resolve(ch, 0, wide, Presentation::Emoji)
                .expect("a glyph");
            assert!(colored.color, "{ch:?}");
            assert_eq!(family(&colored), "Segoe UI Emoji", "{ch:?}");
        }
        // A selector after a letter changes nothing.
        let letter = fonts
            .resolve('a', 0, false, Presentation::Emoji)
            .expect("a glyph");
        assert!(!letter.color && !letter.fallback);
        let keycap = fonts
            .resolve('1', 0, false, Presentation::Keycap)
            .expect("a glyph");
        // Regression: sized by the digit, the keycap was cut off on both sides.
        assert!(keycap.color && keycap.em < fonts.em * 0.6);
    }

    /// Cascadia Mono and Consolas have all four styles: none may be faked.
    #[test]
    fn styles_are_real_faces_of_the_primary_family() {
        let mut fonts = Fonts::new(FontKey::new(96)).expect("a font");
        let mut pictures = Vec::new();
        for style in 0..4 {
            let face = fonts.face(style).expect("a face");
            // SAFETY: a getter on a live face.
            assert_eq!(unsafe { face.GetSimulations() }.0, 0, "style {style}");
            let glyph = text(&mut fonts, 'a', style, false);
            pictures.push(draw(&mut fonts, &[&glyph]));
        }
        assert!(ink(&pictures[1]) > ink(&pictures[0]), "bold is heavier");
        assert!(ink(&pictures[3]) > ink(&pictures[2]), "bold italic too");
        assert_ne!(
            pictures[0], pictures[2],
            "italic leans or has its own shape"
        );
    }

    #[test]
    fn lines_are_inside_the_cell_and_visible_at_any_dpi() {
        for dpi in [72, 96, 120, 144, 168, 192, 288, 384] {
            let cell = Fonts::new(FontKey::new(dpi)).expect("a font").cell;
            for line in [cell.underline, cell.strikeout] {
                assert!(line.thickness >= 1, "dpi {dpi}");
                assert!(line.top + line.thickness <= cell.height, "dpi {dpi}");
            }
            assert!(cell.underline.top >= cell.baseline, "dpi {dpi}");
            assert!(cell.strikeout.top < cell.baseline, "dpi {dpi}");
        }
    }

    /// Regression: a mark the font of its base lacks was dropped.
    #[test]
    fn a_mark_missing_in_the_font_of_the_base_comes_from_another() {
        let mut fonts = Fonts::new(FontKey::new(96)).expect("a font");
        for (ch, wide, mark) in [
            ('x', false, '\u{5B4}'),
            ('e', false, '\u{20D7}'),
            ('\u{4E2D}', true, '\u{301}'),
            ('\u{273B}', false, '\u{301}'),
        ] {
            let base = text(&mut fonts, ch, 0, wide);
            let full = fonts.em();
            let found = fonts.mark(&base, mark, 0, full).expect("looked up");
            let found = found.expect("some font has the mark");
            let cell = fonts.cell;
            let width = cell.width * if wide { 2 } else { 1 };
            let mut slot = vec![0; (width * cell.height * 4) as usize];
            fonts
                .rasterize(&found, width, &mut slot)
                .expect("rasterised");
            assert!(ink(&slot) > 0, "{ch:?} + {mark:?}");
        }
        let base = text(&mut fonts, 'a', 0, false);
        // A private use character that no font has.
        assert!(
            fonts
                .mark(&base, '\u{10FFFD}', 0, 16.0)
                .expect("looked up")
                .is_none()
        );
    }

    /// Regression: the marks of Cascadia Mono were placed outside the cell.
    #[test]
    fn a_combining_mark_is_drawn_inside_the_cell_of_its_base() {
        for dpi in [96, 144, 192] {
            let mut fonts = Fonts::new(FontKey::new(dpi)).expect("a font");
            for style in 0..4 {
                let base = text(&mut fonts, 'e', style, false);
                let full = fonts.em();
                let mark = fonts
                    .mark(&base, '\u{301}', style, full)
                    .expect("a glyph")
                    .expect("the face has the acute accent");
                let plain = draw(&mut fonts, &[&base]);
                let marked = draw(&mut fonts, &[&base, &mark]);
                let alone = draw(&mut fonts, &[&mark]);
                assert!(ink(&marked) > ink(&plain), "dpi {dpi} style {style}");
                // All of the accent, not a sliver at the edge: it has about as
                // much ink here as with room to spare on both sides.
                let cell = fonts.cell;
                let mut wide = vec![0; (cell.width * 3 * cell.height * 4) as usize];
                let shifted = Glyph {
                    origin_x: mark.origin_x + cell.width as f32,
                    ..mark.clone()
                };
                fonts
                    .rasterize(&shifted, cell.width * 3, &mut wide)
                    .expect("rasterised");
                assert!(
                    ink(&alone) * 10 >= ink(&wide) * 9,
                    "dpi {dpi} style {style}"
                );
            }
        }
    }

    #[test]
    fn characters_outside_the_primary_font_fall_back() {
        let mut fonts = Fonts::new(FontKey::new(96)).expect("a font");
        let plain = text(&mut fonts, 'a', 0, false);
        assert!(!plain.fallback && !plain.missing && !plain.color);
        let cjk = text(&mut fonts, '中', 0, true);
        assert!(cjk.fallback && !cjk.missing && !cjk.color);
        assert!(
            ink(&{
                let cell = fonts.cell;
                let mut slot = vec![0; (cell.width * 2 * cell.height * 4) as usize];
                fonts
                    .rasterize(&cjk, cell.width * 2, &mut slot)
                    .expect("rasterised");
                slot
            }) > 0
        );
    }
}
