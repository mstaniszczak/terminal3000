//! A D3D11 device and one waitable flip-model swap chain per window. Frames are
//! a plain clear: the questions are about chains and windows, not drawing.

use windows::Win32::Foundation::{HANDLE, HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
    D3D11_CREATE_DEVICE_SINGLETHREADED, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_PRESENT_PARAMETERS, DXGI_PRESENT_TEST,
    DXGI_SCALING_NONE, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice1, IDXGIFactory2,
    IDXGISwapChain1, IDXGISwapChain2,
};
use windows::core::{Error, Interface, Result};

use crate::args::Kind;
use crate::process::Handle;

pub struct Device {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    pub level: i32,
    pub adapter: String,
}

/// The same flags and feature levels as `crates/t3k`: "lean" on hardware only.
pub fn create_device(kind: Kind) -> Result<Device> {
    let driver = match kind {
        Kind::Hardware => D3D_DRIVER_TYPE_HARDWARE,
        Kind::Warp => D3D_DRIVER_TYPE_WARP,
    };
    let mut flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
    if kind == Kind::Hardware {
        flags |= D3D11_CREATE_DEVICE_SINGLETHREADED
            | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
    }
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut device: Option<ID3D11Device> = None;
    let mut level = D3D_FEATURE_LEVEL::default();
    // SAFETY: the out pointers refer to live locals; no adapter or software
    // module is passed with these driver types.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            flags,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            Some(&mut level),
            None,
        )?;
    }
    let device = device.ok_or_else(Error::empty)?;
    // SAFETY: getters on a live device and its adapter.
    let (context, adapter) = unsafe {
        let context = device.GetImmediateContext()?;
        let name = device
            .cast::<IDXGIDevice1>()?
            .GetAdapter()?
            .GetDesc()?
            .Description;
        let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        (context, String::from_utf16_lossy(&name[..length]))
    };
    Ok(Device {
        device,
        context,
        level: level.0,
        adapter,
    })
}

impl Device {
    /// Carries out the deferred destruction of released swap chains.
    pub fn flush(&self) {
        // SAFETY: calls on the live immediate context of this device.
        unsafe {
            self.context.ClearState();
            self.context.Flush();
        }
    }
}

/// Field order is drop order: the view, then the chain, then the wait handle.
pub struct Chain {
    view: ID3D11RenderTargetView,
    chain: IDXGISwapChain1,
    waitable: Handle,
}

impl Chain {
    pub fn new(device: &Device, hwnd: HWND, size: (u32, u32)) -> Result<Self> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0.max(1),
            Height: size.1.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_NONE,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            Flags: DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32,
            ..Default::default()
        };
        // SAFETY: `hwnd` is a live window of this thread and `desc` is fully
        // initialised. The waitable object is ours to close, which `Handle`
        // does. Buffer 0 of a flip-model chain is the current back buffer.
        unsafe {
            let factory: IDXGIFactory2 = device
                .device
                .cast::<IDXGIDevice1>()?
                .GetAdapter()?
                .GetParent()?;
            let chain = factory.CreateSwapChainForHwnd(&device.device, hwnd, &desc, None, None)?;
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;
            let latency: IDXGISwapChain2 = chain.cast()?;
            latency.SetMaximumFrameLatency(1)?;
            let waitable = latency.GetFrameLatencyWaitableObject();
            if waitable.is_invalid() {
                return Err(Error::from_thread());
            }
            let waitable = Handle(waitable);
            let buffer: ID3D11Texture2D = chain.GetBuffer(0)?;
            let mut view = None;
            device
                .device
                .CreateRenderTargetView(&buffer, None, Some(&mut view))?;
            Ok(Self {
                view: view.ok_or_else(Error::empty)?,
                chain,
                waitable,
            })
        }
    }

    pub fn waitable(&self) -> HANDLE {
        self.waitable.0
    }

    /// Clears to a grey level and presents at the next refresh. Returns the
    /// `HRESULT`, which tells an occluded window apart from a failure.
    pub fn present(&self, device: &Device, shade: f32) -> i32 {
        let parameters = DXGI_PRESENT_PARAMETERS::default();
        // SAFETY: the view belongs to this device; no rectangles are passed.
        unsafe {
            device
                .context
                .ClearRenderTargetView(&self.view, &[shade, shade, shade, 1.0]);
            self.chain.Present1(1, DXGI_PRESENT(0), &parameters).0
        }
    }

    /// What a present would report now, without showing anything.
    pub fn test_present(&self) -> i32 {
        let parameters = DXGI_PRESENT_PARAMETERS::default();
        // SAFETY: as in `present`.
        unsafe { self.chain.Present1(0, DXGI_PRESENT_TEST, &parameters).0 }
    }

    /// Presents made through this chain so far.
    pub fn present_count(&self) -> Result<u32> {
        // SAFETY: a getter on a live chain.
        unsafe { self.chain.GetLastPresentCount() }
    }
}
