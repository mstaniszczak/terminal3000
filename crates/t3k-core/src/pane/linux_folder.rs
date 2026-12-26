//! Looking inside a distribution for a folder which a shell must not be started
//! without: `wsl.exe --cd` to a folder that is not there, or may not be entered,
//! prints an error and starts the shell in `/`, where it would run what was
//! typed for the folder.
//!
//! The distribution is asked through the `wsl.exe`
//! of the shell, with the options of the shell's own command line, so that the
//! same distribution and user answer. What is run is `test`, with `--exec`: no
//! shell reads the path. Runs on the pane thread, with one limit for all the
//! questions of a start, [`LIMIT`].

use std::io::{self, Read};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::ShellCommand;
use crate::cmdline::{quote_argument, wsl_options};

/// How long `wsl.exe` has to answer. A virtual machine that is not running yet
/// takes some seconds, which the start of the shell would spend as well.
const LIMIT: Duration = Duration::from_secs(30);
/// Most bytes kept of what `wsl.exe` printed.
const OUTPUT_CAP: u64 = 4096;
/// Longest part shown of it, in characters.
const MAX_REASON: usize = 160;
/// How often the process is looked at while it prints nothing.
const STEP: Duration = Duration::from_millis(10);
/// How long the output of a process that has ended is waited for.
const GRACE: Duration = Duration::from_millis(500);
/// The process creation flag that keeps a console program without a window.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What is asked about a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Question {
    /// Whether it is a folder that can be entered.
    Enterable,
    /// Whether it is a folder.
    Folder,
    /// Whether anything has that name.
    Anything,
    /// Whether `/` is a folder, which it is in every distribution: a no says
    /// that the other noes are worth nothing.
    Root,
}

/// The arguments of the `wsl.exe` of `shell` that ask `question` about
/// `folder`, a path from `/`, as they stand on the command line. A successful
/// exit is a yes.
fn command_line(shell: &ShellCommand, question: Question, folder: &str) -> Vec<String> {
    let mut args = Vec::with_capacity(8);
    for (_, name, value) in wsl_options(&shell.args) {
        // Where the shell starts and how it is run says nothing about who
        // answers.
        if matches!(name, "~" | "--cd" | "--shell-type") {
            continue;
        }
        args.push(name.to_owned());
        args.extend(value.map(|value| quote_argument(value)));
    }
    let (test, suffix) = match question {
        // A name is looked up in a folder only by who may enter it.
        Question::Enterable => ("-d", "/."),
        Question::Folder | Question::Root => ("-d", ""),
        Question::Anything => ("-e", ""),
    };
    let folder = if question == Question::Root {
        "/"
    } else {
        folder
    };
    args.extend(["--exec", "test", test].map(str::to_owned));
    // Quoted whatever it holds, so that nothing rests on which white space
    // `wsl.exe` splits at. The folder has neither a quote nor a backslash, see
    // [`crate::start::place_linux`].
    args.push(format!("\"{folder}{suffix}\""));
    args
}

/// What `wsl.exe` answered. `test` prints nothing, while `wsl.exe` says on its
/// standard output why it could not run it.
fn answer(code: Option<i32>, output: &[u8]) -> Result<bool, String> {
    match code {
        Some(0) if output.is_empty() => Ok(true),
        Some(1) if output.is_empty() => Ok(false),
        _ => Err(said(output).unwrap_or_else(|| match code {
            Some(code) => format!("wsl.exe ended with code {code}"),
            None => "wsl.exe ended without a code".to_owned(),
        })),
    }
}

/// The first line that was printed, as it may be shown. `wsl.exe` writes
/// UTF-16 unless it is told otherwise.
fn said(output: &[u8]) -> Option<String> {
    let text = if output.contains(&0) {
        let units: Vec<u16> = output
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(output).into_owned()
    };
    text.lines()
        .map(|line| line.trim_start_matches('\u{feff}').trim())
        .find(|line| !line.is_empty())
        .map(|line| {
            line.chars()
                .take(MAX_REASON)
                .map(|c| if c.is_control() { '?' } else { c })
                .collect()
        })
}

