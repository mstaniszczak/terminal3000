//! `dev far-end`: the other side of a send through a session, for tests. It is
//! the model of that side as a console program, so that a pane has something to
//! send files to without a network or WSL.
//!
//! The model echoes and reads lines itself, so the console hands over every
//! byte as it is typed. Ctrl+D or `exit` at its prompt, or the end of the input,
//! ends the program. It reads no settings and writes only into the folder of
//! the files and to the report.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use t3k_core::transfer::far::model::{FarEnd, Framing, Held, Options, Storage};
use t3k_core::transfer::far::{WHYS, Why};

use super::report::Json;
use crate::platform::console;

/// Ends the program at the prompt.
const CTRL_D: u8 = 0x04;
/// Bytes of input taken at once; more than one chunk of data.
const READ_BYTES: usize = 32 * 1024;
/// How often and after what pause the report is tried again: somebody may be
/// reading the file that is to be replaced.
const REPORT_TRIES: u32 = 100;
const REPORT_PAUSE: Duration = Duration::from_millis(10);

/// The failures that keep the receiver from running at all.
const UNFIT: [Why; 7] = [
    Why::NoStty,
    Why::NoMktemp,
    Why::NoSha256,
    Why::NoHead,
    Why::NoTr,
    Why::NoBase64,
    Why::NotWritable,
];

const KNOWN_FAULTS: &str = "no-stty, no-mktemp, no-sha256, no-head, no-tr, no-base64, \
                            not-writable, silent, late:BYTES, stall:CHUNKS, dies:CHUNKS, \
                            damaged:NAME, refuses:NAME[:WHY], write-fails:NAME[:WHY], \
                            lost:REPLY, mute:REPLY, repeat, painted-once, wrap:COLUMNS";

/// What `dev far-end` was asked to do.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Args {
    /// Where the files are kept; the current folder without it.
    folder: Option<PathBuf>,
    /// What the receiver says its folder is, in place of one made of `folder`.
    says_folder: Option<String>,
    prompt: Option<String>,
    report: Option<PathBuf>,
    /// The program ends when the session does, as that of a session would.
    leaves_when_dead: bool,
    /// All but the folder, which is known only when the program runs.
    options: Options,
}

/// Reads what follows `dev far-end`.
pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Args, String> {
    let mut parsed = Args::default();
    while let Some(argument) = args.next() {
        let Some(flag) = argument.to_str() else {
            return Err(format!("unknown argument '{}'", argument.to_string_lossy()));
        };
        let mut value = || args.next().ok_or_else(|| format!("{flag} needs a value"));
        match flag {
            "--folder" => once(&mut parsed.folder, path(flag, value()?)?, flag)?,
            "--report" => once(&mut parsed.report, path(flag, value()?)?, flag)?,
            "--says-folder" => once(&mut parsed.says_folder, text(flag, value()?)?, flag)?,
            "--prompt" => once(&mut parsed.prompt, text(flag, value()?)?, flag)?,
            "--fault" => fault(&mut parsed.options, &text(flag, value()?)?)?,
            "--text" => parsed.options.framing = Framing::Text,
            "--leaves-when-dead" => parsed.leaves_when_dead = true,
            _ => return Err(format!("unknown argument '{flag}'")),
        }
    }
    Ok(parsed)
}

fn once<T>(slot: &mut Option<T>, value: T, flag: &str) -> Result<(), String> {
    match slot.replace(value) {
        None => Ok(()),
        Some(_) => Err(format!("{flag} given more than once")),
    }
}

fn text(flag: &str, value: OsString) -> Result<String, String> {
    value
        .into_string()
        .map_err(|value| format!("{flag}: not valid Unicode: '{}'", value.to_string_lossy()))
}

/// A path, which need not be valid Unicode. An option in its place is a
/// forgotten path.
fn path(flag: &str, value: OsString) -> Result<PathBuf, String> {
    if value.to_string_lossy().starts_with("--") {
        return Err(format!(
            "{flag} needs a path, got '{}'",
            value.to_string_lossy()
        ));
    }
    Ok(PathBuf::from(value))
}

