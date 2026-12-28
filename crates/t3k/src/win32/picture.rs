//! A PNG in memory, decoded and scaled by the imaging component of Windows,
//! which is loaded by the first call.

use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeHighQualityCubic,
    WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};

use crate::win32::shell::Com;

/// The longest side of a picture that is decoded or made, in pixels.
const MAX_SIDE: u32 = 4096;

/// Rows of BGRA pixels with premultiplied alpha, the top one first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The picture of `png`, and the size it has in the file. `target` says from
/// that size which one to scale it to.
pub fn decode(
    png: &[u8],
    target: impl FnOnce((u32, u32)) -> (u32, u32),
) -> Result<(Picture, (u32, u32)), String> {
    // Declared first, so that it is undone after the objects are released.
    let _com = Com::new();
    let failed = |e: windows::core::Error| format!("decoding a picture failed: {e}");
    let fits = |(width, height): (u32, u32)| {
        let side = 1..=MAX_SIDE;
        side.contains(&width) && side.contains(&height)
    };
    // SAFETY: COM calls on objects made here, on this thread. The stream reads
    // `png`, which outlives it and everything that reads from the stream: all
    // are released when this function returns. The pointer that may be null is
    // one the call accepts, and the pixel buffer is passed with its length.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(failed)?;
        let stream = factory.CreateStream().map_err(failed)?;
        stream.InitializeFromMemory(png).map_err(failed)?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .map_err(failed)?;
        let frame = decoder.GetFrame(0).map_err(failed)?;
        let mut source = (0, 0);
        frame
            .GetSize(&mut source.0, &mut source.1)
            .map_err(failed)?;
        let (width, height) = target(source);
        if !fits(source) || !fits((width, height)) {
            return Err("decoding a picture failed: its size is out of range".to_owned());
        }
        // Converted before it is scaled: clear pixels must not lend their
        // colour to those beside them.
        let converter = factory.CreateFormatConverter().map_err(failed)?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(failed)?;
        let scaler = factory.CreateBitmapScaler().map_err(failed)?;
        scaler
            .Initialize(
                &converter,
                width,
                height,
                WICBitmapInterpolationModeHighQualityCubic,
            )
            .map_err(failed)?;
        let stride = width * 4;
        // At most `MAX_SIDE` squared times four, which fits.
        let mut pixels = vec![0; stride as usize * height as usize];
        scaler
            .CopyPixels(std::ptr::null(), stride, &mut pixels)
            .map_err(failed)?;
        Ok((
            Picture {
                width,
                height,
                pixels,
            },
            source,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOGO: &[u8] = include_bytes!("../../assets/logo.png");

    /// Windows that need no other COM of the test thread.
    fn on_own_thread(test: impl FnOnce() + Send + 'static) {
        std::thread::spawn(test).join().expect("the test thread");
    }

    #[test]
    fn the_logo_is_decoded_at_the_size_asked_for() {
        on_own_thread(|| {
            for size in [(400, 77), (800, 154), (1000, 193)] {
                let (picture, source) = decode(LOGO, |_| size).expect("decoded");
                assert_eq!(source, (800, 154));
                assert_eq!((picture.width, picture.height), size);
                assert_eq!(picture.pixels.len() as u32, size.0 * size.1 * 4);
                // Transparent in the corner, and lettering somewhere.
                assert_eq!(picture.pixels[..4], [0, 0, 0, 0]);
                assert!(
                    picture
                        .pixels
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|p| p[3] == 255)
                );
            }
        });
    }

    #[test]
    fn what_cannot_be_decoded_is_an_error() {
        on_own_thread(|| {
            for bytes in [&b"not a picture"[..], &LOGO[..20]] {
                let error = decode(bytes, |size| size).expect_err("refused");
                assert!(error.starts_with("decoding a picture failed: "), "{error}");
            }
            for size in [(0, 10), (10, MAX_SIDE + 1)] {
                let error = decode(LOGO, |_| size).expect_err("refused");
                assert!(error.ends_with("out of range"), "{error}");
            }
        });
    }
}
