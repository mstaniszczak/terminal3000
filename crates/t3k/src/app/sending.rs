//! Sending dropped files through the session of a pane, as far as it is decided
//! without a window or a process: when it is offered, what is asked, and every
//! text that is shown about a send.

use std::path::Path;
use std::time::{Duration, Instant};

use t3k_core::alacritty_terminal::Term;
use t3k_core::alacritty_terminal::event::EventListener;
use t3k_core::alacritty_terminal::grid::Dimensions;
use t3k_core::alacritty_terminal::index::Column;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::alacritty_terminal::term::cell::Flags;
use t3k_core::foreground::command::may_ask_a_far_daemon;
use t3k_core::transfer::far::{Fault, failure_line, undone};
use t3k_core::transfer::{Phase, Refusal, Report, Status};

use super::closing::cells;
use super::drag::shown;
use super::far_end::FarShell;

/// Why the zone does not send, or why a drop there sent nothing.
pub const SENDING_HERE: &str = "files are being sent through this pane";
pub const NARROW: &str = "the pane is too narrow to send through";
pub const NOT_A_SHELL: &str = "what runs here does not lead to a shell";
pub const NO_PROMPT: &str =
    "there is no prompt where the cursor is; press Enter in the shell and drop the files again";
pub const CHANGED: &str = "the pane changed while the question stood; drop the files again";
pub const ASKED_ELSE: &str = "a question was waiting for an answer";
pub const ENDED: &str = "the shell of the pane has ended";
pub const LOOK_FAILED: &str =
    "what runs in this pane is not known: looking at it failed; drop the files again";
/// Why a pane takes no drop before the files are on their way.
pub const ABOUT_TO_SEND: &str = "files are about to be sent through this pane";
/// Said of a drop that ended a send between its yes and its start.
pub const WERE_ABOUT_TO_SEND: &str =
    "files were about to be sent through this pane, and nothing was sent";
/// How long a pane takes nothing typed after input ended such a send.
pub const TYPE_AHEAD: Duration = Duration::from_secs(1);
/// Said of a paste, or of a drop, while files are sent through the pane.
pub const NOT_PASTED: &str = "nothing was pasted: files are being sent through this pane";
/// Said of a paste that came between the yes and the start, which ends both.
pub const PASTE_ENDS_SEND: &str =
    "nothing was pasted: files were about to be sent through this pane, and nothing was sent";
pub const TOO_NARROW_TO_ASK: &str = "the pane is too narrow to ask where the files go";
/// A drop that was answered with no.
pub const NOTHING: &str = "nothing was sent";

/// On a pane from the drop until the question.
pub const CHECKING_LINE: &str = "Checking the files and what runs here";
/// On a pane while the receiver starts.
pub const ASKING_LINE: &str = "Asking the far shell what it can do";

/// The least width of a pane through which files are sent, in cells.
pub const MIN_COLUMNS: usize = 42;
/// How long a pane must have printed nothing before anything is typed into it.
pub const QUIET: Duration = Duration::from_millis(300);
/// Longest a drop waits for the files and the pane to be looked at.
pub const PREPARE_WAIT: Duration = Duration::from_secs(20);

/// Most cells of the cursor's row that the question quotes, and the fewest of
/// one that is longer: with fewer than the first of those a shorter question is
/// taken instead, and with fewer than the second none is asked.
const QUOTED: usize = 40;
const QUOTED_WELL: usize = 20;
const QUOTED_LEAST: usize = 12;
/// Bytes a second of a send, roughly, by what carries the session.
///
/// Over a network, through each console host: measured with `ssh`.
const WINDOWS_HOST_RATE: u64 = 30 * 1024;
const OPEN_CONSOLE_RATE: u64 = 85 * 1024;
/// Into a container on this machine, through either console host: estimated from
/// one send of 6 MB on the console host of Windows, which took about 35 s, and
/// rounded down so that the time errs on the long side. Nothing was measured
/// with the other console host.
const THIS_MACHINE_RATE: u64 = 170 * 1024;
const KB: u64 = 1024;
const MB: u64 = 1024 * 1024;
/// Most files of one send that are logged each by itself.
const LOGGED_FAILURES: usize = 100;

/// Programs that lead to another shell and whose command lines are not read.
const NOT_OFFERED: [&str; 4] = ["plink", "mosh", "mosh-client", "telnet"];
/// What inside a WSL distribution may lead to another shell, by name.
const LEADS_INSIDE_WSL: [&str; 8] = [
    "ssh", "docker", "podman", "kubectl", "gcloud", "sudo", "su", "doas",
];

