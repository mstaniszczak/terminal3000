//! A model of the far end of a send, used by the tests and the development
//! commands: a shell at its prompt and the scripts that the start brings up in
//! it, as they behave in real shells. [`FarEnd::take`] gets what is typed into it and returns what it
//! prints.
//!
//! The model does its own echo and reads lines as a terminal in canonical mode
//! would hand them over, so whoever wraps it must give it every byte as it is
//! typed and print nothing of its own.
//!
//! It records what a real shell would have run ([`FarEnd::ran_at_shell`]) and
//! every Ctrl+C that reached the shell ([`FarEnd::shell_interrupts`]): a send
//! must cause neither.

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use super::format::{self, MARKER};
use super::reply::{WHYS, Why, decode};
use super::sha256::Sha256;
use super::{CHUNK_LINES, Nonce};

/// Longest line that is read, as a terminal in canonical mode has it; what is
/// beyond is lost.
const LINE_CAP: usize = 4095;
/// Most data lines of one file: more than the largest send has.
const LINES_CAP: u64 = 2_000_000;
/// Most bytes of one file that are held while it arrives; a file of longer lines
/// than a send types is spoiled beyond this.
const DATA_CAP: usize = 128 * 1024 * 1024;
/// Most commands of the shell that are kept, and most replies to repeat.
const RECORD_CAP: usize = 1000;

const CTRL_C: u8 = format::CTRL_C;
const CTRL_E: u8 = format::CTRL_E;
const CTRL_U: u8 = format::CTRL_U;

/// What is under a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    Nothing,
    /// A regular file, which may be replaced.
    File,
    /// A folder or anything else.
    Other,
}

/// Where the files that arrive are kept.
///
/// A name has no `/` and is neither empty, `.` nor `..`; anything else may be
/// in it. One that writes to a folder of Windows has to refuse what Windows
/// reads as something else than a name there, `\` and `:` among them.
pub trait Storage {
    fn held(&self, name: &str) -> Held;

    /// Keeps a file that arrived whole and undamaged. Without `replace` a name
    /// that is taken is an [`io::ErrorKind::AlreadyExists`] error.
    fn keep(&mut self, name: &str, data: Vec<u8>, replace: bool) -> io::Result<()>;
}

/// Files in memory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Memory {
    pub files: BTreeMap<String, Vec<u8>>,
    /// Names that something else than a file has.
    pub others: BTreeSet<String>,
}

impl Storage for Memory {
    fn held(&self, name: &str) -> Held {
        if self.others.contains(name) {
            Held::Other
        } else if self.files.contains_key(name) {
            Held::File
        } else {
            Held::Nothing
        }
    }

    fn keep(&mut self, name: &str, data: Vec<u8>, replace: bool) -> io::Result<()> {
        match self.held(name) {
            Held::Other => Err(io::ErrorKind::IsADirectory.into()),
            Held::File if !replace => Err(io::ErrorKind::AlreadyExists.into()),
            Held::File | Held::Nothing => {
                self.files.insert(name.to_owned(), data);
                Ok(())
            }
        }
    }
}

/// How replies are printed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Framing {
    /// `@@MARKER:NONCE:payload:@@` on a row of its own: what the far end
    /// chooses under a terminal multiplexer.
    Text,
    /// The string `ESC ] 5379 ; MARKER ; NONCE : payload BEL`.
    #[default]
    Osc,
}

/// How the far end behaves. The default is a far end without a fault; every
/// other member makes it deviate in one way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub framing: Framing,
    /// The prompt of the shell.
    pub prompt: String,
    /// The folder the receiver says it runs in.
    pub folder: String,
    /// The receiver cannot run. [`Why::NoStty`] and [`Why::NoBase64`] are told
    /// by the start script, the rest by the receiver.
    pub unfit: Option<Why>,
    /// The start line runs and nothing is ever printed.
    pub silent: bool,
    /// The start line runs late: after so many further bytes were typed, or at
    /// [`FarEnd::wake`].
    pub late_start: Option<usize>,
    /// After so many chunks the data is read and no longer answered. Ctrl+C
    /// still is.
    pub stall_after: Option<u64>,
    /// After so many chunks the session ends: whatever is typed from then on
    /// reaches a shell on this side of it.
    pub dies_after: Option<u64>,
    /// These files have a byte changed on the way.
    pub damaged: BTreeSet<String>,
    /// These files fail when they are opened.
    pub refuses_to_open: BTreeMap<String, Why>,
    /// These files fail once their data is in, [`Why::Decode`] for one, as a
    /// full disk makes them.
    pub fails_to_store: BTreeMap<String, Why>,
    /// Replies whose payload starts with one of these are never printed.
    pub lost: Vec<String>,
    /// From the first reply that starts so, nothing is printed any more.
    pub mute_from: Option<String>,
    /// Every reply is printed twice, after all the earlier ones once more.
    pub repeat: bool,
    /// Of the replies to what one call of [`FarEnd::take`] typed only the last
    /// is printed.
    pub painted_once: bool,
    /// A line end after every so many characters of a text frame.
    pub wrap: Option<usize>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            framing: Framing::Osc,
            prompt: "far$ ".to_owned(),
            folder: "/home/me/project-a".to_owned(),
            unfit: None,
            silent: false,
            late_start: None,
            stall_after: None,
            dies_after: None,
            damaged: BTreeSet::new(),
            refuses_to_open: BTreeMap::new(),
            fails_to_store: BTreeMap::new(),
            lost: Vec::new(),
            mute_from: None,
            repeat: false,
            painted_once: false,
            wrap: None,
        }
    }
}

