//! The colours of the chrome and the tint of panes.

use super::super::terminal::default_background;
use super::super::{ACCENT, Rgb};
use super::IDLE_GRAY;

/// The share of the colour in a tinted background, in percent.
const PAPER_TINT: u32 = 12;
/// The share of the colour in a header or tab without the focus, in percent.
const IDLE_TINT: u32 = 45;

const BLACK: Rgb = 0x00_00_00;
const WHITE: Rgb = 0xFF_FF_FF;

/// `base` with `percent` of `over` mixed into each channel, rounded.
fn mix(base: Rgb, over: Rgb, percent: u32) -> Rgb {
    let channel = |shift: u32| {
        let (base, over) = ((base >> shift) & 0xFF, (over >> shift) & 0xFF);
        ((base * (100 - percent) + over * percent + 50) / 100) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// The relative luminance of WCAG 2.
fn luminance(color: Rgb) -> f64 {
    let channel = |shift: u32| {
        let value = f64::from((color >> shift) & 0xFF) / 255.0;
        if value <= 0.040_45 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

pub(super) fn tinted_paper(paper: Rgb, tint: Rgb) -> Rgb {
    mix(paper, tint, PAPER_TINT)
}

pub(super) fn header_colors(color: Option<Rgb>, focused: bool) -> (Rgb, Rgb) {
    let background = match (color, focused) {
        (Some(color), true) => color,
        (Some(color), false) => mix(default_background(), color, IDLE_TINT),
        (None, true) => ACCENT,
        (None, false) => IDLE_GRAY,
    };
    // Contrast with white is 1.05 / (L + 0.05), with black (L + 0.05) / 0.05.
    let light = luminance(background) + 0.05;
    let text = if 1.05 * 0.05 >= light * light {
        WHITE
    } else {
        BLACK
    };
    (background, text)
}

#[cfg(test)]
mod tests {
    use t3k_core::default_color;
    use t3k_core::model::Tint;

    use super::super::tint_rgb;
    use super::*;

    /// The default text colour of the palette.
    const TEXT: Rgb = 0xCC_CC_CC;

    /// The contrast ratio of WCAG 2.
    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn palette() -> Vec<(&'static str, Rgb)> {
        Tint::names()
            .iter()
            .map(|&name| (name, tint_rgb(name.parse().expect("a palette name"))))
            .collect()
    }

    fn ansi(index: usize) -> Rgb {
        let color = default_color(index);
        u32::from_be_bytes([0, color.r, color.g, color.b])
    }

    #[test]
    fn the_contrast_formula_is_that_of_wcag() {
        assert!((contrast(WHITE, BLACK) - 21.0).abs() < 1e-9);
        assert!((contrast(0x77_77_77, WHITE) - 4.478).abs() < 0.001);
    }

    #[test]
    fn mixing_is_per_channel_and_rounded() {
        assert_eq!(mix(0x000000, 0xFFFFFF, 0), 0x000000);
        assert_eq!(mix(0x000000, 0xFFFFFF, 100), 0xFFFFFF);
        assert_eq!(tinted_paper(0x0C0C0C, 0x0C0C0C), 0x0C0C0C);
        // 12 * 0.88 + 209 * 0.12 = 35.6, and so on.
        assert_eq!(tinted_paper(0x0C0C0C, 0xD13438), 0x241111);
    }

    #[test]
    fn default_text_stays_readable_on_every_tint() {
        let paper = default_background();
        assert_eq!(paper, 0x0C0C0C);
        assert_eq!(ansi(7), TEXT);
        assert!((contrast(TEXT, paper) - 12.2).abs() < 0.1);
        for (name, color) in palette() {
            let ratio = contrast(TEXT, tinted_paper(paper, color));
            println!("text on {name}: {ratio:.2}");
            assert!(ratio >= 10.0, "{name}: {ratio}");
        }
        // Even white, the worst colour that can be written as `#rrggbb`.
        let worst = contrast(TEXT, tinted_paper(paper, WHITE));
        println!("text on white tint: {worst:.2}");
        assert!(worst >= 9.0, "{worst}");
    }

    #[test]
    fn the_ansi_colours_keep_their_contrast() {
        let paper = default_background();
        let mut least = f64::MAX;
        for (name, color) in palette() {
            let tinted = tinted_paper(paper, color);
            for index in 0..16 {
                let kept = contrast(ansi(index), tinted) / contrast(ansi(index), paper);
                assert!(kept >= 0.85, "ANSI {index} on {name}: {kept}");
                least = least.min(kept);
            }
        }
        println!("least contrast kept by an ANSI colour: {least:.4}");
    }

    #[test]
    fn header_text_is_readable_on_any_colour() {
        let mut colours: Vec<Option<Rgb>> =
            palette().iter().map(|&(_, color)| Some(color)).collect();
        colours.extend([None, Some(BLACK), Some(WHITE), Some(0x808080)]);
        // Every 0x11 of each channel: 4096 colours, the grays among them.
        colours.extend((0..0x1000u32).map(|n| {
            let channel = |shift: u32| ((n >> shift) & 0xF) * 0x11;
            Some(channel(8) << 16 | channel(4) << 8 | channel(0))
        }));
        // And every gray, where black and white are closest.
        colours.extend((0..=0xFFu32).map(|n| Some(n * 0x01_01_01)));
        let mut least = f64::MAX;
        for color in colours {
            for focused in [true, false] {
                let (background, text) = header_colors(color, focused);
                let other = if text == BLACK { WHITE } else { BLACK };
                let ratio = contrast(text, background);
                assert!(
                    ratio >= contrast(other, background) - 1e-9,
                    "{color:?} {focused}"
                );
                assert!(ratio >= 4.5, "{color:?} {focused}: {ratio}");
                least = least.min(ratio);
            }
        }
        println!("least contrast of header text: {least:.3}");
    }

    #[test]
    fn a_header_has_the_full_colour_only_with_the_focus() {
        assert_eq!(header_colors(Some(0xD13438), true).0, 0xD13438);
        let idle = mix(0x0C0C0C, 0xD13438, 45);
        assert_eq!(header_colors(Some(0xD13438), false).0, idle);
        assert_eq!(header_colors(None, true), (ACCENT, BLACK));
        assert_eq!(header_colors(None, false), (IDLE_GRAY, WHITE));
    }
}
