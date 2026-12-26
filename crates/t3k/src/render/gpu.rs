//! Direct3D 11 and DXGI objects: the waitable flip-model swap chain, the atlas
//! texture, the instanced pipeline and the back buffer. COM objects are released
//! by the `Drop` impls of the `windows` types.

use std::cell::OnceCell;
use std::ops::Range;
use std::os::windows::io::{AsHandle, BorrowedHandle, FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::{DXGI_STATUS_OCCLUDED, HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BIND_VERTEX_BUFFER, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC1_COLOR, D3D11_BLEND_ONE,
    D3D11_BLEND_OP_ADD, D3D11_BLEND_ZERO, D3D11_BOX, D3D11_BUFFER_DESC,
    D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CPU_ACCESS_READ, D3D11_CPU_ACCESS_WRITE,
    D3D11_INPUT_ELEMENT_DESC, D3D11_INPUT_PER_INSTANCE_DATA, D3D11_MAP_READ,
    D3D11_MAP_WRITE_DISCARD, D3D11_MAPPED_SUBRESOURCE, D3D11_RENDER_TARGET_BLEND_DESC,
    D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC,
    D3D11_USAGE_IMMUTABLE, D3D11_USAGE_STAGING, D3D11_VIEWPORT, ID3D11BlendState, ID3D11Buffer,
    ID3D11Device, ID3D11DeviceContext, ID3D11InputLayout, ID3D11PixelShader,
    ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16_UINT,
    DXGI_FORMAT_R32_UINT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
    DXGI_PRESENT_ALLOW_TEARING, DXGI_PRESENT_PARAMETERS, DXGI_PRESENT_TEST, DXGI_SCALING_NONE,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice1, IDXGIFactory2, IDXGIFactory5, IDXGISwapChain1,
    IDXGISwapChain2,
};
use windows::core::{BOOL, Error, HRESULT, Interface, PCSTR, Result, s};

use super::blend::TextSettings;
use crate::frame::Rgb;
use crate::frame::atlas::Slot;
use crate::frame::damage::BUFFERS;
use crate::frame::geometry::CellMetrics;

/// Per-instance data of one quad; must match `VsIn` in the shader.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Instance {
    /// Top left corner in window pixels.
    pub origin: [u16; 2],
    pub size: [u16; 2],
    pub slot: [u16; 2],
    pub fg: Rgb,
    pub bg: Rgb,
    pub cursor: Rgb,
    /// The `DRAW_*` flags of `frame::compose` and the renderer's own.
    pub flags: u32,
}

pub struct SwapChain {
    chain: IDXGISwapChain1,
    /// Signalled when the chain can take another frame.
    waitable: OwnedHandle,
    pub size: (u32, u32),
    pub adapter: String,
    /// Presents with sync interval 0 may tear, so they are not held back.
    pub tearing: bool,
}

/// What became of a presented frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presented {
    Shown,
    /// `DXGI_STATUS_OCCLUDED`: the call succeeded, but nothing of the window
    /// can be seen.
    Occluded,
}

/// Whether the system supports tearing presents in a window.
fn tearing_supported(factory: &IDXGIFactory2) -> bool {
    let Ok(factory) = factory.cast::<IDXGIFactory5>() else {
        return false;
    };
    let mut allowed = BOOL::default();
    // SAFETY: the pointer and size describe the BOOL this feature writes.
    let checked = unsafe {
        factory.CheckFeatureSupport(
            DXGI_FEATURE_PRESENT_ALLOW_TEARING,
            (&raw mut allowed).cast(),
            size_of::<BOOL>() as u32,
        )
    };
    checked.is_ok() && allowed.as_bool()
}

fn chain_flags(tearing: bool) -> i32 {
    let waitable = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0;
    if tearing {
        waitable | DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0
    } else {
        waitable
    }
}