/// The name of a program in the output of
/// [`wsl_probe`](t3k_core::foreground::wsl_probe) that may lead to another
/// shell. Whether it does is for the far probe to say, after a drop.
pub fn wsl_leads(probe: &str) -> Option<&'static str> {
    probe
        .lines()
        .filter_map(|line| line.strip_prefix("fg "))
        .find_map(|name| LEADS_INSIDE_WSL.iter().copied().find(|&lead| lead == name))
}

/// Whether the program of a pane reads keys itself, so that typed lines would
/// not reach a shell.
pub fn reads_keys(mode: TermMode) -> bool {
    mode.intersects(TermMode::ALT_SCREEN | TermMode::MOUSE_MODE | TermMode::KITTY_KEYBOARD_PROTOCOL)
        || !mode.contains(TermMode::SHOW_CURSOR)
}

/// Whether files are offered to be sent through a pane in which `program` leads
/// to another shell: the program's name, or why not where that is worth saying;
/// `None` where sending has nothing to do with the pane. `answered` is what the
/// user has said of the shell at the far end.
pub fn offer(
    program: Option<&str>,
    mode: TermMode,
    columns: usize,
    answered: Option<FarShell>,
) -> Option<Result<&str, &'static str>> {
    let program = program.filter(|program| !never_offered(program))?;
    if reads_keys(mode) || matches!(answered, Some(FarShell::PowerShell | FarShell::Cmd)) {
        return None;
    }
    Some(if columns < MIN_COLUMNS {
        Err(NARROW)
    } else {
        Ok(program)
    })
}

/// The text left of the cursor on the cursor's row.
pub fn cursor_row<T: EventListener>(term: &Term<T>) -> String {
    let cursor = term.grid().cursor.point;
    let columns = cursor.column.0.min(term.columns());
    let row = &term.grid()[cursor.line];
    let mut text = String::new();
    for column in 0..columns {
        let cell = &row[Column(column)];
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            continue;
        }
        text.push(cell.c);
        text.extend(cell.zerowidth().into_iter().flatten());
    }
    text
}

/// `row` as the question quotes it, with what could mislead spelled out.
/// `None` for a row with nothing on it.
pub fn quoted(row: &str) -> Option<String> {
    let row = row.trim_end();
    (!row.trim_start().is_empty()).then(|| shown(row))
}

/// `text`, or its end behind `…` where it takes more than `most` cells.
fn end_of(text: &str, most: usize) -> String {
    if cells(text) <= most {
        return text.to_owned();
    }
    let mut start = text.len();
    for (at, _) in text.char_indices().rev() {
        // One cell is for the mark of the cut.
        if cells(&text[at..]) >= most {
            break;
        }
        start = at;
    }
    format!("…{}", &text[start..])
}

fn files_noun(files: u64) -> &'static str {
    if files == 1 { "file" } else { "files" }
}

pub fn size(bytes: u64) -> String {
    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < MB {
        format!("{} KB", bytes / KB)
    } else if bytes < 10 * MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else {
        format!("{} MB", (bytes + MB / 2) / MB)
    }
}

/// Where the shell is that a send goes to, as far as its speed depends on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    /// A container on this machine.
    ThisMachine,
    /// Also where it cannot be told.
    Network,
}

/// What carries a send through `program`, whose command line is `argv`. Only the
/// program that was found is looked at: what leads on from inside a container is
/// not seen. `wsl` counts as a network, for an `ssh` that was typed inside a
/// `wsl` that a Windows shell started is not seen either.
pub fn link(program: &str, argv: Option<&[String]>) -> Link {
    let near = matches!(program, "docker" | "docker-compose" | "podman")
        && argv.is_some_and(|argv| !may_ask_a_far_daemon(argv));
    if near {
        Link::ThisMachine
    } else {
        Link::Network
    }
}

/// How long `bytes` take through the terminal, roughly.
pub fn estimate(bytes: u64, link: Link, open_console: bool) -> String {
    let rate = match link {
        Link::ThisMachine => THIS_MACHINE_RATE,
        Link::Network if open_console => OPEN_CONSOLE_RATE,
        Link::Network => WINDOWS_HOST_RATE,
    };
    let seconds = bytes.div_ceil(rate).max(1);
    if seconds < 60 {
        format!("about {seconds} s")
    } else {
        format!("about {} min", (seconds + 30) / 60)
    }
}