/// Makes the far end deviate as one `--fault` says.
fn fault(options: &mut Options, fault: &str) -> Result<(), String> {
    let (name, value) = match fault.split_once(':') {
        Some((name, value)) => (name, Some(value)),
        None => (fault, None),
    };
    let unknown = || format!("unknown fault '{fault}'; known faults: {KNOWN_FAULTS}");
    let alone = || match value {
        None => Ok(()),
        Some(_) => Err(format!("--fault {name} takes nothing after it")),
    };
    let given = || {
        value
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("--fault {name} needs a value after a colon"))
    };
    let number = || {
        let value = given()?;
        value
            .parse::<u64>()
            .map_err(|_| format!("--fault {name}: not a number: '{value}'"))
    };
    let size = || {
        usize::try_from(number()?).map_err(|_| format!("--fault {name}: the number is too large"))
    };
    let file_why = || {
        let value = given()?;
        let (file, why) = value.split_once(':').unwrap_or((value, "write"));
        let why = WHYS.iter().find(|(word, _)| *word == why);
        why.map(|&(_, why)| (file.to_owned(), why))
            .ok_or_else(unknown)
    };
    let unfit = WHYS
        .iter()
        .find(|(word, why)| *word == name && UNFIT.contains(why));
    if let Some(&(_, why)) = unfit {
        alone()?;
        options.unfit = Some(why);
        return Ok(());
    }
    match name {
        "silent" => {
            alone()?;
            options.silent = true;
        }
        "repeat" => {
            alone()?;
            options.repeat = true;
        }
        "painted-once" => {
            alone()?;
            options.painted_once = true;
        }
        "late" => options.late_start = Some(size()?),
        "stall" => options.stall_after = Some(number()?),
        "dies" => options.dies_after = Some(number()?),
        "wrap" => {
            let columns = size()?;
            if columns == 0 {
                return Err("--fault wrap needs at least one column".to_owned());
            }
            options.wrap = Some(columns);
        }
        "damaged" => {
            options.damaged.insert(given()?.to_owned());
        }
        "refuses" => {
            let (file, why) = file_why()?;
            options.refuses_to_open.insert(file, why);
        }
        "write-fails" => {
            let (file, why) = file_why()?;
            options.fails_to_store.insert(file, why);
        }
        "lost" => options.lost.push(given()?.to_owned()),
        "mute" => options.mute_from = Some(given()?.to_owned()),
        _ => return Err(unknown()),
    }
    Ok(())
}

/// Files in a folder of this machine.
#[derive(Debug)]
struct Disk {
    folder: PathBuf,
    /// Name and bytes of every file that was stored.
    kept: BTreeMap<String, u64>,
}

impl Disk {
    fn new(folder: PathBuf) -> Self {
        Self {
            folder,
            kept: BTreeMap::new(),
        }
    }

    /// Puts a new file under `target`, which must not be taken.
    fn place_new(temporary: &Path, target: &Path, data: &[u8]) -> io::Result<()> {
        match fs::hard_link(temporary, target) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                // A volume without hard links.
                write_new(target, data)
            }
            linked => linked,
        }
    }
}

impl Storage for Disk {
    fn held(&self, name: &str) -> Held {
        // A refused name is not even looked up: it may stand for a device or
        // for a place outside the folder.
        if refused(name) {
            return Held::Nothing;
        }
        match fs::symlink_metadata(self.folder.join(name)) {
            Ok(found) if found.is_file() => Held::File,
            Ok(_) => Held::Other,
            // Also what cannot be looked at; storing it then fails.
            Err(_) => Held::Nothing,
        }
    }