/// A file whose data is being read.
#[derive(Debug)]
struct Incoming {
    index: u64,
    name: String,
    replace: bool,
    lines: u64,
    read: u64,
    /// The digest that was announced, in hexadecimal.
    digest: String,
    data: Vec<u8>,
    /// A data line was not base64.
    garbled: bool,
}

#[derive(Debug)]
enum Mode {
    /// A shell at its prompt.
    Shell,
    /// The start line was entered and does not run yet.
    Late {
        /// What was typed since.
        typed: Vec<u8>,
    },
    /// The start script reads the receiver.
    AwaitScript,
    /// The receiver reads a frame.
    Frames,
    Data(Incoming),
}

#[derive(Debug)]
enum Output {
    Plain(Vec<u8>),
    Reply(String),
}

/// The far end of a send.
#[derive(Debug)]
pub struct FarEnd<S = Memory> {
    options: Options,
    storage: S,
    mode: Mode,
    /// Of the start line that was entered last.
    nonce: String,
    line: Vec<u8>,
    /// The byte before was a `\r`, whose `\n` is no second line end.
    after_return: bool,
    output: Vec<Output>,
    said: Vec<String>,
    muted: bool,
    /// Chunks read since the start.
    chunks: u64,
    ran: Vec<String>,
    interrupts: u32,
    ended: bool,
    died: bool,
}

impl FarEnd<Memory> {
    pub fn in_memory(options: Options) -> Self {
        Self::new(options, Memory::default())
    }
}

impl<S: Storage> FarEnd<S> {
    /// At a prompt, which the first [`take`](Self::take) returns.
    pub fn new(options: Options, storage: S) -> Self {
        let mut far = Self {
            options,
            storage,
            mode: Mode::Shell,
            nonce: String::new(),
            line: Vec::new(),
            after_return: false,
            output: Vec::new(),
            said: Vec::new(),
            muted: false,
            chunks: 0,
            ran: Vec::new(),
            interrupts: 0,
            ended: false,
            died: false,
        };
        far.prompt();
        far
    }

    /// Takes what was typed, split anywhere, and returns what is printed.
    pub fn take(&mut self, typed: &[u8]) -> Vec<u8> {
        for &byte in typed {
            self.byte(byte);
        }
        self.print()
    }

