//! M1 measurement spike: a terminal grid drawn from a glyph atlas with
//! instanced quads on Direct3D 11, on the hardware or the WARP device.

mod analysis;
mod args;
mod atlas;
mod content;
mod damage;
mod emoji;
mod font;
mod gpu;
mod layout;
mod png;
mod process;
mod renderer;
mod stats;
mod window;

use std::ffi::OsString;
use std::io::Write;
use std::process::{Command, ExitCode};

use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

fn main() -> ExitCode {
    let entered_main = process::now();
    let raw: Vec<OsString> = std::env::args_os().skip(1).collect();
    let options = match args::parse(raw.iter().cloned()) {
        Ok(options) => options,
        Err(error) => return fail(&format!("{error}\n{}", args::USAGE), 2),
    };
    if let Some(runs) = options.startup_runs {
        return match run_startups(&raw, runs) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => fail(&error, 1),
        };
    }
    // SAFETY: called before any window exists; the argument is a constant.
    let aware =
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if let Err(error) = aware {
        return fail(&format!("setting DPI awareness failed: {error}"), 1);
    }
    let entry = window::Entry {
        main: entered_main,
        aware: process::now(),
    };
    match window::run(options, entry) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(&error, 1),
    }
}

/// Starts this program `runs` times in a row. Each run measures from the time
/// passed in `--t0`, which is finer than the recorded process creation time.
fn run_startups(raw: &[OsString], runs: u32) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|e| format!("finding the executable: {e}"))?;
    let mut shared = Vec::new();
    let mut args = raw.iter();
    while let Some(arg) = args.next() {
        if arg == "--startup-runs" {
            args.next();
        } else {
            shared.push(arg);
        }
    }
    for run in 1..=runs {
        let status = Command::new(&program)
            .args(&shared)
            .arg("--exit-after-first-frame")
            .arg("--t0")
            .arg(process::now().to_string())
            .status()
            .map_err(|e| format!("starting run {run}: {e}"))?;
        if !status.success() {
            return Err(format!("run {run} failed with {status}"));
        }
    }
    Ok(())
}

fn fail(message: &str, code: u8) -> ExitCode {
    // Nothing is left to do if stderr itself is gone.
    let _ = writeln!(std::io::stderr(), "atlas-d3d-spike: {message}");
    ExitCode::from(code)
}