impl SwapChain {
    /// `tearing` asks for tearing presents; see the `tearing` field for whether
    /// the system granted them.
    pub fn new(device: &ID3D11Device, hwnd: HWND, size: (u32, u32), tearing: bool) -> Result<Self> {
        let size = (size.0.max(1), size.1.max(1));
        let dxgi_device: IDXGIDevice1 = device.cast()?;
        let mut desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0,
            Height: size.1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: u32::from(BUFFERS),
            Scaling: DXGI_SCALING_NONE,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        // SAFETY: `hwnd` is a live window of this thread and `desc` is fully
        // initialised. DXGI keeps only the window handle, so calls after the
        // window is gone fail instead of touching freed memory.
        let (chain, factory, name, tearing) = unsafe {
            let adapter = dxgi_device.GetAdapter()?;
            let name = adapter.GetDesc()?.Description;
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let tearing = tearing && tearing_supported(&factory);
            desc.Flags = chain_flags(tearing) as u32;
            let chain = factory.CreateSwapChainForHwnd(device, hwnd, &desc, None, None)?;
            (chain, factory, name, tearing)
        };
        let latency: IDXGISwapChain2 = chain.cast()?;
        // SAFETY: setters and getters on the chain just created.
        let waitable = unsafe {
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            latency.SetMaximumFrameLatency(1)?;
            latency.GetFrameLatencyWaitableObject()
        };
        if waitable.is_invalid() {
            return Err(Error::from_thread());
        }
        // SAFETY: the waitable object is a new handle that the caller of
        // GetFrameLatencyWaitableObject must close; OwnedHandle does.
        let waitable = unsafe { OwnedHandle::from_raw_handle(waitable.0) };
        let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        Ok(Self {
            chain,
            waitable,
            size,
            adapter: String::from_utf16_lossy(&name[..length]),
            tearing,
        })
    }

    pub fn waitable(&self) -> BorrowedHandle<'_> {
        self.waitable.as_handle()
    }

    /// Shows the back buffer. `dirty` lists what changed since the last
    /// presented frame; empty means everything.
    pub fn present(&self, sync_interval: u32, dirty: &mut [RECT]) -> Result<Presented> {
        let mut parameters = DXGI_PRESENT_PARAMETERS {
            DirtyRectsCount: dirty.len() as u32,
            ..Default::default()
        };
        if !dirty.is_empty() {
            parameters.pDirtyRects = dirty.as_mut_ptr();
        }
        let flags = if sync_interval == 0 && self.tearing {
            DXGI_PRESENT_ALLOW_TEARING
        } else {
            DXGI_PRESENT(0)
        };
        // SAFETY: the rectangle pointer and count describe `dirty`, which is
        // live for the call.
        let result = unsafe { self.chain.Present1(sync_interval, flags, &parameters) };
        presented(result)
    }

    /// Asks whether the window can be seen again, without presenting anything.
    pub fn test(&self) -> Result<Presented> {
        let parameters = DXGI_PRESENT_PARAMETERS::default();
        // SAFETY: no rectangles are passed.
        let result = unsafe { self.chain.Present1(0, DXGI_PRESENT_TEST, &parameters) };
        presented(result)
    }
}

fn presented(result: HRESULT) -> Result<Presented> {
    if result == DXGI_STATUS_OCCLUDED {
        Ok(Presented::Occluded)
    } else {
        result.ok().map(|()| Presented::Shown)
    }
}

macro_rules! bytecode {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".cso"))
    };
}

pub struct Pipeline {
    pub device: ID3D11Device,
    context: ID3D11DeviceContext,
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    /// Made when the first picture is drawn.
    overlay: OnceCell<Overlay>,
}

/// What draws the pictures of the chrome over the backgrounds.
struct Overlay {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    /// The shader gives the colour, already multiplied by the coverage, and the
    /// coverage of each channel, which is what ClearType needs.
    blend: ID3D11BlendState,
}

impl Overlay {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let mut desc = D3D11_BLEND_DESC::default();
        desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC1_COLOR,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_ZERO,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let (mut vertex, mut pixel, mut blend) = (None, None, None);
        // SAFETY: the descriptor and out pointers refer to live locals, and the
        // bytecode comes from D3DCompile in the build script.
        unsafe {
            device.CreateVertexShader(bytecode!("vs_overlay"), None, Some(&mut vertex))?;
            device.CreatePixelShader(bytecode!("ps_overlay"), None, Some(&mut pixel))?;
            device.CreateBlendState(&desc, Some(&mut blend))?;
        }
        Ok(Self {
            vertex: vertex.ok_or_else(Error::empty)?,
            pixel: pixel.ok_or_else(Error::empty)?,
            blend: blend.ok_or_else(Error::empty)?,
        })
    }
}

fn element(name: PCSTR, format: DXGI_FORMAT, offset: usize) -> D3D11_INPUT_ELEMENT_DESC {
    D3D11_INPUT_ELEMENT_DESC {
        SemanticName: name,
        SemanticIndex: 0,
        Format: format,
        InputSlot: 0,
        AlignedByteOffset: offset as u32,
        InputSlotClass: D3D11_INPUT_PER_INSTANCE_DATA,
        InstanceDataStepRate: 1,
    }
}

