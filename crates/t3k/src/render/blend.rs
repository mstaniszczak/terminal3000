//! What turns the coverage of a glyph into the look of DirectWrite text: the
//! system's text settings and the numbers the pixel shader needs for them. No
//! Windows types.
//!
//! The gamma ratios, and the formulas in `shaders.hlsl` that use them, are those
//! of `dwrite_helpers.cpp` and `dwrite_helpers.hlsl` of the Atlas renderer of
//! Windows Terminal (`src/renderer/atlas`), Copyright (c) Microsoft
//! Corporation, MIT licence (<https://github.com/microsoft/terminal>); see
//! `THIRD-PARTY-NOTICES.md`.

/// The parts of `IDWriteRenderingParams` that change how coverage is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextSettings {
    pub gamma: f32,
    /// Enhanced contrast for ClearType.
    pub contrast: f32,
    /// 0 is grey antialiasing, 1 full ClearType.
    pub cleartype_level: f32,
}

/// Correction of the alpha for gamma 1.0, 1.1 and so on to 2.2.
#[rustfmt::skip]
const GAMMA_RATIOS: [[f32; 4]; 13] = [
    [0.0000, 0.0000, 0.0000, 0.0000],
    [0.0166, -0.0807, 0.2227, -0.0751],
    [0.0350, -0.1760, 0.4325, -0.1370],
    [0.0543, -0.2821, 0.6302, -0.1876],
    [0.0739, -0.3963, 0.8167, -0.2287],
    [0.0933, -0.5161, 0.9926, -0.2616],
    [0.1121, -0.6395, 1.1588, -0.2877],
    [0.1300, -0.7649, 1.3159, -0.3080],
    [0.1469, -0.8911, 1.4644, -0.3234],
    [0.1627, -1.0170, 1.6051, -0.3347],
    [0.1773, -1.1420, 1.7385, -0.3426],
    [0.1908, -1.2652, 1.8650, -0.3476],
    [0.2031, -1.3864, 1.9851, -0.3501],
];

impl TextSettings {
    /// The four ratios of the alpha correction, for the nearest tenth of the
    /// gamma between 1.0 and 2.2.
    pub fn gamma_ratios(&self) -> [f32; 4] {
        // Coverage is between 0 and 1; these undo the 8-bit scaling of the table.
        const NORM_13: f32 = (65536.0 / (255.0 * 255.0) * 4.0) as f32;
        const NORM_24: f32 = (256.0 / 255.0 * 4.0) as f32;
        // A gamma that is not a number becomes the first row.
        let tenth = (self.gamma * 10.0 + 0.5) as i32;
        let row = GAMMA_RATIOS
            .get((tenth.clamp(10, 22) - 10) as usize)
            .copied()
            .unwrap_or_default();
        [
            NORM_13 * row[0] / 4.0,
            NORM_24 * row[1] / 4.0,
            NORM_13 * row[2] / 4.0,
            NORM_24 * row[3] / 4.0,
        ]
    }

    /// What the pixel shader makes of the coverage of one channel, for a text
    /// colour with that channel at `channel` and the brightness `luma`, all
    /// between 0 and 1. The self test holds the drawn pixels against it.
    pub fn corrected(&self, coverage: f32, channel: f32, luma: f32) -> f32 {
        let contrast = self.contrast * (3.0 - 4.0 * luma).clamp(0.0, 1.0);
        let raised = coverage * (contrast + 1.0) / (coverage * contrast + 1.0);
        let [x, y, z, w] = self.gamma_ratios();
        raised + raised * (1.0 - raised) * ((x * channel + y) * raised + (z * channel + w))
    }

    /// Takes colour out of ClearType coverage (BGRA pixels) as far as the
    /// system's ClearType level asks. At level 1 nothing is touched.
    pub fn apply_cleartype_level(&self, coverage: &mut [u8]) {
        if self.cleartype_level >= 1.0 {
            return;
        }
        let level = self.cleartype_level.max(0.0);
        for pixel in coverage.as_chunks_mut::<4>().0 {
            let [b, g, r, _] = *pixel;
            let grey = (f32::from(b) + f32::from(g) + f32::from(r)) / 3.0;
            for channel in &mut pixel[..3] {
                *channel = (grey + (f32::from(*channel) - grey) * level).round() as u8;
            }
            pixel[3] = pixel[0].max(pixel[1]).max(pixel[2]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(gamma: f32, cleartype_level: f32) -> TextSettings {
        TextSettings {
            gamma,
            contrast: 0.5,
            cleartype_level,
        }
    }

    /// Grey text of this brightness.
    fn corrected(coverage: f32, foreground: f32, gamma: f32) -> f32 {
        settings(gamma, 1.0).corrected(coverage, foreground, foreground)
    }

    #[test]
    fn gamma_one_corrects_nothing() {
        assert_eq!(settings(1.0, 1.0).gamma_ratios(), [0.0; 4]);
    }

    #[test]
    fn gamma_is_rounded_to_a_tenth_and_kept_in_the_table() {
        let at = |gamma| settings(gamma, 1.0).gamma_ratios();
        assert_eq!(at(1.84), at(1.8));
        assert_eq!(at(1.86), at(1.9));
        assert_eq!(at(0.0), at(1.0));
        assert_eq!(at(f32::NAN), at(1.0));
        assert_eq!(at(9.0), at(2.2));
    }

    /// Light text gets heavier and dark text lighter, as blending in linear
    /// light would have it; no coverage and full coverage stay.
    #[test]
    fn the_correction_follows_the_brightness_of_the_text() {
        for foreground in [0.0, 0.5, 1.0] {
            assert_eq!(corrected(0.0, foreground, 1.8), 0.0);
            assert_eq!(corrected(1.0, foreground, 1.8), 1.0);
            let mut last = 0.0;
            for step in 1..=20 {
                let now = corrected(step as f32 / 20.0, foreground, 1.8);
                assert!(now > last && now <= 1.0, "{foreground} {step}");
                last = now;
            }
        }
        assert!(corrected(0.5, 1.0, 1.8) > 0.65);
        assert!(corrected(0.5, 0.0, 1.8) < 0.4);
    }

    #[test]
    fn enhanced_contrast_thickens_dark_text_only() {
        let mut plain = settings(1.0, 1.0);
        plain.contrast = 0.0;
        assert_eq!(plain.corrected(0.5, 0.0, 0.0), 0.5);
        let contrasted = settings(1.0, 1.0);
        assert_eq!(contrasted.corrected(0.5, 0.0, 0.0), 0.6);
        assert_eq!(contrasted.corrected(0.5, 1.0, 1.0), 0.5);
    }

    #[test]
    fn the_cleartype_level_mixes_towards_grey() {
        let pixels = [30, 60, 90, 90, 0, 0, 0, 0];
        let mut full = pixels;
        settings(1.8, 1.0).apply_cleartype_level(&mut full);
        assert_eq!(full, pixels);
        let mut grey = pixels;
        settings(1.8, 0.0).apply_cleartype_level(&mut grey);
        assert_eq!(grey, [60, 60, 60, 60, 0, 0, 0, 0]);
        let mut half = pixels;
        settings(1.8, 0.5).apply_cleartype_level(&mut half);
        assert_eq!(half, [45, 60, 75, 75, 0, 0, 0, 0]);
    }
}
