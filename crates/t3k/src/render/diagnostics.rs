//! A Win32 query for the self test. It is here because `dev/` may not contain
//! `unsafe`, which only `render/` and `win32/` may.

use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

/// Milliseconds since the last keyboard or mouse input in the user's session,
/// whichever program it went to; `None` if the system does not say.
pub fn last_input_age_ms() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: writes into a live local whose size it is told.
    let known = unsafe { GetLastInputInfo(&mut info) }.as_bool();
    // SAFETY: a getter without arguments.
    known.then(|| unsafe { GetTickCount() }.wrapping_sub(info.dwTime))
}