/// Whether the folder, shown as `shown`, can be started in, by what `ask`
/// answers. The further questions, asked after a no only, tell why.
fn judge(shown: &str, mut ask: impl FnMut(Question) -> Result<bool, String>) -> Result<(), String> {
    let mut ask = |question| {
        ask(question).map_err(|why| format!("the folder {shown} cannot be checked: {why}"))
    };
    if ask(Question::Enterable)? {
        Ok(())
    } else if ask(Question::Folder)? {
        Err(format!("the folder {shown} cannot be entered"))
    } else if ask(Question::Anything)? {
        Err(format!("{shown} is not a folder"))
    } else if ask(Question::Root)? {
        // `test` says the same of a name behind a folder that the user may not
        // search.
        Err(format!(
            "the folder {shown} does not exist or cannot be reached"
        ))
    } else {
        // Such as a distribution without `test`, which `wsl.exe` answers with
        // the code of a no and nothing on its standard output.
        Err(format!(
            "the folder {shown} cannot be checked: `test` finds nothing in the distribution"
        ))
    }
}

/// Fails, with the problem as a sentence, unless the `wsl.exe` of `shell` says
/// that `folder`, a path from `/`, is a folder that can be entered.
pub(super) fn require(shell: &ShellCommand, folder: &str, shown: &str) -> Result<(), String> {
    require_with(shell, folder, shown, run)
}

/// [`require`] with what runs a command until a deadline.
fn require_with(
    shell: &ShellCommand,
    folder: &str,
    shown: &str,
    mut run: impl FnMut(Command, Instant) -> Result<(Option<i32>, Vec<u8>), String>,
) -> Result<(), String> {
    // One for all the questions.
    let deadline = Instant::now() + LIMIT;
    judge(shown, |question| {
        let mut command = Command::new(&shell.program);
        for arg in command_line(shell, question, folder) {
            command.raw_arg(arg);
        }
        let (code, output) = run(command, deadline)?;
        answer(code, &output)
    })
}

/// What takes the creation flags of a process: [`Command`], whose flags cannot
/// be read back, or what stands for it in a test.
trait CreationFlags {
    fn set_creation_flags(&mut self, flags: u32);
}

impl CreationFlags for Command {
    fn set_creation_flags(&mut self, flags: u32) {
        self.creation_flags(flags);
    }
}

fn without_window(command: &mut impl CreationFlags) {
    command.set_creation_flags(CREATE_NO_WINDOW);
}

fn cannot_run(err: io::Error) -> String {
    format!("wsl.exe could not be run: {err}")
}

/// Starts `command` without a window, with its output to be read.
fn start(command: &mut Command) -> Result<Child, String> {
    without_window(command);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(cannot_run)
}

/// Runs `command` without a window until it ends or `deadline` passes, when it
/// is killed. Returns its exit code and what it printed.
fn run(mut command: Command, deadline: Instant) -> Result<(Option<i32>, Vec<u8>), String> {
    finish(&mut start(&mut command)?, deadline)
}

/// [`run`] for a child that was started by [`start`].
fn finish(child: &mut Child, deadline: Instant) -> Result<(Option<i32>, Vec<u8>), String> {
    let Some(mut stdout) = child.stdout.take() else {
        end(child);
        return Err("wsl.exe could not be run: it has no output".to_owned());
    };
    // Read on a thread of its own, so that the limit holds for a process that
    // prints nothing and does not end. The thread ends with the pipe, which is
    // when the last process that holds its other end has ended. After the limit
    // only `wsl.exe` itself is killed: should something it started keep the end
    // open, the thread stays blocked in its read, with the handle of the pipe
    // and at most `OUTPUT_CAP` bytes, until that process ends. This is accepted:
    // nothing waits for the thread, there is at most one for each start that
    // timed out, and a read of a pipe cannot be given up without unsafe code.
    let (sender, receiver) = mpsc::sync_channel(1);
    let reader = thread::Builder::new()
        .name("t3k-folder-check".to_owned())
        .spawn(move || {
            let mut kept = Vec::new();
            // What could not be read is not there to be judged, and the exit
            // code still is.
            let _ = (&mut stdout).take(OUTPUT_CAP).read_to_end(&mut kept);
            let _ = io::copy(&mut stdout, &mut io::sink());
            // Nobody listens any more after the limit.
            let _ = sender.send(kept);
        });
    if let Err(err) = reader {
        end(child);
        return Err(cannot_run(err));
    }

    let mut output = None;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(err) => {
                end(child);
                return Err(cannot_run(err));
            }
        }
        if Instant::now() >= deadline {
            end(child);
            return Err(format!(
                "wsl.exe did not answer within {} seconds",
                LIMIT.as_secs()
            ));
        }
        if output.is_none() {
            output = receiver.recv_timeout(STEP).ok();
        } else {
            thread::sleep(Duration::from_millis(1));
        }
    };
    let output = output.or_else(|| receiver.recv_timeout(GRACE).ok());
    // Without its output an answer cannot be told from a failure.
    let output = output.ok_or("the output of wsl.exe could not be read")?;
    Ok((status.code(), output))
}