/// The constant buffer: `Params` in the shader, three registers.
type Constants = [f32; 12];

impl Pipeline {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        use std::mem::offset_of;
        let pair = DXGI_FORMAT_R16G16_UINT;
        let word = DXGI_FORMAT_R32_UINT;
        let elements = [
            element(s!("ORIGIN"), pair, offset_of!(Instance, origin)),
            element(s!("SIZE"), pair, offset_of!(Instance, size)),
            element(s!("SLOT"), pair, offset_of!(Instance, slot)),
            element(s!("FG"), word, offset_of!(Instance, fg)),
            element(s!("BG"), word, offset_of!(Instance, bg)),
            element(s!("CURSOR"), word, offset_of!(Instance, cursor)),
            element(s!("FLAGS"), word, offset_of!(Instance, flags)),
        ];
        let mut vertex = None;
        let mut pixel = None;
        let mut layout = None;
        // SAFETY: all descriptors and out pointers refer to live locals, and
        // the bytecode comes from D3DCompile in the build script.
        let context = unsafe {
            device.CreateVertexShader(bytecode!("vs_cell"), None, Some(&mut vertex))?;
            device.CreatePixelShader(bytecode!("ps_cell"), None, Some(&mut pixel))?;
            device.CreateInputLayout(&elements, bytecode!("vs_cell"), Some(&mut layout))?;
            device.GetImmediateContext()?
        };
        Ok(Self {
            device: device.clone(),
            context,
            vertex: vertex.ok_or_else(Error::empty)?,
            pixel: pixel.ok_or_else(Error::empty)?,
            layout: layout.ok_or_else(Error::empty)?,
            overlay: OnceCell::new(),
        })
    }

    fn overlay(&self) -> Result<&Overlay> {
        if let Some(overlay) = self.overlay.get() {
            return Ok(overlay);
        }
        let made = Overlay::new(&self.device)?;
        Ok(self.overlay.get_or_init(|| made))
    }

    /// A guard for objects of this device that have to die as soon as they are
    /// released, as a swap chain must before another is made for its window.
    pub fn flusher(&self) -> Flush {
        Flush(self.context.clone())
    }

    /// Drops the context's references and lets released objects die now. A
    /// flip-model chain must be gone before another is made for its window.
    pub fn clear_and_flush(&self) {
        // SAFETY: calls without arguments on the live immediate context.
        unsafe {
            self.context.ClearState();
            self.context.Flush();
        }
    }
}

/// Unbinds everything and flushes when it is dropped, so that what was released
/// before it is destroyed now and not at some later flush. It is declared after
/// the objects it is for, which makes it the last to go. It keeps the device
/// context, and with it the device, alive.
pub struct Flush(ID3D11DeviceContext);

impl Drop for Flush {
    fn drop(&mut self) {
        // SAFETY: calls without arguments on the live immediate context. Every
        // draw sets its state from scratch, so clearing it takes nothing away.
        unsafe {
            self.0.ClearState();
            self.0.Flush();
        }
    }
}

/// The glyph atlas texture, cleared to transparent black.
pub struct AtlasTexture {
    pub texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    size: u32,
}

impl AtlasTexture {
    pub fn new(pipeline: &Pipeline, size: u32) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size,
            Height: size,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            // Render target: Direct2D draws the colour glyphs into it.
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            ..Default::default()
        };
        let mut texture = None;
        // SAFETY: the descriptor and out pointers are live locals.
        unsafe {
            pipeline
                .device
                .CreateTexture2D(&desc, None, Some(&mut texture))?;
        }
        let texture = texture.ok_or_else(Error::empty)?;
        let mut view = None;
        let mut target = None;
        // SAFETY: as above, for views of the texture just created.
        unsafe {
            pipeline
                .device
                .CreateShaderResourceView(&texture, None, Some(&mut view))?;
            pipeline
                .device
                .CreateRenderTargetView(&texture, None, Some(&mut target))?;
            let target = target.ok_or_else(Error::empty)?;
            pipeline.context.ClearRenderTargetView(&target, &[0.0; 4]);
        }
        Ok(Self {
            texture,
            view: view.ok_or_else(Error::empty)?,
            size,
        })
    }

    /// Writes `pixels` (BGRA, `width` wide) into the slot.
    pub fn upload(&self, pipeline: &Pipeline, slot: Slot, width: u32, pixels: &[u8]) {
        let height = pixels.len() as u32 / (width.max(1) * 4);
        let region = D3D11_BOX {
            left: u32::from(slot.x),
            top: u32::from(slot.y),
            front: 0,
            right: u32::from(slot.x) + width,
            bottom: u32::from(slot.y) + height,
            back: 1,
        };
        // A box outside the texture would make the driver read past `pixels`.
        if region.right > self.size || region.bottom > self.size || height == 0 {
            return;
        }
        // SAFETY: `pixels` holds at least `height` rows of `width * 4` bytes,
        // which is exactly what the box and row pitch make the call read.
        unsafe {
            pipeline.context.UpdateSubresource(
                &self.texture,
                0,
                Some(&region),
                pixels.as_ptr().cast(),
                width * 4,
                0,
            );
        }
    }
}