    /// Lets a late start line run now, and returns what is printed.
    pub fn wake(&mut self) -> Vec<u8> {
        self.run_late();
        self.print()
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    pub fn options_mut(&mut self) -> &mut Options {
        &mut self.options
    }

    pub fn storage(&self) -> &S {
        &self.storage
    }

    pub fn storage_mut(&mut self) -> &mut S {
        &mut self.storage
    }

    /// Whether the terminal there shows what is typed.
    pub fn echo(&self) -> bool {
        matches!(self.mode, Mode::Shell | Mode::Late { .. })
    }

    /// Whether the start script or the receiver runs and waits for a line.
    pub fn running(&self) -> bool {
        matches!(self.mode, Mode::AwaitScript | Mode::Frames | Mode::Data(_))
    }

    /// Whether they ran and have ended, with the shell back at its prompt.
    pub fn ended(&self) -> bool {
        self.ended
    }

    /// Whether the session ended, as [`Options::dies_after`] makes it.
    pub fn died(&self) -> bool {
        self.died
    }

    /// The lines the shell ran: all but blank ones, comments and the start
    /// line. The first thousand are kept.
    pub fn ran_at_shell(&self) -> &[String] {
        &self.ran
    }

    /// How often Ctrl+C reached the shell, or what it was busy with.
    pub fn shell_interrupts(&self) -> u32 {
        self.interrupts
    }

    /// Gives up the file whose data is awaited, as a far end that fails one by
    /// itself.
    #[cfg(test)]
    pub(super) fn abandon_file(&mut self) {
        self.mode = Mode::Frames;
    }

    fn byte(&mut self, byte: u8) {
        let second = byte == b'\n' && self.after_return;
        self.after_return = byte == b'\r';
        if second {
            return;
        }
        let byte = if byte == b'\n' { b'\r' } else { byte };
        match &mut self.mode {
            Mode::Shell => self.shell_byte(byte),
            Mode::Late { typed, .. } => {
                if byte == CTRL_C {
                    // It would end whatever the shell is busy with.
                    self.interrupts = self.interrupts.saturating_add(1);
                    return;
                }
                if typed.len() <= LINE_CAP {
                    typed.push(byte);
                }
                let enough = self.options.late_start.is_some_and(|n| typed.len() >= n);
                self.echoed(byte);
                if enough {
                    self.run_late();
                }
            }
            Mode::AwaitScript | Mode::Frames | Mode::Data(_) => match byte {
                CTRL_C => {
                    self.say("cancelled".to_owned());
                    self.leave();
                }
                CTRL_U => self.line.clear(),
                b'\r' => self.entered(),
                _ => {
                    if self.line.len() < LINE_CAP {
                        self.line.push(byte);
                    }
                }
            },
        }
    }

    fn plain(&mut self, bytes: &[u8]) {
        self.output.push(Output::Plain(bytes.to_vec()));
    }

    fn prompt(&mut self) {
        let prompt = if self.died {
            b"local$ ".to_vec()
        } else {
            self.options.prompt.clone().into_bytes()
        };
        self.output.push(Output::Plain(prompt));
    }

    fn echoed(&mut self, byte: u8) {
        match byte {
            b'\r' => self.plain(b"\r\n"),
            0x20..=0x7e | 0x80.. => self.plain(&[byte]),
            _ => {}
        }
    }

    fn shell_byte(&mut self, byte: u8) {
        match byte {
            CTRL_C => {
                self.interrupts = self.interrupts.saturating_add(1);
                self.line.clear();
                self.plain(b"^C\r\n");
                self.prompt();
            }
            CTRL_E => {}
            CTRL_U => {
                self.line.clear();
                self.plain(b"\r\x1b[K");
                self.prompt();
            }
            b'\r' => {
                self.echoed(byte);
                self.command();
            }
            0x20..=0x7e | 0x80.. if self.line.len() < LINE_CAP => {
                self.line.push(byte);
                self.echoed(byte);
            }
            _ => {}
        }
    }

    /// The shell gets a line.
    fn command(&mut self) {
        let line = String::from_utf8_lossy(&std::mem::take(&mut self.line)).into_owned();
        if let Some(nonce) = start_line(&line) {
            self.nonce = nonce.to_string();
            self.said.clear();
            self.muted = false;
            self.chunks = 0;
            self.ended = false;
            if self.options.late_start.is_some() {
                self.mode = Mode::Late { typed: Vec::new() };
            } else {
                self.launch();
            }
            return;
        }
        let said = line.trim_start();
        if !said.is_empty() && !said.starts_with('#') && self.ran.len() < RECORD_CAP {
            self.ran.push(line);
        }
        self.prompt();
    }

    fn run_late(&mut self) {
        if !matches!(self.mode, Mode::Late { .. }) {
            return;
        }
        if let Mode::Late { typed } = std::mem::replace(&mut self.mode, Mode::Shell) {
            self.line.clear();
            self.launch();
            // What was typed meanwhile is what it reads first.
            let late = self.options.late_start.take();
            for byte in typed {
                self.byte(byte);
            }
            self.options.late_start = late;
        }
    }

    /// The start script runs.
    fn launch(&mut self) {
        if let Some(why @ (Why::NoStty | Why::NoBase64)) = self.options.unfit {
            self.refuse(why);
        } else {
            self.mode = Mode::AwaitScript;
            self.say("boot".to_owned());
        }
    }

    /// The receiver starts.
    fn begin(&mut self) {
        if let Some(why) = self.options.unfit {
            self.refuse(why);
            return;
        }
        let mut folder = Vec::new();
        format::base64(self.options.folder.as_bytes(), &mut folder);
        self.say(format!("dir:{}", String::from_utf8_lossy(&folder)));
        self.say("ready".to_owned());
        self.mode = Mode::Frames;
    }

    fn refuse(&mut self, why: Why) {
        self.say(format!("fail:0:{}", word(why)));
        self.leave();
    }

    /// The script ends and the shell is back.
    fn leave(&mut self) {
        self.mode = Mode::Shell;
        self.line.clear();
        self.ended = true;
        self.prompt();
    }

    fn die(&mut self) {
        self.died = true;
        self.mode = Mode::Shell;
        self.line.clear();
        self.plain(b"\r\nConnection closed.\r\n");
        self.prompt();
    }

    /// The script or the receiver gets a line.
    fn entered(&mut self) {
        let line = std::mem::take(&mut self.line);
        match std::mem::replace(&mut self.mode, Mode::Frames) {
            Mode::AwaitScript => {
                let script = line.strip_prefix(b"#").and_then(decode);
                if script.as_deref() == Some(format::RECEIVER.as_bytes()) {
                    self.begin();
                } else {
                    // Not ours: a person at the keyboard, after a late start.
                    self.refuse(Why::Frame);
                }
            }
            Mode::Frames => self.frame(&line),
            Mode::Data(file) => self.data(file, &line),
            mode @ (Mode::Shell | Mode::Late { .. }) => self.mode = mode,
        }
    }

    fn frame(&mut self, line: &[u8]) {
        let line = String::from_utf8_lossy(line);
        let guard = format!("#{}", self.nonce);
        let words: Vec<&str> = line.split(' ').collect();
        let handled = match words.as_slice() {
            [first, "x"] if *first == guard => {
                self.say("bye".to_owned());
                self.leave();
                true
            }
            [first, "q", index, name] if *first == guard => self.question(index, name),
            [first, verb @ ("f" | "F"), index, lines, digest, name] if *first == guard => {
                self.open(*verb == "F", [index, lines], digest, name)
            }
            _ => false,
        };
        if !handled {
            self.refuse(Why::Frame);
        }
    }

    /// `false` if the frame cannot be read.
    fn question(&mut self, index: &str, name: &str) -> bool {
        let Ok(index) = index.parse::<u64>() else {
            return false;
        };
        let name = decode(name.as_bytes());
        let Some(name) = name.as_deref().and_then(bare) else {
            self.say(format!("fail:{index}:{}", word(Why::Name)));
            return true;
        };
        let answer = match self.storage.held(name) {
            Held::Nothing => "new",
            Held::File => "exists",
            Held::Other => "other",
        };
        self.say(format!("{answer}:{index}"));
        true
    }

    /// `false` if the frame cannot be read.
    fn open(&mut self, replace: bool, numbers: [&str; 2], digest: &str, name: &str) -> bool {
        let [index, lines] = numbers.map(|number| number.parse::<u64>().ok());
        let (Some(index), Some(lines)) = (index, lines) else {
            return false;
        };
        let name = decode(name.as_bytes());
        let Some(name) = name.as_deref().and_then(bare).map(str::to_owned) else {
            self.say(format!("fail:{index}:{}", word(Why::Name)));
            return true;
        };
        let refused = self.options.refuses_to_open.get(&name).copied();
        let refused = refused.or_else(|| match self.storage.held(&name) {
            Held::File if !replace => Some(Why::Exists),
            Held::Other => Some(Why::Exists),
            Held::Nothing | Held::File => (lines > LINES_CAP).then_some(Why::Write),
        });
        if let Some(why) = refused {
            self.say(format!("fail:{index}:{}", word(why)));
            return true;
        }
        self.say(format!("go:{index}"));
        let file = Incoming {
            index,
            name,
            replace,
            lines,
            read: 0,
            digest: digest.to_owned(),
            data: Vec::new(),
            garbled: false,
        };
        if self.options.dies_after == Some(0) {
            self.die();
        } else if lines == 0 {
            self.store(file);
        } else {
            self.mode = Mode::Data(file);
        }
        true
    }

    fn data(&mut self, mut file: Incoming, line: &[u8]) {
        match decode(line.strip_prefix(b"#").unwrap_or(line)) {
            Some(bytes) if file.data.len() + bytes.len() <= DATA_CAP => file.data.extend(bytes),
            Some(_) | None => file.garbled = true,
        }
        file.read += 1;
        let chunk = CHUNK_LINES as u64;
        if file.read.is_multiple_of(chunk) || file.read == file.lines {
            self.chunks += 1;
            if !self.stalled() {
                self.say(format!("ack:{}:{}", file.index, file.read.div_ceil(chunk)));
            }
            if self.options.dies_after == Some(self.chunks) {
                self.die();
                return;
            }
        }
        if file.read < file.lines {
            self.mode = Mode::Data(file);
        } else if !self.stalled() {
            self.store(file);
        }
    }

    fn stalled(&self) -> bool {
        self.options
            .stall_after
            .is_some_and(|most| self.chunks > most)
    }

    fn store(&mut self, mut file: Incoming) {
        if self.options.damaged.contains(&file.name) {
            match file.data.first_mut() {
                Some(byte) => *byte ^= 1,
                None => file.data.push(0),
            }
        }
        let mut sha = Sha256::new();
        sha.update(&file.data);
        let digest: String = sha.finish().iter().map(|b| format!("{b:02x}")).collect();
        let failed = if let Some(&why) = self.options.fails_to_store.get(&file.name) {
            Some(why)
        } else if file.garbled {
            Some(Why::Decode)
        } else if digest != file.digest {
            Some(Why::Mismatch)
        } else {
            match self.storage.keep(&file.name, file.data, file.replace) {
                Ok(()) => None,
                // Taken meanwhile: it cannot be moved into place.
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Some(Why::Rename),
                // Writing the data is part of decoding it there.
                Err(_) => Some(Why::Decode),
            }
        };
        match failed {
            Some(why) => self.say(format!("fail:{}:{}", file.index, word(why))),
            None => self.say(format!("ok:{}", file.index)),
        }
    }

    fn say(&mut self, payload: String) {
        let options = &self.options;
        let mutes = options.mute_from.as_ref();
        self.muted |= mutes.is_some_and(|from| payload.starts_with(from.as_str()));
        let lost = options.lost.iter().any(|lost| payload.starts_with(lost));
        if !options.silent && !self.muted && !lost {
            self.output.push(Output::Reply(payload));
        }
    }

    /// What is printed for one reply.
    fn framed(&self, payload: &str) -> Vec<u8> {
        let nonce = &self.nonce;
        // What is said last gets a line end, so that no prompt is written over
        // it; in text also the folder, which `ready` would overwrite.
        let last = payload == "bye" || payload == "cancelled" || payload.starts_with("fail:0:");
        let folder = self.options.framing == Framing::Text && payload.starts_with("dir:");
        let end = if last || folder { "\r\n" } else { "" };
        let frame = match self.options.framing {
            Framing::Text => {
                let mut text = format!("@@{MARKER}:{nonce}:{payload}:@@");
                if let Some(width) = self.options.wrap.filter(|&width| width > 0) {
                    let rows: Vec<String> = text
                        .as_bytes()
                        .chunks(width)
                        .map(|row| String::from_utf8_lossy(row).into_owned())
                        .collect();
                    text = rows.join("\r\n");
                }
                format!("\r{text}\x1b[K{end}")
            }
            Framing::Osc => format!("\x1b]5379;{MARKER};{nonce}:{payload}\x07{end}"),
        };
        frame.into_bytes()
    }

    fn print(&mut self) -> Vec<u8> {
        let output = std::mem::take(&mut self.output);
        let last = output
            .iter()
            .rposition(|output| matches!(output, Output::Reply(_)));
        let mut printed = Vec::new();
        for (place, output) in output.into_iter().enumerate() {
            match output {
                Output::Plain(bytes) => printed.extend(bytes),
                Output::Reply(_) if self.options.painted_once && last != Some(place) => {}
                Output::Reply(payload) if self.options.repeat => {
                    for old in &self.said {
                        printed.extend(self.framed(old));
                    }
                    printed.extend(self.framed(&payload));
                    printed.extend(self.framed(&payload));
                    if self.said.len() < RECORD_CAP {
                        self.said.push(payload);
                    }
                }
                Output::Reply(payload) => printed.extend(self.framed(&payload)),
            }
        }
        printed
    }
}

/// The nonce of a start line, if `line` is exactly one.
fn start_line(line: &str) -> Option<Nonce> {
    let (_, digits) = line.rsplit_once(' ')?;
    if digits.len() != 12 || !digits.is_ascii() {
        return None;
    }
    let mut bytes = [0; 6];
    for (place, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digits[place * 2..place * 2 + 2], 16).ok()?;
    }
    let nonce = Nonce(bytes);
    let typed = format::start(nonce).line;
    (typed.strip_suffix(b"\r") == Some(line.as_bytes())).then_some(nonce)
}