/// The question before anything is sent, for a pane `width` cells wide: the
/// wordings in the order in which they are preferred, each with as much of the
/// end of `row` as it names. `row` is what [`quoted`] gave. `None` if not even
/// the shortest wording can say where the files go.
pub fn question(
    files: u64,
    bytes: u64,
    program: &str,
    row: &str,
    width: usize,
) -> Option<Vec<String>> {
    let noun = files_noun(files);
    let what = format!("Send {files} {noun} ({})", size(bytes));
    let answers = "Enter = send, Esc = cancel";
    let wordings: [&dyn Fn(&str) -> String; 4] = [
        &|row| format!("{what} through {program} to the shell at \"{row}\"? {answers}"),
        &|row| format!("{what} to \"{row}\"? {answers}"),
        &|row| format!("Send {files} {noun} to \"{row}\"? Enter/Esc"),
        &|row| format!("Send to \"{row}\"? Enter/Esc"),
    ];
    let all = cells(row).min(QUOTED);
    let mut preferred: Vec<String> = Vec::new();
    // First every wording with a quote that says enough, then with less.
    let well = all.min(QUOTED_WELL);
    let least = all.min(QUOTED_LEAST);
    for quotes in [(well..=all), (least..=well.saturating_sub(1))] {
        for wording in wordings {
            for most in quotes.clone().rev() {
                let text = wording(&end_of(row, most));
                if preferred.last() != Some(&text) {
                    preferred.push(text);
                }
            }
        }
    }
    // A short row leaves the second round empty.
    let shortest = wordings[3](&end_of(row, least));
    if preferred.last() != Some(&shortest) {
        preferred.push(shortest.clone());
    }
    (cells(&shortest) <= width).then_some(preferred)
}

/// What the command that `suggest` gave is called.
fn command_kind(command: &str) -> &'static str {
    match command.split_whitespace().next() {
        Some("scp") => "an scp command",
        Some("docker") => "a docker cp command",
        Some("podman") => "a podman cp command",
        Some("gcloud") => "a gcloud command",
        _ => "a command",
    }
}

/// The question about much to send, longest wording first. `command` is one
/// that copies the files another way, if there is one.
pub fn large_question(
    bytes: u64,
    link: Link,
    open_console: bool,
    command: Option<&str>,
) -> Vec<String> {
    let size = size(bytes);
    let time = estimate(bytes, link, open_console);
    let slow = format!("{size} through the terminal would take {time}");
    let short = format!("{size} would take {time}");
    let Some(command) = command else {
        return vec![
            format!(
                "{slow}, and no command could be made for this session. \
                 Enter = send, Esc = cancel"
            ),
            format!("{short}. Enter = send, Esc = cancel"),
            format!("Send {size}? Enter = send, Esc = cancel"),
            "Send? Enter/Esc".to_owned(),
        ];
    };
    let kind = command_kind(command);
    vec![
        format!("{slow}. Enter = send, C = copy {kind}, Esc = cancel"),
        format!("{short}. Enter = send, C = copy, Esc = cancel"),
        format!("Send {size}? Enter = send, C = copy, Esc = no"),
        "Send? Enter/C/Esc".to_owned(),
    ]
}

/// The result of a send that was answered with the command instead. What
/// `report` has to say of the send itself stays.
pub fn copied_instead(command: &str, report: &Report) -> String {
    let mut line = format!("{NOTHING}; copied to the clipboard: {}", shown(command));
    if let Some(failure) = failure_line(report) {
        let failure = failure
            .strip_prefix(NOTHING)
            .map_or(failure.as_str(), |rest| rest.trim_start_matches([':', ' ']));
        line.push_str("; ");
        line.push_str(&shown(failure));
    }
    line
}

/// Why nothing is sent where the far program cannot be watched.
pub fn unwatched(program: &str) -> String {
    format!(
        "Windows does not let the terminal watch {program} here, so it could not tell when the \
         session ends"
    )
}

/// Whether files are never sent through `program`, whose command lines are not
/// read.
pub fn never_offered(program: &str) -> bool {
    NOT_OFFERED.contains(&program)
}

/// What the second look at a pane finds, after the yes and before anything is
/// typed.
#[derive(Debug, Clone, Copy)]
pub struct SecondLook<'a> {
    /// The program that leads on is the run that was asked about.
    pub same_run: bool,
    /// The row the question quoted, and the cursor's row now.
    pub asked_row: &'a str,
    pub row: Option<&'a str>,
    pub mode: TermMode,
    pub answered: Instant,
    pub now: Instant,
    /// When the pane last printed, and when something was last written to it.
    pub printed: Option<Instant>,
    pub written: Option<Instant>,
}

