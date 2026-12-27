//! What the window has read from the keyboard and the mouse, as plain values:
//! the Win32 layer fills them in, and `dev pane` makes the same ones from a
//! script.

use t3k_core::input::{Mods, MouseButton};

/// One key press as Windows reports it, with what the keyboard layout made of
/// it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyStroke {
    /// Virtual-key code.
    pub vk: u16,
    pub scancode: u16,
    /// The extended-key flag.
    pub extended: bool,
    /// An auto-repeat of a key that is held.
    pub repeat: bool,
    /// How many presses this stands for.
    pub count: u16,
    pub mods: Mods,
    /// The UTF-16 units `TranslateMessage` produced for this press.
    pub text: Vec<u16>,
    /// `TranslateMessage` reported a dead key.
    pub dead: bool,
    /// `MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR)`, dead-key bit included.
    pub unshifted: u32,
    /// Caps Lock and Num Lock are on.
    pub caps_lock: bool,
    pub num_lock: bool,
    /// What the layout types for the key with Shift alone; read only while
    /// Shift is held.
    pub shifted: Option<char>,
    /// Time of the message in milliseconds; it wraps around.
    pub time: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseKind {
    Down(MouseButton),
    Up(MouseButton),
    Move,
    /// `delta` as `WM_MOUSEWHEEL` has it (120 is a notch, positive is away from
    /// the user); `lines` is the system's lines-per-notch setting.
    Wheel {
        delta: i16,
        lines: u32,
    },
}

/// One mouse message. The position is in pixels of the client area and lies
/// outside it while the mouse is captured and dragged out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseInput {
    pub kind: MouseKind,
    pub x: i32,
    pub y: i32,
    pub mods: Mods,
    /// Time of the message in milliseconds; it wraps around.
    pub time: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputEvent {
    Key(KeyStroke),
    /// A key went up. It has no text and no count; its modifiers and locks are
    /// those of the moment. Only the keyboard protocol cares.
    KeyUp(KeyStroke),
    /// One UTF-16 unit of text that no key press brought: an input method, an
    /// Alt code, an injected character.
    Text {
        unit: u16,
        repeat: u16,
    },
    Mouse(MouseInput),
    /// The pointer is not over the client area any more.
    PointerLeft,
    /// Another window took the mouse while a button was down.
    CaptureLost,
    /// The window lost the keyboard focus.
    FocusLost,
}