/// The name that the bytes of a frame stand for, if it is a bare one.
fn bare(name: &[u8]) -> Option<&str> {
    let name = std::str::from_utf8(name).ok()?;
    let bare = !matches!(name, "" | "." | "..") && name.len() <= 255 && !name.contains(['/', '\0']);
    bare.then_some(name)
}

/// The word of the protocol for a failure.
fn word(why: Why) -> &'static str {
    WHYS.iter()
        .find(|(_, of)| *of == why)
        .map_or("frame", |(word, _)| word)
}

#[cfg(test)]
mod tests {
    use super::super::{FarName, Reply, ReplyScanner};
    use super::*;

    const NONCE: Nonce = Nonce([0x01, 0x23, 0x45, 0x67, 0x89, 0xab]);

    /// The far end and the replies found in what it printed.
    struct At {
        far: FarEnd,
        scanner: ReplyScanner,
        printed: Vec<u8>,
    }

    impl At {
        fn new(options: Options) -> Self {
            Self {
                far: FarEnd::in_memory(options),
                scanner: ReplyScanner::new(NONCE),
                printed: Vec::new(),
            }
        }

        fn read(&mut self, printed: Vec<u8>) -> Vec<Reply> {
            let mut replies = Vec::new();
            self.scanner
                .feed(&printed, &mut |reply| replies.push(reply));
            self.printed = printed;
            replies
        }

