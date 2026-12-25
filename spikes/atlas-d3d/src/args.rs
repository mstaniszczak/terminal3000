//! Command line parsing. Pure, so it can be tested without a window.

use std::ffi::OsString;
use std::path::PathBuf;

pub const USAGE: &str = "usage: atlas-d3d-spike [--device hardware|warp] [--lean] [--parallel-device] \
     [--blend dual|single] [--capture FILE.png] [--no-tearing] [--trace-modules] [--no-ime] \
     [--exit-after-first-frame | --startup-runs N | --run-ms N | --bench N | --bench-row N \
     | --paced-ms N [--mode full|row] | --self-test]";

/// Upper bound for every number on the command line; keeps the preallocated
/// sample buffers small.
const MAX: u32 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Hardware,
    Warp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blend {
    /// Background pass, then a glyph pass with dual-source blending.
    Dual,
    /// One pass, composed in the pixel shader.
    Single,
}

/// What changes between two frames of a load test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Load {
    Full,
    Row,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Interactive,
    ExitAfterFirstFrame,
    RunMs(u32),
    Bench { frames: u32, load: Load },
    Paced { ms: u32, load: Load },
    SelfTest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub mode: Mode,
    pub device: DeviceKind,
    pub lean: bool,
    pub parallel_device: bool,
    pub blend: Blend,
    pub capture: Option<PathBuf>,
    /// Start the program this many times and let each run print its startup.
    pub startup_runs: Option<u32>,
    /// Set by the startup runner: the time just before the process was created.
    pub t0: Option<u64>,
    pub trace_modules: bool,
    pub no_ime: bool,
    /// Bench without `DXGI_PRESENT_ALLOW_TEARING`.
    pub no_tearing: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: Mode::Interactive,
            device: DeviceKind::Hardware,
            lean: false,
            parallel_device: false,
            blend: Blend::Dual,
            capture: None,
            startup_runs: None,
            t0: None,
            trace_modules: false,
            no_ime: false,
            no_tearing: false,
        }
    }
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Options, String> {
    let mut args = args.into_iter();
    let mut options = Options::default();
    let mut modes = 0;
    let mut load = None;
    while let Some(arg) = args.next() {
        let Some(flag) = arg.to_str() else {
            return Err(format!("unknown argument {arg:?}"));
        };
        let mut set_mode = |options: &mut Options, mode| {
            options.mode = mode;
            modes += 1;
        };
        match flag {
            "--device" => {
                options.device = match word(flag, args.next())?.as_str() {
                    "hardware" => DeviceKind::Hardware,
                    "warp" => DeviceKind::Warp,
                    other => return Err(format!("--device: unknown value {other:?}")),
                }
            }
            "--blend" => {
                options.blend = match word(flag, args.next())?.as_str() {
                    "dual" => Blend::Dual,
                    "single" => Blend::Single,
                    other => return Err(format!("--blend: unknown value {other:?}")),
                }
            }
            "--mode" => {
                load = Some(match word(flag, args.next())?.as_str() {
                    "full" => Load::Full,
                    "row" => Load::Row,
                    other => return Err(format!("--mode: unknown value {other:?}")),
                })
            }
            "--lean" => options.lean = true,
            "--parallel-device" => options.parallel_device = true,
            "--trace-modules" => options.trace_modules = true,
            "--no-ime" => options.no_ime = true,
            "--no-tearing" => options.no_tearing = true,
            "--capture" => {
                let path = args.next().ok_or("--capture needs a path")?;
                options.capture = Some(PathBuf::from(path));
            }
            "--t0" => {
                let value = word(flag, args.next())?;
                options.t0 = Some(value.parse().map_err(|e| format!("--t0: {e}"))?);
            }
            "--startup-runs" => options.startup_runs = Some(number(flag, args.next())?),
            "--exit-after-first-frame" => set_mode(&mut options, Mode::ExitAfterFirstFrame),
            "--self-test" => set_mode(&mut options, Mode::SelfTest),
            "--run-ms" => {
                let ms = number(flag, args.next())?;
                set_mode(&mut options, Mode::RunMs(ms));
            }
            "--bench" => {
                let frames = number(flag, args.next())?;
                let load = Load::Full;
                set_mode(&mut options, Mode::Bench { frames, load });
            }
            "--bench-row" => {
                let frames = number(flag, args.next())?;
                let load = Load::Row;
                set_mode(&mut options, Mode::Bench { frames, load });
            }
            "--paced-ms" => {
                let ms = number(flag, args.next())?;
                let load = Load::Full;
                set_mode(&mut options, Mode::Paced { ms, load });
            }
            _ => return Err(format!("unknown argument {arg:?}")),
        }
    }
    if modes > 1 {
        return Err("more than one mode given".to_owned());
    }
    if let Some(load) = load {
        let Mode::Paced { ms, .. } = options.mode else {
            return Err("--mode only applies to --paced-ms".to_owned());
        };
        options.mode = Mode::Paced { ms, load };
    }
    if options.startup_runs.is_some() && modes != 0 {
        return Err("--startup-runs cannot be combined with a mode".to_owned());
    }
    if let Mode::RunMs(ms) = options.mode
        && ms <= crate::window::IDLE_SETTLE_MS
    {
        return Err(format!(
            "--run-ms must be longer than {} ms",
            crate::window::IDLE_SETTLE_MS
        ));
    }
    Ok(options)
}

fn word(flag: &str, value: Option<OsString>) -> Result<String, String> {
    value
        .ok_or_else(|| format!("{flag} needs a value"))?
        .into_string()
        .map_err(|value| format!("{flag}: not valid Unicode: {value:?}"))
}

fn number(flag: &str, value: Option<OsString>) -> Result<u32, String> {
    let value = word(flag, value)?;
    match value.parse::<u32>() {
        Ok(n) if (1..=MAX).contains(&n) => Ok(n),
        _ => Err(format!("{flag}: expected 1..={MAX}, got {value:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Options, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn parses_modes_and_switches() {
        assert_eq!(run(&[]), Ok(Options::default()));
        let options = run(&["--device", "warp", "--lean", "--bench-row", "500"]).expect("valid");
        assert_eq!(options.device, DeviceKind::Warp);
        assert!(options.lean);
        assert_eq!(
            options.mode,
            Mode::Bench {
                frames: 500,
                load: Load::Row
            }
        );
        // --mode may come before or after --paced-ms.
        for args in [
            ["--paced-ms", "10000", "--mode", "row"],
            ["--mode", "row", "--paced-ms", "10000"],
        ] {
            assert_eq!(
                run(&args).expect("valid").mode,
                Mode::Paced {
                    ms: 10000,
                    load: Load::Row
                }
            );
        }
    }

    #[test]
    fn rejects_bad_input() {
        for args in [
            &["--nope"][..],
            &["--bench"],
            &["--bench", "0"],
            &["--bench", "x"],
            &["--device", "gpu"],
            &["--mode", "row"],
            &["--bench", "1", "--run-ms", "5000"],
            &["--startup-runs", "3", "--self-test"],
            &["--run-ms", "100"],
        ] {
            assert!(run(args).is_err(), "{args:?}");
        }
    }
}
