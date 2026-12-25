//! D3D11 + DXGI flip-model swap chain + Direct2D device context + DirectWrite.
//! All COM objects are released by the `Drop` impls of the `windows` types.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
    D2D1_BITMAP_PROPERTIES1, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE, D2D1CreateFactory, ID2D1DeviceContext, ID2D1Factory1,
    ID2D1Image, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_METRICS, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_GLYPH_METRICS,
    DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_SCALING_NONE, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
    IDXGIDevice1, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
};
use windows::core::{BOOL, Error, Interface, PCWSTR, Result, w};

use crate::content::{CURSOR, CURSOR_COL, CURSOR_ROW, DEFAULT_BG, Rgb, Screen};

const FONT_POINTS: f32 = 11.0;

/// The monospace font at one DPI, with its cell size in physical pixels.
pub struct Font {
    factory: IDWriteFactory,
    format: IDWriteTextFormat,
    pub family: &'static str,
    /// Exactly the glyph advance, so long runs stay on the grid.
    pub cell_width: f32,
    pub cell_height: f32,
}

impl Font {
    pub fn new(dpi: u32) -> Result<Self> {
        // SAFETY: plain factory creation without pointers.
        let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        Self::with_factory(factory, dpi)
    }

    pub fn set_dpi(&mut self, dpi: u32) -> Result<()> {
        *self = Self::with_factory(self.factory.clone(), dpi)?;
        Ok(())
    }

    fn with_factory(factory: IDWriteFactory, dpi: u32) -> Result<Self> {
        let mut collection: Option<IDWriteFontCollection> = None;
        // SAFETY: the out pointer refers to a live local.
        unsafe { factory.GetSystemFontCollection(&mut collection, false)? };
        let collection = collection.ok_or_else(Error::empty)?;

        let (name, family, index) = find_family(&collection)?;

        // SAFETY: `index` was just returned by this collection; all out
        // pointers refer to live locals and the counts match (one glyph).
        let (metrics, advance) = unsafe {
            let face = collection
                .GetFontFamily(index)?
                .GetFirstMatchingFont(
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                )?
                .CreateFontFace()?;
            let mut metrics = DWRITE_FONT_METRICS::default();
            face.GetMetrics(&mut metrics);
            let code = u32::from('M');
            let mut glyph = 0u16;
            face.GetGlyphIndices(&code, 1, &mut glyph)?;
            let mut glyph_metrics = DWRITE_GLYPH_METRICS::default();
            face.GetDesignGlyphMetrics(&glyph, 1, &mut glyph_metrics, false)?;
            (metrics, glyph_metrics.advanceWidth)
        };

        // The render target stays at 96 DPI, so this is in physical pixels.
        let em = FONT_POINTS * dpi as f32 / 72.0;
        let scale = em / f32::from(metrics.designUnitsPerEm);
        let gap = f32::from(metrics.lineGap);
        let line = (f32::from(metrics.ascent) + f32::from(metrics.descent) + gap) * scale;
        let cell_height = line.ceil();
        let baseline =
            ((f32::from(metrics.ascent) + gap / 2.0) * scale + (cell_height - line) / 2.0).round();

        // SAFETY: the name and locale are NUL-terminated static strings.
        let format = unsafe {
            let format = factory.CreateTextFormat(
                family,
                &collection,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                em,
                w!("en-us"),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            // Fallback fonts (CJK, emoji) then share the baseline of the grid.
            format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, cell_height, baseline)?;
            format
        };

        Ok(Self {
            factory,
            format,
            family: name,
            cell_width: advance as f32 * scale,
            cell_height,
        })
    }

    /// How many whole cells fit into a client area.
    pub fn grid(&self, width: u32, height: u32) -> (usize, usize) {
        (
            (width as f32 / self.cell_width) as usize,
            (height as f32 / self.cell_height) as usize,
        )
    }

    /// The client size in pixels that holds `cols` x `rows` cells.
    pub fn client_size(&self, cols: usize, rows: usize) -> (i32, i32) {
        (
            (cols as f32 * self.cell_width).ceil() as i32,
            (rows as f32 * self.cell_height).ceil() as i32,
        )
    }
}

fn find_family(collection: &IDWriteFontCollection) -> Result<(&'static str, PCWSTR, u32)> {
    let candidates = [
        ("Cascadia Mono", w!("Cascadia Mono")),
        ("Consolas", w!("Consolas")),
    ];
    for (name, wide) in candidates {
        let mut index = 0;
        let mut exists = BOOL::default();
        // SAFETY: the name is NUL-terminated and both out pointers are live.
        unsafe { collection.FindFamilyName(wide, &mut index, &mut exists)? };
        if exists.as_bool() {
            return Ok((name, wide, index));
        }
    }
    Err(Error::new(
        windows::Win32::Foundation::E_FAIL,
        "neither Cascadia Mono nor Consolas is installed",
    ))
}

/// CPU time of one frame, split at `Present`.
pub struct FrameTimes {
    pub draw: Duration,
    pub present: Duration,
}

pub struct Renderer {
    swap_chain: IDXGISwapChain1,
    context: ID2D1DeviceContext,
    brush: ID2D1SolidColorBrush,
    pub size: (u32, u32),
}

