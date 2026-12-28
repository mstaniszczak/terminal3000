//! Copying dropped files into the folder of a pane's shell, as far as it is
//! decided without a window or a process: whether a folder can be copied into,
//! and every text that is shown about a copy.

use std::path::Path;
use std::time::{Duration, Instant};

use t3k_core::directory::Directory;
use t3k_core::foreground::{Foreground, Remoteness, ShellKind, wsl_at_prompt, wsl_remote};
use t3k_core::transfer::{Phase, Report, Status};

use super::drag::shown;
use crate::frame::chrome::no_copy_sentence;

/// Why files are not copied, as the zone and the messages say it.
pub const BUSY: &str = "a program is running here";
pub const UNSEEN: &str = "it cannot be told what runs here";
pub const NO_FOLDER: &str = "the folder of this shell is not known";
pub const OTHER_DISTRO: &str = "the folder is of another WSL distribution";
pub const UNWRITABLE: &str = "Windows cannot write into the folder of this shell";
pub const UNRESOLVED: &str = "the folder could not be found inside WSL";
pub const COPYING_HERE: &str = "a copy is still running here";

/// Whether a message on a pane that copies says nothing that the progress of
/// the copy does not: that a copy runs there. The next step of the copy takes
/// its place; every other message stays to be read.
pub fn gives_way_to_progress(message: &str) -> bool {
    message == not_copied(COPYING_HERE) || message == no_copy_sentence(COPYING_HERE)
}

/// Longest one question to a WSL distribution may take.
pub const WSL_LIMIT: Duration = Duration::from_secs(5);
/// Longest a drop waits to learn whether its files can be copied: both
/// questions to a distribution and what comes before them, so that a slow one
/// that answers is heard.
pub const COPY_LOOK_WAIT: Duration = WSL_LIMIT.saturating_mul(2).saturating_add(SPARE);
const SPARE: Duration = Duration::from_secs(2);
/// Longest an Enter is kept from a pane after a drop on it that may copy. It
/// covers [`COPY_LOOK_WAIT`] and the planning of a large copy, and ends so that
/// a copy stuck in planning cannot leave the pane deaf to Enter.
pub const ENTER_HOLD: Duration = Duration::from_secs(30);
/// Shown on a pane while a drop on it waits to learn whether it copies.
pub const CHECKING_LINE: &str = "Checking what runs here before anything is copied";
/// Why such a drop is given up.
pub const LOOKED_TOO_LONG: &str =
    "what runs in this pane was not found out in time; drop the files again";
pub const LOOK_FAILED: &str =
    "what runs in this pane is not known: looking at it failed; drop the files again";
/// Why a text with a line end is not pasted while Enter is kept from a pane.
pub const HELD_PASTE: &str = "nothing was pasted: a line end is not sent while dropped files wait";
/// Most files of one copy that are logged each by itself.
const LOGGED_FAILURES: usize = 100;
/// How long a copy runs before its progress is shown.
const QUIET: Duration = Duration::from_secs(1);
/// Least time between two changes of the progress line.
const STEP: Duration = Duration::from_millis(250);

/// The folder files would be copied into, or why they would not be.
pub type CopyLook = Result<Directory, &'static str>;

/// What the list of Windows processes says of a copy into a pane.
#[derive(Debug, PartialEq, Eq)]
pub enum Judged {
    /// The shell is at its prompt here.
    Here(Directory),
    /// What runs has to be asked for inside the distribution `distro`.
    InWsl { folder: Directory, distro: String },
}

/// `idle` says that nothing was started from the pane's shell, `alternate`
/// that the pane shows the alternate screen, which a program that fills it
/// does, `folder` is where the shell last said it is and `distro` the WSL
/// distribution of the pane, if it can be told.
pub fn judge(
    found: Foreground,
    idle: bool,
    alternate: bool,
    folder: Option<&Directory>,
    distro: Option<&str>,
) -> Result<Judged, &'static str> {
    if let Remoteness::Remote(program) = found.remote {
        return Err(program.running_here());
    }
    if alternate {
        return Err(BUSY);
    }
    let distro = if found.shell == ShellKind::Wsl {
        Some(distro.ok_or(UNSEEN)?)
    } else if found.remote == Remoteness::Unknown {
        return Err(UNSEEN);
    } else if !idle {
        return Err(BUSY);
    } else {
        None
    };
    let folder = folder.ok_or(NO_FOLDER)?;
    if folder.to_windows().is_none() {
        return Err(UNWRITABLE);
    }
    let Some(distro) = distro else {
        return Ok(Judged::Here(folder.clone()));
    };
    if let Directory::Wsl { distro: own, .. } = folder
        && !own.eq_ignore_ascii_case(distro)
    {
        return Err(OTHER_DISTRO);
    }
    Ok(Judged::InWsl {
        folder: folder.clone(),
        distro: distro.to_owned(),
    })
}