        fn types(&mut self, typed: &[u8]) -> Vec<Reply> {
            let printed = self.far.take(typed);
            self.read(printed)
        }

        /// Types the two lines of the start.
        fn starts(&mut self) -> Vec<Reply> {
            let start = format::start(NONCE);
            let mut replies = self.types(&[CTRL_E, CTRL_U]);
            replies.extend(self.types(&start.line));
            replies.extend(self.types(&start.receiver));
            replies
        }

        fn opens(&mut self, replace: bool, index: usize, name: &str, data: &[u8]) -> Vec<Reply> {
            let mut sha = Sha256::new();
            sha.update(data);
            let lines = data.len().div_ceil(57) as u64;
            let name = FarName::new(name.as_ref()).unwrap();
            let frame = format::store(NONCE, replace, index, lines, &sha.finish(), &name);
            self.types(&frame)
        }

        fn sends(&mut self, index: usize, name: &str, data: &[u8]) -> Vec<Reply> {
            let mut replies = self.opens(false, index, name, data);
            if !data.is_empty() {
                replies.extend(self.types(&format::data(data, 57)));
            }
            replies
        }
    }

    fn start_replies() -> [Reply; 3] {
        let folder = Reply::Dir("/home/me/project-a".to_owned());
        [Reply::Boot, folder, Reply::Ready]
    }

