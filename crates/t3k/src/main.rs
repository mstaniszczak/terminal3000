//! Entry point of the terminal: the window with one shell, the version, the
//! help and the developer commands.

// `unsafe` lives only at the two FFI boundaries.
#![deny(unsafe_code)]

mod app;
mod branding;
mod cli;
mod dev;
mod frame;
mod log;
#[allow(unsafe_code)]
mod render;
#[allow(unsafe_code)]
mod win32;

use std::io::Write;
use std::process::ExitCode;

use branding::{APP_ID, APP_NAME, EXE_NAME};
use cli::Command;

/// Exit code for a command line that could not be understood.
const EXIT_USAGE: u8 = 2;

fn main() -> ExitCode {
    // Before anything can load a DLL from an unexpected place.
    if let Err(error) = win32::restrict_dll_search() {
        report(&error);
        return ExitCode::FAILURE;
    }
    let entered = win32::ticks_now();
    if let Err(error) = win32::set_dpi_awareness() {
        // Only the sharpness of a window depends on it.
        report(&error);
    }
    let aware = win32::ticks_now();
    log::install_panic_hook();

    // `args_os`, not `args`: the latter panics on arguments that are not
    // valid Unicode, and Windows file names may contain such sequences.
    match cli::parse(std::env::args_os().skip(1)) {
        Ok(Command::Run) => match app::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                report(&error);
                // Whoever opened the window from Explorer sees no console.
                win32::window::error_box(&error);
                ExitCode::FAILURE
            }
        },
        Ok(Command::Version) => {
            println!("{}", version_line());
            ExitCode::SUCCESS
        }
        Ok(Command::DevPane(options)) => match dev::run_pane(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                report(&error);
                ExitCode::FAILURE
            }
        },
        Ok(Command::DevGrid(options)) => match dev::run_grid(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                report(&error);
                ExitCode::FAILURE
            }
        },
        Ok(Command::DevWorkspace(options)) => match dev::run_workspace(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                report(&error);
                ExitCode::FAILURE
            }
        },
        Ok(Command::DevEmit(emit)) => match dev::run_emit(emit) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                report(&error);
                ExitCode::FAILURE
            }
        },
        Ok(Command::Help) => {
            print_help();
            ExitCode::SUCCESS
        }
        Ok(Command::DevRender(options)) => {
            let entry = dev::Entry {
                main: entered,
                aware,
            };
            match dev::run(options, entry) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    report(&error);
                    ExitCode::FAILURE
                }
            }
        }
        Err(err) => {
            eprintln!("{EXE_NAME}: {err}. Try '{EXE_NAME} --help'.");
            ExitCode::from(EXIT_USAGE)
        }
    }
}

/// Writes an error to stderr without panicking when stderr is closed.
fn report(message: &str) {
    // Nothing is left to do if stderr itself is gone.
    let _ = writeln!(std::io::stderr(), "{EXE_NAME}: {message}");
}

/// A problem that does not end the program.
fn warn(message: &str) {
    report(&format!("warning: {message}"));
}

fn version_line() -> String {
    format!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"))
}

fn print_help() {
    println!("{}", version_line());
    println!();
    println!("Usage: {EXE_NAME} [OPTION]");
    println!("       without arguments, opens the terminal with one pane");
    println!(
        "       {EXE_NAME} dev render [--device hardware|warp] [--panes 1|8] [--capture PATH]"
    );
    println!("         [--exit-after-first-frame | --run-ms N | --bench N | --bench-row N");
    println!("          | --paced-ms N [--mode full|row] | --self-test]");
    println!("       {EXE_NAME} dev pane --shell PATH [--arg TEXT]... [--type TEXT] [--run-ms N]");
    println!(
        "         [--device hardware|warp] [--until TEXT] [--modal-ms N] [--resize COLSxROWS]"
    );
    println!("         [--capture PATH] [--keys SCRIPT] [--trace-input]");
    println!("         [--clipboard-text TEXT | --clipboard-file PATH]");
    println!("       {EXE_NAME} dev grid --panes 1|2|4|8 [--shell PATH [--arg TEXT]...]");
    println!("         [--device hardware|warp] [--cells COLSxROWS] [--capture PATH]");
    println!("         [--idle-ms N | --load agent --seconds N | --latency --keys N [--flood]");
    println!("          | --fill-scrollback | [--run-ms N] [--keys SCRIPT]]");
    println!("       {EXE_NAME} dev workspace [--tabs N] [--grid COLSxROWS] [--cells COLSxROWS]");
    println!("         [--shell PATH [--arg TEXT]...] [--device hardware|warp] [--capture PATH]");
    println!("         [--idle-ms N | --hidden-load --seconds N [--hidden-flood] | --switch N");
    println!("          | --latency --keys N [--hidden-flood] | [--run-ms N] [--keys SCRIPT]]");
    println!("         [--settings PATH]");
    println!();
    println!("Options:");
    println!("  -V, --version  Print the version and exit");
    println!("  -h, --help     Print this help and exit");
    println!();
    println!("Settings are read from %APPDATA%\\{APP_ID}\\settings.json.");
}
