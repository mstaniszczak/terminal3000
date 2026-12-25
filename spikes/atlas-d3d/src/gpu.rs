//! Direct3D 11 and DXGI: device, waitable flip-model swap chain, the atlas
//! texture and the instanced pipeline. COM objects are released by the `Drop`
//! impls of the `windows` types.

use windows::Win32::Foundation::{HANDLE, HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL,
    D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BIND_VERTEX_BUFFER, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC1_ALPHA,
    D3D11_BLEND_INV_SRC1_COLOR, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BOX, D3D11_BUFFER_DESC,
    D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CPU_ACCESS_READ, D3D11_CPU_ACCESS_WRITE,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
    D3D11_CREATE_DEVICE_SINGLETHREADED, D3D11_INPUT_ELEMENT_DESC, D3D11_INPUT_PER_INSTANCE_DATA,
    D3D11_MAP_READ, D3D11_MAP_WRITE_DISCARD, D3D11_MAPPED_SUBRESOURCE,
    D3D11_RENDER_TARGET_BLEND_DESC, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_DYNAMIC, D3D11_USAGE_STAGING, D3D11_VIEWPORT, D3D11CreateDevice, ID3D11BlendState,
    ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11InputLayout, ID3D11PixelShader,
    ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16_UINT,
    DXGI_FORMAT_R32_UINT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
    DXGI_PRESENT_ALLOW_TEARING, DXGI_PRESENT_PARAMETERS, DXGI_SCALING_NONE, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice1, IDXGIFactory2, IDXGIFactory5, IDXGISwapChain1,
    IDXGISwapChain2,
};
use windows::core::{BOOL, Error, Interface, PCSTR, Result, s};

use crate::args::{Blend, DeviceKind};
use crate::atlas::Slot;
use crate::content::{DEFAULT_BG, Rgb};
use crate::damage::BUFFERS;
use crate::process::{self, Handle};

pub const ATLAS_SIZE: u32 = 1024;

pub const FLAG_WIDE: u32 = 1;
pub const FLAG_COLOR: u32 = 2;
pub const FLAG_BLANK: u32 = 4;

/// Per-instance data of one cell; must match `VsIn` in the shader.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Instance {
    pub cell: [u16; 2],
    pub slot: [u16; 2],
    pub fg: Rgb,
    pub bg: Rgb,
    pub flags: u32,
}

/// A created device and when `D3D11CreateDevice` started and returned.
pub struct Device {
    pub device: ID3D11Device,
    pub level: D3D_FEATURE_LEVEL,
    pub started: u64,
    pub finished: u64,
}

/// Safe to run on a helper thread: the device is free threaded, and a single
/// threaded one is only handed over, never shared.
pub fn create_device(kind: DeviceKind, lean: bool) -> Result<Device> {
    let driver = match kind {
        DeviceKind::Hardware => D3D_DRIVER_TYPE_HARDWARE,
        DeviceKind::Warp => D3D_DRIVER_TYPE_WARP,
    };
    let mut flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
    if lean {
        flags |= D3D11_CREATE_DEVICE_SINGLETHREADED
            | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
    }
    let mut device: Option<ID3D11Device> = None;
    let mut level = D3D_FEATURE_LEVEL::default();
    let started = process::now();
    // SAFETY: the out pointers refer to live locals; no adapter or software
    // module is passed with these driver types.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            Some(&mut level),
            None,
        )?;
    }
    let finished = process::now();
    Ok(Device {
        device: device.ok_or_else(Error::empty)?,
        level,
        started,
        finished,
    })
}

pub struct SwapChain {
    chain: IDXGISwapChain1,
    /// Signalled when the chain can take another frame.
    waitable: Handle,
    pub size: (u32, u32),
    pub adapter: String,
    /// Presents with sync interval 0 may tear, so they are not held back.
    pub tearing: bool,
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
    pub fn new(
        device: &ID3D11Device,
        hwnd: HWND,
        width: u32,
        height: u32,
        tearing: bool,
    ) -> Result<Self> {
        let dxgi_device: IDXGIDevice1 = device.cast()?;
        let mut desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width.max(1),
            Height: height.max(1),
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
        // window is gone fail instead of touching freed memory. The waitable
        // object is ours to close, which `Handle` does.
        unsafe {
            let adapter = dxgi_device.GetAdapter()?;
            let name = adapter.GetDesc()?.Description;
            let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            let factory: IDXGIFactory2 = adapter.GetParent()?;
            let tearing = tearing && tearing_supported(&factory);
            desc.Flags = chain_flags(tearing) as u32;
            let chain = factory.CreateSwapChainForHwnd(device, hwnd, &desc, None, None)?;
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            let latency: IDXGISwapChain2 = chain.cast()?;
            latency.SetMaximumFrameLatency(1)?;
            let waitable = latency.GetFrameLatencyWaitableObject();
            if waitable.is_invalid() {
                return Err(Error::from_thread());
            }
            Ok(Self {
                chain,
                waitable: Handle(waitable),
                size: (width, height),
                adapter: String::from_utf16_lossy(&name[..length]),
                tearing,
            })
        }
    }

