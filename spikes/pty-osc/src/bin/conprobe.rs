//! Test child for `pty-osc input-probe`: records exactly what a Windows console
//! program receives from ConPTY, and writes given bytes to its output.
//!
//! `conprobe bytes <log>`        VT input on, bytes from stdin copied to the log
//! `conprobe records <log>`      VT input off, one log line per `INPUT_RECORD`
//! `conprobe records-vt <log>`   VT input on, one log line per `INPUT_RECORD`
//! `conprobe emit <log> <hex>..` write each case on a `g` key, log the reply
//!
//! `<log>.ready` appears once the console modes are set. The input modes end on
//! `@@@`; every mode ends after a hard time limit.

use std::fs::File;
use std::io::{self, Read, Write};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Console::{
    DISABLE_NEWLINE_AUTO_RETURN, ENABLE_ECHO_INPUT, ENABLE_EXTENDED_FLAGS, ENABLE_LINE_INPUT,
    ENABLE_MOUSE_INPUT, ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT, ENABLE_QUICK_EDIT_MODE,
    ENABLE_VIRTUAL_TERMINAL_INPUT, ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT,
    FOCUS_EVENT, GetConsoleMode, GetStdHandle, INPUT_RECORD, KEY_EVENT, MOUSE_EVENT,
    ReadConsoleInputW, STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode,
    WINDOW_BUFFER_SIZE_EVENT,
};
use windows_sys::Win32::System::Threading::WaitForSingleObject;

const HARD_LIMIT: Duration = Duration::from_secs(150);
const SENTINEL: &[u8] = b"@@@";
/// Mode sets a real application sends, so that paste, focus and mouse input are
/// not filtered out for lack of a request.
const INPUT_MODE_SETS: &[u8] = b"\x1b[?2004h\x1b[?1004h\x1b[?1000h\x1b[?1006h";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Detached on purpose: it ends with the process.
    let limit = thread::Builder::new().name("limit".to_owned()).spawn(|| {
        thread::sleep(HARD_LIMIT);
        std::process::exit(3);
    });
    if let Err(err) = limit {
        eprintln!("cannot start the time limit thread: {err}");
        return ExitCode::FAILURE;
    }
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("conprobe: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> io::Result<()> {
    let usage = || io::Error::other("usage: conprobe bytes|records|records-vt|emit <log> [hex..]");
    let mode = args.first().ok_or_else(usage)?.as_str();
    let log_path = args.get(1).ok_or_else(usage)?;
    let console = Console::open(mode != "records")?;
    let mut log = File::create(log_path)?;
    let mut out = io::stdout();
    if mode != "emit" {
        out.write_all(INPUT_MODE_SETS)?;
        out.flush()?;
    }
    File::create(format!("{log_path}.ready"))?;
    match mode {
        "bytes" => copy_bytes(&mut log),
        "records" | "records-vt" => dump_records(&console, &mut log),
        "emit" => emit(&console, &mut log, &args[2..]),
        _ => Err(usage()),
    }
}

/// The standard console handles with raw modes; the old modes come back on drop.
/// The handles belong to the process and are not closed here.
struct Console {
    input: HANDLE,
    output: HANDLE,
    old_input: u32,
    old_output: u32,
}

impl Console {
    fn open(vt_input: bool) -> io::Result<Self> {
        let (input, old_input) = std_handle(STD_INPUT_HANDLE)?;
        let (output, old_output) = std_handle(STD_OUTPUT_HANDLE)?;
        let console = Self {
            input,
            output,
            old_input,
            old_output,
        };
        let cooked =
            ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT | ENABLE_QUICK_EDIT_MODE;
        let mut input_mode = (old_input & !(cooked | ENABLE_VIRTUAL_TERMINAL_INPUT))
            | ENABLE_EXTENDED_FLAGS
            | ENABLE_MOUSE_INPUT
            | ENABLE_WINDOW_INPUT;
        if vt_input {
            input_mode |= ENABLE_VIRTUAL_TERMINAL_INPUT;
        }
        set_mode(console.input, input_mode)?;
        set_mode(
            console.output,
            old_output
                | ENABLE_PROCESSED_OUTPUT
                | ENABLE_VIRTUAL_TERMINAL_PROCESSING
                | DISABLE_NEWLINE_AUTO_RETURN,
        )?;
        Ok(console)
    }

    /// The next input record, or `None` if nothing arrives within `timeout`.
    fn read_record(&self, timeout: Duration) -> io::Result<Option<INPUT_RECORD>> {
        let millis = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX - 1);
        // SAFETY: `self.input` is the process's console input handle.
        if unsafe { WaitForSingleObject(self.input, millis) } != WAIT_OBJECT_0 {
            return Ok(None);
        }
        // SAFETY: `INPUT_RECORD` is a plain C struct; all zeroes is a valid value.
        let mut record: INPUT_RECORD = unsafe { std::mem::zeroed() };
        let mut read = 0;
        // SAFETY: room for exactly one record and a valid out pointer.
        if unsafe { ReadConsoleInputW(self.input, &mut record, 1, &mut read) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((read == 1).then_some(record))
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        // A failure here cannot be handled and the console dies with the test.
        let _ = set_mode(self.input, self.old_input);
        let _ = set_mode(self.output, self.old_output);
    }
}