/// A pixel image copied back from the GPU: BGRA without row padding.
#[derive(Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// The back buffer view, sized to the window, and the constants of the shader
/// that go with it: they hold the window size and the metrics of its font, so
/// each window has its own.
pub struct Target {
    view: ID3D11RenderTargetView,
    back_buffer: ID3D11Texture2D,
    viewport: D3D11_VIEWPORT,
    constants: ID3D11Buffer,
}

impl Target {
    pub fn new(
        pipeline: &Pipeline,
        chain: &SwapChain,
        cell: CellMetrics,
        settings: TextSettings,
    ) -> Result<Self> {
        let size = chain.size;
        let [x, y, z, w] = settings.gamma_ratios();
        let constants: Constants = [
            size.0 as f32,
            size.1 as f32,
            cell.line_width as f32,
            settings.contrast,
            cell.underline.top as f32,
            cell.underline.thickness as f32,
            cell.strikeout.top as f32,
            cell.strikeout.thickness as f32,
            x,
            y,
            z,
            w,
        ];
        let constants_desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<Constants>() as u32,
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: constants.as_ptr().cast(),
            ..Default::default()
        };
        let mut view = None;
        let mut buffer = None;
        // SAFETY: buffer 0 of a D3D11 flip-model chain always is the current
        // back buffer; the descriptor and out pointers are live locals; `data`
        // points to exactly the `ByteWidth` bytes of `constants`, which are
        // copied during the call.
        let back_buffer: ID3D11Texture2D = unsafe {
            let back_buffer: ID3D11Texture2D = chain.chain.GetBuffer(0)?;
            pipeline
                .device
                .CreateRenderTargetView(&back_buffer, None, Some(&mut view))?;
            pipeline
                .device
                .CreateBuffer(&constants_desc, Some(&data), Some(&mut buffer))?;
            back_buffer
        };
        Ok(Self {
            view: view.ok_or_else(Error::empty)?,
            back_buffer,
            constants: buffer.ok_or_else(Error::empty)?,
            viewport: D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: size.0 as f32,
                Height: size.1 as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            },
        })
    }

    /// Releases every back buffer reference, then resizes the chain. The
    /// caller builds a new `Target` afterwards.
    pub fn resize(
        old: Option<Target>,
        pipeline: &Pipeline,
        chain: &mut SwapChain,
        size: (u32, u32),
    ) -> Result<()> {
        drop(old);
        pipeline.clear_and_flush();
        // SAFETY: no reference to a back buffer is left, which ResizeBuffers
        // requires.
        unsafe {
            chain.chain.ResizeBuffers(
                0,
                size.0,
                size.1,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(chain_flags(chain.tearing)),
            )?;
        }
        chain.size = size;
        Ok(())
    }

    /// Draws into the back buffer: the instances of `cells`, then over them
    /// those of `overlay`. With `clear`, the whole buffer is first filled with
    /// that colour.
    pub fn draw(
        &self,
        pipeline: &Pipeline,
        atlas: &AtlasTexture,
        instances: &InstanceBuffer,
        cells: Range<usize>,
        overlay: Range<usize>,
        clear: Option<Rgb>,
    ) -> Result<()> {
        // The first instance and how many there are.
        let part = |range: Range<usize>| {
            let end = range.end.min(instances.capacity);
            let start = range.start.min(end);
            (start as u32, (end - start) as u32)
        };
        let ((first_cell, cells), (first_over, over)) = (part(cells), part(overlay));
        let over = match over {
            0 => None,
            count => Some((pipeline.overlay()?, count)),
        };
        let context = &pipeline.context;
        let stride = size_of::<Instance>() as u32;
        let offset = 0u32;
        let buffer = Some(instances.buffer.clone());
        // SAFETY: every bound object is alive and belongs to this device; the
        // pointers refer to live locals. The state is set from scratch each
        // frame because Direct2D changes it when it fills the atlas.
        unsafe {
            context.ClearState();
            context.IASetInputLayout(&pipeline.layout);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.IASetVertexBuffers(0, 1, Some(&buffer), Some(&stride), Some(&offset));
            context.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.RSSetViewports(Some(&[self.viewport]));
            context.OMSetRenderTargets(Some(&[Some(self.view.clone())]), None);
            context.PSSetShaderResources(0, Some(&[Some(atlas.view.clone())]));
            if let Some(color) = clear {
                context.ClearRenderTargetView(&self.view, &rgba(color));
            }
            if cells > 0 {
                context.VSSetShader(&pipeline.vertex, None);
                context.PSSetShader(&pipeline.pixel, None);
                context.DrawInstanced(4, cells, 0, first_cell);
            }
            // The layout fits: both vertex shaders take the same input.
            if let Some((overlay, count)) = over {
                context.VSSetShader(&overlay.vertex, None);
                context.PSSetShader(&overlay.pixel, None);
                context.OMSetBlendState(&overlay.blend, None, u32::MAX);
                context.DrawInstanced(4, count, 0, first_over);
            }
        }
        Ok(())
    }

    /// Copies the back buffer to the CPU.
    pub fn read_back(&self, pipeline: &Pipeline) -> Result<Image> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a getter writing into a live local.
        unsafe { self.back_buffer.GetDesc(&mut desc) };
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        desc.MiscFlags = 0;
        let mut staging = None;
        // SAFETY: the descriptor and out pointer are live locals.
        unsafe {
            pipeline
                .device
                .CreateTexture2D(&desc, None, Some(&mut staging))?;
        }
        let staging: ID3D11Texture2D = staging.ok_or_else(Error::empty)?;
        let row = desc.Width as usize * 4;
        let mut pixels = vec![0; row * desc.Height as usize];
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the staging texture matches the back buffer. While mapped,
        // `pData` covers `Height` rows of `RowPitch >= row` bytes, so every
        // copied slice is inside both buffers.
        unsafe {
            pipeline.context.CopyResource(&staging, &self.back_buffer);
            pipeline
                .context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for (index, line) in pixels.chunks_exact_mut(row.max(1)).enumerate() {
                let source = mapped
                    .pData
                    .cast::<u8>()
                    .add(index * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(source, line.as_mut_ptr(), row);
            }
            pipeline.context.Unmap(&staging, 0);
        }
        Ok(Image {
            width: desc.Width,
            height: desc.Height,
            pixels,
        })
    }
}