/// The rest of the decision for a WSL pane. `probe` is what
/// [`wsl_probe`](t3k_core::foreground::wsl_probe) printed; `resolve` gives the
/// path of a folder of the distribution with no link in it, so that what is
/// named to the user is where the files go.
pub fn inside_wsl(
    folder: Directory,
    probe: Option<&str>,
    resolve: impl FnOnce(&str) -> Option<String>,
) -> CopyLook {
    let probe = probe.ok_or(UNSEEN)?;
    match wsl_remote(probe) {
        Remoteness::Remote(program) => return Err(program.running_here()),
        Remoteness::Unknown => return Err(UNSEEN),
        Remoteness::Local => {}
    }
    if !wsl_at_prompt(probe) {
        return Err(BUSY);
    }
    let Directory::Wsl { distro, path } = folder else {
        return Ok(folder);
    };
    let path = resolve(&path)
        .filter(|path| path.starts_with('/') && !path.chars().any(char::is_control))
        .ok_or(UNRESOLVED)?;
    let resolved = Directory::Wsl { distro, path };
    if resolved.to_windows().is_none() {
        return Err(UNWRITABLE);
    }
    Ok(resolved)
}

/// The last name of a folder, or all of a root, as it may be shown.
pub fn folder_name(folder: &Directory) -> String {
    let whole = folder.display();
    let name = match folder {
        Directory::Windows(_) => whole.trim_end_matches('\\').rsplit('\\').next(),
        Directory::Wsl { path, .. } => path.trim_end_matches('/').rsplit('/').next(),
    };
    let name = name.filter(|name| !name.is_empty() && !name.ends_with(':'));
    shown(name.unwrap_or(&whole))
}

/// The question about files that are in the way, longest wording first. Every
/// wording says what Enter does.
pub fn overwrite_question(existing: usize, files: u64, name: &str) -> Vec<String> {
    let noun = if files == 1 { "file" } else { "files" };
    vec![
        format!(
            "Overwrite {existing} of {files} {noun} in {name}? Enter = overwrite, Esc = cancel"
        ),
        format!("Overwrite {existing} of {files} {noun}? Enter = overwrite, Esc = cancel"),
        format!("Overwrite {existing}? Enter = yes, Esc = cancel"),
        "Overwrite? Enter/Esc".to_owned(),
    ]
}

/// The line about a copy that runs; `None` while it asks or has ended.
pub fn progress(status: &Status, name: &str) -> Option<String> {
    if matches!(status.phase, Phase::Asking | Phase::Finished) {
        return None;
    }
    if status.cancelling {
        return Some(match &status.finishing {
            Some(file) => {
                let file = file.file_name().unwrap_or(file.as_os_str());
                let file = shown(&file.to_string_lossy());
                format!("Finishing {file} before the copy to {name} is cancelled")
            }
            None => format!("Cancelling the copy to {name}"),
        });
    }
    Some(match status.phase {
        Phase::Planning => format!("Preparing to copy to {name}"),
        _ => {
            let noun = if status.files == 1 { "file" } else { "files" };
            format!(
                "Copying {} of {} {noun} to {name}",
                status.files_done, status.files
            )
        }
    })
}

/// What is said when a copy has ended.
#[derive(Debug, PartialEq, Eq)]
pub struct Ending {
    /// For the pane.
    pub line: String,
    /// For the error log: everything that was not done for a fault.
    pub faults: Vec<String>,
}