impl Renderer {
    pub fn new(hwnd: HWND, width: u32, height: u32) -> Result<Self> {
        let mut device: Option<ID3D11Device> = None;
        // SAFETY: the only out pointer refers to a live local; no adapter or
        // software module is passed for a hardware device.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
        }
        let device = device.ok_or_else(Error::empty)?;
        let dxgi_device: IDXGIDevice1 = device.cast()?;

        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width.max(1),
            Height: height.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_NONE,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        // SAFETY: `hwnd` is a live window of this thread at the time of the
        // call and `desc` is a live, fully initialised struct. The window may be
        // destroyed before the renderer; DXGI keeps only the handle, so later
        // calls on the swap chain then fail with an error instead of touching
        // freed memory.
        let swap_chain = unsafe {
            let factory: IDXGIFactory2 = dxgi_device.GetAdapter()?.GetParent()?;
            let swap_chain = factory.CreateSwapChainForHwnd(&device, hwnd, &desc, None, None)?;
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            swap_chain
        };

        // SAFETY: plain object creation; the colour pointer is a live local.
        let (context, brush) = unsafe {
            let factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let context = factory
                .CreateDevice(&dxgi_device)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            context.SetDpi(96.0, 96.0);
            context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
            context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            let brush = context.CreateSolidColorBrush(&colour(CURSOR), None)?;
            (context, brush)
        };

        let renderer = Self {
            swap_chain,
            context,
            brush,
            size: (width, height),
        };
        renderer.create_target()?;
        Ok(renderer)
    }

    fn create_target(&self) -> Result<()> {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
            ..Default::default()
        };
        // SAFETY: buffer 0 of a D3D11 flip-model chain is always the current
        // back buffer, and `props` is live for the call.
        unsafe {
            let surface: IDXGISurface = self.swap_chain.GetBuffer(0)?;
            let bitmap = self
                .context
                .CreateBitmapFromDxgiSurface(&surface, Some(&props))?;
            self.context.SetTarget(&bitmap);
        }
        Ok(())
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        // SAFETY: ResizeBuffers needs every back buffer reference gone; the
        // only one is the target bitmap held by the context.
        unsafe {
            self.context.SetTarget(None::<&ID2D1Image>);
            self.swap_chain.ResizeBuffers(
                0,
                width,
                height,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        self.size = (width, height);
        self.create_target()
    }

    pub fn draw(&self, font: &Font, screen: &Screen, sync_interval: u32) -> Result<FrameTimes> {
        let start = Instant::now();
        // SAFETY: all calls are between BeginDraw and EndDraw on the thread
        // that owns the context; every pointer refers to a live value.
        unsafe {
            self.context.BeginDraw();
        }
        let drawn = self.draw_cells(font, screen);
        // SAFETY: closes the BeginDraw above, also when a cell failed.
        unsafe {
            self.context.EndDraw(None, None)?;
        }
        drawn?;
        let draw = start.elapsed();

        let start = Instant::now();
        // SAFETY: no pointers are passed.
        unsafe {
            self.swap_chain
                .Present(sync_interval, DXGI_PRESENT(0))
                .ok()?;
        }
        Ok(FrameTimes {
            draw,
            present: start.elapsed(),
        })
    }

    fn draw_cells(&self, font: &Font, screen: &Screen) -> Result<()> {
        // SAFETY: called between BeginDraw and EndDraw.
        unsafe {
            self.context.Clear(Some(&colour(DEFAULT_BG)));
        }
        for row in 0..screen.rows {
            let line = screen.line(row);
            // Backgrounds first, so no background covers a neighbour's glyph.
            for run in &line.runs {
                self.fill(&cell_rect(font, row, run.col, run.cells), run.bg)?;
            }
            for run in &line.runs {
                self.text(
                    font,
                    &run.text,
                    &cell_rect(font, row, run.col, run.cells),
                    run.fg,
                );
            }
        }

        if CURSOR_ROW < screen.rows
            && let Some((run, text, col)) = screen.line(CURSOR_ROW).glyph_at(CURSOR_COL)
        {
            let cells = if run.wide { 2 } else { 1 };
            let rect = cell_rect(font, CURSOR_ROW, col, cells);
            self.fill(&rect, CURSOR)?;
            self.text(font, text, &rect, run.bg);
        }
        Ok(())
    }

    fn fill(&self, rect: &D2D_RECT_F, rgb: Rgb) -> Result<()> {
        // SAFETY: both pointers refer to live values; only called while drawing.
        unsafe {
            self.brush.SetColor(&colour(rgb));
            self.context.FillRectangle(rect, &self.brush);
        }
        Ok(())
    }

    fn text(&self, font: &Font, text: &[u16], rect: &D2D_RECT_F, rgb: Rgb) {
        // SAFETY: all pointers refer to live values; only called while drawing.
        unsafe {
            self.brush.SetColor(&colour(rgb));
            self.context.DrawText(
                text,
                &font.format,
                rect,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

fn cell_rect(font: &Font, row: usize, col: usize, cells: usize) -> D2D_RECT_F {
    let top = row as f32 * font.cell_height;
    D2D_RECT_F {
        left: (col as f32 * font.cell_width).round(),
        top,
        right: ((col + cells) as f32 * font.cell_width).round(),
        bottom: top + font.cell_height,
    }
}

fn colour(rgb: Rgb) -> D2D1_COLOR_F {
    let channel = |shift: u32| ((rgb >> shift) & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a: 1.0,
    }
}