    fn keep(&mut self, name: &str, data: Vec<u8>, replace: bool) -> io::Result<()> {
        if refused(name) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        match self.held(name) {
            Held::Other => return Err(io::ErrorKind::IsADirectory.into()),
            Held::File if !replace => return Err(io::ErrorKind::AlreadyExists.into()),
            Held::File | Held::Nothing => {}
        }
        let target = self.folder.join(name);
        let temporary = self
            .folder
            .join(format!(".far-end-{}.tmp", std::process::id()));
        write_new(&temporary, &data)?;
        let placed = if replace {
            fs::rename(&temporary, &target)
        } else {
            Self::place_new(&temporary, &target, &data)
        };
        // Gone already after a rename. What else is left is of no use.
        let _ = fs::remove_file(&temporary);
        placed?;
        self.kept.insert(name.to_owned(), data.len() as u64);
        Ok(())
    }
}

/// Writes a file that must not exist yet, and removes it again if the writing
/// fails.
fn write_new(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let written = file.write_all(data);
    if written.is_err() {
        drop(file);
        // It is ours and incomplete.
        let _ = fs::remove_file(path);
    }
    written
}

/// Whether Windows would read `name` as something else than a file of that
/// name in the folder.
fn refused(name: &str) -> bool {
    name.is_empty() || name.contains(['\\', '/', ':']) || name.ends_with(['.', ' ']) || device(name)
}

/// Whether Windows may take the name for a device, with or without an
/// extension.
fn device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_lowercase();
    if matches!(
        stem.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) {
        return true;
    }
    let number = stem
        .strip_prefix("com")
        .or_else(|| stem.strip_prefix("lpt"));
    number.is_some_and(|number| {
        let mut number = number.chars();
        matches!(number.next(), Some('0'..='9' | '¹' | '²' | '³')) && number.next().is_none()
    })
}

/// The folder that is told for `folder`: it looks like one of a far system.
fn told_folder(folder: &Path) -> String {
    match folder.file_name() {
        Some(name) => format!("/home/me/{}", name.to_string_lossy()),
        None => "/home/me".to_owned(),
    }
}

/// What a test is told about the far end.
fn state(far: &FarEnd<Disk>) -> String {
    let files: Vec<String> = far
        .storage()
        .kept
        .iter()
        .map(|(name, &bytes)| {
            Json::default()
                .text("name", name)
                .raw("bytes", bytes)
                .finish()
        })
        .collect();
    let mut json = Json::default();
    json.raw("ended", far.ended())
        .raw("echo", far.echo())
        .raw("died", far.died())
        .list(
            "ran_at_shell",
            far.ran_at_shell().iter().map(String::as_str),
        )
        .raw("shell_interrupts", far.shell_interrupts())
        .raw("files", format_args!("[{}]", files.join(",")));
    json.finish()
}

/// The file of `--report`, which always holds one whole state.
struct Report {
    path: PathBuf,
    written: String,
}

impl Report {
    fn update(&mut self, state: String) -> Result<(), String> {
        if state == self.written {
            return Ok(());
        }
        let mut temporary = self.path.clone().into_os_string();
        temporary.push(format!(".{}.tmp", std::process::id()));
        let temporary = PathBuf::from(temporary);
        let failed = |error: io::Error| {
            format!("writing the report {} failed: {error}", self.path.display())
        };
        fs::write(&temporary, &state).map_err(failed)?;
        let mut tries = 1;
        while let Err(error) = fs::rename(&temporary, &self.path) {
            if tries == REPORT_TRIES {
                // What is left of the attempt is of no use.
                let _ = fs::remove_file(&temporary);
                return Err(failed(error));
            }
            tries += 1;
            std::thread::sleep(REPORT_PAUSE);
        }
        self.written = state;
        Ok(())
    }
}

/// Gives the far end what was typed and adds what it prints to `printed`.
/// `true` once the program is to end: Ctrl+D or `exit` at the prompt.
fn typed(far: &mut FarEnd<Disk>, mut chunk: &[u8], printed: &mut Vec<u8>) -> bool {
    let ran = far.ran_at_shell().len();
    while let Some(at) = chunk.iter().position(|&byte| byte == CTRL_D) {
        let (before, from) = chunk.split_at(at);
        printed.extend(far.take(before));
        if !far.running() {
            return true;
        }
        let (end, after) = from.split_at(1);
        printed.extend(far.take(end));
        chunk = after;
    }
    printed.extend(far.take(chunk));
    let mut new = far.ran_at_shell().iter().skip(ran);
    new.any(|line| line.trim() == "exit")
}

