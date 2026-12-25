//! M2 prototype: the Windows behaviours the design of several windows, a menu
//! bar and a hub window rests on. See README.md.

mod args;
mod close;
mod gpu;
mod idle;
mod interactive;
mod json;
mod menu_size;
mod output;
mod process;
mod recorder;
mod series;
mod window;

use std::io::Write;
use std::process::ExitCode;

use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

use args::Command;

fn main() -> ExitCode {
    let options = match args::parse(std::env::args_os().skip(1)) {
        Ok(options) => options,
        Err(error) => return fail(&format!("{error}\n{}", args::USAGE), 2),
    };
    // SAFETY: called before any window exists; the argument is a constant.
    let aware =
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if let Err(error) = aware {
        return fail(&format!("setting DPI awareness failed: {error}"), 1);
    }
    let result =
        output::Output::open(options.out.as_deref()).and_then(|mut out| match options.command {
            Command::Idle(config) => idle::run(&config, &mut out),
            Command::Series { rounds, ms, client } => series::run(rounds, ms, client, &mut out),
            Command::Close {
                device,
                cycles,
                frames,
                client,
            } => close::run(device, cycles, frames, client, &mut out),
            Command::MenuSize => menu_size::run(&mut out),
            Command::Interactive => interactive::run(out),
        });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(&error, 1),
    }
}

fn fail(message: &str, code: u8) -> ExitCode {
    // Nothing is left to do if stderr itself is gone.
    let _ = writeln!(std::io::stderr(), "m2-windows: {message}");
    ExitCode::from(code)
}