/// The dynamic vertex buffer of instances. It only grows, so a steady screen
/// allocates nothing.
pub struct InstanceBuffer {
    buffer: ID3D11Buffer,
    capacity: usize,
}

/// Instances are allocated in blocks of this many.
const BLOCK: usize = 4096;

impl InstanceBuffer {
    pub fn new(pipeline: &Pipeline, needed: usize) -> Result<Self> {
        let capacity = needed.max(1).div_ceil(BLOCK) * BLOCK;
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: u32::try_from(capacity * size_of::<Instance>())
                .map_err(|_| Error::empty())?,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        let mut buffer = None;
        // SAFETY: the descriptor and out pointer are live locals.
        unsafe {
            pipeline
                .device
                .CreateBuffer(&desc, None, Some(&mut buffer))?;
        }
        Ok(Self {
            buffer: buffer.ok_or_else(Error::empty)?,
            capacity,
        })
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn write(&self, pipeline: &Pipeline, instances: &[Instance]) -> Result<()> {
        let count = instances.len().min(self.capacity);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the mapped region holds `capacity` instances and at most that
        // many are copied; Unmap follows before the buffer is used.
        unsafe {
            pipeline.context.Map(
                &self.buffer,
                0,
                D3D11_MAP_WRITE_DISCARD,
                0,
                Some(&mut mapped),
            )?;
            std::ptr::copy_nonoverlapping(
                instances.as_ptr(),
                mapped.pData.cast::<Instance>(),
                count,
            );
            pipeline.context.Unmap(&self.buffer, 0);
        }
        Ok(())
    }
}

fn rgba(rgb: Rgb) -> [f32; 4] {
    let channel = |shift: u32| ((rgb >> shift) & 0xFF) as f32 / 255.0;
    [channel(16), channel(8), channel(0), 1.0]
}