/// Where the far end talks to.
struct Talk<'a, W> {
    output: &'a mut W,
    /// The output is a console, which takes nothing but UTF-8.
    console: bool,
}

impl<W: Write> Talk<'_, W> {
    fn print(&mut self, printed: &[u8]) -> Result<(), String> {
        let written = if self.console {
            // A line that was cut may end within a character.
            self.output
                .write_all(String::from_utf8_lossy(printed).as_bytes())
        } else {
            self.output.write_all(printed)
        };
        written
            .and_then(|()| self.output.flush())
            .map_err(|e| format!("writing to standard output failed: {e}"))
    }
}

/// Runs the far end until it is left or the input ends. The report is up to
/// date before anything that follows from it is printed.
fn converse<W: Write>(
    far: &mut FarEnd<Disk>,
    input: &mut impl Read,
    talk: &mut Talk<'_, W>,
    report: &mut Option<Report>,
    leaves_when_dead: bool,
) -> Result<(), String> {
    let mut note = |far: &FarEnd<Disk>| match report {
        Some(report) => report.update(state(far)),
        None => Ok(()),
    };
    note(far)?;
    let prompt = far.take(b"");
    talk.print(&prompt)?;
    let mut buffer = vec![0; READ_BYTES];
    let mut printed = Vec::new();
    loop {
        let read = match input.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(format!("reading standard input failed: {error}")),
        };
        let Some(chunk) = buffer.get(..read) else {
            return Err("reading standard input gave more than was asked for".to_owned());
        };
        printed.clear();
        let leave = typed(far, chunk, &mut printed);
        note(far)?;
        talk.print(&printed)?;
        if leave || leaves_when_dead && far.died() {
            return Ok(());
        }
    }
}

