//! A rectangle of the layout and of the renderer.

/// A rectangle in physical pixels of a window's client area.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}
