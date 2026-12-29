//! The size of the text of the panes, in points: the one of the settings and how
//! far the user has zoomed from it.

/// The smallest and the largest size the settings take and zooming reaches.
pub const MIN_FONT_SIZE: u32 = 6;
pub const MAX_FONT_SIZE: u32 = 72;
/// The size without a setting.
pub const DEFAULT_FONT_SIZE: u32 = 11;

const _: () = assert!(MIN_FONT_SIZE <= DEFAULT_FONT_SIZE && DEFAULT_FONT_SIZE <= MAX_FONT_SIZE);

fn clamp(points: i64) -> u32 {
    let points = points.clamp(i64::from(MIN_FONT_SIZE), i64::from(MAX_FONT_SIZE));
    // Within the range of the constants.
    u32::try_from(points).unwrap_or(DEFAULT_FONT_SIZE)
}

/// The size in force. Zooming is kept as an offset from the size of the
/// settings, so that a change of the setting keeps what was zoomed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSize {
    base: u32,
    offset: i64,
}

impl Default for TextSize {
    fn default() -> Self {
        Self::new(DEFAULT_FONT_SIZE)
    }
}

impl TextSize {
    /// The size `base` of the settings, not zoomed.
    pub fn new(base: u32) -> Self {
        Self {
            base: clamp(base.into()),
            offset: 0,
        }
    }

    /// The size the panes are drawn in, always within the range.
    pub fn points(self) -> u32 {
        clamp(i64::from(self.base) + self.offset)
    }

    /// Zooms by `steps` points, in for a positive number. Stops at the ends of
    /// the range, and a step back from an end changes the size at once.
    pub fn zoom(&mut self, steps: i32) {
        let to = clamp(i64::from(self.points()) + i64::from(steps));
        self.offset = i64::from(to) - i64::from(self.base);
    }

    /// Back to the size of the settings.
    pub fn reset(&mut self) {
        self.offset = 0;
    }

    /// Takes over another size of the settings; what was zoomed stays.
    pub fn set_base(&mut self, base: u32) {
        self.base = clamp(base.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zooming_adds_to_the_size_of_the_settings_and_is_undone_by_a_reset() {
        let mut size = TextSize::default();
        assert_eq!(size.points(), 11);
        size.zoom(1);
        size.zoom(2);
        assert_eq!(size.points(), 14);
        size.zoom(-5);
        assert_eq!(size.points(), 9);
        size.reset();
        assert_eq!(size.points(), 11);
    }

    #[test]
    fn the_ends_of_the_range_are_not_passed() {
        let mut size = TextSize::new(11);
        size.zoom(i32::MAX);
        assert_eq!(size.points(), MAX_FONT_SIZE);
        size.zoom(1);
        assert_eq!(size.points(), MAX_FONT_SIZE);
        // Nothing was counted past the end.
        size.zoom(-1);
        assert_eq!(size.points(), MAX_FONT_SIZE - 1);
        size.zoom(i32::MIN);
        assert_eq!(size.points(), MIN_FONT_SIZE);
        size.zoom(-1);
        size.zoom(1);
        assert_eq!(size.points(), MIN_FONT_SIZE + 1);
        assert_eq!(TextSize::new(0).points(), MIN_FONT_SIZE);
        assert_eq!(TextSize::new(u32::MAX).points(), MAX_FONT_SIZE);
    }

    #[test]
    fn another_setting_keeps_what_was_zoomed() {
        let mut size = TextSize::new(11);
        size.zoom(3);
        size.set_base(20);
        assert_eq!(size.points(), 23);
        size.set_base(71);
        assert_eq!(size.points(), MAX_FONT_SIZE);
        // From where the text is, not from where the offset would put it.
        size.zoom(-1);
        assert_eq!(size.points(), 71);
        size.reset();
        assert_eq!(size.points(), 71);
    }
}
