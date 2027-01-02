//! Entry point of the terminal: the window with one shell, the version, the
//! help, the user commands and the developer commands.

// `unsafe` lives only at the two FFI boundaries.
#![deny(unsafe_code)]

mod app;
mod branding;
mod cli;
mod dev;
mod frame;
mod hook;
mod log;
mod platform;
#[allow(unsafe_code)]
mod render;
mod transfer;
#[allow(unsafe_code)]
mod win32;

use std::io::Write;
use std::process::ExitCode;

use app::instance::InstanceError;
use branding::{APP_ID, APP_NAME, EXE_NAME};
use cli::Command;
use cli::control::{self, EXIT_USAGE};

fn main() -> ExitCode {
    // Before anything that may write to a console, a log or a window: what a
    // hook runs does nothing of that.
    if std::env::args_os()
        .nth(1)
        .is_some_and(|first| first == hook::COMMAND)
    {
        return hook::run();
    }
    // Before anything can load a DLL from an unexpected place.
    if let Err(error) = platform::restrict_dll_search() {
        report(&error);
        return ExitCode::FAILURE;
    }
    let entered = platform::ticks_now();
    if let Err(error) = platform::set_dpi_awareness() {
        // Only the sharpness of a window depends on it.
        report(&error);
    }
    let aware = platform::ticks_now();
    log::install_panic_hook();

    // `args_os`, not `args`: the latter panics on arguments that are not
    // valid Unicode, and Windows file names may contain such sequences.
    let command = cli::parse(cli::arguments(std::env::args_os().skip(1)));
    // Only the bare start of the application can be unattended.
    let attended = platform::console::attended(matches!(command, Ok(Command::Run { .. })));
    match command {
        Ok(Command::Run { session }) => match app::run(session) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                report(&error);
                // A launcher may hand over handles that lead nowhere.
                log::record(&error);
                // The one message box of the start: commands never show one,
                // see `attended`.
                if !attended {
                    platform::window::error_box(&error);
                }
                ExitCode::FAILURE
            }
        },
        Ok(Command::Control(invocation)) => ExitCode::from(cli::send::run(invocation)),
        Ok(Command::Hooks(options)) => ExitCode::from(cli::hooks::run(options)),
        // Nobody sees its standard streams. Until it is open the command that
        // started it says what became of it; after that it is the user's
        // program like any other.
        Ok(Command::Instance) => match app::run_instance() {
            Ok(()) => ExitCode::SUCCESS,
            Err(InstanceError::Start(error)) => {
                log::record(&error);
                ExitCode::FAILURE
            }
            Err(InstanceError::Running(error)) => {
                log::record(&error);
                platform::window::error_box(&error);
                ExitCode::FAILURE
            }
        },
        Ok(Command::DevArgs(args)) => exit(dev::run_args(&args)),
        Ok(Command::DevSleep { ms }) => {
            dev::run_sleep(ms);
            ExitCode::SUCCESS
        }
        Ok(Command::DevDetachTest) => exit(dev::run_detach_test()),
        Ok(Command::DevFarEnd(args)) => exit(dev::run_far_end(args)),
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
            control::print_failure(&format!("{err}. Try '{EXE_NAME} --help'."));
            ExitCode::from(EXIT_USAGE)
        }
    }
}

fn exit(result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            report(&error);
            ExitCode::FAILURE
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
    println!("       without arguments, opens the terminal with one pane, or a new window");
    println!("       in the terminal that is running");
    println!("       {EXE_NAME} {}", cli::NO_RESTORE);
    println!("       the same, but without a session: the one that the setting");
    println!("       restore_session keeps is not opened, this run saves none, and the");
    println!("       saved one is left as it is");
    println!();
    println!("Commands for the running terminal; open, new-window and new-tab can start it");
    println!("when it is not running, and one started so has no session either:");
    println!("       {EXE_NAME} open --layout NAME|PATH");
    println!("       {EXE_NAME} save-layout NAME|PATH [--window w1] [--force]");
    println!("       {EXE_NAME} new-window [PANE OPTIONS]");
    println!("       {EXE_NAME} new-tab [--window w1] [--tab-name TEXT] [--tab-color COLOUR]");
    println!("         [PANE OPTIONS]");
    println!("       {EXE_NAME} split [--pane p12] [--right|--down|--left|--up] [--size 1-99]");
    println!("         [PANE OPTIONS]");
    println!("       {EXE_NAME} focus --pane p12 | --tab t3 | --window w1 | --jump 1-9");
    println!("       PANE OPTIONS: [--cwd DIR] [--shell PROFILE] [--name TEXT] [--color COLOUR]");
    println!("         [--jump 1-9] [--no-focus] [--run TEXT | --run - | -- PROGRAM ARG...]");
    println!(
        "       COLOUR: {} or '#rrggbb'",
        t3k_core::model::Tint::names().join(", ")
    );
    println!("       --size is the share of the new pane in percent. --run types a line into");
    println!("       the shell ('-' reads it from standard input); -- runs a program instead");
    println!("       of a shell. A layout NAME is kept in %APPDATA%\\{APP_ID}\\layouts.");
    println!();
    println!("The hooks of Claude Code, by which it reports its state to the terminal:");
    println!("       {EXE_NAME} hooks install [--wsl DISTRIBUTION] [--file PATH] [--apply]");
    println!("       {EXE_NAME} hooks uninstall [--wsl DISTRIBUTION] [--file PATH] [--apply]");
    println!("         [--this-program]");
    println!("       Without --apply the change to the settings file of Claude Code is only");
    println!("       shown. --file names another settings file. --this-program takes out only");
    println!("       the hooks that run this copy of the program, under its full path.");
    println!("For the hooks of Claude Code, which give it their input on standard input:");
    println!("       {EXE_NAME} hook");
    println!();
    println!("Developer commands:");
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
    println!("         [--settings PATH [--session PATH]] [--pipe NAME] [--layout PATH]");
    println!("         [--instance bare|started] [--report PATH]");
    println!();
    println!("Options:");
    println!("  -V, --version  Print the version and exit");
    println!("  -h, --help     Print this help and exit");
    println!();
    println!("Settings are read from %APPDATA%\\{APP_ID}\\settings.json.");
}
