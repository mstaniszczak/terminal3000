//! Built-in colours, used to answer colour queries for entries that no
//! program has changed. Themes replace this when the renderer arrives.

use alacritty_terminal::vte::ansi::{NamedColor, Rgb};

/// The 16 ANSI colours of the Windows Terminal "Campbell" scheme.
const ANSI: [(u8, u8, u8); 16] = [
    (12, 12, 12),
    (197, 15, 31),
    (19, 161, 14),
    (193, 156, 0),
    (0, 55, 218),
    (136, 23, 152),
    (58, 150, 221),
    (204, 204, 204),
    (118, 118, 118),
    (231, 72, 86),
    (22, 198, 12),
    (249, 241, 165),
    (59, 120, 255),
    (180, 0, 158),
    (97, 214, 214),
    (242, 242, 242),
];

const FOREGROUND: (u8, u8, u8) = (204, 204, 204);
const BACKGROUND: (u8, u8, u8) = (12, 12, 12);

/// The default colour of a palette entry, indexed like `Term::colors`.
pub fn default_color(index: usize) -> Rgb {
    let (r, g, b) = match index {
        0..16 => ANSI[index],
        16..232 => {
            let level = |step: usize| [0u8, 95, 135, 175, 215, 255][step % 6];
            let cube = index - 16;
            (level(cube / 36), level(cube / 6), level(cube))
        }
        232..256 => {
            // 24 steps from 8 to 238, so the result always fits.
            let gray = u8::try_from(8 + (index - 232) * 10).unwrap_or(u8::MAX);
            (gray, gray, gray)
        }
        _ if index == NamedColor::Background as usize => BACKGROUND,
        _ => FOREGROUND,
    };
    Rgb { r, g, b }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_xterm_layout() {
        assert_eq!(default_color(16), Rgb { r: 0, g: 0, b: 0 });
        assert_eq!(default_color(196), Rgb { r: 255, g: 0, b: 0 });
        assert_eq!(
            default_color(231),
            Rgb {
                r: 255,
                g: 255,
                b: 255
            }
        );
        assert_eq!(default_color(232), Rgb { r: 8, g: 8, b: 8 });
        assert_eq!(
            default_color(255),
            Rgb {
                r: 238,
                g: 238,
                b: 238
            }
        );
        assert_eq!(
            default_color(NamedColor::Background as usize),
            Rgb {
                r: 12,
                g: 12,
                b: 12
            }
        );
    }
}