impl SecondLook<'_> {
    /// Whether the pane is as it was when the user said yes.
    pub fn unchanged(&self) -> bool {
        let quiet = self
            .printed
            .is_none_or(|at| self.now.saturating_duration_since(at) >= QUIET);
        let untouched = self.written.is_none_or(|at| at < self.answered);
        self.same_run
            && self.row == Some(self.asked_row)
            && !reads_keys(self.mode)
            && quiet
            && untouched
    }
}

/// The message for a send that did not happen.
pub fn not_sent(why: &str) -> String {
    format!("{NOTHING}: {}", shown(why))
}

/// Why the files are refused, in the words of a drop.
pub fn refusal(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Far(Fault::Folder(path)) => format!(
            "\"{}\" is a folder; folders are copied only to a local shell",
            file_name(path)
        ),
        other => other.to_string(),
    }
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    shown(&name.to_string_lossy())
}

/// The last part of a folder of the far end, as it may be shown.
pub fn folder_name(folder: &str) -> String {
    let name = folder.trim_end_matches('/').rsplit('/').next();
    shown(name.filter(|name| !name.is_empty()).unwrap_or(folder))
}

/// The line about a send that runs; `None` while it asks or has ended. `name`
/// is that of the far folder, once it was told, and `files` how many were
/// dropped.
pub fn progress(status: &Status, name: Option<&str>, files: u64) -> Option<String> {
    if matches!(status.phase, Phase::Asking | Phase::Finished) {
        return None;
    }
    if status.cancelling {
        return Some(match name {
            Some(name) => format!("Cancelling the send to {name}"),
            None => "Cancelling the send".to_owned(),
        });
    }
    if status.phase == Phase::Planning {
        return Some(match name {
            Some(_) => format!("Sending {files} {}…", files_noun(files)),
            None => ASKING_LINE.to_owned(),
        });
    }
    let to = name.map_or_else(String::new, |name| format!(" to {name}"));
    let total = size(status.bytes);
    let done = size(status.bytes_done);
    // The unit is said once where both have it.
    let done = total
        .rsplit_once(' ')
        .and_then(|(_, unit)| done.strip_suffix(unit))
        .map_or(done.as_str(), str::trim_end);
    Some(format!(
        "Sending {} of {} {}{to}: {done} of {total}. Ctrl+C = cancel",
        status.files_done,
        status.files,
        files_noun(status.files)
    ))
}

/// What is said when a send has ended.
#[derive(Debug, PartialEq, Eq)]
pub struct Ending {
    /// For the pane.
    pub line: String,
    /// For the error log.
    pub faults: Vec<String>,
}

