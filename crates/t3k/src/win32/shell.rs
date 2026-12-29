//! Opening a file in the user's editor, through the association of its type or
//! in Notepad, and a link in the browser. The path or the link is always handed
//! over as a value of its own, never as part of a command line that something
//! could read again.

use std::io;
use std::marker::PhantomData;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use windows::Win32::Foundation::ERROR_CANCELLED;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

/// Set while a file is being opened.
static OPENING: AtomicBool = AtomicBool::new(false);
/// Set while a link is being opened.
static LINKING: AtomicBool = AtomicBool::new(false);
/// Most characters of a link that a message quotes.
const SHOWN_OF_A_LINK: usize = 100;

/// What the shell is asked to do with a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verb {
    Edit,
    Open,
}

/// Why the shell did not do what it was asked.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Refused {
    /// The user cancelled a prompt, such as the one for elevation.
    ByTheUser,
    Failed(String),
}

impl From<windows::core::Error> for Refused {
    fn from(error: windows::core::Error) -> Self {
        if error.code() == ERROR_CANCELLED.to_hresult() {
            Self::ByTheUser
        } else {
            Self::Failed(error.to_string())
        }
    }
}

/// COM on this thread for as long as the value lives. The shell may start the
/// handler of a file type through COM and asks its caller to have set it up as
/// a single-threaded apartment.
pub(super) struct Com {
    /// Whether this value has a `CoUninitialize` to make.
    owed: bool,
    /// COM is set up per thread, so the value must not leave its own.
    _thread: PhantomData<*const ()>,
}

impl Com {
    pub(super) fn new() -> Self {
        // SAFETY: the reserved argument is null; a successful call is undone by
        // `drop`, on this thread.
        let result =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        // `S_OK` and `S_FALSE` (set up already) both count and have to be
        // undone. `RPC_E_CHANGED_MODE` (the thread has the other kind of
        // apartment) and other failures must not be. The shell is asked either
        // way, and Notepad is there if it cannot.
        Self {
            owed: result.is_ok(),
            _thread: PhantomData,
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.owed {
            // SAFETY: balances the successful call of `new`, on the same
            // thread, which the value cannot leave.
            unsafe { CoUninitialize() };
        }
    }
}

/// Holds a flag for as long as it lives, so that only one holder exists.
struct InFlight<'a>(&'a AtomicBool);

