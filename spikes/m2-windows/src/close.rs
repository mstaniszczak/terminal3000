//! The other half of question 1: two chains on one device presented from one
//! loop through both wait handles, and one of the windows closed while the other
//! keeps presenting, many times over.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::{
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, QS_ALLINPUT,
};
use windows::core::Error;

use crate::args::Kind;
use crate::gpu::{self, Chain, Device};
use crate::idle::idle_until;
use crate::json::Json;
use crate::output::Output;
use crate::process::{self, Holdings};
use crate::window;

/// What a run of frames did.
#[derive(Default)]
struct Frames {
    presented: [u32; 2],
    /// Loop turns that presented one chain, and two.
    turns_with: [u32; 2],
    present_calls: u32,
    present_ms_sum: f64,
    present_ms_max: f64,
    /// Presents that did not return `S_OK`, such as "occluded".
    other_results: u32,
    timeouts: u32,
    wall_ms: f64,
}

impl Frames {
    fn json(&self, windows: usize) -> String {
        let mut json = Json::default();
        let average = self.present_ms_sum / f64::from(self.present_calls.max(1));
        json.array(
            "presented",
            self.presented[..windows].iter().map(u32::to_string),
        )
        .raw("turns_with_one", self.turns_with[0])
        .raw("turns_with_two", self.turns_with[1])
        .ms("wall_ms", self.wall_ms)
        .ms(
            "fps_per_window",
            f64::from(self.presented[0]) * 1000.0 / self.wall_ms.max(0.001),
        )
        .ms("present_ms_avg", average)
        .ms("present_ms_max", self.present_ms_max)
        .raw("other_results", self.other_results)
        .raw("timeouts", self.timeouts);
        json.finish()
    }
}

