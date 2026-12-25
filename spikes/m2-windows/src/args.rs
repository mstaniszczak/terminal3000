//! Command line parsing.

use std::ffi::OsString;
use std::path::PathBuf;

pub const USAGE: &str = "\
usage:
  m2-windows idle --windows 1|2 --devices 1|2 --device hardware|warp
                  [--menu] [--ms 30000] [--client WxH] [--out FILE]
  m2-windows series [--rounds 3] [--ms 30000] [--client WxH] [--out FILE]
  m2-windows close --device hardware|warp [--cycles 10] [--frames 144]
                  [--client WxH] [--out FILE]
  m2-windows menu-size [--out FILE]
  m2-windows interactive [--out results/interactive.jsonl]";

/// Client size at 96 DPI of each measurement window.
pub const DEFAULT_CLIENT: (u32, u32) = (640, 400);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Hardware,
    Warp,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Hardware => "hardware",
            Kind::Warp => "warp",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Idle {
    pub windows: u32,
    pub devices: u32,
    pub device: Kind,
    pub menu: bool,
    pub ms: u32,
    pub client: (u32, u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Idle(Idle),
    Series {
        rounds: u32,
        ms: u32,
        client: (u32, u32),
    },
    Close {
        device: Kind,
        cycles: u32,
        frames: u32,
        client: (u32, u32),
    },
    MenuSize,
    Interactive,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    pub command: Command,
    pub out: Option<PathBuf>,
}

#[derive(Default)]
struct Raw {
    windows: Option<u32>,
    devices: Option<u32>,
    device: Option<Kind>,
    menu: bool,
    ms: Option<u32>,
    client: Option<(u32, u32)>,
    rounds: Option<u32>,
    cycles: Option<u32>,
    frames: Option<u32>,
    out: Option<PathBuf>,
}

fn number(value: &str, name: &str, max: u32) -> Result<u32, String> {
    match value.parse::<u32>() {
        Ok(n) if n >= 1 && n <= max => Ok(n),
        _ => Err(format!("{name} takes a number from 1 to {max}")),
    }
}

fn client(value: &str) -> Result<(u32, u32), String> {
    let (width, height) = value
        .split_once('x')
        .ok_or_else(|| "--client takes WIDTHxHEIGHT".to_owned())?;
    Ok((
        number(width, "--client", 4096)?,
        number(height, "--client", 4096)?,
    ))
}

pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Options, String> {
    let name = args.next().ok_or_else(|| "no command".to_owned())?;
    let name = name.to_string_lossy().into_owned();
    let mut raw = Raw::default();
    while let Some(arg) = args.next() {
        let arg = arg.to_string_lossy().into_owned();
        if arg == "--menu" {
            raw.menu = true;
            continue;
        }
        let value = args
            .next()
            .ok_or_else(|| format!("{arg} is unknown or lacks a value"))?;
        if arg == "--out" {
            raw.out = Some(PathBuf::from(value));
            continue;
        }
        let value = value.to_string_lossy();
        match arg.as_str() {
            "--windows" => raw.windows = Some(number(&value, &arg, 2)?),
            "--devices" => raw.devices = Some(number(&value, &arg, 2)?),
            "--device" => {
                raw.device = Some(match value.as_ref() {
                    "hardware" => Kind::Hardware,
                    "warp" => Kind::Warp,
                    _ => return Err("--device takes hardware or warp".to_owned()),
                });
            }
            "--ms" => raw.ms = Some(number(&value, &arg, 600_000)?),
            "--client" => raw.client = Some(client(&value)?),
            "--rounds" => raw.rounds = Some(number(&value, &arg, 20)?),
            "--cycles" => raw.cycles = Some(number(&value, &arg, 1000)?),
            "--frames" => raw.frames = Some(number(&value, &arg, 100_000)?),
            _ => return Err(format!("unknown option {arg}")),
        }
    }
    let size = raw.client.unwrap_or(DEFAULT_CLIENT);
    let ms = raw.ms.unwrap_or(30_000);
    let command = match name.as_str() {
        "idle" => {
            let windows = raw.windows.unwrap_or(1);
            let devices = raw.devices.unwrap_or(1);
            if devices > windows {
                return Err("--devices cannot exceed --windows".to_owned());
            }
            Command::Idle(Idle {
                windows,
                devices,
                device: raw.device.ok_or("--device is needed")?,
                menu: raw.menu,
                ms,
                client: size,
            })
        }
        "series" => Command::Series {
            rounds: raw.rounds.unwrap_or(3),
            ms,
            client: size,
        },
        "close" => Command::Close {
            device: raw.device.ok_or("--device is needed")?,
            cycles: raw.cycles.unwrap_or(10),
            frames: raw.frames.unwrap_or(144),
            client: size,
        },
        "menu-size" => Command::MenuSize,
        "interactive" => Command::Interactive,
        _ => return Err(format!("unknown command {name}")),
    };
    let out = match (&command, raw.out) {
        (Command::Interactive, None) => Some(PathBuf::from("results/interactive.jsonl")),
        (_, out) => out,
    };
    Ok(Options { command, out })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Options, String> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn reads_an_idle_run() {
        let options = run(&[
            "idle",
            "--windows",
            "2",
            "--devices",
            "2",
            "--device",
            "warp",
            "--menu",
            "--client",
            "300x200",
        ])
        .expect("valid");
        assert_eq!(
            options.command,
            Command::Idle(Idle {
                windows: 2,
                devices: 2,
                device: Kind::Warp,
                menu: true,
                ms: 30_000,
                client: (300, 200),
            })
        );
    }

    #[test]
    fn refuses_bad_input() {
        for args in [
            &["idle"][..],
            &["idle", "--device", "warp", "--devices", "2"],
            &["idle", "--device", "warp", "--windows", "3"],
            &["idle", "--device", "warp", "--ms", "0"],
            &["idle", "--device", "warp", "--client", "300"],
            &["idle", "--device"],
            &["nothing"],
            &[],
        ] {
            assert!(run(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn interactive_has_a_default_result_file() {
        let options = run(&["interactive"]).expect("valid");
        assert_eq!(
            options.out,
            Some(PathBuf::from("results/interactive.jsonl"))
        );
        assert_eq!(run(&["menu-size"]).expect("valid").out, None);
    }
}
