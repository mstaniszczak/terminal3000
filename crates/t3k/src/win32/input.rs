//! Reads what a keyboard or mouse message needs from the system, while the
//! message is being handled. What it means is decided in `app`.

use std::ffi::c_void;

use t3k_core::input::Mods;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetDoubleClickTime, GetKeyState, GetKeyboardLayout, MAPVK_VK_TO_CHAR,
    MAPVK_VK_TO_VSC, MapVirtualKeyW, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    ToUnicodeEx, TrackMouseEvent, VK_CAPITAL, VK_CONTROL, VK_LWIN, VK_MENU, VK_NUMLOCK,
    VK_RCONTROL, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageTime, GetSystemMetrics, MSG, PM_NOREMOVE, PM_REMOVE, PeekMessageW, PostQuitMessage,
    SM_CXDOUBLECLK, SM_CXDRAG, SM_CYDOUBLECLK, SM_CYDRAG, SPI_GETWHEELSCROLLLINES,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WM_CHAR, WM_DEADCHAR, WM_KEYDOWN,
    WM_KEYFIRST, WM_KEYLAST, WM_KEYUP, WM_QUIT, WM_SYSCHAR, WM_SYSDEADCHAR, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};

use crate::app::control::ClickRules;
use crate::app::event::KeyStroke;

/// Most characters taken for one key press; a layout makes a few at most.
const MAX_CHARS_PER_KEY: usize = 16;
/// The setting of Windows if it cannot be read.
const DEFAULT_WHEEL_LINES: u32 = 3;
/// Likewise, in pixels at 96 DPI.
const DEFAULT_DRAG: u32 = 4;

/// The modifiers held when the current message was made.
pub fn modifiers() -> Mods {
    // SAFETY: the function takes a key code and returns a value.
    let down = |key: u16| unsafe { GetKeyState(i32::from(key)) } < 0;
    Mods {
        shift: down(VK_SHIFT.0),
        ctrl: down(VK_CONTROL.0),
        alt: down(VK_MENU.0),
        win: down(VK_LWIN.0) || down(VK_RWIN.0),
    }
}

/// Whether the right Ctrl was held when the current message was made.
pub fn right_ctrl_down() -> bool {
    // SAFETY: the function takes a key code and returns a value.
    unsafe { GetKeyState(i32::from(VK_RCONTROL.0)) < 0 }
}

/// Whether the key message being handled is the left Ctrl that Windows makes up
/// on a layout with AltGr, which no key stands for: the right Alt arrives as
/// that Ctrl and then itself, two messages of the same time.
pub fn made_up_ctrl(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    let (_, _, extended, _) = key_bits(lparam.0);
    if wparam.0 != usize::from(VK_CONTROL.0) || extended {
        return false;
    }
    // Before the look ahead, which makes the time that of what it sees.
    let time = message_time();
    let mut next = MSG::default();
    // SAFETY: `next` is a live local and the window is ours. Nothing is removed.
    let found =
        unsafe { PeekMessageW(&mut next, Some(hwnd), WM_KEYFIRST, WM_KEYLAST, PM_NOREMOVE) };
    found.as_bool() && completes_altgr(message, time, &next)
}

/// Whether `next` is the right Alt of an AltGr whose Ctrl is the message
/// `message` of the time `time`: a press follows a press, a release a release.
fn completes_altgr(message: u32, time: u32, next: &MSG) -> bool {
    let down = |message| message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
    let up = |message| message == WM_KEYUP || message == WM_SYSKEYUP;
    let (_, _, extended, _) = key_bits(next.lParam.0);
    (down(message) && down(next.message) || up(message) && up(next.message))
        && next.wParam.0 == usize::from(VK_MENU.0)
        && extended
        && next.time == time
}

/// Whether Caps Lock and Num Lock were on when the current message was made.
fn locks() -> (bool, bool) {
    // SAFETY: the function takes a key code and returns a value. The lowest bit
    // is the toggle state.
    let on = |key: u16| unsafe { GetKeyState(i32::from(key)) } & 1 != 0;
    (on(VK_CAPITAL.0), on(VK_NUMLOCK.0))
}

/// The one character that the keyboard layout types for a key with Shift
/// alone. `None` for dead keys and keys that type none or several.
fn shifted_character(vk: u16, scancode: u16) -> Option<char> {
    /// Leaves the state of the keyboard, dead keys included, as it is.
    const KEEP_STATE: u32 = 0x4;
    let mut keys = [0_u8; 256];
    keys[usize::from(VK_SHIFT.0)] = 0x80;
    let mut units = [0_u16; 8];
    // SAFETY: a getter that takes a thread, this one.
    let layout = unsafe { GetKeyboardLayout(0) };
    // SAFETY: both buffers are live locals and their lengths are passed with
    // them.
    let written = unsafe {
        ToUnicodeEx(
            u32::from(vk),
            u32::from(scancode),
            &keys,
            &mut units,
            KEEP_STATE,
            Some(layout),
        )
    };
    let units = units.get(..usize::try_from(written).ok()?)?;
    let mut chars = char::decode_utf16(units.iter().copied());
    let first = chars.next()?.ok()?;
    (chars.next().is_none() && !first.is_control()).then_some(first)
}