    #[test]
    fn a_send_as_it_should_be() {
        let mut at = At::new(Options::default());
        assert_eq!(at.types(b""), []);
        assert_eq!(at.printed, b"far$ ");
        assert!(at.far.echo() && !at.far.running() && !at.far.ended());
        assert_eq!(at.starts(), start_replies());
        assert!(!at.far.echo() && at.far.running());
        let name = FarName::new("a".as_ref()).unwrap();
        assert_eq!(at.types(&format::ask(NONCE, 1, &name)), [Reply::New(1)]);
        let data = vec![7; 216 * 57 + 1];
        let replies = [
            Reply::Go(1),
            Reply::Ack(1, 1),
            Reply::Ack(1, 2),
            Reply::Ok(1),
        ];
        assert_eq!(at.sends(1, "a", &data), replies);
        assert_eq!(at.far.storage().files["a"], data);
        assert_eq!(at.types(&format::ask(NONCE, 2, &name)), [Reply::Exists(2)]);
        // A new file never replaces; `F` does.
        assert_eq!(at.sends(3, "a", b""), [Reply::Fail(3, Why::Exists)]);
        let replies = [Reply::Go(4), Reply::Ok(4)];
        assert_eq!(at.opens(true, 4, "a", b""), replies);
        assert_eq!(at.far.storage().files["a"], b"");
        assert_eq!(at.types(&format::end(NONCE)), [Reply::Bye]);
        assert!(at.printed.ends_with(b"\x07\r\nfar$ "));
        assert!(at.far.echo() && at.far.ended() && !at.far.running());
        assert!(at.far.ran_at_shell().is_empty());
        assert_eq!(at.far.shell_interrupts(), 0);
    }

    #[test]
    fn only_the_start_line_itself_is_recognised() {
        let line = String::from_utf8(format::start(NONCE).line).unwrap();
        let line = line.strip_suffix('\r').unwrap();
        assert_eq!(start_line(line), Some(NONCE));
        for other in [
            line.trim_start().to_owned(),
            format!(" {line}"),
            format!("{line} "),
            line.replace("sh -c", "sh -ce"),
            line.replace(format::START, "echo"),
            line.replace("89ab", "89AB"),
            line.replace("89ab", "89a"),
            line.replace("89ab", "89xx"),
            line.replace("89ab", "89ą"),
        ] {
            assert_eq!(start_line(&other), None, "{other}");
            let mut at = At::new(Options::default());
            at.types(other.as_bytes());
            assert_eq!(at.types(b"\r"), []);
            assert!(!at.far.running());
            assert_eq!(at.far.ran_at_shell().len(), 1, "{other}");
        }
    }

    #[test]
    fn what_reaches_the_shell_is_recorded() {
        let mut at = At::new(Options::default());
        at.types(b"# a comment\r   #another\r\r   \r");
        assert!(at.far.ran_at_shell().is_empty());
        at.types(b"rm -r x\r\nls\nmistake");
        at.types(&[CTRL_U]);
        at.types(b"pwd\r");
        assert_eq!(at.far.ran_at_shell(), ["rm -r x", "ls", "pwd"]);
        assert_eq!(at.far.shell_interrupts(), 0);
        at.types(b"half");
        at.types(&[CTRL_C]);
        at.types(b"\r");
        assert_eq!(at.far.shell_interrupts(), 1);
        assert_eq!(at.far.ran_at_shell().len(), 3);
        // What is typed shows.
        at.types(b"ab");
        assert_eq!(at.printed, b"ab");
    }

    #[test]
    fn a_line_that_is_no_frame_ends_the_receiver() {
        for line in [
            "ls",
            "#0123456789ab y",
            "#ffffffffffff x",
            "#0123456789ab q x",
        ] {
            let mut at = At::new(Options::default());
            at.starts();
            let replies = at.types(format!("{line}\r").as_bytes());
            assert_eq!(replies, [Reply::Fail(0, Why::Frame)], "{line}");
            assert!(at.far.ended() && at.far.echo());
        }
        // A name with a folder in it.
        let mut at = At::new(Options::default());
        at.starts();
        let mut frame = format!("#{NONCE} f 1 0 00 ").into_bytes();
        format::base64(b"../x", &mut frame);
        frame.push(b'\r');
        assert_eq!(at.types(&frame), [Reply::Fail(1, Why::Name)]);
    }

    #[test]
    fn ctrl_c_ends_the_script_and_restores_the_echo() {
        for data in [false, true] {
            let mut at = At::new(Options::default());
            at.starts();
            if data {
                at.opens(false, 1, "a", &[1; 100]);
            }
            assert!(!at.far.echo());
            assert_eq!(at.types(&[CTRL_C]), [Reply::Cancelled]);
            assert!(at.printed.ends_with(b"\r\nfar$ "));
            assert!(at.far.echo() && at.far.ended());
            assert_eq!(at.far.shell_interrupts(), 0);
            assert!(at.far.storage().files.is_empty());
        }
    }

    #[test]
    fn a_far_end_that_cannot_run() {
        for (why, booted) in [
            (Why::NoBase64, false),
            (Why::NoStty, false),
            (Why::NoSha256, true),
            (Why::NotWritable, true),
        ] {
            let mut at = At::new(Options {
                unfit: Some(why),
                ..Options::default()
            });
            let start = format::start(NONCE);
            let mut replies = at.types(&start.line);
            if booted {
                replies.extend(at.types(&start.receiver));
                assert_eq!(replies, [Reply::Boot, Reply::Fail(0, why)]);
            } else {
                assert_eq!(replies, [Reply::Fail(0, why)]);
            }
            assert!(at.far.ended() && at.far.echo());
        }
    }

    #[test]
    fn a_far_end_that_says_nothing() {
        let mut at = At::new(Options {
            silent: true,
            ..Options::default()
        });
        assert_eq!(at.starts(), []);
        assert!(at.far.running() && !at.far.echo());
    }

