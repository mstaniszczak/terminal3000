//! The colours of the chrome and the tint of panes.
//!
//! The chrome is dark, a little lighter than a pane. What has the focus (the
//! active tab, the header of the focused pane) is one step lighter again, with
//! bright text and a marker in the accent colour; the rest has dim text. A tint
//! colours the background: strongly over the chrome with the focus, faintly
//! over the darker background of a pane without it, so that even a gray tint
//! is not taken for the focus.

use super::super::terminal::default_background;
use super::super::{ACCENT, Rgb};
use super::{ACTIVE_BG, ACTIVE_FG, BAR_BG, BAR_FG, HOVER_BG, HOVER_FG, TINT_FG};

/// The share of the colour in a tinted background, in percent.
const PAPER_TINT: u32 = 12;
/// The share of the colour in the focused header or active tab, in percent.
const ACTIVE_TINT: u32 = 45;
/// The share of the colour in a header or tab without the focus, in percent.
const IDLE_TINT: u32 = 26;
/// The share of white that a tinted tab gets under the pointer, in percent.
const HOVER_LIGHT: u32 = 8;
/// The share of the text colour in what is behind a mark: that of a badge, or
/// of a close mark under the pointer. In percent.
const BUTTON_SHARE: u32 = 18;
/// The share of white in the marker of a tinted header or tab, in percent.
const MARKER_LIGHT: u32 = 40;
/// The least contrast of a marker against what is behind it.
const MARKER_CONTRAST: f64 = 3.0;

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

/// The contrast ratio of WCAG 2.
fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Black or white, whichever has the more contrast with `color`.
pub(super) fn black_or_white(color: Rgb) -> Rgb {
    if contrast(WHITE, color) >= contrast(BLACK, color) {
        WHITE
    } else {
        BLACK
    }
}

/// The grey that stands out as much as a grey can from both `one` and `other`:
/// the one whose weaker contrast of the two is the largest.
pub(super) fn grey_apart_from(one: Rgb, other: Rgb) -> Rgb {
    let weaker = |grey: Rgb| contrast(grey, one).min(contrast(grey, other));
    (0..=0xFF)
        .map(|level| level * 0x01_01_01)
        .max_by(|&a, &b| weaker(a).total_cmp(&weaker(b)))
        .unwrap_or(BLACK)
}

pub(super) fn tinted_paper(paper: Rgb, tint: Rgb) -> Rgb {
    mix(paper, tint, PAPER_TINT)
}

pub(super) fn header_colors(color: Option<Rgb>, focused: bool) -> (Rgb, Rgb) {
    match (color, focused) {
        (None, true) => (ACTIVE_BG, ACTIVE_FG),
        (None, false) => (BAR_BG, BAR_FG),
        (Some(color), true) => {
            // Any colour can be a tint: black or white, whichever reads better.
            let background = mix(ACTIVE_BG, color, ACTIVE_TINT);
            (background, black_or_white(background))
        }
        // Over black nearly, so the text reads on any colour and a gray stays
        // apart from the background of what has the focus.
        (Some(color), false) => (mix(default_background(), color, IDLE_TINT), TINT_FG),
    }
}

/// The background and the text colour of a tab under the pointer that is not the
/// active one.
pub(super) fn hover_colors(color: Option<Rgb>) -> (Rgb, Rgb) {
    match color {
        None => (HOVER_BG, HOVER_FG),
        Some(_) => {
            let idle = header_colors(color, false).0;
            (mix(idle, WHITE, HOVER_LIGHT), WHITE)
        }
    }
}

/// What is behind a mark of the colour `text` on `background`.
pub(super) fn button_back(background: Rgb, text: Rgb) -> Rgb {
    mix(background, text, BUTTON_SHARE)
}

/// The marker of the focus on a header or tab with these colours: the accent,
/// or a light shade of the tint where that can be seen and the text colour
/// where not.
pub(super) fn marker_color(color: Option<Rgb>, background: Rgb, text: Rgb) -> Rgb {
    let Some(color) = color else {
        return ACCENT;
    };
    let light = mix(color, WHITE, MARKER_LIGHT);
    if contrast(light, background) >= MARKER_CONTRAST {
        light
    } else {
        text
    }
}

/// The colour of a status mark: `wanted` on a header or tab without a tint, the
/// text colour on a tinted one, where `wanted` could vanish.
pub(super) fn mark_color(color: Option<Rgb>, wanted: Rgb, text: Rgb) -> Rgb {
    if color.is_some() { text } else { wanted }
}

#[cfg(test)]
mod tests {
    use t3k_core::default_color;
    use t3k_core::model::Tint;