/// The scan code of a key, for a message made by ourselves.
pub fn scancode(vk: u16) -> isize {
    // SAFETY: takes numbers and returns one.
    let code = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) };
    (code & 0xFF) as isize
}

/// The repeat count, scan code, extended flag and previous state in the
/// `lparam` of a key message.
fn key_bits(lparam: isize) -> (u16, u16, bool, bool) {
    (
        (lparam & 0xFFFF) as u16,
        ((lparam >> 16) & 0xFF) as u16,
        lparam & (1 << 24) != 0,
        lparam & (1 << 30) != 0,
    )
}

/// Takes the characters that `TranslateMessage` has just posted for the key
/// message being handled. Returns them and whether it was a dead key.
fn take_characters(hwnd: HWND) -> (Vec<u16>, bool) {
    let mut units = Vec::new();
    let mut dead = false;
    let mut message = MSG::default();
    for _ in 0..MAX_CHARS_PER_KEY {
        // Two ranges: one range over both would take the system key messages
        // that lie between them.
        // SAFETY: `message` is a live local and the window is ours.
        let found = unsafe {
            PeekMessageW(&mut message, Some(hwnd), WM_CHAR, WM_DEADCHAR, PM_REMOVE).as_bool()
                || PeekMessageW(
                    &mut message,
                    Some(hwnd),
                    WM_SYSCHAR,
                    WM_SYSDEADCHAR,
                    PM_REMOVE,
                )
                .as_bool()
        };
        if !found {
            break;
        }
        match message.message {
            WM_CHAR | WM_SYSCHAR => units.push((message.wParam.0 & 0xFFFF) as u16),
            WM_DEADCHAR | WM_SYSDEADCHAR => dead = true,
            // Retrieved whatever the filter; it must not be lost.
            WM_QUIT => {
                // SAFETY: posts the quit message again for the loop.
                unsafe { PostQuitMessage((message.wParam.0 & 0xFFFF) as i32) };
                break;
            }
            _ => break,
        }
    }
    (units, dead)
}

/// Everything about the `WM_KEYDOWN` or `WM_SYSKEYDOWN` being handled.
pub fn read_key(hwnd: HWND, wparam: WPARAM, lparam: LPARAM, mods: Mods) -> KeyStroke {
    let vk = (wparam.0 & 0xFFFF) as u16;
    let (count, scancode, extended, repeat) = key_bits(lparam.0);
    // Before the characters are taken: each message has a time of its own.
    let time = message_time();
    let (text, dead) = take_characters(hwnd);
    // SAFETY: takes numbers and returns one.
    let unshifted = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_CHAR) };
    let (caps_lock, num_lock) = locks();
    let shifted = mods
        .shift
        .then(|| shifted_character(vk, scancode))
        .flatten();
    KeyStroke {
        vk,
        scancode,
        extended,
        repeat,
        count,
        mods,
        text,
        dead,
        unshifted,
        caps_lock,
        num_lock,
        shifted,
        time,
    }
}

/// The `WM_KEYUP` or `WM_SYSKEYUP` being handled.
pub fn read_release(wparam: WPARAM, lparam: LPARAM, mods: Mods) -> KeyStroke {
    let (_, scancode, extended, _) = key_bits(lparam.0);
    let (caps_lock, num_lock) = locks();
    KeyStroke {
        vk: (wparam.0 & 0xFFFF) as u16,
        scancode,
        extended,
        mods,
        caps_lock,
        num_lock,
        time: message_time(),
        ..KeyStroke::default()
    }
}

/// A position given in screen coordinates, in those of the client area.
pub fn to_client(hwnd: HWND, x: i32, y: i32) -> (i32, i32) {
    let mut point = POINT { x, y };
    // SAFETY: `point` is a live local; a failure leaves it unchanged.
    let _ = unsafe { ScreenToClient(hwnd, &mut point) };
    (point.x, point.y)
}

/// The time of the message being handled, in milliseconds.
pub fn message_time() -> u32 {
    // SAFETY: a getter without arguments. The value is a wrapping tick count.
    unsafe { GetMessageTime() }.cast_unsigned()
}

/// The clock of [`message_time`] as it stands now.
pub fn tick_count() -> u32 {
    // SAFETY: a getter without arguments.
    unsafe { GetTickCount() }
}

/// Whether this window has the mouse capture.
pub fn has_capture(hwnd: HWND) -> bool {
    // SAFETY: a getter without arguments.
    unsafe { GetCapture() == hwnd }
}

/// Sends the mouse to this window, also from outside of it, until released.
pub fn capture_mouse(hwnd: HWND) {
    // SAFETY: our own window; the return value is the previous owner.
    unsafe {
        let _ = SetCapture(hwnd);
    }
}

