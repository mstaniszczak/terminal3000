//! `dev far-end` of the built program, driven by the sending side: through
//! pipes, and in a pseudoconsole without a window for what only a console and
//! its host have. Every file is in a folder of the test's own under the build
//! output.

#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use t3k_core::alacritty_terminal::event::WindowSize;
use t3k_core::alacritty_terminal::tty::{
    self, ChildEvent, EventedPty, EventedReadWrite, Options, Shell,
};
use t3k_core::transfer::far::{
    Action, Answer, FarName, Fault, Input, Item, Limits, Nonce, Reply, ReplyScanner, Sender, Sha256,
};
use t3k_core::transfer::{Event, Refusal, Report};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
/// Generous: the machine runs many other things.
const PATIENCE: Duration = Duration::from_secs(120);
const NONCE: Nonce = Nonce([0x01, 0x23, 0x45, 0x67, 0x89, 0xab]);
/// Three chunks of data, the first two of about 17 KB of typed text each.
const BIG: usize = 30_000;

/// A folder with `here` to send from and `there` to send to, removed with the
/// value.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("far-end-{name}-{}", std::process::id()));
        fs::create_dir_all(folder.join("here")).expect("a folder for the test");
        fs::create_dir_all(folder.join("there")).expect("a folder for the test");
        Self(folder)
    }

    fn there(&self) -> PathBuf {
        self.0.join("there")
    }

    fn report_file(&self) -> PathBuf {
        self.0.join("report.json")
    }

    fn report(&self) -> String {
        fs::read_to_string(self.report_file()).expect("the report")
    }

    /// A file to send.
    fn file(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.0.join("here").join(name);
        fs::write(&path, data).expect("a file to send");
        path
    }

    fn arrived(&self, name: &str) -> Option<Vec<u8>> {
        fs::read(self.there().join(name)).ok()
    }

    fn arguments(&self, more: &[&str]) -> Vec<std::ffi::OsString> {
        let mut arguments: Vec<std::ffi::OsString> =
            ["dev", "far-end", "--folder"].map(Into::into).to_vec();
        arguments.push(self.there().into());
        arguments.push("--report".into());
        arguments.push(self.report_file().into());
        arguments.extend(more.iter().map(|&one| OsStr::new(one).into()));
        arguments
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Bytes that are all different enough for a change of order to show.
fn bytes(length: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_u32;
    (0..length)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

/// Whether `seen` holds `wanted`.
fn holds(seen: &[u8], wanted: &str) -> bool {
    seen.windows(wanted.len())
        .any(|part| part == wanted.as_bytes())
}

/// The other side, as the sender sees it.
trait Far {
    fn types(&mut self, typed: &[u8]);
    /// Waits for output, and returns it.
    fn printed(&mut self) -> Vec<u8>;
    /// All that was printed.
    fn seen(&self) -> &[u8];

    #[track_caller]
    fn until_printed(&mut self, wanted: &str) {
        while !holds(self.seen(), wanted) {
            self.printed();
        }
    }
}

/// The program with pipes for its input and output.
struct Piped {
    child: Child,
    input: Option<ChildStdin>,
    output: Option<Receiver<Vec<u8>>>,
    reader: Option<JoinHandle<()>>,
    /// All that was printed.
    seen: Vec<u8>,
}

impl Piped {
    fn start(scratch: &Scratch, more: &[&str]) -> Self {
        let mut child = Command::new(EXE)
            .args(scratch.arguments(more))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the program runs");
        let input = child.stdin.take();
        let mut pipe = child.stdout.take().expect("a pipe");
        let (send, output) = sync_channel(64);
        // Ends with the pipe, or when nobody listens any more.
        let reader = std::thread::spawn(move || {
            let mut buffer = [0; 4096];
            while let Ok(read @ 1..) = pipe.read(&mut buffer) {
                if send.send(buffer[..read].to_vec()).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            input,
            output: Some(output),
            reader: Some(reader),
            seen: Vec::new(),
        }
    }

    /// Waits for the program to end by itself.
    #[track_caller]
    fn ended(&mut self) -> ExitStatus {
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().expect("the child") {
                return status;
            }
            assert!(start.elapsed() < PATIENCE, "the program did not end");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Far for Piped {
    fn types(&mut self, typed: &[u8]) {
        let input = self.input.as_mut().expect("the input is open");
        input.write_all(typed).expect("typed");
        input.flush().expect("typed");
    }

    fn printed(&mut self) -> Vec<u8> {
        let output = self.output.as_ref().expect("a reader");
        match output.recv_timeout(PATIENCE) {
            Ok(printed) => {
                self.seen.extend_from_slice(&printed);
                printed
            }
            Err(error @ (RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected)) => {
                panic!(
                    "no output ({error}) after: {:?}",
                    String::from_utf8_lossy(&self.seen)
                )
            }
        }
    }

    fn seen(&self) -> &[u8] {
        &self.seen
    }
}

impl Drop for Piped {
    fn drop(&mut self) {
        // Our own child; it may have ended already.
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.output = None;
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

/// The program in a pseudoconsole, as a pane starts it. What is read from it
/// are the bytes that the reader of a pane gets: the replies are in them, and
/// an OSC string never shows on a screen.
struct Paned {
    pty: tty::Pty,
    /// All that the console host gave out.
    seen: Vec<u8>,
}

impl Paned {
    fn start(scratch: &Scratch, more: &[&str]) -> Self {
        let arguments = scratch.arguments(more);
        let arguments = arguments
            .into_iter()
            .map(|one| one.into_string().expect("a path in Unicode"));
        let options = Options {
            shell: Some(Shell::new(format!("\"{EXE}\""), arguments.collect())),
            working_directory: None,
            drain_on_exit: false,
            env: Default::default(),
            escape_args: true,
        };
        let size = WindowSize {
            num_lines: 30,
            num_cols: 120,
            cell_width: 8,
            cell_height: 16,
        };
        Self {
            pty: tty::new(&options, size, 0).expect("a pseudoconsole"),
            seen: Vec::new(),
        }
    }

    /// What is there now, if anything.
    fn read(&mut self) -> Vec<u8> {
        let mut buffer = [0; 4096];
        let read = self.pty.reader().read(&mut buffer).expect("output");
        self.seen.extend_from_slice(&buffer[..read]);
        buffer[..read].to_vec()
    }

    /// Waits for the program to end by itself.
    #[track_caller]
    fn ended(&mut self) -> Option<i32> {
        let start = Instant::now();
        loop {
            if let Some(ChildEvent::Exited(status)) = self.pty.next_child_event() {
                return status.and_then(|status| status.code());
            }
            assert!(start.elapsed() < PATIENCE, "the program did not end");
            // The host must not be left with output that nobody takes.
            self.read();
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Far for Paned {
    fn types(&mut self, mut typed: &[u8]) {
        let start = Instant::now();
        while !typed.is_empty() {
            let taken = self.pty.writer().write(typed).expect("input is accepted");
            typed = &typed[taken..];
            if taken == 0 {
                assert!(start.elapsed() < PATIENCE, "the input is not taken");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    fn printed(&mut self) -> Vec<u8> {
        let start = Instant::now();
        loop {
            let printed = self.read();
            if !printed.is_empty() {
                return printed;
            }
            assert!(
                start.elapsed() < PATIENCE,
                "no output after: {:?}",
                String::from_utf8_lossy(&self.seen)
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn seen(&self) -> &[u8] {
        &self.seen
    }
}

/// What the sender is given next.
enum Next {
    Reply(Reply),
    Block(usize, Vec<u8>),
    End(usize, u64, [u8; 32]),
    Answer(Answer),
    Cancel,
    Gone,
}

/// The files of `sources`, to be sent under their names.
fn items(sources: &[PathBuf]) -> Vec<Item> {
    sources
        .iter()
        .map(|source| {
            let name = source.file_name().expect("a file");
            item(source, name.to_str().expect("a name in Unicode"))
        })
        .collect()
}

fn item(source: &Path, name: &str) -> Item {
    Item {
        source: source.to_owned(),
        name: FarName::new(name.as_ref()).expect("a name that can be sent"),
        len: fs::metadata(source).expect("a file").len(),
    }
}

/// Sends `items` to `far` and returns what the sender reports. Existing files
/// are replaced. With `cancel` the send is cancelled once a chunk was read.
/// Every send in one pseudoconsole needs a nonce of its own: the host may
/// paint the replies of an earlier one again.
fn send(far: &mut dyn Far, nonce: Nonce, items: Vec<Item>, cancel: bool) -> Report {
    let sources: Vec<PathBuf> = items.iter().map(|item| item.source.clone()).collect();
    let mut read = vec![0; items.len()];
    let mut sender = Sender::new(items, nonce, Limits::default(), Instant::now());
    let mut scanner = ReplyScanner::new(nonce);
    let mut next = VecDeque::new();
    let mut report = None;
    loop {
        while let Some(action) = sender.next_action() {
            match action {
                Action::Type(typed) => far.types(&typed),
                Action::Digest { item } => {
                    let data = fs::read(&sources[item]).expect("the file");
                    let mut sha = Sha256::new();
                    sha.update(&data);
                    next.push_back(Next::End(item, data.len() as u64, sha.finish()));
                }
                Action::Read { item, max } => {
                    let data = fs::read(&sources[item]).expect("the file");
                    let from: usize = read[item];
                    read[item] = data.len().min(from + max);
                    next.push_back(Next::Block(item, data[from..read[item]].to_vec()));
                }
                Action::Event(Event::Asked) => {
                    next.push_back(Next::Answer(Answer::Overwrite(true)));
                }
                Action::Event(Event::Finished(done)) => report = Some(done),
                Action::Event(_) | Action::CheckSession => {}
                Action::AskLarge { bytes, .. } => panic!("{bytes} bytes are not many"),
                Action::Finish => return report.expect("a report"),
            }
        }
        let Some(input) = next.pop_front() else {
            let printed = far.printed();
            if String::from_utf8_lossy(&printed).contains("Connection closed.") {
                next.push_back(Next::Gone);
            }
            scanner.feed(&printed, &mut |reply| {
                let ack = matches!(reply, Reply::Ack(..));
                next.push_back(Next::Reply(reply));
                if cancel && ack {
                    next.push_back(Next::Cancel);
                }
            });
            continue;
        };
        let now = Instant::now();
        match input {
            Next::Reply(reply) => sender.take(Input::Reply(reply), now),
            Next::Block(item, bytes) => sender.take(
                Input::Block {
                    item,
                    bytes: &bytes,
                },
                now,
            ),
            Next::End(item, len, digest) => {
                sender.take(Input::EndOfFile { item, len, digest }, now);
            }
            Next::Answer(answer) => sender.take(Input::Answer(answer), now),
            Next::Cancel => sender.take(Input::Cancel, now),
            Next::Gone => sender.take(Input::SessionEnded, now),
        }
    }
}

#[test]
fn files_arrive_new_replaced_and_empty() {
    let scratch = Scratch::new("files");
    let big = bytes(BIG);
    let sources = [
        scratch.file("new.bin", &big),
        scratch.file("existing.txt", b"the new text"),
        scratch.file("empty", b""),
    ];
    fs::write(scratch.there().join("existing.txt"), b"old").expect("written");
    let mut far = Piped::start(&scratch, &[]);
    let report = send(&mut far, NONCE, items(&sources), false);
    assert_eq!((report.copied, report.overwritten), (2, 1), "{report:?}");
    assert!(report.failed.is_empty() && report.cut_short.is_none());
    assert!(!report.unconfirmed_end);
    assert_eq!(scratch.arrived("new.bin"), Some(big));
    assert_eq!(
        scratch.arrived("existing.txt"),
        Some(b"the new text".to_vec())
    );
    assert_eq!(scratch.arrived("empty"), Some(Vec::new()));
    // Written before the last reply was printed.
    assert_eq!(
        scratch.report(),
        format!(
            "{{\"ended\":true,\"echo\":true,\"died\":false,\"ran_at_shell\":[],\
             \"shell_interrupts\":0,\"files\":[{{\"name\":\"empty\",\"bytes\":0}},\
             {{\"name\":\"existing.txt\",\"bytes\":12}},{{\"name\":\"new.bin\",\"bytes\":{BIG}}}]}}"
        )
    );
    far.types(&[0x04]);
    assert_eq!(far.ended().code(), Some(0));
}

/// Names that Windows would read as something else fail their own file, and
/// the receiver goes on.
#[test]
fn a_refused_name_fails_its_file_only() {
    let scratch = Scratch::new("names");
    let source = scratch.file("source", b"text");
    let refused = ["a:b", "CON", "nul.txt", "dot."];
    let mut all: Vec<Item> = refused.iter().map(|name| item(&source, name)).collect();
    all.push(item(&source, "good"));
    let mut far = Piped::start(&scratch, &[]);
    let report = send(&mut far, NONCE, all, false);
    assert_eq!(report.copied, 1, "{report:?}");
    assert!(report.cut_short.is_none() && report.refused.is_none());
    let failed = (source.clone(), "it could not be written there".to_owned());
    assert_eq!(report.failed, vec![failed; refused.len()]);
    assert_eq!(scratch.arrived("good"), Some(b"text".to_vec()));
    let names: Vec<_> = fs::read_dir(scratch.there())
        .expect("the folder")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(names, ["good"]);
}

#[test]
fn a_damaged_file_is_not_kept() {
    let scratch = Scratch::new("damaged");
    let sources = [scratch.file("a.txt", b"one"), scratch.file("b.txt", b"two")];
    let mut far = Piped::start(&scratch, &["--fault", "damaged:a.txt"]);
    let report = send(&mut far, NONCE, items(&sources), false);
    assert_eq!(report.copied, 1, "{report:?}");
    let failed = (
        sources[0].clone(),
        "it arrived damaged and was removed".to_owned(),
    );
    assert_eq!(report.failed, [failed]);
    assert_eq!(scratch.arrived("a.txt"), None);
    assert_eq!(scratch.arrived("b.txt"), Some(b"two".to_vec()));
}

/// The start of a reply in either framing. The echo of the start line holds
/// neither.
const OSC_REPLY: &str = "\x1b]5379;T3K;";
const TEXT_REPLY: &str = "@@T3K:";

#[test]
fn replies_in_osc_strings() {
    let scratch = Scratch::new("osc");
    let sources = [scratch.file("a.txt", b"text")];
    let mut far = Piped::start(&scratch, &[]);
    let report = send(&mut far, NONCE, items(&sources), false);
    assert_eq!(report.copied, 1, "{report:?}");
    assert_eq!(scratch.arrived("a.txt"), Some(b"text".to_vec()));
    far.until_printed("\x1b]5379;T3K;0123456789ab:bye\x07");
    assert!(!holds(far.seen(), TEXT_REPLY));
}

#[test]
fn replies_in_text() {
    let scratch = Scratch::new("text");
    let sources = [scratch.file("a.txt", b"text")];
    let mut far = Piped::start(&scratch, &["--text"]);
    let report = send(&mut far, NONCE, items(&sources), false);
    assert_eq!(report.copied, 1, "{report:?}");
    assert_eq!(scratch.arrived("a.txt"), Some(b"text".to_vec()));
    far.until_printed("@@T3K:0123456789ab:bye:@@");
    assert!(!holds(far.seen(), OSC_REPLY));
}

#[test]
fn what_is_typed_without_a_start_reaches_the_shell() {
    let scratch = Scratch::new("shell");
    let mut far = Piped::start(&scratch, &["--prompt", "there> "]);
    far.until_printed("there> ");
    far.types(b"echo hi\r");
    far.until_printed("echo hi\r\nthere> ");
    let report = scratch.report();
    assert!(
        report.contains("\"ran_at_shell\":[\"echo hi\"]"),
        "{report}"
    );
    // The end of the input ends the program.
    far.input = None;
    assert_eq!(far.ended().code(), Some(0));
    assert_eq!(scratch.report(), report);
}

#[test]
fn a_session_that_dies_stays() {
    let scratch = Scratch::new("dies");
    let sources = [scratch.file("new.bin", &bytes(BIG))];
    let mut far = Piped::start(&scratch, &["--fault", "dies:1"]);
    let report = send(&mut far, NONCE, items(&sources), false);
    let ended = Some(Refusal::Far(Fault::SessionEnded));
    assert_eq!(report.refused, ended, "{report:?}");
    far.types(b"ls\r");
    far.until_printed("local$ ls\r\nlocal$ ");
    let report = scratch.report();
    assert!(
        report.contains("\"died\":true,\"ran_at_shell\":[\"ls\"]"),
        "{report}"
    );
    assert!(far.child.try_wait().expect("the child").is_none());
    far.types(b"exit\r");
    assert_eq!(far.ended().code(), Some(0));
}

#[test]
fn an_unknown_fault_and_a_missing_folder() {
    let scratch = Scratch::new("refused");
    let run = |arguments: Vec<std::ffi::OsString>| {
        let output = Command::new(EXE)
            .args(arguments)
            .stdin(Stdio::null())
            .output()
            .expect("the program runs");
        assert_eq!(output.stdout, b"");
        let error = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.code(), error)
    };
    let (code, error) = run(scratch.arguments(&["--fault", "nope"]));
    assert_eq!(code, Some(2), "{error}");
    assert!(
        error.contains("unknown fault 'nope'") && error.contains("painted-once"),
        "{error}"
    );
    fs::remove_dir(scratch.there()).expect("removed");
    let (code, error) = run(scratch.arguments(&[]));
    assert_eq!(code, Some(1), "{error}");
    assert!(error.contains("is not a folder"), "{error}");
}

/// Through a console and its host: every byte arrives as it is typed, chunks
/// of about 17 KB and Ctrl+C among them, and the replies come out of the host.
/// Returns what the host gave out.
fn in_a_pseudoconsole(name: &str, framing: &[&str]) -> Vec<u8> {
    let scratch = Scratch::new(name);
    let big = bytes(BIG);
    // Long enough to be more than a row of the console.
    let folder = format!("/home/me/{}", "project-a/".repeat(60));
    let mut more = vec!["--says-folder", &folder];
    more.extend_from_slice(framing);
    let mut far = Paned::start(&scratch, &more);
    // From the prompt on the console is raw. The host paints the space after
    // it as a move of the cursor.
    far.until_printed("far$");
    let sources = [scratch.file("new.bin", &big)];
    let report = send(&mut far, NONCE, items(&sources), false);
    assert_eq!(report.copied, 1, "{report:?}");
    assert_eq!(scratch.arrived("new.bin"), Some(big));
    let mut told = Vec::new();
    ReplyScanner::new(NONCE).feed(far.seen(), &mut |reply| {
        if let Reply::Dir(folder) = reply {
            told.push(folder);
        }
    });
    assert!(told.contains(&folder), "{told:?}");

    // Ctrl+C inside a file is a byte that the receiver reads.
    let second = Nonce([0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54]);
    let sources = [scratch.file("other.bin", &bytes(BIG))];
    let report = send(&mut far, second, items(&sources), true);
    assert!(report.cancelled, "{report:?}");
    assert_eq!(scratch.arrived("other.bin"), None);
    let state = scratch.report();
    assert!(
        state.contains("\"ran_at_shell\":[],\"shell_interrupts\":0"),
        "{state}"
    );

    // At the prompt it is a byte too, and ends nothing.
    far.types(&[0x03]);
    far.until_printed("^C");
    let state = scratch.report();
    assert!(state.contains("\"shell_interrupts\":1"), "{state}");

    far.types(&[0x04]);
    assert_eq!(far.ended(), Some(0));
    std::mem::take(&mut far.seen)
}

#[test]
fn in_a_pane_with_replies_in_osc_strings() {
    let seen = in_a_pseudoconsole("pane-osc", &[]);
    // The strings come out of the host as they were written.
    for reply in ["boot", "ready", "ok:1", "bye"] {
        let whole = format!("\x1b]5379;T3K;0123456789ab:{reply}\x07");
        assert!(holds(&seen, &whole), "{reply}");
    }
    assert!(!holds(&seen, TEXT_REPLY));
}

#[test]
fn in_a_pane_with_replies_in_text() {
    let seen = in_a_pseudoconsole("pane-text", &["--text"]);
    assert!(holds(&seen, TEXT_REPLY));
    assert!(!holds(&seen, OSC_REPLY));
}
