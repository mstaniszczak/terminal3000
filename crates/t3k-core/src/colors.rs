//! The colours of the panes: the built-in ones, those the settings choose in
//! their place, and the 256 entries that programs pick from. Also the answers
//! to colour queries for entries that no program has changed.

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

const fn rgb((r, g, b): (u8, u8, u8)) -> Rgb {
    Rgb { r, g, b }
}

/// The names of the colours that can be chosen, as the settings write them: the
/// colours of the terminal, then the 16 ANSI colours in the order of
/// [`Palette::ansi`].
pub const COLOR_NAMES: [&str; 21] = [
    "foreground",
    "background",
    "cursor",
    "selection_foreground",
    "selection_background",
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright_black",
    "bright_red",
    "bright_green",
    "bright_yellow",
    "bright_blue",
    "bright_magenta",
    "bright_cyan",
    "bright_white",
];

/// Where the ANSI colours begin in [`COLOR_NAMES`].
const FIRST_ANSI: usize = 5;

/// The colours of the panes. The built-in ones are those of the Windows
/// Terminal "Campbell" scheme. The entries of the palette from 16 on, the
/// colour cube and the greys, are the same for every palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub ansi: [Rgb; 16],
    pub foreground: Rgb,
    pub background: Rgb,
    /// `None`: that of the foreground.
    pub cursor: Option<Rgb>,
    /// The colour of selected text and what is behind it. With neither, the
    /// two colours of a selected cell change places.
    pub selection_foreground: Option<Rgb>,
    pub selection_background: Option<Rgb>,
}

impl Default for Palette {
    fn default() -> Self {
        Self::BUILT_IN
    }
}

impl Palette {
    /// The colours without a setting.
    pub const BUILT_IN: Self = {
        let mut ansi = [Rgb { r: 0, g: 0, b: 0 }; 16];
        let mut index = 0;
        while index < ansi.len() {
            ansi[index] = rgb(ANSI[index]);
            index += 1;
        }
        Self {
            ansi,
            foreground: rgb(FOREGROUND),
            background: rgb(BACKGROUND),
            cursor: None,
            selection_foreground: None,
            selection_background: None,
        }
    };

    /// Sets the colour called `name`, one of [`COLOR_NAMES`]. Returns whether
    /// there is one of that name.
    pub fn set(&mut self, name: &str, color: Rgb) -> bool {
        match name {
            "foreground" => self.foreground = color,
            "background" => self.background = color,
            "cursor" => self.cursor = Some(color),
            "selection_foreground" => self.selection_foreground = Some(color),
            "selection_background" => self.selection_background = Some(color),
            _ => {
                let ansi = COLOR_NAMES[FIRST_ANSI..]
                    .iter()
                    .position(|&ansi| ansi == name)
                    .and_then(|index| self.ansi.get_mut(index));
                let Some(ansi) = ansi else {
                    return false;
                };
                *ansi = color;
            }
        }
        true
    }

    /// The colour of a palette entry, indexed like `Term::colors`.
    pub fn color(&self, index: usize) -> Rgb {
        match index {
            0..16 => self.ansi[index],
            16..232 => {
                let level = |step: usize| [0u8, 95, 135, 175, 215, 255][step % 6];
                let cube = index - 16;
                rgb((level(cube / 36), level(cube / 6), level(cube)))
            }
            232..256 => {
                // 24 steps from 8 to 238, so the result always fits.
                let gray = u8::try_from(8 + (index - 232) * 10).unwrap_or(u8::MAX);
                rgb((gray, gray, gray))
            }
            _ if index == NamedColor::Background as usize => self.background,
            _ if index == NamedColor::Cursor as usize => self.cursor.unwrap_or(self.foreground),
            _ => self.foreground,
        }
    }
}

/// The built-in colour of a palette entry, indexed like `Term::colors`.
pub fn default_color(index: usize) -> Rgb {
    Palette::BUILT_IN.color(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_sets_its_own_colour() {
        let color = Rgb { r: 1, g: 2, b: 3 };
        let mut seen = Vec::new();
        for name in COLOR_NAMES {
            let mut palette = Palette::default();
            assert!(palette.set(name, color), "{name}");
            assert_ne!(palette, Palette::default(), "{name}");
            assert!(!seen.contains(&palette), "{name}");
            seen.push(palette);
        }
        let mut palette = Palette::default();
        for name in ["", "purple", "Red", "colour"] {
            assert!(!palette.set(name, color), "{name}");
        }
        assert_eq!(palette, Palette::default());
        // The ANSI colours are in the order of the terminal.
        assert!(palette.set("red", color));
        assert!(palette.set("bright_white", color));
        assert_eq!((palette.color(1), palette.color(15)), (color, color));
    }

    #[test]
    fn the_cube_and_the_greys_do_not_change() {
        let mut palette = Palette::default();
        for name in COLOR_NAMES {
            palette.set(name, Rgb { r: 1, g: 2, b: 3 });
        }
        for index in 16..256 {
            assert_eq!(palette.color(index), default_color(index), "{index}");
        }
    }

    #[test]
    fn a_cursor_without_a_colour_has_that_of_the_text() {
        let cursor = NamedColor::Cursor as usize;
        let mut palette = Palette::default();
        assert_eq!(palette.color(cursor), default_color(cursor));
        let ink = Rgb { r: 1, g: 2, b: 3 };
        palette.foreground = ink;
        assert_eq!(palette.color(cursor), ink);
        palette.cursor = Some(Rgb { r: 9, g: 9, b: 9 });
        assert_eq!(palette.color(cursor), Rgb { r: 9, g: 9, b: 9 });
        assert_eq!(palette.color(NamedColor::Foreground as usize), ink);
    }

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
