//! Question 1 (and the idle half of question 5): what one or two idle windows
//! cost. Nothing is presented and no timer runs during the interval.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, WAIT_FAILED, WAIT_OBJECT_0};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, QS_ALLINPUT,
};
use windows::core::Error;

use crate::args::Idle;
use crate::gpu::{self, Chain, Device};
use crate::json::Json;
use crate::output::Output;
use crate::process;
use crate::window::{self, Window};

/// The interval starts this long after the first frames.
const SETTLE: Duration = Duration::from_millis(2000);

/// Sleeps in the message loop until `end`, dispatching what arrives. Returns how
/// often the wait woke up for a message.
pub fn idle_until(end: Instant) -> Result<u64, String> {
    let mut wakes = 0;
    loop {
        window::pump();
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(wakes);
        }
        let timeout = u32::try_from(left.as_millis() + 1).unwrap_or(u32::MAX - 1);
        // SAFETY: no handles are passed.
        let result =
            unsafe { MsgWaitForMultipleObjectsEx(None, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        if result == WAIT_FAILED {
            return Err(format!("waiting failed: {}", Error::from_thread()));
        }
        if result == WAIT_OBJECT_0 {
            wakes += 1;
        }
    }
}

/// Field order is drop order: every chain goes before its window.
struct Surface {
    chain: Chain,
    window: Window,
    device: usize,
}

struct Seen {
    covered: Vec<String>,
    hidden: u32,
    foreground: bool,
}

fn look(surfaces: &[Surface]) -> Seen {
    let own: Vec<HWND> = surfaces.iter().map(|s| s.window.0).collect();
    let mut seen = Seen {
        covered: Vec::new(),
        hidden: 0,
        foreground: false,
    };
    // SAFETY: a getter without arguments.
    let foreground = unsafe { GetForegroundWindow() };
    for hwnd in &own {
        match window::covering(*hwnd, &own) {
            Some(covers) => seen.covered.extend(covers),
            None => seen.hidden += 1,
        }
        seen.foreground |= *hwnd == foreground;
    }
    seen
}

fn messages_json(counts: &BTreeMap<u32, u64>) -> String {
    let items: Vec<String> = counts
        .iter()
        .map(|(message, count)| format!("\"0x{message:04x}\":{count}"))
        .collect();
    format!("{{{}}}", items.join(","))
}

pub fn run(config: &Idle, out: &mut Output) -> Result<(), String> {
    let class = window::register_class(window::MEASURE_CLASS, Some(window::measure_procedure))?;
    let mut devices: Vec<Device> = Vec::new();
    for _ in 0..config.devices {
        devices.push(
            gpu::create_device(config.device).map_err(|e| format!("D3D11CreateDevice: {e}"))?,
        );
    }
    let mut surfaces = Vec::new();
    for slot in 0..config.windows {
        let window = window::measurement_window(&class, config.client, slot, config.menu)?;
        let device = (slot % config.devices) as usize;
        let size = window::client_size(window.0)?;
        let chain = Chain::new(&devices[device], window.0, size)
            .map_err(|e| format!("creating a swap chain: {e}"))?;
        surfaces.push(Surface {
            chain,
            window,
            device,
        });
    }
    let mut first_presents = Vec::new();
    for surface in &surfaces {
        // SAFETY: the handle is owned by the live chain.
        unsafe {
            WaitForSingleObject(surface.chain.waitable(), 1000);
        }
        let result = surface.chain.present(&devices[surface.device], 0.1);
        first_presents.push(format!("\"0x{:08x}\"", result as u32));
    }
    idle_until(Instant::now() + SETTLE)?;

    let start_seen = look(&surfaces);
    let count = |surfaces: &[Surface]| -> Result<u32, String> {
        surfaces.iter().try_fold(0, |sum, s| {
            s.chain
                .present_count()
                .map(|n| sum + n)
                .map_err(|e| format!("GetLastPresentCount: {e}"))
        })
    };
    let presents_before = count(&surfaces)?;
    window::take_received();
    let start = process::sample_start().map_err(|e| format!("sampling: {e}"))?;
    let wakes = idle_until(Instant::now() + Duration::from_millis(u64::from(config.ms)))?;
    let end = process::sample_end().map_err(|e| format!("sampling: {e}"))?;
    let received = window::take_received();
    let presents = count(&surfaces)? - presents_before;
    let end_seen = look(&surfaces);
    let tests: Vec<String> = surfaces
        .iter()
        .map(|s| format!("\"0x{:08x}\"", s.chain.test_present() as u32))
        .collect();
    let held = process::holdings().map_err(|e| format!("reading the holdings: {e}"))?;
    let usage = start.until(&end);
    let client = window::client_size(surfaces.first().ok_or("no window")?.window.0)?;
    let adapter = devices.first().ok_or("no device")?;

    let mut json = Json::kind("idle");
    json.text("device", config.device.name())
        .raw("windows", config.windows)
        .raw("devices", config.devices)
        .raw("menu", config.menu)
        .text("adapter", &adapter.adapter)
        .text("feature_level", &format!("0x{:x}", adapter.level))
        .raw("dpi", surfaces.first().map_or(0, |s| s.window.dpi()))
        .raw("client_width", client.0)
        .raw("client_height", client.1)
        .ms("interval_ms", usage.wall_ms)
        .raw("cycles", usage.process.cycles)
        .raw("ui_cycles", usage.ui.cycles)
        .raw("other_cycles", usage.others.cycles)
        .raw("busy_other_threads", usage.busy_threads)
        .ms("cpu_ms", usage.process.ms)
        .ms("ui_cpu_ms", usage.ui.ms)
        .raw("frames_presented", presents)
        .raw("wakes", wakes)
        .raw("messages", received.values().sum::<u64>())
        .raw("messages_by_id", messages_json(&received))
        .raw("private_bytes", held.private_bytes)
        .raw("threads", held.threads)
        .raw("handles", held.handles)
        .raw("gdi_objects", held.gdi_objects)
        .raw("user_objects", held.user_objects)
        .array("first_present", first_presents.into_iter())
        .array("test_present_after", tests.into_iter())
        .raw("hidden_start", start_seen.hidden)
        .raw("hidden_end", end_seen.hidden)
        .list(
            "covered_start",
            start_seen.covered.iter().map(String::as_str),
        )
        .list("covered_end", end_seen.covered.iter().map(String::as_str))
        .raw("took_focus", start_seen.foreground || end_seen.foreground);
    out.line(&json.finish())?;

    // Chains first, then their windows, then the devices.
    drop(surfaces);
    drop(devices);
    Ok(())
}
