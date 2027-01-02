//! Hidden commands for tests of how the program is called: what arrives of a
//! command line, and whether a detached start leaves the caller alone.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::os::windows::ffi::OsStrExt;
use std::time::Duration;

use crate::platform::launch;

/// How long the child of `dev detach-test` stays.
const CHILD_MS: u32 = 5000;

/// The arguments as one line of JSON: an array of strings, in ASCII. Arguments
/// that are not valid Unicode keep their UTF-16 units.
fn json(args: &[OsString]) -> String {
    let mut out = String::from("[");
    for (index, arg) in args.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        string(&mut out, arg);
    }
    out.push(']');
    out
}

fn string(out: &mut String, text: &OsStr) {
    out.push('"');
    for unit in text.encode_wide() {
        match char::from_u32(u32::from(unit)) {
            Some(c @ ('"' | '\\')) => out.extend(['\\', c]),
            Some(c @ ' '..='~') => out.push(c),
            // Writing into a `String` cannot fail.
            _ => {
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out.push('"');
}

/// `dev args`.
pub fn run_args(args: &[OsString]) -> Result<(), String> {
    super::print_line(&json(args))
}

/// `dev sleep`.
pub fn run_sleep(ms: u32) {
    std::thread::sleep(Duration::from_millis(u64::from(ms)));
}

/// `dev detach-test`: the id of the child, which outlives this process.
pub fn run_detach_test() -> Result<(), String> {
    let own = std::env::current_exe().map_err(|e| format!("finding the program: {e}"))?;
    let args = ["dev", "sleep", &CHILD_MS.to_string()].map(OsString::from);
    let child = launch::start_detached(&own, &args)?;
    super::print_line(&child.id.to_string())
}

#[cfg(test)]
mod tests {
    use std::os::windows::ffi::OsStringExt;

    use super::*;

    #[test]
    fn arguments_are_printed_as_json_in_ascii() {
        assert_eq!(json(&[]), "[]");
        let args = [
            OsString::from("a b"),
            OsString::from(""),
            OsString::from("q\"\\\n"),
            OsString::from("ż😀"),
            OsString::from_wide(&[0xD800]),
        ];
        assert_eq!(
            json(&args),
            r#"["a b","","q\"\\\u000a","\u017c\ud83d\ude00","\ud800"]"#
        );
    }
}