/// Presents `count` frames to each chain (one or two) from one loop. `batched`
/// holds a ready chain back until all are ready, so that they are presented in
/// the same turn.
fn run_frames(
    device: &Device,
    chains: &[&Chain],
    count: u32,
    batched: bool,
) -> Result<Frames, String> {
    let chains = &chains[..chains.len().min(2)];
    let mut frames = Frames::default();
    let mut ready = [false; 2];
    let began = Instant::now();
    loop {
        window::pump();
        let pending: Vec<usize> = (0..chains.len())
            .filter(|&i| frames.presented[i] < count)
            .collect();
        if pending.is_empty() {
            break;
        }
        let can = if batched {
            pending.iter().all(|&i| ready[i])
        } else {
            pending.iter().any(|&i| ready[i])
        };
        if can {
            let mut done = 0;
            for &i in &pending {
                if !ready[i] {
                    continue;
                }
                let shade = if frames.presented[i] % 2 == 0 {
                    0.10
                } else {
                    0.12
                };
                let before = Instant::now();
                let result = chains[i].present(device, shade);
                let ms = before.elapsed().as_secs_f64() * 1000.0;
                if result < 0 {
                    return Err(format!("Present1 failed: 0x{:08x}", result as u32));
                }
                frames.other_results += u32::from(result != 0);
                frames.present_calls += 1;
                frames.present_ms_sum += ms;
                frames.present_ms_max = frames.present_ms_max.max(ms);
                frames.presented[i] += 1;
                ready[i] = false;
                done += 1;
            }
            if done > 0 {
                frames.turns_with[usize::min(done, 2) - 1] += 1;
            }
            continue;
        }
        let waited: Vec<usize> = pending.iter().copied().filter(|&i| !ready[i]).collect();
        let handles: Vec<HANDLE> = waited.iter().map(|&i| chains[i].waitable()).collect();
        // SAFETY: the handles are owned by the live chains.
        let result = unsafe {
            MsgWaitForMultipleObjectsEx(Some(&handles), 1000, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if result == WAIT_FAILED {
            return Err(format!("waiting failed: {}", Error::from_thread()));
        }
        if result == WAIT_TIMEOUT {
            frames.timeouts += 1;
            if frames.timeouts > 5 {
                return Err("a wait handle was not signalled for 6 s".to_owned());
            }
            continue;
        }
        let index = (result.0 - WAIT_OBJECT_0.0) as usize;
        if let Some(&first) = waited.get(index) {
            ready[first] = true;
            // The others may be signalled too. A successful wait takes the
            // signal, so it is remembered.
            for &i in waited.iter().filter(|&&i| i != first) {
                // SAFETY: as above.
                ready[i] = unsafe { WaitForSingleObject(chains[i].waitable(), 0) } == WAIT_OBJECT_0;
            }
        }
    }
    frames.wall_ms = began.elapsed().as_secs_f64() * 1000.0;
    Ok(frames)
}

fn holdings_json(held: &Holdings) -> String {
    let mut json = Json::default();
    json.raw("private_bytes", held.private_bytes)
        .raw("threads", held.threads)
        .raw("handles", held.handles)
        .raw("gdi_objects", held.gdi_objects)
        .raw("user_objects", held.user_objects);
    json.finish()
}

fn settled_holdings() -> Result<Holdings, String> {
    idle_until(Instant::now() + Duration::from_millis(500))?;
    process::holdings().map_err(|e| format!("reading the holdings: {e}"))
}

pub fn run(
    kind: Kind,
    cycles: u32,
    count: u32,
    client: (u32, u32),
    out: &mut Output,
) -> Result<(), String> {
    let class = window::register_class(window::MEASURE_CLASS, Some(window::measure_procedure))?;
    let device = gpu::create_device(kind).map_err(|e| format!("D3D11CreateDevice: {e}"))?;
    let chain_for = |hwnd| {
        let size = window::client_size(hwnd)?;
        Chain::new(&device, hwnd, size).map_err(|e| format!("creating a swap chain: {e}"))
    };
    // Declared before the chain so that the chain is dropped first.
    let first_window = window::measurement_window(&class, client, 0, false)?;
    let first = chain_for(first_window.0)?;
    run_frames(&device, &[&first], 30, false)?;
    let line = |out: &mut Output, step: &str, cycle: u32, key: &str, value: &str| {
        let mut json = Json::kind("close");
        json.text("device", kind.name())
            .text("step", step)
            .raw("cycle", cycle)
            .raw(key, value);
        out.line(&json.finish())
    };
    line(
        out,
        "baseline_one_window",
        0,
        "held",
        &holdings_json(&settled_holdings()?),
    )?;
    let alone = run_frames(&device, &[&first], count, false)?;
    line(out, "one_window_frames", 0, "frames", &alone.json(1))?;

    for cycle in 1..=cycles {
        let second_window = window::measurement_window(&class, client, 1, false)?;
        let second = chain_for(second_window.0)?;
        let as_signalled = run_frames(&device, &[&first, &second], count, false)?;
        line(
            out,
            "two_as_signalled",
            cycle,
            "frames",
            &as_signalled.json(2),
        )?;
        let batched = run_frames(&device, &[&first, &second], count, true)?;
        line(out, "two_batched", cycle, "frames", &batched.json(2))?;
        line(
            out,
            "held_with_two",
            cycle,
            "held",
            &holdings_json(&process::holdings().map_err(|e| e.to_string())?),
        )?;
        let covered = window::covering(first_window.0, &[second_window.0])
            .zip(window::covering(second_window.0, &[first_window.0]))
            .map(|(a, b)| !a.is_empty() || !b.is_empty());

        drop(second);
        device.flush();
        drop(second_window);
        let after = run_frames(&device, &[&first], count, false)?;
        line(out, "one_after_close", cycle, "frames", &after.json(1))?;
        let mut held = holdings_json(&settled_holdings()?);
        held.pop();
        held.push_str(&format!(
            ",\"covered_or_hidden_with_two\":{}}}",
            covered.unwrap_or(true)
        ));
        line(out, "held_after_close", cycle, "held", &held)?;
    }
    drop(first);
    device.flush();
    Ok(())
}