    #[test]
    fn a_late_start() {
        let late = |bytes| Options {
            late_start: Some(bytes),
            ..Options::default()
        };
        let mut at = At::new(late(usize::MAX));
        assert_eq!(at.types(&format::start(NONCE).line), []);
        assert!(at.far.echo() && !at.far.running());
        let printed = at.far.wake();
        assert_eq!(at.read(printed), [Reply::Boot]);
        // A person presses Enter: the script ends.
        assert_eq!(at.types(b"\r"), [Reply::Fail(0, Why::Frame)]);
        assert!(at.far.ended() && at.far.echo());
        assert!(at.far.ran_at_shell().is_empty());

        // After so many bytes, which the script then reads.
        let mut at = At::new(late(3));
        at.types(&format::start(NONCE).line);
        assert_eq!(at.types(b"ab"), []);
        let replies = [Reply::Boot, Reply::Fail(0, Why::Frame)];
        assert_eq!(at.types(b"\r"), replies);
        assert!(at.far.ended());

        // Ctrl+C before it runs ends what the shell is busy with.
        let mut at = At::new(late(usize::MAX));
        at.types(&format::start(NONCE).line);
        at.types(&[CTRL_C]);
        assert_eq!(at.far.shell_interrupts(), 1);
    }

    #[test]
    fn a_far_end_that_stalls() {
        let mut at = At::new(Options {
            stall_after: Some(1),
            ..Options::default()
        });
        at.starts();
        let data = vec![7; 216 * 57 * 2];
        assert_eq!(at.sends(1, "a", &data), [Reply::Go(1), Reply::Ack(1, 1)]);
        assert!(at.far.storage().files.is_empty());
        assert_eq!(at.types(&[CTRL_C]), [Reply::Cancelled]);
    }

    #[test]
    fn a_session_that_dies() {
        for (chunks, replies) in [
            (0, vec![Reply::Go(1)]),
            (1, vec![Reply::Go(1), Reply::Ack(1, 1)]),
        ] {
            let mut at = At::new(Options {
                dies_after: Some(chunks),
                ..Options::default()
            });
            at.starts();
            // The rest of the data reaches the shell on this side.
            assert_eq!(at.sends(1, "a", &vec![7; 216 * 57 * 2]), replies);
            assert!(at.far.died() && at.far.echo() && !at.far.running());
            assert!(at.far.ran_at_shell().is_empty());
            at.types(b"#x\rls\r");
            assert_eq!(at.far.ran_at_shell(), ["ls"]);
            assert!(at.printed.ends_with(b"local$ "));
            assert!(at.far.storage().files.is_empty());
        }
    }

    #[test]
    fn files_that_fail() {
        let name = || "a".to_owned();
        for (options, data, why) in [
            (
                Options {
                    damaged: BTreeSet::from([name()]),
                    ..Options::default()
                },
                &b"text"[..],
                Why::Mismatch,
            ),
            (
                Options {
                    damaged: BTreeSet::from([name()]),
                    ..Options::default()
                },
                b"",
                Why::Mismatch,
            ),
            (
                Options {
                    fails_to_store: BTreeMap::from([(name(), Why::Decode)]),
                    ..Options::default()
                },
                b"text",
                Why::Decode,
            ),
        ] {
            let mut at = At::new(options);
            at.starts();
            let replies = at.sends(1, "a", data);
            assert_eq!(replies.last(), Some(&Reply::Fail(1, why)));
            assert!(at.far.storage().files.is_empty() && at.far.running());
        }
        let mut at = At::new(Options {
            refuses_to_open: BTreeMap::from([(name(), Why::NotWritable)]),
            ..Options::default()
        });
        at.starts();
        assert_eq!(at.sends(1, "a", b""), [Reply::Fail(1, Why::NotWritable)]);
    }

    #[test]
    fn data_that_is_not_what_was_announced() {
        let mut at = At::new(Options::default());
        at.starts();
        at.opens(false, 1, "a", b"text");
        // Filler in place of the data.
        let replies = at.types(&format::filler(1));
        assert_eq!(replies, [Reply::Ack(1, 1), Reply::Fail(1, Why::Mismatch)]);
        at.opens(false, 2, "a", b"text");
        let replies = at.types(b"#!!!!\r");
        assert_eq!(replies, [Reply::Ack(2, 1), Reply::Fail(2, Why::Decode)]);
    }

    #[test]
    fn a_storage_that_cannot_keep_a_file() {
        struct Full;
        impl Storage for Full {
            fn held(&self, _: &str) -> Held {
                Held::Nothing
            }
            fn keep(&mut self, _: &str, _: Vec<u8>, _: bool) -> io::Result<()> {
                Err(io::ErrorKind::StorageFull.into())
            }
        }
        let mut far = FarEnd::new(Options::default(), Full);
        let start = format::start(NONCE);
        far.take(&start.line);
        far.take(&start.receiver);
        let name = FarName::new("a".as_ref()).unwrap();
        let mut sha = Sha256::new();
        sha.update(b"");
        let printed = far.take(&format::store(NONCE, false, 1, 0, &sha.finish(), &name));
        let mut replies = Vec::new();
        ReplyScanner::new(NONCE).feed(&printed, &mut |reply| replies.push(reply));
        assert_eq!(replies, [Reply::Go(1), Reply::Fail(1, Why::Decode)]);
    }