fn std_handle(id: STD_HANDLE) -> io::Result<(HANDLE, u32)> {
    // SAFETY: plain call; the result is checked before use.
    let handle = unsafe { GetStdHandle(id) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let mut mode = 0;
    // SAFETY: a standard handle and a valid out pointer.
    if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((handle, mode))
}

fn set_mode(handle: HANDLE, mode: u32) -> io::Result<()> {
    // SAFETY: a console handle obtained from `GetStdHandle`.
    if unsafe { SetConsoleMode(handle, mode) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Keeps the last few characters to recognise the sentinel.
#[derive(Default)]
struct Tail(Vec<u8>);

impl Tail {
    fn push(&mut self, bytes: &[u8]) -> bool {
        self.0.extend_from_slice(bytes);
        let found = self.0.windows(SENTINEL.len()).any(|w| w == SENTINEL);
        let keep = self.0.len().min(SENTINEL.len() - 1);
        self.0.drain(..self.0.len() - keep);
        found
    }
}

fn copy_bytes(log: &mut File) -> io::Result<()> {
    let mut stdin = io::stdin().lock();
    let mut buf = [0u8; 4096];
    let mut tail = Tail::default();
    loop {
        let n = stdin.read(&mut buf)?;
        if n == 0 {
            return Ok(());
        }
        log.write_all(&buf[..n])?;
        if tail.push(&buf[..n]) {
            return Ok(());
        }
    }
}

fn dump_records(console: &Console, log: &mut File) -> io::Result<()> {
    let mut tail = Tail::default();
    loop {
        let Some(record) = console.read_record(Duration::from_secs(60))? else {
            return Ok(());
        };
        let (line, typed) = describe(&record);
        writeln!(log, "{line}")?;
        if let Some(typed) = typed
            && tail.push(&[typed])
        {
            return Ok(());
        }
    }
}

/// One log line per record, plus the ASCII character of a key press.
fn describe(record: &INPUT_RECORD) -> (String, Option<u8>) {
    match u32::from(record.EventType) {
        KEY_EVENT => {
            // SAFETY: `EventType` says the union holds a key event.
            let key = unsafe { record.Event.KeyEvent };
            // SAFETY: both members of the character union are plain integers.
            let unit = unsafe { key.uChar.UnicodeChar };
            let line = format!(
                "KEY down={} vk=0x{:02X} sc=0x{:02X} ch=U+{unit:04X} state=0x{:04X} rep={}",
                key.bKeyDown,
                key.wVirtualKeyCode,
                key.wVirtualScanCode,
                key.dwControlKeyState,
                key.wRepeatCount
            );
            // Modifier keys carry no character and must not break the sentinel.
            let typed = u8::try_from(unit)
                .ok()
                .filter(|&b| b != 0 && key.bKeyDown != 0);
            (line, typed)
        }
        MOUSE_EVENT => {
            // SAFETY: `EventType` says the union holds a mouse event.
            let mouse = unsafe { record.Event.MouseEvent };
            let line = format!(
                "MOUSE x={} y={} buttons=0x{:X} state=0x{:X} flags=0x{:X}",
                mouse.dwMousePosition.X,
                mouse.dwMousePosition.Y,
                mouse.dwButtonState,
                mouse.dwControlKeyState,
                mouse.dwEventFlags
            );
            (line, None)
        }
        FOCUS_EVENT => {
            // SAFETY: `EventType` says the union holds a focus event.
            let focus = unsafe { record.Event.FocusEvent };
            (format!("FOCUS set={}", focus.bSetFocus), None)
        }
        WINDOW_BUFFER_SIZE_EVENT => ("SIZE".to_owned(), None),
        other => (format!("OTHER type={other}"), None),
    }
}

fn unhex(text: &str) -> io::Result<Vec<u8>> {
    let bad = || io::Error::other(format!("not hex: {text}"));
    if text.len() % 2 != 0 || !text.is_ascii() {
        return Err(bad());
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|_| bad()))
        .collect()
}

/// The character of a key press, if the record is one.
fn pressed(record: &INPUT_RECORD) -> Option<u16> {
    if u32::from(record.EventType) != KEY_EVENT {
        return None;
    }
    // SAFETY: `EventType` says the union holds a key event.
    let key = unsafe { record.Event.KeyEvent };
    // SAFETY: both members of the character union are plain integers.
    let unit = unsafe { key.uChar.UnicodeChar };
    (key.bKeyDown != 0 && unit != 0).then_some(unit)
}

fn emit(console: &Console, log: &mut File, cases: &[String]) -> io::Result<()> {
    let mut out = io::stdout();
    for (index, case) in cases.iter().enumerate() {
        let bytes = unhex(case)?;
        loop {
            match console.read_record(Duration::from_secs(30))? {
                Some(record) if pressed(&record) == Some(u16::from(b'g')) => break,
                Some(_) => {}
                None => return Err(io::Error::other("no go key")),
            }
        }
        write!(out, "<<B{index:02}>>")?;
        out.write_all(&bytes)?;
        write!(out, "<<A{index:02}>>")?;
        out.flush()?;
        // A reply ends after one second of silence.
        let mut reply = Vec::new();
        while let Some(record) = console.read_record(Duration::from_secs(1))? {
            if let Some(unit) = pressed(&record)
                && reply.len() < 4096
            {
                reply.push(unit);
            }
        }
        let hex: String = String::from_utf16_lossy(&reply)
            .bytes()
            .map(|b| format!(" {b:02x}"))
            .collect();
        writeln!(log, "{index:02}{hex}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A modifier key carries no character; counting it as one split the
    /// sentinel, so the record mode never ended by itself.
    #[test]
    fn a_modifier_key_types_nothing() {
        // SAFETY: `INPUT_RECORD` is a plain C struct; all zeroes is a valid value.
        let mut record: INPUT_RECORD = unsafe { std::mem::zeroed() };
        record.EventType = KEY_EVENT as u16;
        record.Event.KeyEvent.bKeyDown = 1;
        assert_eq!(describe(&record).1, None);
    }
}
