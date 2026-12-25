//! The `IDWriteTextAnalysisSource` that `IDWriteFontFallback::MapCharacters`
//! reads the text through. The vtable is written out by hand because the
//! `implement` macro needs `windows-core` as a direct dependency.

use std::ffi::c_void;

use windows::Win32::Foundation::{E_NOINTERFACE, E_POINTER, S_OK};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_READING_DIRECTION, DWRITE_READING_DIRECTION_LEFT_TO_RIGHT, IDWriteTextAnalysisSource,
    IDWriteTextAnalysisSource_Vtbl,
};
use windows::core::{GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface};

/// Locale reported for every character, NUL-terminated.
const LOCALE: [u16; 6] = [
    b'e' as u16,
    b'n' as u16,
    b'-' as u16,
    b'u' as u16,
    b's' as u16,
    0,
];

/// One character, laid out as a COM object: the vtable pointer comes first.
#[repr(C)]
pub struct Source {
    vtable: &'static IDWriteTextAnalysisSource_Vtbl,
    text: [u16; 2],
    length: u32,
}

static VTABLE: IDWriteTextAnalysisSource_Vtbl = IDWriteTextAnalysisSource_Vtbl {
    base__: IUnknown_Vtbl {
        QueryInterface: query_interface,
        AddRef: add_ref,
        Release: release,
    },
    GetTextAtPosition: text_at,
    GetTextBeforePosition: text_before,
    GetParagraphReadingDirection: reading_direction,
    GetLocaleName: locale_name,
    GetNumberSubstitution: number_substitution,
};

impl Source {
    /// Boxed so that the object never moves while DirectWrite may know it.
    pub fn new() -> Box<Self> {
        Box::new(Self {
            vtable: &VTABLE,
            text: [0; 2],
            length: 0,
        })
    }

    /// Sets the character to analyse and returns its length in UTF-16 units.
    pub fn set(&mut self, ch: char) -> u32 {
        self.length = ch.encode_utf16(&mut self.text).len() as u32;
        self.length
    }

    /// The object as a COM interface pointer, for [`Interface::from_raw_borrowed`].
    pub fn as_raw(&self) -> *mut c_void {
        std::ptr::from_ref(self).cast_mut().cast()
    }
}

/// # Safety
/// `this` must be the pointer handed out by [`Source::as_raw`].
unsafe fn source<'a>(this: *mut c_void) -> &'a Source {
    // SAFETY: guaranteed by the caller; the box outlives every COM call.
    unsafe { &*this.cast::<Source>() }
}

unsafe extern "system" fn query_interface(
    this: *mut c_void,
    iid: *const GUID,
    interface: *mut *mut c_void,
) -> HRESULT {
    if iid.is_null() || interface.is_null() {
        return E_POINTER;
    }
    // SAFETY: both pointers are non-null and provided by the COM caller.
    unsafe {
        if *iid == IUnknown::IID || *iid == IDWriteTextAnalysisSource::IID {
            *interface = this;
            S_OK
        } else {
            *interface = std::ptr::null_mut();
            E_NOINTERFACE
        }
    }
}

// The owner of the box decides the lifetime, so there is nothing to count.
unsafe extern "system" fn add_ref(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn text_at(
    this: *mut c_void,
    position: u32,
    text: *mut *mut u16,
    length: *mut u32,
) -> HRESULT {
    if text.is_null() || length.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is our object and the out pointers are non-null. The
    // returned pointer stays inside `text` because `position < length <= 2`.
    unsafe {
        let source = source(this);
        if position < source.length {
            *text = source.text.as_ptr().add(position as usize).cast_mut();
            *length = source.length - position;
        } else {
            *text = std::ptr::null_mut();
            *length = 0;
        }
    }
    S_OK
}

unsafe extern "system" fn text_before(
    this: *mut c_void,
    position: u32,
    text: *mut *mut u16,
    length: *mut u32,
) -> HRESULT {
    if text.is_null() || length.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is our object and the out pointers are non-null.
    unsafe {
        let source = source(this);
        if position > 0 && position <= source.length {
            *text = source.text.as_ptr().cast_mut();
            *length = position;
        } else {
            *text = std::ptr::null_mut();
            *length = 0;
        }
    }
    S_OK
}

unsafe extern "system" fn reading_direction(_this: *mut c_void) -> DWRITE_READING_DIRECTION {
    DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
}

unsafe extern "system" fn locale_name(
    this: *mut c_void,
    position: u32,
    length: *mut u32,
    locale: *mut *mut u16,
) -> HRESULT {
    if length.is_null() || locale.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is our object, the out pointers are non-null and the
    // locale is a static NUL-terminated string that is only read.
    unsafe {
        *length = source(this).length.saturating_sub(position);
        *locale = LOCALE.as_ptr().cast_mut();
    }
    S_OK
}

unsafe extern "system" fn number_substitution(
    this: *mut c_void,
    position: u32,
    length: *mut u32,
    substitution: *mut *mut c_void,
) -> HRESULT {
    if length.is_null() || substitution.is_null() {
        return E_POINTER;
    }
    // SAFETY: `this` is our object and the out pointers are non-null.
    unsafe {
        *length = source(this).length.saturating_sub(position);
        *substitution = std::ptr::null_mut();
    }
    S_OK
}
