//! `dev emit`: a program that runs inside a pane and writes reproducible
//! output, so that measurements need no other tools. The content depends only
//! on the arguments and the step, never on the clock or on chance.

use std::fmt::Write as _;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use crate::cli::Emit;
use crate::platform::console;

/// Bytes of one line of `flood`, its line end included.
pub const FLOOD_LINE_BYTES: u64 = 48;
/// Lines of `flood` that are written at once.
const FLOOD_BATCH: u64 = 1024;
/// First line of `lines`.
pub const LINES_START: &str = "LINES-START";
/// Last line of `lines`.
pub const LINES_END: &str = "LINES-END";
/// Printed by `echo` once it takes input byte by byte.
pub const ECHO_READY: &str = "ECHO-READY";
/// The line below the status of `agent`.
pub const AGENT_PROMPT: &str = "> ";

/// Time between two steps of `agent`.
pub const AGENT_STEP: Duration = Duration::from_millis(25);
/// The status is redrawn every this many steps: ten times a second.
const STATUS_STEPS: u64 = 4;
/// A burst of text starts every this many steps: every 1.5 seconds.
const BURST_PERIOD: u64 = 60;
/// Pieces of one burst, one a step: they take 200 ms.
const BURST_STEPS: u64 = 8;
const SPINNER: [char; 4] = ['✻', '✽', '✢', '·'];
const SYNC_BEGIN: &str = "\x1b[?2026h";
const SYNC_END: &str = "\x1b[?2026l";
/// Characters of an ordinary piece of a burst, and of the one that wraps.
const PIECE_CHARS: usize = 48;
const LONG_PIECE_CHARS: usize = 130;
const BOX_WIDTH: usize = 40;

const WORDS: [&str; 16] = [
    "the", "pane", "copies", "only", "changed", "rows", "while", "another", "one", "prints",
    "output", "and", "nothing", "waits", "for", "it",
];

/// Appends line `number` of `flood`, exactly [`FLOOD_LINE_BYTES`] long.
pub fn flood_line(number: u64, out: &mut Vec<u8>) {
    // Ten digits: the width stays whatever the number.
    let number = number % 10_000_000_000;
    // Writing into a Vec cannot fail.
    let _ = write!(out, "F{number:010} abcdefghijklmnopqrstuvwxyz 0123456\r\n");
}

/// The number of a line of `flood`, if the text is the start of one.
pub fn flood_line_number(line: &str) -> Option<u64> {
    let digits = line.strip_prefix('F')?.get(..10)?;
    digits.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
    digits.parse().ok()
}

fn flood(bytes: u64, out: &mut impl Write) -> io::Result<()> {
    let lines = bytes.div_ceil(FLOOD_LINE_BYTES);
    let mut batch = Vec::new();
    let mut next = 1;
    while next <= lines {
        batch.clear();
        let end = lines.min(next.saturating_add(FLOOD_BATCH - 1));
        for number in next..=end {
            flood_line(number, &mut batch);
        }
        out.write_all(&batch)?;
        next = end.saturating_add(1);
    }
    write!(out, "FLOOD-END {lines}\r\n")?;
    out.flush()
}

fn lines(count: u32, delay: Duration, out: &mut impl Write) -> io::Result<()> {
    write!(out, "{LINES_START}\r\n")?;
    out.flush()?;
    std::thread::sleep(delay);
    let mut batch = Vec::new();
    for number in 1..=count {
        flood_line(u64::from(number), &mut batch);
        if batch.len() >= 64 * 1024 || number == count {
            out.write_all(&batch)?;
            batch.clear();
        }
    }
    write!(out, "{LINES_END} {count}\r\n")?;
    out.flush()
}