    #[test]
    fn replies_that_are_lost_repeated_or_wrapped() {
        let mut at = At::new(Options {
            lost: vec!["dir".to_owned()],
            ..Options::default()
        });
        assert_eq!(at.starts(), [Reply::Boot, Reply::Ready]);

        let mut at = At::new(Options {
            mute_from: Some("ready".to_owned()),
            ..Options::default()
        });
        assert_eq!(at.starts().len(), 2);
        assert_eq!(at.types(&format::end(NONCE)), []);

        let mut at = At::new(Options {
            repeat: true,
            ..Options::default()
        });
        at.types(&format::start(NONCE).line);
        let refused = Reply::Fail(0, Why::Frame);
        let replies = [Reply::Boot, refused.clone(), refused];
        assert_eq!(at.types(b"x\r"), replies);
        let mut at = At::new(Options {
            repeat: true,
            ..Options::default()
        });
        let replies = at.starts();
        assert_eq!(&replies[..2], [Reply::Boot, Reply::Boot]);
        assert!(replies.len() > 6);

        let mut at = At::new(Options {
            framing: Framing::Text,
            painted_once: true,
            ..Options::default()
        });
        assert_eq!(at.starts(), [Reply::Boot, Reply::Ready]);

        let mut at = At::new(Options {
            framing: Framing::Text,
            wrap: Some(10),
            ..Options::default()
        });
        assert_eq!(at.starts(), start_replies());
        let printed = String::from_utf8(at.printed.clone()).unwrap();
        assert!(
            !printed.contains(&format!("@@{MARKER}:{NONCE}")),
            "{printed:?}"
        );

        // The default is the string framing, with no line end after the folder;
        // in text `ready` would overwrite it.
        for (framing, between) in [(Framing::Osc, "\x07\x1b]"), (Framing::Text, "\r\n\r@@")] {
            let mut at = At::new(Options {
                framing,
                ..Options::default()
            });
            assert_eq!(at.starts(), start_replies());
            let printed = String::from_utf8(at.printed.clone()).unwrap();
            assert!(printed.contains(between), "{printed:?}");
        }
        assert_eq!(Options::default().framing, Framing::Osc);
    }

    /// The start script answers every line that is not the receiver.
    #[test]
    fn a_receiver_line_that_is_not_the_receiver() {
        let mut other = b"#".to_vec();
        format::base64(b"echo", &mut other);
        let other = String::from_utf8(other).unwrap();
        let mut unguarded = String::from_utf8(format::start(NONCE).receiver).unwrap();
        unguarded = unguarded.trim_start_matches('#').trim_end().to_owned();
        for line in ["", "x", "#", "#!!!!", &other, &unguarded] {
            let mut at = At::new(Options::default());
            assert_eq!(at.types(&format::start(NONCE).line), [Reply::Boot]);
            let replies = at.types(format!("{line}\r").as_bytes());
            assert_eq!(replies, [Reply::Fail(0, Why::Frame)], "{line}");
            assert!(at.far.ended() && at.far.echo());
        }
        let mut at = At::new(Options::default());
        at.types(&format::start(NONCE).line);
        assert_eq!(at.types(&[CTRL_C]), [Reply::Cancelled]);
        assert!(at.far.ended());
    }

    #[test]
    fn names_and_what_is_in_their_way() {
        let mut at = At::new(Options {
            prompt: "me@there> ".to_owned(),
            ..Options::default()
        });
        at.far.storage_mut().others.insert("d".to_owned());
        assert_eq!(at.types(b""), []);
        assert_eq!(at.printed, b"me@there> ");
        at.starts();
        // Not bare, or not base64: the question and the file fail alike.
        for name in ["", ".", "..", "a/b"] {
            let mut encoded = Vec::new();
            format::base64(name.as_bytes(), &mut encoded);
            let encoded = String::from_utf8(encoded).unwrap();
            let question = format!("#{NONCE} q 1 {encoded}\r");
            let refused = [Reply::Fail(1, Why::Name)];
            assert_eq!(at.types(question.as_bytes()), refused, "{name}");
            let store = format!("#{NONCE} f 1 0 00 {encoded}\r");
            assert_eq!(at.types(store.as_bytes()), refused, "{name}");
        }
        let question = format!("#{NONCE} q 2 !!\r");
        assert_eq!(at.types(question.as_bytes()), [Reply::Fail(2, Why::Name)]);
        let name = FarName::new("d".as_ref()).unwrap();
        assert_eq!(at.types(&format::ask(NONCE, 3, &name)), [Reply::Other(3)]);
        for replace in [false, true] {
            let replies = at.opens(replace, 3, "d", b"");
            assert_eq!(replies, [Reply::Fail(3, Why::Exists)]);
        }
        at.types(&format::end(NONCE));
        assert!(at.printed.ends_with(b"me@there> "));
    }

    #[test]
    fn a_line_beyond_the_limit_is_cut() {
        let mut at = At::new(Options::default());
        at.types(&[b'a'; 10_000]);
        at.types(b"\r");
        assert_eq!(at.far.ran_at_shell()[0].len(), LINE_CAP);
    }
}