pub fn ending(report: &Report, name: Option<&str>, program: &str) -> Ending {
    let mut faults: Vec<String> = report
        .failed
        .iter()
        .take(LOGGED_FAILURES)
        .map(|(path, why)| {
            let path = shown(&path.to_string_lossy());
            format!("send through {program}: {path}: {}", shown(why))
        })
        .collect();
    if report.failed.len() > faults.len() {
        faults.push(format!(
            "send through {program}: {} failures in all, the first {LOGGED_FAILURES} are logged",
            report.failed.len()
        ));
    }
    let arrived = report.copied + report.overwritten;
    let failure = failure_line(report).map(|line| shown(&line));
    // Nothing arrived, and the whole send has one thing to say.
    if report.refused.is_some() {
        let line = match &report.refused {
            Some(why @ Refusal::Far(Fault::Folder(_))) => not_sent(&refusal(why)),
            _ => failure.unwrap_or_else(|| NOTHING.to_owned()),
        };
        faults.push(format!("send through {program}: {line}"));
        return Ending { line, faults };
    }
    if let Some(fault) = &report.cut_short {
        faults.push(format!("send through {program}: {fault}"));
    }
    let undone = undone(report);
    // Only where no file may be there is it said that nothing was sent.
    if arrived == 0 && report.skipped == 0 && undone.unsure.is_none() {
        let line = match failure {
            Some(line) if line.starts_with(NOTHING) => line,
            Some(line) => format!("{NOTHING}: {line}"),
            None if report.cancelled => not_sent("the send was cancelled"),
            None => NOTHING.to_owned(),
        };
        return Ending { line, faults };
    }
    let fault = report.cut_short.as_ref().map(ToString::to_string);
    let to = name.map_or_else(String::new, |name| format!(" to {name}"));
    let mut line = match (report.cancelled, &fault) {
        (true, _) => format!("Send{to} cancelled: "),
        (false, Some(fault)) => format!("Send{to} ended: {}; ", shown(fault)),
        (false, None) if name.is_some() => format!("Sent{to} through {program}: "),
        (false, None) => format!("Sent through {program}: "),
    };
    line.push_str(&format!(
        "copied {}, overwritten {}, skipped {}, failed {}",
        report.copied,
        report.overwritten,
        report.skipped,
        undone.failed.len()
    ));
    if undone.not_sent > 0 {
        line.push_str(&format!(", not sent {}", undone.not_sent));
    }
    if let Some(path) = undone.unsure {
        line.push_str(&format!(
            "; \"{}\" may or may not have arrived",
            file_name(path)
        ));
    }
    if let Some((path, why)) = undone.failed.first() {
        line.push_str(&format!("; first: {}: {}", file_name(path), shown(why)));
    }
    // Why it was cancelled badly, and the hint about the far terminal.
    if report.cancelled
        && let Some(fault) = &fault
    {
        line.push_str(&format!("; {}", shown(fault)));
    }
    let hint = failure_line(&Report {
        unconfirmed_end: report.unconfirmed_end,
        ..Report::default()
    });
    if let Some(hint) = hint {
        line.push_str("; ");
        line.push_str(&hint);
    }
    Ending { line, faults }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use t3k_core::foreground::{Process, far_run};

    use super::*;

    const PROMPT: TermMode = TermMode::SHOW_CURSOR;

    #[test]
    fn sending_is_offered_at_a_shell_behind_a_known_program() {
        assert_eq!(offer(Some("ssh"), PROMPT, 80, None), Some(Ok("ssh")));
        assert_eq!(
            offer(Some("ssh"), PROMPT, 42, Some(FarShell::Linux)),
            Some(Ok("ssh"))
        );
        assert_eq!(offer(Some("ssh"), PROMPT, 41, None), Some(Err(NARROW)));
        assert_eq!(offer(None, PROMPT, 80, None), None);
        for program in ["plink", "mosh", "mosh-client", "telnet"] {
            assert_eq!(offer(Some(program), PROMPT, 80, None), None, "{program}");
        }
        for mode in [
            PROMPT | TermMode::ALT_SCREEN,
            PROMPT | TermMode::MOUSE_REPORT_CLICK,
            PROMPT | TermMode::DISAMBIGUATE_ESC_CODES,
            TermMode::empty(),
        ] {
            assert_eq!(offer(Some("ssh"), mode, 80, None), None, "{mode:?}");
        }
        for shell in [FarShell::PowerShell, FarShell::Cmd] {
            assert_eq!(offer(Some("ssh"), PROMPT, 80, Some(shell)), None);
        }
    }

    #[test]
    fn a_probe_of_wsl_names_what_may_lead_on() {
        for (probe, leads) in [
            ("fg ssh\nok\n", Some("ssh")),
            ("fg bash\nfg sudo\nok\n", Some("sudo")),
            ("fg doas\nok\n", Some("doas")),
            ("fg bash\nok\n", None),
            ("fg sshd\nok\n", None),
            ("", None),
        ] {
            assert_eq!(wsl_leads(probe), leads, "{probe:?}");
        }
    }

    #[test]
    fn the_row_is_quoted_with_nothing_hidden_and_cut_from_its_start() {
        assert_eq!(quoted(""), None);
        assert_eq!(quoted("    "), None);
        assert_eq!(quoted("far$ ").as_deref(), Some("far$"));
        assert_eq!(quoted("a\u{202e}b$").as_deref(), Some(r"a\u{202e}b$"));
        assert_eq!(end_of("abcdef", 6), "abcdef");
        assert_eq!(end_of("abcdef", 4), "…def");
        // Two cells for each of these, so that one cell may stay empty.
        assert_eq!(end_of("日本語$", 6), "…本語$");
        assert_eq!(end_of("日本語$", 5), "…語$");
    }

    #[test]
    fn every_wording_says_where_the_files_go_and_names_enter() {
        let row = "deploy@web1:~/app$";
        let first = |width| {
            let all = question(3, 1_258_292, "ssh", row, width).expect("wordings");
            super::super::closing::fitting(&all, width).to_owned()
        };
        assert_eq!(
            first(120),
            "Send 3 files (1.2 MB) through ssh to the shell at \"deploy@web1:~/app$\"? \
             Enter = send, Esc = cancel"
        );
        assert_eq!(
            first(80),
            "Send 3 files (1.2 MB) to \"deploy@web1:~/app$\"? Enter = send, Esc = cancel"
        );
        assert_eq!(
            first(60),
            "Send 3 files to \"deploy@web1:~/app$\"? Enter/Esc"
        );
        assert_eq!(first(42), "Send to \"deploy@web1:~/app$\"? Enter/Esc");
        let wide = "日".repeat(30) + "$";
        for row in [
            "me@box:~$ ".trim_end().to_owned(),
            "u@host:~/a/very/long/way$".chars().take(30).collect(),
            "x".repeat(59) + "$",
            wide,
        ] {
            for width in [42, 48, 60, 80, 120] {
                let all = question(3, 1_258_292, "ssh", &row, width).expect("wordings");
                let text = super::super::closing::fitting(&all, width);
                assert!(cells(text) <= width, "{width}: {text}");
                assert!(text.contains("Enter"), "{width}: {text}");
                let quote = text.split('"').nth(1).expect("a quote");
                let end = quote.trim_start_matches('…');
                assert!(row.ends_with(end), "{width}: {text}");
                let least = cells(&row).min(QUOTED_LEAST);
                // A wide character may leave one cell unused.
                assert!(cells(quote) + 1 >= least, "{width}: {text}");
                assert!(cells(quote) <= QUOTED, "{width}: {text}");
            }
        }
        // A shorter wording with more of the row before a longer one with less.
        let long = "x".repeat(59) + "$";
        let all = question(3, 5, "ssh", &long, 80).expect("wordings");
        let text = super::super::closing::fitting(&all, 80);
        let quote = text.split('"').nth(1).expect("a quote");
        assert!(cells(quote) >= QUOTED_WELL, "{text}");
        assert_eq!(question(3, 5, "ssh", &long, 32), None);
        assert!(question(3, 5, "ssh", &long, 33).is_some());
        assert!(
            question(1, 5, "su", "$", 80).expect("wordings")[0].starts_with("Send 1 file (5 B)")
        );
    }

    #[test]
    fn nothing_is_typed_into_a_pane_that_is_not_as_it_was() {
        let answered = Instant::now();
        let at = |ms| answered + Duration::from_millis(ms);
        let same = SecondLook {
            same_run: true,
            asked_row: "far$",
            row: Some("far$"),
            mode: PROMPT,
            answered,
            now: at(400),
            printed: Some(at(100)),
            written: answered.checked_sub(Duration::from_millis(1)),
        };
        assert!(same.unchanged());
        assert!(
            SecondLook {
                printed: None,
                written: None,
                ..same
            }
            .unchanged()
        );
        for changed in [
            SecondLook {
                same_run: false,
                ..same
            },
            SecondLook {
                row: Some("far$ x"),
                ..same
            },
            SecondLook { row: None, ..same },
            SecondLook {
                mode: PROMPT | TermMode::ALT_SCREEN,
                ..same
            },
            SecondLook {
                printed: Some(at(101)),
                ..same
            },
            SecondLook {
                written: Some(answered),
                ..same
            },
            SecondLook {
                written: Some(at(1)),
                ..same
            },
        ] {
            assert!(!changed.unchanged(), "{changed:?}");
        }
    }

    #[test]
    fn a_command_is_shown_spelled_out_and_the_report_is_kept() {
        let report = Report {
            unconfirmed_end: true,
            ..Report::default()
        };
        let line = copied_instead("scp a\u{202e}b h:~", &report);
        assert!(
            line.starts_with(r"nothing was sent; copied to the clipboard: scp a\u{202e}b h:~; "),
            "{line}"
        );
        assert!(line.contains("stty sane"), "{line}");
    }

    #[test]
    fn a_large_send_says_how_long_and_offers_a_command_where_there_is_one() {
        let bytes = 48 * MB;
        let far = Link::Network;
        assert_eq!(
            large_question(bytes, far, false, Some("scp a b:~"))[0],
            "48 MB through the terminal would take about 27 min. \
             Enter = send, C = copy an scp command, Esc = cancel"
        );
        for (command, kind) in [
            ("docker cp a c:/", "copy a docker cp command,"),
            ("gcloud compute scp a b:", "copy a gcloud command,"),
        ] {
            assert!(large_question(bytes, far, false, Some(command))[0].contains(kind));
        }
        assert_eq!(
            large_question(bytes, far, false, None)[0],
            "48 MB through the terminal would take about 27 min, and no command could be made \
             for this session. Enter = send, Esc = cancel"
        );
        assert_eq!(estimate(6 * MB, far, true), "about 1 min");
        assert_eq!(estimate(3 * MB, far, true), "about 37 s");
        for wordings in [
            large_question(bytes, far, false, None),
            large_question(bytes, far, false, Some("scp a b:~")),
        ] {
            assert!(
                wordings
                    .windows(2)
                    .all(|pair| pair[0].len() > pair[1].len())
            );
        }
    }

    fn argv(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn a_container_on_this_machine_takes_less_time() {
        let network = ("about 3 min", "about 1 min");
        let local = ("about 37 s", "about 37 s");
        for (program, line, (windows, open)) in [
            ("ssh", "ssh web1", network),
            ("docker", "docker exec -it web sh", local),
            ("docker", "docker run -it -c 512 ubuntu", local),
            ("docker-compose", "docker-compose exec web sh", local),
            ("podman", "podman exec -it web sh", local),
            ("wsl", "wsl", network),
            ("kubectl", "kubectl exec -it p -- sh", network),
            ("gcloud", "gcloud compute ssh vm", network),
            // Anything else, also `sudo` inside WSL, which may run `ssh`.
            ("sudo", "sudo ssh web1", network),
            ("unknown", "unknown", network),
            // A daemon that is named may be on another machine.
            ("docker", "docker -H ssh://web1 exec -it web sh", network),
            ("podman", "podman --remote exec -it web sh", network),
        ] {
            let link = link(program, Some(&argv(line)));
            assert_eq!(estimate(6 * MB, link, false), windows, "{line}");
            assert_eq!(estimate(6 * MB, link, true), open, "{line}");
        }
        // Without its command line the daemon of a container is not known.
        assert_eq!(link("docker", None), Link::Network);
    }

    /// The program found in a pane and the link of a send from there, where
    /// each of `chain`, a name and a command line, started the next one.
    fn found_in(chain: &[(&str, &str)]) -> (String, Link) {
        let list: Vec<Process> = (1..)
            .zip(chain)
            .map(|(id, (name, _))| Process {
                id,
                parent: id - 1,
                name: (*name).to_owned(),
                created: u64::from(id),
            })
            .collect();
        let line = |id: u32| argv(chain[id as usize - 1].1);
        let far = far_run(&list, 1, |run| Some(line(run.id))).expect("a program that leads on");
        let program = far.program.to_string();
        let link = link(&program, Some(&line(far.run.id)));
        (program, link)
    }

    #[test]
    fn a_chain_through_ssh_goes_at_the_network_rate() {
        let shell = ("powershell.exe", "powershell");
        // A `docker exec` typed on the far machine is no process here.
        assert_eq!(
            found_in(&[shell, ("ssh.exe", "ssh web1")]),
            ("ssh".to_owned(), Link::Network)
        );
        // A local `docker` that reaches its daemon through an `ssh` of its own.
        assert_eq!(
            found_in(&[
                shell,
                ("docker.exe", "docker -H ssh://web1 exec -it web sh"),
                ("ssh.exe", "ssh -- web1 docker system dial-stdio"),
            ]),
            ("docker".to_owned(), Link::Network)
        );
    }

    #[test]
    fn wsl_goes_at_the_network_rate_for_it_may_hide_an_ssh() {
        // What was typed inside, `ssh web1` for one, is no process of Windows.
        assert_eq!(
            found_in(&[("powershell.exe", "powershell"), ("wsl.exe", "wsl")]),
            ("wsl".to_owned(), Link::Network)
        );
    }

    #[test]
    fn the_second_question_names_the_time_of_the_link() {
        let first = |program, line| {
            let link = link(program, Some(&argv(line)));
            large_question(6 * MB, link, false, Some("docker cp a c:/"))[0].clone()
        };
        assert_eq!(
            first("docker", "docker exec -it web sh"),
            "6.0 MB through the terminal would take about 37 s. \
             Enter = send, C = copy a docker cp command, Esc = cancel"
        );
        assert_eq!(
            first("ssh", "ssh web1"),
            "6.0 MB through the terminal would take about 3 min. \
             Enter = send, C = copy a docker cp command, Esc = cancel"
        );
    }

    #[test]
    fn the_progress_line_follows_the_engine() {
        let mut status = Status::default();
        let line = |status: &Status, name| progress(status, name, 3);
        assert_eq!(line(&status, None).as_deref(), Some(ASKING_LINE));
        assert_eq!(
            line(&status, Some("app")).as_deref(),
            Some("Sending 3 files…")
        );
        status.phase = Phase::Copying;
        status.files = 3;
        status.files_done = 2;
        status.bytes = 3_565_158;
        status.bytes_done = 1_258_292;
        assert_eq!(
            line(&status, Some("app")).as_deref(),
            Some("Sending 2 of 3 files to app: 1.2 of 3.4 MB. Ctrl+C = cancel")
        );
        status.bytes_done = 12;
        assert_eq!(
            line(&status, None).as_deref(),
            Some("Sending 2 of 3 files: 12 B of 3.4 MB. Ctrl+C = cancel")
        );
        status.cancelling = true;
        assert_eq!(
            line(&status, Some("app")).as_deref(),
            Some("Cancelling the send to app")
        );
        status.phase = Phase::Asking;
        assert_eq!(line(&status, None), None);
    }

    #[test]
    fn the_end_is_told_with_counts_or_with_why_nothing_arrived() {
        let done = Report {
            copied: 2,
            overwritten: 1,
            ..Report::default()
        };
        assert_eq!(
            ending(&done, Some("app"), "ssh").line,
            "Sent to app through ssh: copied 2, overwritten 1, skipped 0, failed 0"
        );
        let unsure = Report {
            unconfirmed_end: true,
            ..done.clone()
        };
        let line = ending(&unsure, None, "ssh").line;
        assert!(line.starts_with("Sent through ssh: copied 2"), "{line}");
        assert!(line.contains("stty sane"), "{line}");
        let cancelled = Report {
            copied: 1,
            cancelled: true,
            cancelled_files: 2,
            ..Report::default()
        };
        assert_eq!(
            ending(&cancelled, Some("app"), "ssh").line,
            "Send to app cancelled: copied 1, overwritten 0, skipped 0, failed 0, not sent 2"
        );
        let nothing = Report {
            cancelled: true,
            cancelled_files: 2,
            ..Report::default()
        };
        assert_eq!(
            ending(&nothing, None, "ssh").line,
            "nothing was sent: the send was cancelled"
        );
        let cut = Report {
            cut_short: Some(Fault::SessionEnded),
            ..Report::default()
        };
        assert_eq!(
            ending(&cut, None, "ssh").line,
            "nothing was sent: the session ended"
        );
        let unsure = Report {
            cut_short: Some(Fault::Silent),
            failed: vec![
                (
                    PathBuf::from(r"C:\s\big.bin"),
                    "the far end stopped answering; it may or may not have arrived".to_owned(),
                ),
                (
                    PathBuf::from(r"C:\s\b"),
                    "the far end stopped answering".to_owned(),
                ),
            ],
            ..Report::default()
        };
        assert_eq!(
            ending(&unsure, Some("app"), "ssh").line,
            "Send to app ended: the far end stopped answering; copied 0, overwritten 0, \
             skipped 0, failed 0, not sent 1; \"big.bin\" may or may not have arrived"
        );
        let given_up = Report {
            cancelled: true,
            failed: vec![(
                PathBuf::from(r"C:\s\a"),
                "it may or may not have arrived".to_owned(),
            )],
            ..Report::default()
        };
        assert_eq!(
            ending(&given_up, None, "ssh").line,
            "Send cancelled: copied 0, overwritten 0, skipped 0, failed 0; \
             \"a\" may or may not have arrived"
        );
        let silent = Report {
            refused: Some(Refusal::Far(Fault::NoAnswer)),
            ..Report::default()
        };
        let line = ending(&silent, None, "ssh").line;
        assert!(
            line.starts_with("nothing was sent: no answer came"),
            "{line}"
        );
        let failed = Report {
            copied: 1,
            failed: vec![(PathBuf::from(r"C:\s\b"), "full".to_owned())],
            ..Report::default()
        };
        let end = ending(&failed, Some("app"), "ssh");
        assert!(
            end.line.ends_with("failed 1; first: b: full"),
            "{}",
            end.line
        );
        assert_eq!(end.faults, [r"send through ssh: C:\s\b: full"]);
    }

    #[test]
    fn a_folder_is_refused_in_the_words_of_a_drop() {
        let folder = Refusal::Far(Fault::Folder(PathBuf::from(r"C:\work\photos")));
        assert_eq!(
            not_sent(&refusal(&folder)),
            "nothing was sent: \"photos\" is a folder; folders are copied only to a local shell"
        );
        assert_eq!(folder_name("/home/me/app/"), "app");
        assert_eq!(folder_name("~"), "~");
        assert_eq!(folder_name("/"), "/");
    }
}
