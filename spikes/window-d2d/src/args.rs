//! Command line parsing. Pure, so it can be tested without a window.

use std::ffi::OsString;

pub const USAGE: &str =
    "usage: window-d2d-spike [--exit-after-first-frame | --run-ms N | --bench N]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Interactive,
    ExitAfterFirstFrame,
    RunMs(u32),
    Bench(u32),
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Mode, String> {
    let mut args = args.into_iter();
    let Some(first) = args.next() else {
        return Ok(Mode::Interactive);
    };
    let mode = match first.to_str() {
        Some("--exit-after-first-frame") => Mode::ExitAfterFirstFrame,
        Some("--run-ms") => Mode::RunMs(number("--run-ms", args.next())?),
        Some("--bench") => Mode::Bench(number("--bench", args.next())?),
        _ => return Err(format!("unknown argument {first:?}")),
    };
    match args.next() {
        None => Ok(mode),
        Some(extra) => Err(format!("unexpected argument {extra:?}")),
    }
}

fn number(flag: &str, value: Option<OsString>) -> Result<u32, String> {
    let value = value.ok_or_else(|| format!("{flag} needs a number"))?;
    match value.to_str().and_then(|text| text.parse::<u32>().ok()) {
        // The upper bound keeps the preallocated bench sample buffer small.
        Some(n) if (1..=1_000_000).contains(&n) => Ok(n),
        _ => Err(format!("{flag}: expected 1..=1000000, got {value:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Mode, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn parses_every_mode() {
        assert_eq!(run(&[]), Ok(Mode::Interactive));
        assert_eq!(
            run(&["--exit-after-first-frame"]),
            Ok(Mode::ExitAfterFirstFrame)
        );
        assert_eq!(run(&["--run-ms", "30000"]), Ok(Mode::RunMs(30000)));
        assert_eq!(run(&["--bench", "500"]), Ok(Mode::Bench(500)));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(run(&["--nope"]).is_err());
        assert!(run(&["--bench"]).is_err());
        assert!(run(&["--bench", "0"]).is_err());
        assert!(run(&["--bench", "x"]).is_err());
        assert!(run(&["--bench", "1", "2"]).is_err());
    }
}