    use super::super::{
        ATTENTION_FG, BAR_FG_OFF, DONE_FG, EDIT_BG, EDIT_FG, FAILED_FG, SEPARATOR_FG, UNSEEN_FG,
        tint_rgb,
    };
    use super::*;

    /// The default text colour of the palette.
    const TEXT: Rgb = 0xCC_CC_CC;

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
    fn black_or_white_reads_on_any_colour() {
        for color in colours().into_iter().flatten() {
            let ratio = contrast(black_or_white(color), color);
            assert!(ratio >= 4.5, "#{color:06X}: {ratio}");
        }
    }

    /// Also where the two are the same, or at both ends of the range.
    #[test]
    fn a_grey_stands_out_from_any_two_colours() {
        let all: Vec<Rgb> = colours().into_iter().flatten().collect();
        // A sample: every pair is looked for among all the greys.
        for &one in all.iter().step_by(61).chain(&[BLACK, WHITE]) {
            for &other in all.iter().step_by(67).chain(&[BLACK, WHITE, one]) {
                let grey = grey_apart_from(one, other);
                let ratio = contrast(grey, one).min(contrast(grey, other));
                assert!(ratio >= 2.1, "#{one:06X} #{other:06X}: {ratio}");
            }
        }
        // White text on the built-in background and black on white.
        for (text, paper) in [(WHITE, 0x0C_0C_0C), (BLACK, WHITE)] {
            let grey = grey_apart_from(text, paper);
            assert!(contrast(grey, text) >= 4.0, "#{grey:06X}");
            assert!(contrast(grey, paper) >= 4.0, "#{grey:06X}");
        }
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

    /// No tint, the palette and everything that can be written as `#rrggbb`,
    /// sampled.
    fn colours() -> Vec<Option<Rgb>> {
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
        colours
    }

    /// The least contrast of text, on any tint and with or without the focus.
    const TEXT_CONTRAST: f64 = 4.5;
    /// What the dim text of a tab or header with neither focus nor tint has
    /// against the bar: dimmer than this it is not meant to be.
    const DIM_CONTRAST: f64 = 6.3;
    /// The least colour difference that sets an idle tint apart from the plain
    /// chrome.
    const TINT_DIFFERENCE: f64 = 6.0;

    /// The CIELAB coordinates of an sRGB colour under D65.
    fn lab(color: Rgb) -> [f64; 3] {
        let linear = |shift: u32| {
            let value = f64::from((color >> shift) & 0xFF) / 255.0;
            if value <= 0.040_45 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = (linear(16), linear(8), linear(0));
        let f = |t: f64| {
            if t > 216.0 / 24389.0 {
                t.cbrt()
            } else {
                t * 24389.0 / (27.0 * 116.0) + 16.0 / 116.0
            }
        };
        let x = f((0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047);
        let y = f(0.2126 * r + 0.7152 * g + 0.0722 * b);
        let z = f((0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883);
        [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
    }

    /// The colour difference of CIE 1976: about 2 can just be seen.
    fn difference(a: Rgb, b: Rgb) -> f64 {
        lab(a)
            .iter()
            .zip(lab(b))
            .map(|(a, b)| (a - b) * (a - b))
            .sum::<f64>()
            .sqrt()
    }

    #[test]
    fn an_idle_tint_is_apart_from_the_plain_chrome() {
        assert!((difference(WHITE, BLACK) - 100.0).abs() < 0.01);
        assert_eq!(palette().len(), 9);
        for (name, color) in palette() {
            let idle = header_colors(Some(color), false).0;
            let (active, bar) = (difference(idle, ACTIVE_BG), difference(idle, BAR_BG));
            println!("{name} #{idle:06X}: {active:.1} from active, {bar:.1} from the bar");
            assert!(active >= TINT_DIFFERENCE, "{name}: {active}");
            assert!(bar >= TINT_DIFFERENCE, "{name}: {bar}");
        }
    }

    #[test]
    fn every_pair_of_the_bar_has_its_contrast() {
        for (name, fg, bg, least) in [
            ("a button", BAR_FG, BAR_BG, 4.5),
            ("a button under the pointer", HOVER_FG, HOVER_BG, 4.5),
            ("an arrow with nothing to do", BAR_FG_OFF, BAR_BG, 3.0),
            ("the name being typed", EDIT_FG, EDIT_BG, 4.5),
            ("the focused text", ACTIVE_FG, ACTIVE_BG, 4.5),
            ("the dim text", BAR_FG, BAR_BG, DIM_CONTRAST),
            ("the accent", ACCENT, ACTIVE_BG, 3.0),
            ("unseen output", UNSEEN_FG, BAR_BG, 3.0),
            ("unseen output, focused", UNSEEN_FG, ACTIVE_BG, 3.0),
            ("attention", ATTENTION_FG, BAR_BG, 3.0),
            ("attention, focused", ATTENTION_FG, ACTIVE_BG, 3.0),
            ("a failure", FAILED_FG, BAR_BG, 4.5),
            ("a failure, focused", FAILED_FG, ACTIVE_BG, 4.5),
            ("an answer not looked at", DONE_FG, BAR_BG, 3.0),
            ("an answer not looked at, focused", DONE_FG, ACTIVE_BG, 3.0),
            // The dark mark in the box of a pane that wants the user.
            ("the mark of a wait", BAR_BG, ATTENTION_FG, 4.5),
            ("the mark of a failure", BAR_BG, FAILED_FG, 4.5),
            // A line, not text: it has to be seen, no more.
            ("a separator", SEPARATOR_FG, BAR_BG, 1.5),
            ("the title of a drop zone", HOVER_FG, BAR_BG, 4.5),
            ("the second line under the pointer", TINT_FG, ACTIVE_BG, 4.5),
            (
                "why nothing can be dropped",
                HOVER_FG,
                default_background(),
                4.5,
            ),
        ] {
            let ratio = contrast(fg, bg);
            println!("{name}: {ratio:.2}");
            assert!(ratio >= least, "{name}: {ratio}");
        }
    }

    #[test]
    fn text_and_marks_are_readable_on_any_colour() {
        let (mut focused_least, mut idle_least) = (f64::MAX, f64::MAX);
        let (mut dim, mut badge) = (f64::MAX, f64::MAX);
        for color in colours() {
            for focused in [true, false] {
                let (background, text) = header_colors(color, focused);
                let ratio = contrast(text, background);
                assert!(ratio >= TEXT_CONTRAST, "{color:?} {focused}: {ratio}");
                let least = match (color, focused) {
                    (None, false) => &mut dim,
                    (_, true) => &mut focused_least,
                    (Some(_), false) => &mut idle_least,
                };
                *least = least.min(ratio);
                for mark in [UNSEEN_FG, ATTENTION_FG, FAILED_FG, DONE_FG] {
                    let mark = mark_color(color, mark, text);
                    assert!(contrast(mark, background) >= 3.0, "{color:?} {focused}");
                }
            }
            // Under the pointer the text is no harder to read, nor are the marks
            // on their boxes.
            let (background, text) = hover_colors(color);
            let ratio = contrast(text, background);
            assert!(ratio >= TEXT_CONTRAST, "{color:?} hovered: {ratio}");
            let looks = [
                header_colors(color, true),
                header_colors(color, false),
                (background, text),
            ];
            for (background, text) in looks {
                let ratio = contrast(text, button_back(background, text));
                badge = badge.min(ratio);
                assert!(ratio >= 3.0, "{color:?} on a box: {ratio}");
            }
            let (background, text) = header_colors(color, true);
            let marker = marker_color(color, background, text);
            assert!(contrast(marker, background) >= 3.0, "{color:?}");
        }
        assert!(dim >= DIM_CONTRAST, "{dim}");
        println!(
            "least contrast: {focused_least:.3} focused, {idle_least:.3} tinted without, \
             {dim:.3} dim, {badge:.3} on a box"
        );
    }

    #[test]
    fn a_tint_shows_more_with_the_focus() {
        assert_eq!(
            header_colors(Some(0xD13438), true).0,
            mix(ACTIVE_BG, 0xD13438, 45)
        );
        assert_eq!(
            header_colors(Some(0xD13438), false),
            (mix(default_background(), 0xD13438, 26), TINT_FG)
        );
        assert_eq!(header_colors(None, true), (ACTIVE_BG, ACTIVE_FG));
        assert_eq!(header_colors(None, false), (BAR_BG, BAR_FG));
        // Each palette colour stays apart from the plain chrome and from the
        // other state of itself, and has its own marker.
        for (name, color) in palette() {
            let (focused, text) = header_colors(Some(color), true);
            let idle = header_colors(Some(color), false).0;
            assert_ne!(focused, ACTIVE_BG, "{name}");
            assert_ne!(idle, BAR_BG, "{name}");
            assert!(luminance(focused) > luminance(idle), "{name}");
            assert_ne!(marker_color(Some(color), focused, text), text, "{name}");
        }
    }

    #[test]
    fn what_has_the_focus_is_the_lightest() {
        let paper = luminance(default_background());
        assert!(paper < luminance(BAR_BG));
        assert!(luminance(BAR_BG) < luminance(HOVER_BG));
        assert!(luminance(HOVER_BG) < luminance(ACTIVE_BG));
        assert!(luminance(BAR_FG) < luminance(ACTIVE_FG));
    }
}
