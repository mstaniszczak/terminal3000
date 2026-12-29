//! The panic log and the error log. A window program has no stderr anyone sees,
//! so both are appended to files under `%LOCALAPPDATA%`. A panic message can
//! quote data, terminal output included, so only its location and a short
//! prefix of the message are written.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::branding::APP_ID;

const FILE_NAME: &str = "panic.log";
const ERROR_FILE_NAME: &str = "error.log";
/// Longest prefix kept of a panic message, in characters.
const MAX_MESSAGE: usize = 80;
/// Longest error kept, in characters.
const MAX_ERROR: usize = 2000;
/// A log larger than this starts over.
const MAX_LOG_BYTES: u64 = 1 << 20;

/// What the logs go below.
#[cfg(not(test))]
fn local_app_data() -> Option<OsString> {
    std::env::var_os("LOCALAPPDATA")
}

/// In a test build a folder of the temporary directory, so that no unit test writes
/// into the logs of the user.
#[cfg(test)]
fn local_app_data() -> Option<OsString> {
    Some(std::env::temp_dir().join("t3k-test-logs").into_os_string())
}

/// The log directory below the value of `%LOCALAPPDATA%`, if that is usable.
fn directory(local_app_data: Option<OsString>) -> Option<PathBuf> {
    let base = PathBuf::from(local_app_data?);
    base.is_absolute().then(|| base.join(APP_ID).join("logs"))
}

/// At most `limit` characters of `text` on one line.
fn one_line(text: &str, limit: usize) -> String {
    text.chars()
        .take(limit)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// One line describing a panic. The message is cut before anything it quotes:
/// a failed slice of a string quotes the string.
fn entry(message: &str, location: Option<(&str, u32, u32)>) -> String {
    let quoted = message.find(['`', '"', '\'']).unwrap_or(message.len());
    let message = one_line(&message[..quoted], MAX_MESSAGE);
    match location {
        Some((file, line, column)) => format!("panic at {file}:{line}:{column}: {message}\n"),
        None => format!("panic: {message}\n"),
    }
}

fn append(directory: &Path, name: &str, line: &str) -> io::Result<()> {
    std::fs::create_dir_all(directory)?;
    let path = directory.join(name);
    let full = std::fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_LOG_BYTES);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(!full)
        .write(true)
        .truncate(full)
        .open(path)?;
    file.write_all(line.as_bytes())
}

/// Appends an error that the program survived to the error log.
pub fn record(message: &str) {
    if let Some(directory) = directory(local_app_data()) {
        let line = format!("{}\n", one_line(message, MAX_ERROR));
        // Nothing is left to do if the log cannot be written; the caller also
        // shows the problem on screen or on stderr.
        let _ = append(&directory, ERROR_FILE_NAME, &line);
    }
}

/// The panic log, if `%LOCALAPPDATA%` is usable.
pub fn path() -> Option<PathBuf> {
    directory(local_app_data()).map(|directory| directory.join(FILE_NAME))
}

/// What the user is told about a caught panic of `what`. The panic itself is
/// left out, see [`path`].
pub fn panic_notice(what: &str) -> String {
    let log = path().map_or_else(|| "nowhere".to_owned(), |path| path.display().to_string());
    format!("{what} panicked; details should be logged to {log}")
}

/// Logs every panic of every thread, then does what Rust does by default.
pub fn install_panic_hook() {
    let directory = directory(local_app_data());
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("panic without a message");
        let location = info.location().map(|l| (l.file(), l.line(), l.column()));
        if let Some(directory) = &directory {
            // A panic hook has nowhere to report its own failure; the default
            // hook below still writes to stderr when there is one.
            let _ = append(directory, FILE_NAME, &entry(message, location));
        }
        default(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_lives_under_local_app_data() {
        let path = directory(Some(OsString::from(r"C:\base"))).expect("absolute");
        assert_eq!(path, Path::new(r"C:\base").join(APP_ID).join("logs"));
        assert_eq!(directory(None), None);
        // A relative value would put the log into the current directory.
        assert_eq!(directory(Some(OsString::from("base"))), None);
        assert_eq!(directory(Some(OsString::new())), None);
    }

    /// Regression: tests that run the application and meet a problem wrote it
    /// into the error log of the user.
    #[test]
    fn a_test_build_logs_below_the_temporary_directory() {
        let path = path().expect("a path");
        assert!(path.starts_with(std::env::temp_dir()), "{path:?}");
        let users = directory(std::env::var_os("LOCALAPPDATA")).expect("set on Windows");
        assert!(!path.starts_with(&users), "{path:?}");
    }

    #[test]
    fn an_entry_is_one_bounded_line() {
        assert_eq!(
            entry("bad\r\nthing", Some(("src/a.rs", 3, 7))),
            "panic at src/a.rs:3:7: bad  thing\n"
        );
        assert_eq!(entry("x", None), "panic: x\n");
        let long = entry(&"ą".repeat(100_000), None);
        assert_eq!(long.chars().count(), "panic: \n".len() + MAX_MESSAGE);
        assert_eq!(one_line("a\u{1b}[31mb", 4), "a [3");
    }

    /// Regression: a panic message was logged whole, and such a message can
    /// quote terminal text: a failed `expect` prints the error value, and a
    /// failed string slice the character (older toolchains the whole string).
    #[test]
    fn quoted_data_is_left_out_of_the_log() {
        let text = String::from("secret żółć");
        let caught = std::panic::catch_unwind(|| text[..8].len()).expect_err("must panic");
        let message = caught.downcast_ref::<String>().expect("a message");
        let logged = entry(message, Some(("a.rs", 1, 1)));
        assert!(!logged.contains('ż'), "{logged}");
        assert!(
            logged.starts_with("panic at a.rs:1:1: end byte index 8 "),
            "{logged}"
        );
        for quoting in ["got `secret`", "got \"secret\"", "got 's'ecret"] {
            assert_eq!(entry(quoting, None), "panic: got \n");
        }
    }

    #[test]
    fn entries_are_appended_and_a_large_log_starts_over() {
        let directory = std::env::temp_dir().join(format!("t3k-log-test-{}", std::process::id()));
        let path = directory.join(FILE_NAME);
        append(&directory, FILE_NAME, "one\n").expect("write");
        append(&directory, FILE_NAME, "two\n").expect("write");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "one\ntwo\n");
        let big = "x".repeat(MAX_LOG_BYTES as usize + 1);
        append(&directory, FILE_NAME, &big).expect("write");
        append(&directory, FILE_NAME, "new\n").expect("write");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "new\n");
        std::fs::remove_dir_all(&directory).expect("clean up");
    }
}
