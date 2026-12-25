//! Unicode text on the Windows clipboard. The clipboard is closed and its
//! memory unlocked or freed by the types that hold them.

use std::ffi::c_void;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};

use crate::app::clipboard::too_large;

/// `CF_UNICODETEXT`, defined by the crate only with all of OLE.
const UNICODE_TEXT: u32 = 13;
/// Another program may hold the clipboard for a moment.
const OPEN_TRIES: u32 = 5;
const OPEN_PAUSE: Duration = Duration::from_millis(5);

/// The clipboard as used on behalf of a window.
#[derive(Debug, Clone, Copy)]
pub struct SystemClipboard {
    /// The owner window as a number. Without an owner, `SetClipboardData` fails
    /// after `EmptyClipboard`.
    owner: isize,
}

/// The open clipboard.
struct Open;

impl Open {
    fn new(owner: isize) -> Result<Self, String> {
        let owner = HWND(owner as *mut c_void);
        let mut tries = 0;
        loop {
            // SAFETY: the handle is only an identifier that the system checks.
            match unsafe { OpenClipboard(Some(owner)) } {
                Ok(()) => return Ok(Self),
                Err(error) if tries + 1 >= OPEN_TRIES => {
                    return Err(format!("another program holds the clipboard: {error}"));
                }
                Err(_) => {
                    tries += 1;
                    thread::sleep(OPEN_PAUSE);
                }
            }
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: this value exists only while this thread has it open.
        // A failure leaves nothing to do.
        let _ = unsafe { CloseClipboard() };
    }
}

/// A locked block of global memory, seen as UTF-16 units.
struct Locked {
    memory: HGLOBAL,
    data: *mut u16,
    units: usize,
}

impl Locked {
    fn new(memory: HGLOBAL) -> Result<Self, String> {
        // SAFETY: the system checks the handle and returns null on failure.
        let size = unsafe { GlobalSize(memory) };
        // SAFETY: as above.
        let data = unsafe { GlobalLock(memory) };
        if data.is_null() {
            return Err("locking the clipboard memory failed".to_owned());
        }
        Ok(Self {
            memory,
            data: data.cast(),
            units: size / size_of::<u16>(),
        })
    }

    fn as_mut_slice(&mut self) -> &mut [u16] {
        // SAFETY: the block stays at `data` while it is locked, which is as
        // long as `self` lives; it holds at least `units` units, global memory
        // is aligned for them, and `&mut self` makes this the only view.
        unsafe { std::slice::from_raw_parts_mut(self.data, self.units) }
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // SAFETY: locked in `new`. The result cannot tell success from failure
        // here and nothing could be done about the latter.
        let _ = unsafe { GlobalUnlock(self.memory) };
    }
}

/// Global memory that is still ours to free.
struct Owned(Option<HGLOBAL>);

impl Drop for Owned {
    fn drop(&mut self) {
        if let Some(memory) = self.0.take() {
            // SAFETY: allocated by us, not locked, and not handed over.
            let _ = unsafe { GlobalFree(Some(memory)) };
        }
    }
}

/// The text up to the first NUL, or the number of bytes of a text longer than
/// `max_bytes`.
fn decode(units: &[u16], max_bytes: usize) -> Result<String, usize> {
    let limit = max_bytes / 2;
    let end = units
        .iter()
        .take(limit.saturating_add(1))
        .position(|&unit| unit == 0);
    match end {
        Some(end) if end <= limit => Ok(String::from_utf16_lossy(&units[..end])),
        None if units.len() <= limit => Ok(String::from_utf16_lossy(units)),
        _ => Err(units.len().saturating_mul(2)),
    }
}

/// The text with its terminating NUL. A NUL inside it would cut it short.
fn encode(text: &str) -> Vec<u16> {
    text.encode_utf16()
        .filter(|&unit| unit != 0)
        .chain([0])
        .collect()
}

impl SystemClipboard {
    pub fn new(owner: HWND) -> Self {
        Self {
            owner: owner.0 as isize,
        }
    }

    /// The text on the clipboard, `None` if it holds none.
    pub fn read_text(&self, max_bytes: usize) -> Result<Option<String>, String> {
        // SAFETY: a query without pointers.
        if unsafe { IsClipboardFormatAvailable(UNICODE_TEXT) }.is_err() {
            return Ok(None);
        }
        let _open = Open::new(self.owner)?;
        // SAFETY: the clipboard is open. The handle stays the clipboard's.
        let data = unsafe { GetClipboardData(UNICODE_TEXT) }
            .map_err(|e| format!("reading the clipboard failed: {e}"))?;
        let mut locked = Locked::new(HGLOBAL(data.0))?;
        decode(locked.as_mut_slice(), max_bytes)
            .map(Some)
            .map_err(too_large)
    }

    pub fn write_text(&self, text: &str) -> Result<(), String> {
        let units = encode(text);
        // SAFETY: allocates; the result is owned by the value below.
        let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of_val(units.as_slice())) }
            .map_err(|e| format!("allocating clipboard memory failed: {e}"))?;
        let mut owned = Owned(Some(memory));
        {
            let mut locked = Locked::new(memory)?;
            let target = locked.as_mut_slice();
            let target = target
                .get_mut(..units.len())
                .ok_or("the clipboard memory is too small")?;
            target.copy_from_slice(&units);
        }
        let _open = Open::new(self.owner)?;
        // SAFETY: the clipboard is open.
        unsafe { EmptyClipboard() }.map_err(|e| format!("emptying the clipboard failed: {e}"))?;
        // SAFETY: the clipboard is open and owned by our window, and `memory`
        // is an unlocked movable block that holds NUL-terminated UTF-16.
        unsafe { SetClipboardData(UNICODE_TEXT, Some(HANDLE(memory.0))) }
            .map_err(|e| format!("writing the clipboard failed: {e}"))?;
        // The system frees it from now on.
        owned.0 = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The clipboard itself is not touched by any test: it is the user's.

    #[test]
    fn text_ends_at_the_nul_and_is_bounded() {
        let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        assert_eq!(decode(&units("zażółć\0rest"), 100), Ok("zażółć".to_owned()));
        assert_eq!(decode(&units("no nul"), 100), Ok("no nul".to_owned()));
        assert_eq!(decode(&units("abcd\0"), 8), Ok("abcd".to_owned()));
        assert_eq!(decode(&units("abcde\0"), 8), Err(12));
        assert_eq!(decode(&units("abcde"), 8), Err(10));
        // A block larger than its text is fine.
        assert_eq!(decode(&units("a\0\0\0\0\0\0\0"), 8), Ok("a".to_owned()));
        assert_eq!(decode(&[0xD800, 0], 8), Ok("\u{FFFD}".to_owned()));
    }

    #[test]
    fn written_text_has_one_nul_at_its_end() {
        assert_eq!(encode("a\0b"), [97, 98, 0]);
        assert_eq!(encode(""), [0]);
        assert_eq!(encode("😀"), [0xD83D, 0xDE00, 0]);
    }
}
