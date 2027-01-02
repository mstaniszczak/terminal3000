//! The Direct3D 11 device, created on a helper thread while the window is
//! being made: it does not need one.

use std::thread::JoinHandle;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS,
    D3D11_CREATE_DEVICE_SINGLETHREADED, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::core::Error;

use super::error::{Context, RenderError};
use crate::frame::recovery::{DeviceKind, with_fallback};
use crate::platform;

pub struct Device {
    pub(super) device: ID3D11Device,
    pub level: i32,
    pub kind: DeviceKind,
    /// What was asked for; a rebuild asks for it again.
    pub requested: DeviceKind,
    /// Why the hardware device was given up for WARP.
    pub fallback: Option<String>,
    /// When creation started and returned, in 100 ns units of system time.
    pub started: u64,
    pub finished: u64,
}

/// Whether a device of this kind is created with the flags that keep the driver
/// from adding threads. WARP rasterises on the CPU, where those flags cost most
/// of the frame rate.
pub fn lean(kind: DeviceKind) -> bool {
    kind == DeviceKind::Hardware
}

/// The shaders are compiled for shader model 4.0, so older hardware cannot be
/// used; asking for these levels makes its creation fail, and WARP takes over.
const FEATURE_LEVELS: [D3D_FEATURE_LEVEL; 4] = [
    D3D_FEATURE_LEVEL_11_1,
    D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_10_0,
];

fn create_one(kind: DeviceKind) -> Result<(ID3D11Device, i32), RenderError> {
    let driver = match kind {
        DeviceKind::Hardware => D3D_DRIVER_TYPE_HARDWARE,
        DeviceKind::Warp => D3D_DRIVER_TYPE_WARP,
    };
    let mut flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
    if lean(kind) {
        flags |= D3D11_CREATE_DEVICE_SINGLETHREADED
            | D3D11_CREATE_DEVICE_PREVENT_INTERNAL_THREADING_OPTIMIZATIONS;
    }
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
            Some(&FEATURE_LEVELS),
            D3D11_SDK_VERSION,
            Some(&mut device),
            Some(&mut level),
            None,
        )
    }
    .context("D3D11CreateDevice")?;
    let device = device
        .ok_or_else(Error::empty)
        .context("D3D11CreateDevice")?;
    Ok((device, level.0))
}

/// Creates the preferred device, falling back to WARP.
pub fn create_device(preferred: DeviceKind) -> Result<Device, RenderError> {
    let started = platform::ticks_now();
    let chosen = with_fallback(preferred, create_one)?;
    let (device, level) = chosen.device;
    Ok(Device {
        device,
        level,
        kind: chosen.kind,
        requested: preferred,
        fallback: chosen.fallback.map(|error| error.to_string()),
        started,
        finished: platform::ticks_now(),
    })
}

/// The helper thread creates the device and ends. It is joined by `join`, or by
/// dropping this when setup fails before the device is needed.
pub struct DeviceThread(Option<JoinHandle<Result<Device, RenderError>>>);

impl DeviceThread {
    pub fn spawn(preferred: DeviceKind) -> Result<Self, String> {
        std::thread::Builder::new()
            .name("d3d11-device".to_owned())
            .spawn(move || create_device(preferred))
            .map(|thread| Self(Some(thread)))
            .map_err(|e| format!("starting the device thread failed: {e}"))
    }

    pub fn join(mut self) -> Result<Device, String> {
        let thread = self
            .0
            .take()
            .ok_or("the device thread was already joined")?;
        thread
            .join()
            .map_err(|_| "the device thread panicked".to_owned())?
            .map_err(|e| e.to_string())
    }
}

impl Drop for DeviceThread {
    fn drop(&mut self) {
        if let Some(thread) = self.0.take() {
            // Setup already failed; this result has nobody left to use it.
            let _ = thread.join();
        }
    }
}