pub fn run(args: Args) -> Result<(), String> {
    let folder = match args.folder {
        Some(folder) => folder,
        None => std::env::current_dir().map_err(|e| format!("finding the folder: {e}"))?,
    };
    let folder =
        std::path::absolute(&folder).map_err(|e| format!("finding {}: {e}", folder.display()))?;
    if !folder.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    let mut options = args.options;
    options.folder = args.says_folder.unwrap_or_else(|| told_folder(&folder));
    if let Some(prompt) = args.prompt {
        options.prompt = prompt;
    }
    let mut far = FarEnd::new(options, Disk::new(folder));
    let mut report = args.report.map(|path| Report {
        path,
        written: String::new(),
    });
    // Both are put back on every way out. The modes are set before the first
    // prompt, so whoever waits for it may type anything.
    let console_output = console::virtual_terminal_output()?;
    let _console_input = console::raw_input()?;
    let mut output = io::stdout().lock();
    let mut talk = Talk {
        output: &mut output,
        console: console_output.is_some(),
    };
    let ended = converse(
        &mut far,
        &mut io::stdin().lock(),
        &mut talk,
        &mut report,
        args.leaves_when_dead,
    );
    let reported = match &mut report {
        Some(report) => report.update(state(&far)),
        None => Ok(()),
    };
    ended.and(reported)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::cli::{self, Command, ParseError};

    /// A folder of its own under the temporary directory, removed again.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let name = format!("t3k-far-end-{name}-{}", std::process::id());
            let folder = std::env::temp_dir().join(name);
            fs::create_dir_all(&folder).expect("a folder for the test");
            Self(folder)
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(&self.0)
                .expect("the folder")
                .map(|entry| entry.expect("an entry").file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn parsed(args: &[&str]) -> Result<Args, String> {
        parse(args.iter().map(OsString::from))
    }

    fn faults(faults: &[&str]) -> Result<Options, String> {
        let args: Vec<&str> = faults.iter().flat_map(|one| ["--fault", one]).collect();
        parsed(&args).map(|args| args.options)
    }

    #[test]
    fn every_option_of_the_far_end_has_a_fault_or_a_flag() {
        let options = faults(&[
            "no-base64",
            "silent",
            "late:7",
            "stall:0",
            "dies:2",
            "damaged:a b",
            "damaged:c",
            "refuses:d",
            "refuses:e:not-writable",
            "write-fails:f",
            "write-fails:g:rename",
            "lost:dir",
            "lost:ack:1:1",
            "mute:ok",
            "repeat",
            "painted-once",
            "wrap:10",
        ])
        .expect("known faults");
        // Without `..`, so that a new option of the model is noticed here.
        let Options {
            framing,
            prompt,
            folder,
            unfit,
            silent,
            late_start,
            stall_after,
            dies_after,
            damaged,
            refuses_to_open,
            fails_to_store,
            lost,
            mute_from,
            repeat,
            painted_once,
            wrap,
        } = options;
        assert_eq!(framing, Framing::Osc);
        assert_eq!(prompt, Options::default().prompt);
        assert_eq!(folder, Options::default().folder);
        assert_eq!(unfit, Some(Why::NoBase64));
        assert!(silent && repeat && painted_once);
        assert_eq!(late_start, Some(7));
        assert_eq!((stall_after, dies_after), (Some(0), Some(2)));
        assert_eq!(damaged, BTreeSet::from(["a b".to_owned(), "c".to_owned()]));
        let named = |a: &str, x, b: &str, y| BTreeMap::from([(a.to_owned(), x), (b.to_owned(), y)]);
        assert_eq!(
            refuses_to_open,
            named("d", Why::Write, "e", Why::NotWritable)
        );
        assert_eq!(fails_to_store, named("f", Why::Write, "g", Why::Rename));
        assert_eq!(lost, ["dir", "ack:1:1"]);
        assert_eq!(mute_from.as_deref(), Some("ok"));
        assert_eq!(wrap, Some(10));
        for (word, why) in WHYS {
            let fault = faults(&[word]);
            if UNFIT.contains(&why) {
                assert_eq!(fault.expect("known").unfit, Some(why), "{word}");
                assert!(KNOWN_FAULTS.contains(word), "{word}");
            } else {
                assert!(fault.is_err(), "{word}");
            }
        }
    }

    #[test]
    fn faults_that_cannot_be_read() {
        for fault in [
            "",
            "nope",
            "exists",
            "silent:1",
            "no-base64:1",
            "late",
            "stall:x",
            "dies:-1",
            "wrap:0",
            "damaged:",
            "lost",
            "write-fails:a:nope",
        ] {
            assert!(faults(&[fault]).is_err(), "{fault}");
        }
        let message = faults(&["nope"]).expect_err("unknown");
        assert!(message.starts_with("unknown fault 'nope'"), "{message}");
        assert!(message.ends_with(KNOWN_FAULTS), "{message}");
    }

    #[test]
    fn the_command_line() {
        let all = [
            "dev",
            "far-end",
            "--folder",
            "a",
            "--says-folder",
            "/srv/x",
            "--text",
            "--prompt",
            "> ",
            "--report",
            "r.json",
        ];
        let Ok(Command::DevFarEnd(args)) = cli::parse(all.map(OsString::from)) else {
            panic!("not the command");
        };
        assert_eq!(args.folder, Some(PathBuf::from("a")));
        assert_eq!(args.says_folder.as_deref(), Some("/srv/x"));
        assert_eq!(args.prompt.as_deref(), Some("> "));
        assert_eq!(args.report, Some(PathBuf::from("r.json")));
        assert_eq!(args.options.framing, Framing::Text);
        for args in [
            &["--folder"][..],
            &["--folder", "--text"],
            &["--report", "a", "--report", "b"],
            &["--fault"],
            &["--bogus"],
            &["x"],
        ] {
            assert!(parsed(args).is_err(), "{args:?}");
        }
        let unknown = ["dev", "far-end", "--fault", "nope"].map(OsString::from);
        assert!(matches!(cli::parse(unknown), Err(ParseError::Invalid(_))));
    }

    #[test]
    fn a_new_file_a_taken_name_and_a_replacement() {
        let scratch = Scratch::new("store");
        let mut disk = Disk::new(scratch.0.clone());
        assert_eq!(disk.held("a"), Held::Nothing);
        disk.keep("a", b"one".to_vec(), false).expect("stored");
        assert_eq!(disk.held("a"), Held::File);
        let taken = disk.keep("a", b"two".to_vec(), false).expect_err("taken");
        assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(scratch.0.join("a")).expect("read"), b"one");
        disk.keep("a", b"three".to_vec(), true).expect("replaced");
        assert_eq!(fs::read(scratch.0.join("a")).expect("read"), b"three");
        disk.keep("b", Vec::new(), true).expect("new all the same");
        fs::create_dir(scratch.0.join("d")).expect("a folder");
        assert_eq!(disk.held("d"), Held::Other);
        assert!(disk.keep("d", b"x".to_vec(), true).is_err());
        // Nothing else is left behind.
        assert_eq!(scratch.names(), ["a", "b", "d"]);
        let kept = [("a".to_owned(), 5), ("b".to_owned(), 0)];
        assert_eq!(disk.kept, BTreeMap::from(kept));
    }

    #[test]
    fn names_that_are_refused() {
        let scratch = Scratch::new("names");
        let mut disk = Disk::new(scratch.0.clone());
        for name in [
            "a\\b", "..\\a", "a:b", "C:", "a/b", "a.", "a ", "CON", "con.txt", "Nul", "aux .log",
            "COM1", "lpt9.a.b", "com¹", "conin$", "",
        ] {
            assert!(refused(name), "{name:?}");
            assert_eq!(disk.held(name), Held::Nothing, "{name:?}");
            for replace in [false, true] {
                let error = disk.keep(name, b"x".to_vec(), replace);
                assert!(error.is_err(), "{name:?}");
            }
        }
        for name in [
            "a", ".profile", "console", "com", "com10", "a b.txt", "żółć",
        ] {
            assert!(!refused(name), "{name:?}");
        }
        assert!(scratch.names().is_empty());
    }

    #[test]
    fn a_folder_that_fails() {
        let scratch = Scratch::new("gone");
        let mut disk = Disk::new(scratch.0.join("missing"));
        assert_eq!(disk.held("a"), Held::Nothing);
        for replace in [false, true] {
            assert!(disk.keep("a", b"x".to_vec(), replace).is_err());
        }
        assert!(disk.kept.is_empty());
    }

    /// Runs the far end on `input` and returns what it printed and its state.
    fn talks(input: &[u8]) -> (String, String) {
        let mut far = FarEnd::new(Options::default(), Disk::new(PathBuf::from("unused")));
        let mut output = Vec::new();
        let mut talk = Talk {
            output: &mut output,
            console: false,
        };
        converse(&mut far, &mut &*input, &mut talk, &mut None, false).expect("talked");
        (String::from_utf8(output).expect("UTF-8"), state(&far))
    }

    #[test]
    fn ctrl_d_and_exit_at_the_prompt_end_it() {
        let (printed, state) = talks(b"ab\r\x04cd\r");
        assert_eq!(printed, "far$ ab\r\nfar$ ");
        assert_eq!(
            state,
            "{\"ended\":false,\"echo\":true,\"died\":false,\"ran_at_shell\":[\"ab\"],\
             \"shell_interrupts\":0,\"files\":[]}"
        );
        // The end of the input ends it as well.
        let (printed, _) = talks(b"ab");
        assert_eq!(printed, "far$ ab");

        let mut far = FarEnd::new(Options::default(), Disk::new(PathBuf::from("unused")));
        let mut printed = Vec::new();
        assert!(!typed(&mut far, b"exits\r", &mut printed));
        assert!(typed(&mut far, b" exit \r", &mut printed));
    }

    #[test]
    fn the_told_folder_looks_far() {
        assert_eq!(
            told_folder(Path::new(r"C:\x\project-a")),
            "/home/me/project-a"
        );
        assert_eq!(told_folder(Path::new("C:\\")), "/home/me");
    }
}