/// `name` is that of the destination and `folder` its full path, both as they
/// may be shown.
pub fn ending(report: &Report, name: &str, folder: &str) -> Ending {
    let mut faults: Vec<String> = report
        .failed
        .iter()
        .take(LOGGED_FAILURES)
        .map(|(path, why)| {
            let path = shown(&path.to_string_lossy());
            format!("copy to {folder}: {path}: {}", shown(why))
        })
        .collect();
    if report.failed.len() > faults.len() {
        faults.push(format!(
            "copy to {folder}: {} failures in all, the first {LOGGED_FAILURES} are logged",
            report.failed.len()
        ));
    }
    if let Some(refused) = &report.refused {
        let why = not_copied(&refused.to_string());
        return Ending {
            faults: vec![format!("copy to {folder}: {why}")],
            line: why,
        };
    }
    let cancelled = if report.cancelled { " cancelled" } else { "" };
    let mut line = format!("Copy to {name}{cancelled}: ");
    let done = report.copied + report.overwritten + report.folders_created;
    if report.cancelled && done == 0 && report.failed.is_empty() {
        line.push_str("nothing was copied");
    } else {
        line.push_str(&format!(
            "copied {}, overwritten {}, skipped {}, failed {}",
            report.copied,
            report.overwritten,
            report.skipped,
            report.failed.len()
        ));
        if report.cancelled && report.cancelled_files > 0 {
            line.push_str(&format!(", not copied {}", report.cancelled_files));
        }
    }
    if let Some((path, why)) = report.failed.first() {
        let path = path.file_name().unwrap_or(path.as_os_str());
        let path = shown(&path.to_string_lossy());
        line.push_str(&format!("; first: {path}: {}", shown(why)));
    }
    Ending { line, faults }
}

/// What is logged of a copy that had not stopped when the program ended. `wsl`
/// says that the destination is in WSL, where files are written under their own
/// names; `finishing` is the file that was being written over, if any.
pub fn left_behind(folder: &str, wsl: bool, finishing: Option<&Path>) -> String {
    let left = if wsl {
        "a file there may be incomplete"
    } else {
        "a temporary .partial file may be left there, or an incomplete file \
         if the drive leads into WSL"
    };
    let file = finishing.map_or_else(String::new, |file| {
        format!(": {}", shown(&file.to_string_lossy()))
    });
    format!("a copy to {folder} had not stopped when the program ended; {left}{file}")
}

/// The message for a drop that was to be copied or pasted as a look would tell,
/// and did neither.
pub fn not_dropped(why: &str) -> String {
    format!("nothing was copied or pasted: {}", shown(why))
}

/// [`not_dropped`] for a drop over what was to be the zone that copies, in a
/// pane that turned out to offer no copy. `pastes` says that another drop there
/// would paste.
pub fn no_copy_after_all(why: &str, pastes: bool) -> String {
    let message = not_dropped(why);
    if pastes {
        format!("{message}; drop the files again to paste their paths")
    } else {
        message
    }
}

/// The message for a drop that copied nothing.
pub fn not_copied(why: &str) -> String {
    format!("nothing was copied: {}", shown(why))
}

/// When the progress line of one copy changes.
#[derive(Debug)]
pub struct Clock {
    started: Instant,
    line: Option<String>,
    changed: Option<Instant>,
    /// When a change that is held back is due.
    due: Option<Instant>,
}

impl Clock {
    pub fn new(now: Instant) -> Self {
        Self {
            started: now,
            line: None,
            changed: None,
            due: Some(now + QUIET),
        }
    }

    /// When [`Clock::update`] is wanted without anything having happened.
    pub fn deadline(&self) -> Option<Instant> {
        self.due
    }

    /// The line that is shown.
    pub fn line(&self) -> Option<&str> {
        self.line.as_deref()
    }

