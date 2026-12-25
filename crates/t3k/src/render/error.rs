//! Errors of the renderer, with what was being done.

use std::fmt;

use crate::frame::recovery::is_device_lost;

#[derive(Debug)]
pub enum RenderError {
    /// A Windows API call failed.
    Api {
        what: &'static str,
        error: windows::core::Error,
    },
    /// Rebuilding after a device loss failed, so there is nothing to draw with.
    NoDevice,
    /// A surface was used with an engine that did not open it.
    ForeignEngine,
}

impl RenderError {
    pub fn is_device_lost(&self) -> bool {
        matches!(self, Self::Api { error, .. } if is_device_lost(error.code().0))
    }

    /// Whether the failure of one glyph means that the frame cannot be drawn.
    /// Anything else only costs that glyph, which is drawn as the placeholder.
    pub fn is_fatal_to_frame(&self) -> bool {
        self.is_device_lost() || matches!(self, Self::NoDevice)
    }
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Api { what, error } => write!(f, "{what} failed: {error}"),
            Self::NoDevice => f.write_str("there is no graphics device"),
            Self::ForeignEngine => f.write_str("the surface belongs to another renderer"),
        }
    }
}

pub trait Context<T> {
    fn context(self, what: &'static str) -> Result<T, RenderError>;
}

impl<T> Context<T> for windows::core::Result<T> {
    fn context(self, what: &'static str) -> Result<T, RenderError> {
        self.map_err(|error| RenderError::Api { what, error })
    }
}

#[cfg(test)]
mod tests {
    use windows::core::{Error, HRESULT};

    use super::*;

    fn api(code: u32) -> RenderError {
        RenderError::Api {
            what: "drawing",
            error: Error::from_hresult(HRESULT(code as i32)),
        }
    }

    #[test]
    fn only_a_lost_device_makes_a_glyph_failure_fatal() {
        // E_FAIL, E_OUTOFMEMORY, DWRITE_E_NOFONT: the placeholder is drawn.
        for code in [0x8000_4005, 0x8007_000E, 0x8898_5002] {
            assert!(!api(code).is_fatal_to_frame(), "{code:#x}");
        }
        // Device removed and D2DERR_RECREATE_TARGET.
        for code in [0x887A_0005, 0x8899_000C] {
            assert!(api(code).is_fatal_to_frame(), "{code:#x}");
        }
        assert!(RenderError::NoDevice.is_fatal_to_frame());
    }
}