/// `length` characters of words, starting at a place that `seed` decides.
fn sentence(seed: u64, length: usize) -> String {
    let start = (seed % WORDS.len() as u64) as usize;
    let mut text = String::new();
    for word in WORDS.iter().cycle().skip(start) {
        if text.len() >= length {
            break;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(word);
    }
    text.truncate(length);
    text
}

/// The status line at `step`, without a line end.
fn status_line(step: u64) -> String {
    let spinner = SPINNER[(step / STATUS_STEPS % SPINNER.len() as u64) as usize];
    let seconds = step * AGENT_STEP.as_millis() as u64 / 1000;
    let tokens = step * 3;
    format!("{spinner} Working... ({seconds}s, {tokens} tokens)")
}

/// The text of piece `piece` of burst `burst`.
fn burst_piece(burst: u64, piece: u64) -> String {
    let seed = burst * 7 + piece * 3;
    if burst % 3 == 2 && piece == 4 {
        let line = "─".repeat(BOX_WIDTH - 2);
        let inner = sentence(seed, BOX_WIDTH - 4);
        let inner_width = BOX_WIDTH - 4;
        return format!("┌{line}┐\r\n│ {inner:<inner_width$} │\r\n└{line}┘");
    }
    let length = if piece == 6 {
        LONG_PIECE_CHARS
    } else {
        PIECE_CHARS
    };
    let text = sentence(seed, length);
    let bullet = if piece == 0 { "⏺ " } else { "  " };
    match piece % 4 {
        1 => format!("{bullet}\x1b[38;5;{}m{text}\x1b[0m", 33 + burst % 6),
        2 => format!("{bullet}\x1b[38;2;120;200;{}m{text}\x1b[0m", burst % 256),
        3 => format!("{bullet}\x1b[1m{text}\x1b[0m"),
        _ => format!("{bullet}{text}"),
    }
}

/// The first output of `agent`: a clear screen with the status and the prompt
/// below it. The cursor stays at the end of the prompt.
pub fn agent_begin(out: &mut String) {
    let status = status_line(0);
    // Writing into a String cannot fail.
    let _ = write!(
        out,
        "{SYNC_BEGIN}\x1b[2J\x1b[H{status}\r\n{AGENT_PROMPT}{SYNC_END}"
    );
}

/// What `agent` writes at `step`, counted from 1, if anything: a piece of a
/// burst above the status, or the status redrawn in place, each as one
/// synchronized update.
pub fn agent_step(step: u64, out: &mut String) {
    let phase = step % BURST_PERIOD;
    let status = status_line(step);
    // Writing into a String cannot fail.
    if phase < BURST_STEPS {
        let piece = burst_piece(step / BURST_PERIOD, phase);
        // Up to the status, clear from there, write the piece, and the status
        // again below it.
        let _ = write!(
            out,
            "{SYNC_BEGIN}\x1b[1A\r\x1b[J{piece}\r\n{status}\r\n{AGENT_PROMPT}{SYNC_END}"
        );
    } else if step.is_multiple_of(STATUS_STEPS) {
        let _ = write!(
            out,
            "{SYNC_BEGIN}\x1b[1A\r\x1b[2K{status}\r\n\x1b[2K{AGENT_PROMPT}{SYNC_END}"
        );
    }
}

fn agent(length: Duration, out: &mut impl Write) -> io::Result<()> {
    let start = Instant::now();
    let mut text = String::new();
    agent_begin(&mut text);
    let mut step = 0u32;
    while start.elapsed() < length {
        if !text.is_empty() {
            out.write_all(text.as_bytes())?;
            out.flush()?;
            text.clear();
        }
        step = step.saturating_add(1);
        // From the start, so that the pace does not drift.
        let due = start + AGENT_STEP.saturating_mul(step);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        agent_step(u64::from(step), &mut text);
    }
    Ok(())
}

/// Writes every byte back as soon as it arrives, until the input ends.
fn echo(input: &mut impl Read, out: &mut impl Write) -> io::Result<()> {
    write!(out, "\x1b[2J\x1b[H{ECHO_READY}\r\n")?;
    out.flush()?;
    let mut buffer = [0; 256];
    loop {
        let read = match input.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        out.write_all(&buffer[..read])?;
        out.flush()?;
    }
}

pub fn run(emit: Emit) -> Result<(), String> {
    let _output = console::virtual_terminal_output()?;
    // Before the marker of `echo`: from then on keys must not wait for Enter.
    let _input = match emit {
        Emit::Echo => console::raw_input()?,
        _ => None,
    };
    let mut out = io::stdout().lock();
    let result = match emit {
        Emit::Flood { bytes } => flood(bytes, &mut out),
        Emit::Lines {
            count,
            delay_ms,
            hold_ms,
        } => lines(count, Duration::from_millis(u64::from(delay_ms)), &mut out)
            .map(|()| std::thread::sleep(Duration::from_millis(u64::from(hold_ms)))),
        Emit::Agent { seconds } => agent(Duration::from_secs(u64::from(seconds)), &mut out),
        Emit::Echo => echo(&mut io::stdin().lock(), &mut out),
    };
    result.map_err(|e| format!("emitting failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(bytes: Vec<u8>) -> String {
        String::from_utf8(bytes).expect("UTF-8")
    }

    #[test]
    fn flood_writes_whole_numbered_lines_and_a_marker() {
        let mut out = Vec::new();
        flood(FLOOD_LINE_BYTES * 2500 - 1, &mut out).expect("written");
        let out = text(out);
        let lines: Vec<_> = out.split_terminator("\r\n").collect();
        assert_eq!(lines.len(), 2501);
        assert_eq!(lines[2500], "FLOOD-END 2500");
        for (number, line) in (1..).zip(&lines[..2500]) {
            assert_eq!(line.len() as u64 + 2, FLOOD_LINE_BYTES);
            assert_eq!(flood_line_number(line), Some(number));
        }
    }

    #[test]
    fn only_flood_lines_have_a_number() {
        assert_eq!(flood_line_number("F0000000042 abc"), Some(42));
        for line in ["", "F", "F12", "FLOOD-END 3", "F+000000001", " F0000000001"] {
            assert_eq!(flood_line_number(line), None, "{line:?}");
        }
        let mut out = Vec::new();
        flood_line(u64::MAX, &mut out);
        assert_eq!(out.len() as u64, FLOOD_LINE_BYTES);
    }

    #[test]
    fn lines_are_between_two_markers() {
        let mut out = Vec::new();
        lines(3000, Duration::ZERO, &mut out).expect("written");
        let out = text(out);
        let lines: Vec<_> = out.split_terminator("\r\n").collect();
        assert_eq!(lines.len(), 3002);
        assert_eq!(lines[0], LINES_START);
        assert_eq!(flood_line_number(lines[3000]), Some(3000));
        assert_eq!(lines[3001], "LINES-END 3000");
    }

    /// Every write of `agent` is one synchronized update; the status is redrawn
    /// ten times a second and a burst comes every 1.5 seconds.
    #[test]
    fn agent_steps_are_synchronized_updates() {
        let steps: Vec<_> = (1..=BURST_PERIOD * 6)
            .map(|step| {
                let mut out = String::new();
                agent_step(step, &mut out);
                out
            })
            .collect();
        for out in steps.iter().filter(|out| !out.is_empty()) {
            assert!(out.starts_with(SYNC_BEGIN) && out.ends_with(SYNC_END));
            assert_eq!(out.matches(SYNC_BEGIN).count(), 1);
            assert_eq!(out.matches(SYNC_END).count(), 1);
            // Up to the status line and back to the end of the prompt.
            assert!(out.contains("\x1b[1A\r"));
            assert!(out.ends_with(&format!("{AGENT_PROMPT}{SYNC_END}")));
        }
        let period = &steps[BURST_PERIOD as usize - 1..BURST_PERIOD as usize * 2 - 1];
        let bursts = period.iter().filter(|out| out.contains("\x1b[J")).count();
        let redraws = period.iter().filter(|out| out.contains("\x1b[2K")).count();
        // 15 status times in 1.5 s, of which 2 fall into the burst.
        assert_eq!((bursts, redraws), (8, 13));
        let spinners: Vec<_> = (0..5)
            .map(|n| status_line(n * STATUS_STEPS).chars().next())
            .collect();
        assert_eq!(spinners, ['✻', '✽', '✢', '·', '✻'].map(Some));
        assert_eq!(status_line(400), "✻ Working... (10s, 1200 tokens)");
    }

    #[test]
    fn a_burst_is_a_few_hundred_characters_with_wraps_and_boxes() {
        let visible: usize = (0..BURST_STEPS)
            .map(|piece| burst_piece(0, piece).chars().count())
            .sum();
        assert!((400..700).contains(&visible), "{visible}");
        assert!(burst_piece(0, 6).chars().count() > 100);
        let boxed = burst_piece(2, 4);
        let widths: Vec<_> = boxed
            .split("\r\n")
            .map(|line| line.chars().count())
            .collect();
        assert_eq!(widths, [BOX_WIDTH; 3]);
        assert!(boxed.starts_with('┌') && boxed.ends_with('┘'));
        assert_eq!(sentence(0, 9), "the pane ");
    }

    #[test]
    fn echo_writes_back_what_it_reads() {
        let mut out = Vec::new();
        echo(&mut &b"ab\x1b[A"[..], &mut out).expect("echoed");
        assert_eq!(text(out), format!("\x1b[2J\x1b[H{ECHO_READY}\r\nab\x1b[A"));
    }
}
