//! M1 measurement spike: a Win32 window drawing a fake terminal grid with
//! Direct2D/DirectWrite on a DXGI flip-model swap chain.

mod args;
mod content;
mod process;
mod renderer;
mod stats;
mod window;

use std::io::Write;
use std::process::ExitCode;

use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

fn main() -> ExitCode {
    let entered_main = process::now();
    let mode = match args::parse(std::env::args_os().skip(1)) {
        Ok(mode) => mode,
        Err(error) => return fail(&format!("{error}\n{}", args::USAGE), 2),
    };
    // SAFETY: called before any window exists; the argument is a constant.
    let aware =
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if let Err(error) = aware {
        return fail(&format!("setting DPI awareness failed: {error}"), 1);
    }
    match window::run(mode, entered_main) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(&error, 1),
    }
}

fn fail(message: &str, code: u8) -> ExitCode {
    // Nothing is left to do if stderr itself is gone.
    let _ = writeln!(std::io::stderr(), "window-d2d-spike: {message}");
    ExitCode::from(code)
}
