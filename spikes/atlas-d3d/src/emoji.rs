//! Colour glyphs: Direct2D draws them straight into their atlas slot. Created at
//! the first colour glyph, so a screen without one never pays for Direct2D.

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::DirectWrite::{DWRITE_MEASURING_MODE_NATURAL, IDWriteTextFormat};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGISurface};
use windows::core::{Interface, Result};

pub struct Painter {
    context: ID2D1DeviceContext,
    /// Only for the parts of a glyph without a colour of their own.
    brush: ID2D1SolidColorBrush,
}

impl Painter {
    pub fn new(device: &ID3D11Device, atlas: &ID3D11Texture2D) -> Result<Self> {
        let dxgi_device: IDXGIDevice = device.cast()?;
        let surface: IDXGISurface = atlas.cast()?;
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        let white = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        // SAFETY: plain object creation; the pointers refer to live locals.
        unsafe {
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let context = factory
                .CreateDevice(&dxgi_device)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetDpi(96.0, 96.0);
            // ClearType needs an opaque target; the slot is transparent.
            context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let bitmap = context.CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            context.SetTarget(&bitmap);
            let brush = context.CreateSolidColorBrush(&white, None)?;
            Ok(Self { context, brush })
        }
    }

    /// Replaces the content of `rect` with `ch`, premultiplied.
    pub fn draw(&self, ch: char, format: &IDWriteTextFormat, rect: D2D_RECT_F) -> Result<()> {
        let mut units = [0; 2];
        let text = ch.encode_utf16(&mut units);
        // SAFETY: every call is between BeginDraw and EndDraw on the thread
        // that owns the context, and all pointers refer to live values.
        unsafe {
            self.context.BeginDraw();
            self.context
                .PushAxisAlignedClip(&rect, D2D1_ANTIALIAS_MODE_ALIASED);
            // None clears to transparent black.
            self.context.Clear(None);
            self.context.DrawText(
                text,
                format,
                &rect,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            self.context.PopAxisAlignedClip();
            self.context.EndDraw(None, None)
        }
    }
}