impl<'a> InFlight<'a> {
    fn take(flag: &'a AtomicBool) -> Option<Self> {
        (!flag.swap(true, Ordering::AcqRel)).then(|| Self(flag))
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Opens `path`, the full path of an existing file, in the user's editor and
/// returns at once: the shell may take long, so it is asked on a thread of its
/// own. That thread ends when the shell has answered; nothing waits for it.
///
/// The "edit" action of the file's type is tried first, then "open", then
/// Notepad. If the user cancels a prompt of the shell, nothing else is tried
/// and nothing is reported. `on_failure` is called on that thread, only if all
/// three failed; its text is for the user. An error returned here means nothing
/// was started: the path is not a file, or an earlier call has not finished.
pub fn open_in_editor(
    path: &Path,
    on_failure: impl FnOnce(String) + Send + 'static,
) -> Result<(), String> {
    check_target(path)?;
    let Some(opening) = InFlight::take(&OPENING) else {
        return Err("an editor is still being opened".to_owned());
    };
    let path = path.to_owned();
    let work = move || {
        let _com = Com::new();
        let file = HSTRING::from(path.as_path());
        // The editor must not hold on to the current directory of the terminal.
        let directory = path.parent().map(HSTRING::from);
        open_with(
            &path,
            |verb| shell_execute(verb, &file, directory.as_ref()),
            || start_notepad(&path),
        )
    };
    thread::Builder::new()
        .name("t3k-open-editor".to_owned())
        .spawn(move || run_then_report(opening, work, on_failure))
        .map(drop)
        .map_err(|e| format!("starting the thread that opens the editor failed: {e}"))
}

/// Opens `url`, an `http` or `https` address, in the user's browser and returns
/// at once, as [`open_in_editor`] does for a file. While an earlier link is
/// still being opened another one is not, which `Ok(false)` says. `on_failure`
/// is called on a thread of its own.
pub fn open_link(
    url: &str,
    on_failure: impl FnOnce(String) + Send + 'static,
) -> Result<bool, String> {
    check_link(url)?;
    let Some(opening) = InFlight::take(&LINKING) else {
        return Ok(false);
    };
    let url = url.to_owned();
    let work = move || {
        let _com = Com::new();
        match shell_execute(Verb::Open, &HSTRING::from(url.as_str()), None) {
            Ok(()) | Err(Refused::ByTheUser) => Ok(()),
            Err(Refused::Failed(reason)) => Err(link_failure(&url, &reason)),
        }
    };
    thread::Builder::new()
        .name("t3k-open-link".to_owned())
        .spawn(move || run_then_report(opening, work, on_failure))
        .map(|_| true)
        .map_err(|e| format!("starting the thread that opens the link failed: {e}"))
}

/// The shell runs whatever it is given: only an address of the web may be.
pub fn check_link(url: &str) -> Result<(), String> {
    if t3k_core::is_web_address(url) {
        Ok(())
    } else {
        let start: String = url.chars().take(SHOWN_OF_A_LINK).collect();
        Err(format!("cannot open {start:?}: not a web address"))
    }
}

/// The message about a link the shell did not open. It names the host alone:
/// the rest of an address can hold a secret, and the message is logged.
fn link_failure(url: &str, reason: &str) -> String {
    let rest = url.split_once("://").map_or("", |(_, rest)| rest);
    // A browser takes a backslash there for a slash.
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    let host: String = host.chars().take(SHOWN_OF_A_LINK).collect();
    format!("cannot open the link to {host}: {reason}")
}

/// Does the work while `guard` is held, then reports a failure with the guard
/// let go, so that whoever is told may try again at once.
fn run_then_report<G>(
    guard: G,
    work: impl FnOnce() -> Result<(), String>,
    on_failure: impl FnOnce(String),
) {
    let done = work();
    drop(guard);
    if let Err(error) = done {
        on_failure(error);
    }
}

/// The shell would search for a relative or missing name, and could run what
/// it finds.
fn check_target(path: &Path) -> Result<(), String> {
    if path.is_absolute() && path.is_file() {
        Ok(())
    } else {
        Err(format!(
            "cannot open {}: not the full path of a file",
            path.display()
        ))
    }
}

/// The order of the attempts, apart from the calls that make them.
fn open_with(
    path: &Path,
    mut shell: impl FnMut(Verb) -> Result<(), Refused>,
    notepad: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    // Who cancels wants nothing opened, so that ends it like a success.
    if let Ok(()) | Err(Refused::ByTheUser) = shell(Verb::Edit) {
        return Ok(());
    }
    let reason = match shell(Verb::Open) {
        Ok(()) | Err(Refused::ByTheUser) => return Ok(()),
        Err(Refused::Failed(reason)) => reason,
    };
    notepad().map_err(|error| {
        format!(
            "cannot open {}: the shell: {reason}; Notepad: {error}",
            path.display()
        )
    })
}

/// Asks the shell to apply `verb` to the file or the link.
fn shell_execute(verb: Verb, file: &HSTRING, directory: Option<&HSTRING>) -> Result<(), Refused> {
    let verb = match verb {
        Verb::Edit => w!("edit"),
        Verb::Open => w!("open"),
    };
    let mut request = SHELLEXECUTEINFOW {
        // A structure of some dozen fields: its size fits.
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // The thread ends right after this and has no message loop, so the
        // shell must be done when it returns. A failure comes back here
        // instead of in a box of the shell, so that the next attempt follows.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb,
        lpFile: PCWSTR(file.as_ptr()),
        lpDirectory: directory.map_or(PCWSTR::null(), |text| PCWSTR(text.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        // No owner window, parameters or class.
        ..SHELLEXECUTEINFOW::default()
    };
    // SAFETY: `request` has its size in `cbSize` and lives, writable, for the
    // call. Its pointers are null or lead to NUL-terminated text, a constant,
    // `file` and `directory`, all alive until the function returns. With
    // `SEE_MASK_NOASYNC` none is used after the call, and without
    // `SEE_MASK_NOCLOSEPROCESS` no process handle is handed out to be closed.
    unsafe { ShellExecuteExW(&mut request) }.map_err(Refused::from)
}

/// Starts the Notepad of Windows, by its full path, on the file.
fn start_notepad(path: &Path) -> Result<(), String> {
    let notepad = super::system_directory()?.join("notepad.exe");
    let mut command = Command::new(notepad);
    command
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(directory) = path.parent() {
        command.current_dir(directory);
    }
    command
        .spawn()
        // Dropping the child closes its handle and leaves it running.
        .map(drop)
        .map_err(|e: io::Error| e.to_string())
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::ERROR_NO_ASSOCIATION;
    use windows::Win32::System::Com::COINIT_MULTITHREADED;

    use super::*;

    fn failed(reason: &str) -> Result<(), Refused> {
        Err(Refused::Failed(reason.to_owned()))
    }

    /// Runs the attempts with the given answers and returns the result and the
    /// order of the calls.
    fn attempts(
        edit: Result<(), Refused>,
        open: Result<(), Refused>,
        notepad: Result<(), String>,
    ) -> (Result<(), String>, Vec<&'static str>) {
        let calls = std::cell::RefCell::new(Vec::new());
        let result = open_with(
            Path::new(r"C:\a b\settings.json"),
            |verb| {
                calls.borrow_mut().push(match verb {
                    Verb::Edit => "edit",
                    Verb::Open => "open",
                });
                if verb == Verb::Edit {
                    edit.clone()
                } else {
                    open.clone()
                }
            },
            || {
                calls.borrow_mut().push("notepad");
                notepad
            },
        );
        (result, calls.into_inner())
    }

    #[test]
    fn the_editor_is_tried_before_the_viewer_and_notepad_last() {
        assert_eq!(attempts(Ok(()), Ok(()), Ok(())), (Ok(()), vec!["edit"]));
        assert_eq!(
            attempts(failed("none"), Ok(()), Ok(())),
            (Ok(()), vec!["edit", "open"])
        );
        assert_eq!(
            attempts(failed("none"), failed("none"), Ok(())),
            (Ok(()), vec!["edit", "open", "notepad"])
        );
        let (result, calls) = attempts(
            failed("none"),
            failed("access denied"),
            Err("not found".to_owned()),
        );
        assert_eq!(calls, ["edit", "open", "notepad"]);
        assert_eq!(
            result,
            Err(
                r"cannot open C:\a b\settings.json: the shell: access denied; Notepad: not found"
                    .to_owned()
            )
        );
    }

    #[test]
    fn a_cancelled_prompt_opens_nothing_else() {
        let cancelled = || Err(Refused::ByTheUser);
        assert_eq!(
            attempts(cancelled(), Ok(()), Ok(())),
            (Ok(()), vec!["edit"])
        );
        assert_eq!(
            attempts(failed("none"), cancelled(), Ok(())),
            (Ok(()), vec!["edit", "open"])
        );
    }

    #[test]
    fn only_a_cancel_counts_as_the_users_choice() {
        let error = |code: windows::Win32::Foundation::WIN32_ERROR| {
            Refused::from(windows::core::Error::from_hresult(code.to_hresult()))
        };
        assert_eq!(error(ERROR_CANCELLED), Refused::ByTheUser);
        assert!(matches!(error(ERROR_NO_ASSOCIATION), Refused::Failed(_)));
    }

    #[test]
    fn com_is_undone_only_when_it_was_set_up_here() {
        // Threads of their own: COM belongs to the thread.
        thread::spawn(|| {
            let first = Com::new();
            let second = Com::new();
            assert!(first.owed);
            // Set up already, which counts and is undone too.
            assert!(second.owed);
        })
        .join()
        .expect("an apartment thread");
        thread::spawn(|| {
            // SAFETY: the reserved argument is null; undone below.
            let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            assert!(result.is_ok(), "{result:?}");
            let other = Com::new();
            assert!(!other.owed, "the thread has the other kind");
            drop(other);
            // SAFETY: balances the call above, on the same thread.
            unsafe { CoUninitialize() };
        })
        .join()
        .expect("a multithreaded thread");
    }

    #[test]
    fn only_the_full_path_of_a_file_is_opened() {
        let program = std::env::current_exe().expect("the test program");
        assert_eq!(check_target(&program), Ok(()));
        let directory = program.parent().expect("a directory");
        for bad in [
            directory,
            &directory.join("no-such-file.json"),
            Path::new("settings.json"),
            Path::new(""),
        ] {
            let error = check_target(bad).expect_err("refused");
            assert!(error.starts_with("cannot open "), "{error}");
        }
    }

    /// Only the check: no test calls the opener, which would start what a
    /// broken check let through.
    #[test]
    fn only_an_address_of_the_web_is_opened_as_a_link() {
        for good in [
            crate::branding::PROJECT_URL,
            "http://example.com",
            "HTTPS://example.com/a?b=c#d",
        ] {
            assert_eq!(check_link(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "https://",
            "ftp://example.com",
            "file:///C:/Windows/System32/cmd.exe",
            r"C:\Windows\System32\cmd.exe",
            "ms-settings:display",
            "https://a b",
            "https://example.com/\" --flag",
        ] {
            let error = check_link(bad).expect_err("refused");
            assert!(error.starts_with("cannot open "), "{error}");
        }
    }

    #[test]
    fn the_message_about_a_link_names_the_host_alone() {
        let url = "https://user:secret@example.com:8080/path?token=abc#part";
        assert_eq!(
            link_failure(url, "no browser"),
            "cannot open the link to example.com:8080: no browser"
        );
        assert_eq!(
            link_failure(r"https://example.com\secret?token=abc", "no browser"),
            "cannot open the link to example.com: no browser"
        );
    }

    #[test]
    fn one_opening_at_a_time() {
        let flag = AtomicBool::new(false);
        let first = InFlight::take(&flag).expect("free");
        assert!(InFlight::take(&flag).is_none());
        // Still held after the refused attempt.
        assert!(InFlight::take(&flag).is_none());
        drop(first);
        assert!(InFlight::take(&flag).is_some());
    }

    /// The guard is let go of before the failure is told, so that a retry from
    /// there is not refused.
    #[test]
    fn the_next_opening_is_free_when_a_failure_is_told() {
        let flag = AtomicBool::new(false);
        let guard = InFlight::take(&flag).expect("free");
        let told = std::cell::Cell::new(false);
        run_then_report(
            guard,
            || {
                assert!(InFlight::take(&flag).is_none(), "held during the work");
                Err("no editor".to_owned())
            },
            |error| {
                assert_eq!(error, "no editor");
                assert!(InFlight::take(&flag).is_some(), "free for a retry");
                told.set(true);
            },
        );
        assert!(told.get());
    }
}