    /// Takes what there is to say now. Returns whether the line that is shown
    /// changed. Nothing is shown at first, and a change waits until the line
    /// has stood for a while; taking the line away does not wait.
    pub fn update(&mut self, now: Instant, text: Option<String>) -> bool {
        self.due = None;
        let Some(text) = text else {
            return self.line.take().is_some();
        };
        let quiet_until = self.started + QUIET;
        if now < quiet_until {
            self.due = Some(quiet_until);
            return false;
        }
        if self.line.as_deref() == Some(text.as_str()) {
            return false;
        }
        if let Some(changed) = self.changed
            && now < changed + STEP
        {
            self.due = Some(changed + STEP);
            return false;
        }
        self.line = Some(text);
        self.changed = Some(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use t3k_core::foreground::Remote;
    use t3k_core::transfer::Refusal;

    use super::*;

    fn windows(path: &str) -> Directory {
        Directory::Windows(PathBuf::from(path))
    }

    fn linux(distro: &str, path: &str) -> Directory {
        Directory::Wsl {
            distro: distro.to_owned(),
            path: path.to_owned(),
        }
    }

    fn found(shell: ShellKind, remote: Remoteness) -> Foreground {
        Foreground { shell, remote }
    }

    #[test]
    fn enter_is_kept_for_longer_than_a_drop_waits_for_its_look() {
        assert!(ENTER_HOLD > COPY_LOOK_WAIT);
    }

    #[test]
    fn a_pane_that_offers_no_copy_after_all_says_what_to_do() {
        assert_eq!(
            no_copy_after_all(BUSY, true),
            "nothing was copied or pasted: a program is running here; \
             drop the files again to paste their paths"
        );
        assert_eq!(
            no_copy_after_all(BUSY, false),
            "nothing was copied or pasted: a program is running here"
        );
    }

    #[test]
    fn only_what_says_that_a_copy_runs_gives_way_to_its_progress() {
        for yes in [
            "nothing was copied: a copy is still running here",
            "No copying here: a copy is still running here",
        ] {
            assert!(gives_way_to_progress(yes), "{yes}");
        }
        for no in [
            "nothing was copied: the files dropped before are still waiting",
            "nothing was pasted: it.txt. No copying here: a copy is still running here",
            "the session that was asked about is not in front any more; drop the files again",
            "paste failed: the pipe is closed",
            "settings.json: 1 problem: x: unknown key, ignored",
        ] {
            assert!(!gives_way_to_progress(no), "{no}");
        }
    }

    #[test]
    fn a_windows_shell_must_be_here_idle_and_in_a_known_folder() {
        let folder = windows(r"C:\work\project-a");
        for shell in [ShellKind::PowerShell, ShellKind::Cmd, ShellKind::Other] {
            let local = found(shell, Remoteness::Local);
            assert_eq!(
                judge(local, true, false, Some(&folder), None),
                Ok(Judged::Here(folder.clone()))
            );
            assert_eq!(judge(local, false, false, Some(&folder), None), Err(BUSY));
            assert_eq!(judge(local, true, false, None, None), Err(NO_FOLDER));
            let unknown = found(shell, Remoteness::Unknown);
            assert_eq!(
                judge(unknown, true, false, Some(&folder), None),
                Err(UNSEEN)
            );
        }
        let git_bash = found(ShellKind::Posix, Remoteness::Unknown);
        assert_eq!(
            judge(git_bash, true, false, Some(&folder), None),
            Err(UNSEEN)
        );
        let ssh = Remote::named("ssh").expect("known");
        for shell in [ShellKind::PowerShell, ShellKind::Wsl] {
            let remote = found(shell, Remoteness::Remote(ssh));
            assert_eq!(
                judge(remote, true, false, Some(&folder), Some("Ubuntu")),
                Err("ssh is running here")
            );
        }
        // A Windows shell may stand in a folder of a distribution.
        let inside = linux("Ubuntu", "/home/x");
        let local = found(ShellKind::PowerShell, Remoteness::Local);
        assert_eq!(
            judge(local, true, false, Some(&inside), None),
            Ok(Judged::Here(inside.clone()))
        );
        let odd = linux("Ubuntu", "/home/a:b");
        assert_eq!(judge(local, true, false, Some(&odd), None), Err(UNWRITABLE));
    }

    #[test]
    fn nothing_is_copied_under_a_program_on_the_alternate_screen() {
        let folder = linux("Ubuntu", "/home/x");
        for shell in [ShellKind::PowerShell, ShellKind::Cmd, ShellKind::Wsl] {
            let found = found(shell, Remoteness::Local);
            let judged = judge(found, true, true, Some(&folder), Some("Ubuntu"));
            assert_eq!(judged, Err(BUSY), "{shell:?}");
        }
    }

    #[test]
    fn a_wsl_pane_needs_its_distribution_and_a_folder_of_it() {
        let wsl = found(ShellKind::Wsl, Remoteness::Unknown);
        let folder = linux("Ubuntu", "/home/x");
        let asked = |folder: Directory| {
            Ok(Judged::InWsl {
                folder,
                distro: "ubuntu".to_owned(),
            })
        };
        assert_eq!(
            judge(wsl, false, false, Some(&folder), Some("ubuntu")),
            asked(folder.clone())
        );
        let drive = windows(r"C:\work");
        assert_eq!(
            judge(wsl, false, false, Some(&drive), Some("ubuntu")),
            asked(drive.clone())
        );
        assert_eq!(judge(wsl, true, false, Some(&folder), None), Err(UNSEEN));
        assert_eq!(
            judge(wsl, true, false, None, Some("Ubuntu")),
            Err(NO_FOLDER)
        );
        assert_eq!(
            judge(wsl, true, false, Some(&folder), Some("Debian")),
            Err(OTHER_DISTRO)
        );
    }

    #[test]
    fn inside_wsl_the_probe_decides_and_links_are_resolved() {
        let folder = linux("Ubuntu", "/home/x/link");
        let to = |path: &'static str| move |_: &str| Some(path.to_owned());
        let at_prompt = Some("fg bash\nok\n");
        assert_eq!(
            inside_wsl(folder.clone(), at_prompt, to("/srv/real")),
            Ok(linux("Ubuntu", "/srv/real"))
        );
        for (probe, why) in [
            (None, UNSEEN),
            (Some(""), UNSEEN),
            (Some("fg sudo\nok\n"), UNSEEN),
            (Some("fg ssh\nok\n"), "ssh is running here"),
            (Some("fg vim\nok\n"), BUSY),
        ] {
            let got = inside_wsl(folder.clone(), probe, to("/srv/real"));
            assert_eq!(got, Err(why), "{probe:?}");
        }
        assert_eq!(
            inside_wsl(folder.clone(), at_prompt, |_| None),
            Err(UNRESOLVED)
        );
        for bad in ["relative", "/a\nb"] {
            let got = inside_wsl(folder.clone(), at_prompt, to(bad));
            assert_eq!(got, Err(UNRESOLVED), "{bad:?}");
        }
        assert_eq!(
            inside_wsl(folder, at_prompt, to("/home/a:b")),
            Err(UNWRITABLE)
        );
        let drive = windows(r"C:\work");
        let got = inside_wsl(drive.clone(), at_prompt, |_| None);
        assert_eq!(got, Ok(drive));
    }

    #[test]
    fn a_folder_is_named_by_its_last_part() {
        for (folder, name) in [
            (windows(r"C:\work\project-a"), "project-a"),
            (windows(r"C:\"), r"C:\"),
            (linux("Ubuntu", "/home/x"), "x"),
            (linux("Ubuntu", "/"), "Ubuntu:/"),
            (linux("Ubuntu", r"/home/a\b"), r"a\b"),
            (windows("C:\\w\\a\u{202e}b"), r"a\u{202e}b"),
        ] {
            assert_eq!(folder_name(&folder), name);
        }
    }

    #[test]
    fn the_question_counts_the_files_and_always_names_the_answers() {
        let all = overwrite_question(3, 12, "project-a");
        assert_eq!(
            all[0],
            "Overwrite 3 of 12 files in project-a? Enter = overwrite, Esc = cancel"
        );
        assert!(all.iter().all(|w| w.contains("Enter") && w.contains("Esc")));
        assert!(all.windows(2).all(|pair| pair[0].len() > pair[1].len()));
        assert!(overwrite_question(1, 1, "a")[0].starts_with("Overwrite 1 of 1 file in a?"));
    }

    #[test]
    fn the_progress_line_says_how_far_the_copy_is() {
        let mut status = Status::default();
        let line = |status: &Status| progress(status, "project-a");
        assert_eq!(
            line(&status).as_deref(),
            Some("Preparing to copy to project-a")
        );
        status.phase = Phase::Copying;
        status.files = 340;
        status.files_done = 120;
        assert_eq!(
            line(&status).as_deref(),
            Some("Copying 120 of 340 files to project-a")
        );
        status.cancelling = true;
        assert_eq!(
            line(&status).as_deref(),
            Some("Cancelling the copy to project-a")
        );
        status.finishing = Some(Arc::from(PathBuf::from("C:\\w\\a\u{202e}b").as_path()));
        assert_eq!(
            line(&status).as_deref(),
            Some(r"Finishing a\u{202e}b before the copy to project-a is cancelled")
        );
        for phase in [Phase::Asking, Phase::Finished] {
            status.phase = phase;
            assert_eq!(line(&status), None);
        }
    }

    #[test]
    fn the_end_is_told_with_its_counts_and_the_first_fault() {
        let mut report = Report {
            copied: 2,
            overwritten: 1,
            ..Report::default()
        };
        let told = |report: &Report| ending(report, "project-a", r"C:\project-a");
        assert_eq!(
            told(&report),
            Ending {
                line: "Copy to project-a: copied 2, overwritten 1, skipped 0, failed 0".to_owned(),
                faults: Vec::new(),
            }
        );
        report.failed = vec![
            (PathBuf::from("C:\\s\\a\u{202e}b"), "no\u{2066}".to_owned()),
            (PathBuf::from(r"C:\s\c"), "full".to_owned()),
        ];
        let end = told(&report);
        assert_eq!(
            end.line,
            "Copy to project-a: copied 2, overwritten 1, skipped 0, failed 2; \
             first: a\\u{202e}b: no\\u{2066}"
        );
        assert_eq!(end.faults.len(), 2);
        assert_eq!(end.faults[1], r"copy to C:\project-a: C:\s\c: full");
        assert!(!end.faults[0].chars().any(t3k_core::disturbs));

        let cancelled = Report {
            cancelled: true,
            cancelled_files: 7,
            ..Report::default()
        };
        assert_eq!(
            told(&cancelled).line,
            "Copy to project-a cancelled: nothing was copied"
        );
        let partly = Report {
            copied: 3,
            ..cancelled
        };
        assert_eq!(
            told(&partly).line,
            "Copy to project-a cancelled: copied 3, overwritten 0, skipped 0, failed 0, \
             not copied 7"
        );
        let refused = Report {
            refused: Some(Refusal::AlreadyThere(PathBuf::from("C:\\p\\a\u{200b}"))),
            ..Report::default()
        };
        let end = told(&refused);
        assert!(
            end.line
                .starts_with("nothing was copied: \"C:\\p\\a\\u{200b}\"")
        );
        assert_eq!(end.faults.len(), 1);
    }

    #[test]
    fn only_the_first_failures_are_logged_one_by_one() {
        let failed = |count| Report {
            failed: (0..count)
                .map(|n| (PathBuf::from(format!(r"C:\s\{n}")), "full".to_owned()))
                .collect(),
            ..Report::default()
        };
        let faults = |count| ending(&failed(count), "a", r"C:\a").faults;
        assert_eq!(faults(100).len(), 100);
        let many = faults(2500);
        assert_eq!(many.len(), 101);
        assert_eq!(
            many[100],
            r"copy to C:\a: 2500 failures in all, the first 100 are logged"
        );
    }

    #[test]
    fn a_copy_left_at_the_end_names_what_may_stay() {
        let windows = left_behind(r"C:\a", false, None);
        assert!(windows.contains(".partial file may be left"), "{windows}");
        let wsl = left_behind("Ubuntu:/a", true, None);
        assert!(wsl.contains("may be incomplete"), "{wsl}");
        assert!(!wsl.contains(".partial"), "{wsl}");
        let file = Path::new("x\u{202e}y");
        let named = left_behind("Ubuntu:/a", true, Some(file));
        assert!(named.ends_with(r": x\u{202e}y"), "{named}");
    }

    #[test]
    fn a_look_at_wsl_has_time_for_both_questions() {
        assert!(COPY_LOOK_WAIT > WSL_LIMIT * 2);
    }

    #[test]
    fn the_progress_line_waits_a_second_and_changes_four_times_a_second() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let text = |t: &str| Some(t.to_owned());
        let mut clock = Clock::new(start);
        assert_eq!(clock.deadline(), Some(at(1000)));
        assert!(!clock.update(at(500), text("1")));
        assert_eq!((clock.line(), clock.deadline()), (None, Some(at(1000))));
        assert!(clock.update(at(1000), text("1")));
        assert_eq!((clock.line(), clock.deadline()), (Some("1"), None));
        assert!(!clock.update(at(1100), text("1")));
        assert_eq!(clock.deadline(), None);
        assert!(!clock.update(at(1100), text("2")));
        assert_eq!(clock.deadline(), Some(at(1250)));
        assert!(clock.update(at(1250), text("2")));
        // Taken away at once, as for a question, and nothing is due then.
        assert!(clock.update(at(1260), None));
        assert!(!clock.update(at(1270), None));
        assert_eq!(clock.deadline(), None);
    }
}