    pub fn waitable(&self) -> HANDLE {
        self.waitable.0
    }

    /// Shows the back buffer. `dirty` lists what changed since the last
    /// presented frame; empty means everything.
    pub fn present(&self, sync_interval: u32, dirty: &mut [RECT]) -> Result<()> {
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
        unsafe { self.chain.Present1(sync_interval, flags, &parameters).ok() }
    }
}

pub struct Pipeline {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vs_cell: ID3D11VertexShader,
    vs_glyph: ID3D11VertexShader,
    ps_background: ID3D11PixelShader,
    ps_glyph: ID3D11PixelShader,
    ps_compose: ID3D11PixelShader,
    layout: ID3D11InputLayout,
    dual_source: ID3D11BlendState,
    constants: ID3D11Buffer,
}

macro_rules! bytecode {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".cso"))
    };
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

impl Pipeline {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        let elements = [
            element(
                s!("CELL"),
                DXGI_FORMAT_R16G16_UINT,
                std::mem::offset_of!(Instance, cell),
            ),
            element(
                s!("SLOT"),
                DXGI_FORMAT_R16G16_UINT,
                std::mem::offset_of!(Instance, slot),
            ),
            element(
                s!("FG"),
                DXGI_FORMAT_R32_UINT,
                std::mem::offset_of!(Instance, fg),
            ),
            element(
                s!("BG"),
                DXGI_FORMAT_R32_UINT,
                std::mem::offset_of!(Instance, bg),
            ),
            element(
                s!("FLAGS"),
                DXGI_FORMAT_R32_UINT,
                std::mem::offset_of!(Instance, flags),
            ),
        ];
        let blend = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC1_COLOR,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC1_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let mut blend_desc = D3D11_BLEND_DESC::default();
        blend_desc.RenderTarget[0] = blend;
        let constants_desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<[f32; 4]>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };

        let mut vs_cell = None;
        let mut vs_glyph = None;
        let mut ps_background = None;
        let mut ps_glyph = None;
        let mut ps_compose = None;
        let mut layout = None;
        let mut dual_source = None;
        let mut constants = None;
        // SAFETY: all descriptors and out pointers refer to live locals, and
        // the bytecode comes from D3DCompile in the build script.
        unsafe {
            device.CreateVertexShader(bytecode!("vs_cell"), None, Some(&mut vs_cell))?;
            device.CreateVertexShader(bytecode!("vs_glyph"), None, Some(&mut vs_glyph))?;
            device.CreatePixelShader(bytecode!("ps_background"), None, Some(&mut ps_background))?;
            device.CreatePixelShader(bytecode!("ps_glyph"), None, Some(&mut ps_glyph))?;
            device.CreatePixelShader(bytecode!("ps_compose"), None, Some(&mut ps_compose))?;
            device.CreateInputLayout(&elements, bytecode!("vs_cell"), Some(&mut layout))?;
            device.CreateBlendState(&blend_desc, Some(&mut dual_source))?;
            device.CreateBuffer(&constants_desc, None, Some(&mut constants))?;
        }
        // SAFETY: a getter on a live device.
        let context = unsafe { device.GetImmediateContext()? };
        Ok(Self {
            device: device.clone(),
            context,
            vs_cell: vs_cell.ok_or_else(Error::empty)?,
            vs_glyph: vs_glyph.ok_or_else(Error::empty)?,
            ps_background: ps_background.ok_or_else(Error::empty)?,
            ps_glyph: ps_glyph.ok_or_else(Error::empty)?,
            ps_compose: ps_compose.ok_or_else(Error::empty)?,
            layout: layout.ok_or_else(Error::empty)?,
            dual_source: dual_source.ok_or_else(Error::empty)?,
            constants: constants.ok_or_else(Error::empty)?,
        })
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }
}

/// The glyph atlas texture, cleared to transparent black.
pub struct AtlasTexture {
    pub texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
}