/// Kills and reaps a child that was started here.
fn end(child: &mut Child) {
    // It fails only for a child that has ended, which the wait then reaps.
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(test)]
mod tests {
    use super::*;

    const WSL: &str = r"C:\Windows\System32\wsl.exe";

    fn line(args: &[&str], question: Question, folder: &str) -> Vec<String> {
        command_line(
            &ShellCommand::new(WSL, args.iter().copied()),
            question,
            folder,
        )
    }

    #[test]
    fn the_one_who_answers_is_named_by_the_options_of_the_shell() {
        let asked = ["--exec", "test", "-d", "\"/srv/a/.\""];
        for (args, kept) in [
            (&[][..], &[][..]),
            (&["-d", "Ubuntu"], &["-d", "Ubuntu"]),
            (&["--distribution", "a b"], &["--distribution", "\"a b\""]),
            (
                &["--distribution-id", "{1}", "--system"],
                &["--distribution-id", "{1}", "--system"],
            ),
            (
                &["-u", "me", "--user", "you"],
                &["-u", "me", "--user", "you"],
            ),
            (
                &["~", "--cd", "/usr", "--shell-type", "login", "-u", "me"],
                &["-u", "me"],
            ),
            // What is run, and what is typed for it, is left out.
            (
                &["-d", "Ubuntu", "--", "tool", "-u", "me"],
                &["-d", "Ubuntu"],
            ),
            (&["-e", "tool", "-d", "Other"], &[]),
            (&["--exec", "tool", "--system"], &[]),
            (&["tool", "-d", "Other"], &[]),
        ] {
            let mut expected = kept.to_vec();
            expected.extend(asked);
            assert_eq!(
                line(args, Question::Enterable, "/srv/a"),
                expected,
                "{args:?}"
            );
        }
    }

    #[test]
    fn the_folder_is_one_quoted_argument() {
        let folder = "/srv/a b\u{3000}'$HOME' -x zażółć";
        for (question, test, end) in [
            (Question::Enterable, "-d", "/."),
            (Question::Folder, "-d", ""),
            (Question::Anything, "-e", ""),
        ] {
            let expected = format!("\"{folder}{end}\"");
            assert_eq!(
                line(&[], question, folder),
                ["--exec", "test", test, expected.as_str()]
            );
        }
    }

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn only_a_silent_exit_is_an_answer() {
        assert_eq!(answer(Some(0), b""), Ok(true));
        assert_eq!(answer(Some(1), b""), Ok(false));
        let printed = utf16("\r\nThere is no distribution with the supplied name.\r\nmore\r\n");
        for code in [Some(0), Some(1), Some(-1), None] {
            assert_eq!(
                answer(code, &printed),
                Err("There is no distribution with the supplied name.".to_owned()),
                "{code:?}"
            );
        }
        assert_eq!(answer(Some(1), b"a\x1bb\n"), Err("a?b".to_owned()));
        assert_eq!(
            answer(Some(127), b""),
            Err("wsl.exe ended with code 127".to_owned())
        );
        assert_eq!(
            answer(None, b"\n"),
            Err("wsl.exe ended without a code".to_owned())
        );
        let long = answer(Some(1), &utf16(&"x".repeat(1000))).expect_err("printed");
        assert_eq!(long.len(), MAX_REASON);
    }

    /// The outcome for answers to the questions in their order, which are the
    /// only ones that may be asked.
    fn judged(answers: &[Result<bool, &str>]) -> Result<(), String> {
        let order = [
            Question::Enterable,
            Question::Folder,
            Question::Anything,
            Question::Root,
        ];
        let mut asked = 0;
        let outcome = judge("/a", |question| {
            assert_eq!(question, order[asked]);
            asked += 1;
            answers[asked - 1].map_err(str::to_owned)
        });
        assert_eq!(asked, answers.len());
        outcome
    }