pub fn release_mouse() {
    // SAFETY: releases only a capture of this thread. A failure changes nothing.
    let _ = unsafe { ReleaseCapture() };
}

/// Asks for one `WM_MOUSELEAVE` when the pointer leaves the client area of the
/// window. Returns whether it will come.
pub fn ask_for_leave(hwnd: HWND) -> bool {
    let mut ask = TRACKMOUSEEVENT {
        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    // SAFETY: the structure has its size and is live for the call.
    unsafe { TrackMouseEvent(&mut ask) }.is_ok()
}

pub fn click_rules() -> ClickRules {
    // SAFETY: getters that take constants.
    unsafe {
        ClickRules {
            time_ms: GetDoubleClickTime(),
            width: GetSystemMetrics(SM_CXDOUBLECLK),
            height: GetSystemMetrics(SM_CYDOUBLECLK),
        }
    }
}

/// How far, across and down, the pointer may move with a button down before
/// that is a drag, in pixels of a window at `dpi`.
pub fn drag_distance(dpi: u32) -> (u32, u32) {
    // SAFETY: getters that take constants.
    let (across, down) = unsafe { (GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)) };
    (scaled_drag(across, dpi), scaled_drag(down, dpi))
}

/// The system does not scale these two with the DPI of a window.
fn scaled_drag(metric: i32, dpi: u32) -> u32 {
    let pixels = u32::try_from(metric).ok().filter(|&pixels| pixels > 0);
    pixels.unwrap_or(DEFAULT_DRAG).saturating_mul(dpi) / 96
}

/// Lines per notch of the wheel; `u32::MAX` asks for a page.
pub fn wheel_lines() -> u32 {
    let mut lines = DEFAULT_WHEEL_LINES;
    // SAFETY: for this action the pointer is to a `u32` that is written.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            Some((&raw mut lines).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    match read {
        Ok(()) => lines,
        Err(_) => DEFAULT_WHEEL_LINES,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_starts_further_out_at_a_higher_dpi() {
        assert_eq!(scaled_drag(4, 96), 4);
        assert_eq!(scaled_drag(4, 144), 6);
        assert_eq!(scaled_drag(10, 192), 20);
        // What cannot be read.
        assert_eq!(scaled_drag(0, 96), 4);
        assert_eq!(scaled_drag(-1, 192), 8);
    }

    /// Reads the layout without changing the state of the keyboard. Holds for
    /// any layout whose A key has a capital.
    #[test]
    fn the_shifted_character_is_read_from_the_layout() {
        let shifted = shifted_character(u16::from(b'A'), 0x1E);
        assert!(shifted.is_some_and(char::is_uppercase), "{shifted:?}");
    }

    #[test]
    fn only_the_right_alt_of_the_same_time_makes_a_ctrl_made_up() {
        let next = |message, vk: u16, extended: bool, time| MSG {
            message,
            wParam: WPARAM(usize::from(vk)),
            lParam: LPARAM(isize::from(extended) << 24 | 1),
            time,
            ..MSG::default()
        };
        let alt = |message| next(message, VK_MENU.0, true, 500);
        // AltGr goes down and up.
        assert!(completes_altgr(WM_KEYDOWN, 500, &alt(WM_KEYDOWN)));
        assert!(completes_altgr(WM_KEYDOWN, 500, &alt(WM_SYSKEYDOWN)));
        assert!(completes_altgr(WM_KEYUP, 500, &alt(WM_KEYUP)));
        assert!(completes_altgr(WM_SYSKEYUP, 500, &alt(WM_SYSKEYUP)));
        // A real Ctrl, and AltGr a while later: what follows it is the Ctrl of
        // that AltGr, or the Alt of another time.
        let ctrl = next(WM_KEYDOWN, VK_CONTROL.0, false, 500);
        assert!(!completes_altgr(WM_KEYDOWN, 100, &ctrl));
        assert!(!completes_altgr(WM_KEYDOWN, 100, &alt(WM_KEYDOWN)));
        assert!(!completes_altgr(WM_KEYUP, 499, &alt(WM_KEYUP)));
        // The left Alt, a letter, and the other direction.
        let left = next(WM_SYSKEYDOWN, VK_MENU.0, false, 500);
        assert!(!completes_altgr(WM_KEYDOWN, 500, &left));
        let letter = next(WM_KEYDOWN, u16::from(b'Z'), false, 500);
        assert!(!completes_altgr(WM_KEYDOWN, 500, &letter));
        assert!(!completes_altgr(WM_KEYUP, 500, &alt(WM_KEYDOWN)));
        assert!(!completes_altgr(WM_KEYDOWN, 500, &alt(WM_KEYUP)));
    }

    #[test]
    fn the_bits_of_a_key_message() {
        // Right Alt held down: repeat 1, scan code 0x38, extended, repeated.
        assert_eq!(key_bits(0x6138_0001), (1, 0x38, true, true));
        assert_eq!(key_bits(0x001C_0003), (3, 0x1C, false, false));
    }
}