impl AtlasTexture {
    pub fn new(pipeline: &Pipeline) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: ATLAS_SIZE,
            Height: ATLAS_SIZE,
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
        // The atlas allocator keeps every slot inside the texture.
        debug_assert!(region.right <= ATLAS_SIZE && region.bottom <= ATLAS_SIZE);
        // SAFETY: `pixels` holds `height` rows of `width * 4` bytes, which is
        // exactly what the box and row pitch make the call read.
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

/// The back buffer view and the instance buffer, both sized to the window.
pub struct Target {
    view: ID3D11RenderTargetView,
    back_buffer: ID3D11Texture2D,
    instances: ID3D11Buffer,
    capacity: usize,
    viewport: D3D11_VIEWPORT,
}

impl Target {
    pub fn new(
        pipeline: &Pipeline,
        chain: &SwapChain,
        cell: (u32, u32),
        capacity: usize,
    ) -> Result<Self> {
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: u32::try_from(capacity.max(1) * size_of::<Instance>())
                .map_err(|_| Error::empty())?,
            Usage: D3D11_USAGE_DYNAMIC,
            BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
            CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
            ..Default::default()
        };
        let size = (chain.size.0.max(1), chain.size.1.max(1));
        let constants = [cell.0 as f32, cell.1 as f32, size.0 as f32, size.1 as f32];
        let mut view = None;
        let mut instances = None;
        // SAFETY: buffer 0 of a D3D11 flip-model chain always is the current
        // back buffer; descriptors and out pointers are live locals; the
        // constant buffer holds exactly the four floats passed.
        let back_buffer: ID3D11Texture2D = unsafe {
            let back_buffer: ID3D11Texture2D = chain.chain.GetBuffer(0)?;
            pipeline
                .device
                .CreateRenderTargetView(&back_buffer, None, Some(&mut view))?;
            pipeline
                .device
                .CreateBuffer(&desc, None, Some(&mut instances))?;
            pipeline.context.UpdateSubresource(
                &pipeline.constants,
                0,
                None,
                constants.as_ptr().cast(),
                0,
                0,
            );
            back_buffer
        };
        Ok(Self {
            view: view.ok_or_else(Error::empty)?,
            back_buffer,
            instances: instances.ok_or_else(Error::empty)?,
            capacity: capacity.max(1),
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
        width: u32,
        height: u32,
    ) -> Result<()> {
        drop(old);
        // SAFETY: ClearState and Flush drop the context's references to the old
        // back buffer, which ResizeBuffers requires.
        unsafe {
            pipeline.context.ClearState();
            pipeline.context.Flush();
            chain.chain.ResizeBuffers(
                0,
                width,
                height,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(chain_flags(chain.tearing)),
            )?;
        }
        chain.size = (width, height);
        Ok(())
    }

    /// Draws `instances` into the back buffer. With `clear`, the whole buffer
    /// is first filled with the default background.
    pub fn draw(
        &self,
        pipeline: &Pipeline,
        atlas: &AtlasTexture,
        instances: &[Instance],
        clear: bool,
        blend: Blend,
    ) -> Result<()> {
        let count = instances.len().min(self.capacity);
        let context = &pipeline.context;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: the mapped region holds `capacity` instances and at most that
        // many are copied; Unmap follows before the buffer is used.
        unsafe {
            context.Map(
                &self.instances,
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
            context.Unmap(&self.instances, 0);
        }

        let stride = size_of::<Instance>() as u32;
        let offset = 0u32;
        let buffer = Some(self.instances.clone());
        let count = count as u32;
        // SAFETY: every bound object is alive and belongs to this device; the
        // pointers refer to live locals. The state is set from scratch each
        // frame because Direct2D changes it when it fills the atlas.
        unsafe {
            context.ClearState();
            context.IASetInputLayout(&pipeline.layout);
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.IASetVertexBuffers(0, 1, Some(&buffer), Some(&stride), Some(&offset));
            context.VSSetConstantBuffers(0, Some(&[Some(pipeline.constants.clone())]));
            context.RSSetViewports(Some(&[self.viewport]));
            context.OMSetRenderTargets(Some(&[Some(self.view.clone())]), None);
            context.PSSetShaderResources(0, Some(&[Some(atlas.view.clone())]));
            if clear {
                context.ClearRenderTargetView(&self.view, &rgba(DEFAULT_BG));
            }
            if count == 0 {
                return Ok(());
            }
            context.VSSetShader(&pipeline.vs_cell, None);
            match blend {
                Blend::Dual => {
                    context.PSSetShader(&pipeline.ps_background, None);
                    context.DrawInstanced(4, count, 0, 0);
                    context.VSSetShader(&pipeline.vs_glyph, None);
                    context.PSSetShader(&pipeline.ps_glyph, None);
                    context.OMSetBlendState(&pipeline.dual_source, None, u32::MAX);
                    context.DrawInstanced(4, count, 0, 0);
                }
                Blend::Single => {
                    context.PSSetShader(&pipeline.ps_compose, None);
                    context.DrawInstanced(4, count, 0, 0);
                }
            }
        }
        Ok(())
    }

    /// Copies the back buffer to the CPU as BGRA without row padding.
    pub fn read_back(&self, pipeline: &Pipeline) -> Result<(u32, u32, Vec<u8>)> {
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
            for (index, line) in pixels.chunks_exact_mut(row).enumerate() {
                let source = mapped
                    .pData
                    .cast::<u8>()
                    .add(index * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(source, line.as_mut_ptr(), row);
            }
            pipeline.context.Unmap(&staging, 0);
        }
        Ok((desc.Width, desc.Height, pixels))
    }
}

fn rgba(rgb: Rgb) -> [f32; 4] {
    let channel = |shift: u32| ((rgb >> shift) & 0xFF) as f32 / 255.0;
    [channel(16), channel(8), channel(0), 1.0]
}