    #[test]
    fn only_a_yes_to_the_first_question_starts_the_shell() {
        let refused = |problem: &str| Err(problem.to_owned());
        assert_eq!(judged(&[Ok(true)]), Ok(()));
        assert_eq!(
            judged(&[Ok(false), Ok(true)]),
            refused("the folder /a cannot be entered")
        );
        assert_eq!(
            judged(&[Ok(false), Ok(false), Ok(true)]),
            refused("/a is not a folder")
        );
        assert_eq!(
            judged(&[Ok(false), Ok(false), Ok(false), Ok(true)]),
            refused("the folder /a does not exist or cannot be reached")
        );
        assert_eq!(
            judged(&[Ok(false), Ok(false), Ok(false), Ok(false)]),
            refused("the folder /a cannot be checked: `test` finds nothing in the distribution")
        );
        let unknown = refused("the folder /a cannot be checked: why");
        assert_eq!(judged(&[Err("why")]), unknown);
        assert_eq!(judged(&[Ok(false), Err("why")]), unknown);
        assert_eq!(judged(&[Ok(false), Ok(false), Err("why")]), unknown);
        assert_eq!(
            judged(&[Ok(false), Ok(false), Ok(false), Err("why")]),
            unknown
        );
    }

    #[test]
    fn the_question_about_the_root_is_about_nothing_else() {
        assert_eq!(
            line(&["-u", "me"], Question::Root, "/srv/a"),
            ["-u", "me", "--exec", "test", "-d", "\"/\""]
        );
    }

    #[test]
    fn all_the_questions_of_a_start_share_one_limit() {
        let shell = ShellCommand::new(WSL, ["-d", "Ubuntu"]);
        let before = Instant::now();
        let mut deadlines = Vec::new();
        let outcome = require_with(&shell, "/a", "/a", |_, deadline| {
            deadlines.push(deadline);
            // So that a limit counted anew would be another one.
            thread::sleep(Duration::from_millis(2));
            Ok((Some(1), Vec::new()))
        });
        assert!(outcome.is_err());
        assert_eq!(deadlines.len(), 4);
        assert_eq!(deadlines, [deadlines[0]; 4]);
        assert!(deadlines[0] >= before + LIMIT);
        assert!(deadlines[0] <= Instant::now() + LIMIT);
    }

    #[test]
    fn a_check_is_started_without_a_window() {
        struct Flags(Vec<u32>);
        impl CreationFlags for Flags {
            fn set_creation_flags(&mut self, flags: u32) {
                self.0.push(flags);
            }
        }
        let mut flags = Flags(Vec::new());
        without_window(&mut flags);
        // `CREATE_NO_WINDOW` as Windows defines it.
        assert_eq!(flags.0, [0x0800_0000]);
    }

    /// A program of this system, which stands for `wsl.exe`.
    fn system32(name: &str) -> Command {
        let root = std::env::var("SystemRoot").expect("a Windows directory");
        Command::new(format!(r"{root}\System32\{name}"))
    }

    #[test]
    fn a_process_that_passes_the_limit_is_killed() {
        // Ends by itself after about half a minute, with success.
        let mut command = system32("ping.exe");
        command.args(["-n", "30", "127.0.0.1"]);
        let mut child = start(&mut command).expect("runs");
        let limit = Duration::from_millis(200);
        let outcome = finish(&mut child, Instant::now() + limit);
        let ended = child.try_wait();
        // Before anything can fail, so that nothing is left running.
        end(&mut child);
        assert_eq!(
            outcome,
            Err("wsl.exe did not answer within 30 seconds".to_owned())
        );
        let status = ended.expect("its state").expect("it has ended");
        assert!(!status.success(), "it ran to its end: {status}");
    }

    #[test]
    fn a_process_is_run_to_its_end() {
        let mut command = system32("cmd.exe");
        command.raw_arg("/d /c").raw_arg("echo said& exit 3");
        let ended = run(command, Instant::now() + LIMIT).expect("runs");
        assert_eq!(ended, (Some(3), b"said\r\n".to_vec()));

        let missing = run(
            Command::new(r"C:\t3k-no-such-folder\wsl.exe"),
            Instant::now() + LIMIT,
        );
        assert!(
            missing
                .expect_err("not there")
                .starts_with("wsl.exe could not be run: ")
        );
    }
}
