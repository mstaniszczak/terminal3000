//! The engine run against the model of the far end.

use std::collections::BTreeMap;
use std::mem::discriminant;

use super::format::MARKER;
use super::model::{FarEnd, Framing, Options};
use super::*;
use crate::transfer::{Feed, Phase};

const NONCE: Nonce = Nonce([0x01, 0x23, 0x45, 0x67, 0x89, 0xab]);
const ID: &str = "0123456789ab";
fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut sha = Sha256::new();
    sha.update(bytes);
    sha.finish()
}

/// An input that is on its way to the engine.
#[derive(Debug, Clone)]
enum Coming {
    Reply(Reply),
    Block(usize, Vec<u8>),
    End(usize, u64, [u8; 32]),
    Failed(usize, String),
    Changed(usize),
    Answer(Answer),
    Cancel,
    SessionEnded,
    PaneClosed,
    Deaf,
    Abandon,
    /// The time, a moment before the deadline or at it.
    Early,
    Time,
}

/// The engine, the files of this side, the far end and what goes between.
struct Run {
    sender: Sender,
    scanner: ReplyScanner,
    far: FarEnd,
    disk: Vec<Vec<u8>>,
    offsets: Vec<usize>,
    now: Instant,
    inbox: VecDeque<Coming>,
    typed: Vec<Vec<u8>>,
    events: Vec<Event>,
    feed: Feed,
    report: Option<Report>,
    finished: bool,
    asked_large: Option<(u64, Option<String>)>,
    overwrite: bool,
    large: Answer,
    /// Questions stay open.
    silent_user: bool,
    /// What the file of an item holds once it has been hashed.
    changes: BTreeMap<usize, Vec<u8>>,
    /// The item whose reading fails after so many blocks.
    read_fails: Option<(usize, usize)>,
    /// Longest block given to one read.
    block_cap: usize,
    random: u64,
    heard_start: bool,
    gone: bool,
    /// Data is typed and no reply to it has been taken.
    in_flight: bool,
}

struct Setup {
    limits: Limits,
    files: Vec<(&'static str, Vec<u8>)>,
}

impl Setup {
    fn new(files: &[(&'static str, usize)]) -> Self {
        let files = files
            .iter()
            .enumerate()
            .map(|(place, &(name, len))| {
                let content = (0..len).map(|at| (at * 7 + place) as u8).collect();
                (name, content)
            })
            .collect();
        Self {
            limits: Limits::default(),
            files,
        }
    }

    fn items(&self) -> Vec<Item> {
        self.files
            .iter()
            .map(|(name, content)| Item {
                source: PathBuf::from(format!("from/{name}")),
                name: FarName::new(name.as_ref()).unwrap(),
                len: content.len() as u64,
            })
            .collect()
    }

    fn run(&self) -> Run {
        self.run_against(|_| {})
    }

    /// A far end that is prepared before it sees the start line.
    fn run_against(&self, prepare: impl FnOnce(&mut Options)) -> Run {
        let now = Instant::now();
        let sender = Sender::new(self.items(), NONCE, self.limits.clone(), now);
        let mut run = Run {
            sender,
            scanner: ReplyScanner::new(NONCE),
            far: FarEnd::in_memory(Options::default()),
            disk: self.files.iter().map(|(_, c)| c.clone()).collect(),
            offsets: vec![0; self.files.len()],
            now,
            inbox: VecDeque::new(),
            typed: Vec::new(),
            events: Vec::new(),
            feed: Feed::default(),
            report: None,
            finished: false,
            asked_large: None,
            overwrite: true,
            large: Answer::SendLarge,
            silent_user: false,
            changes: BTreeMap::new(),
            read_fails: None,
            block_cap: usize::MAX,
            random: 1,
            heard_start: false,
            gone: false,
            in_flight: false,
        };
        prepare(run.far.options_mut());
        run.drain();
        run
    }
}

impl Run {
    fn random(&mut self, below: usize) -> usize {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random % below as u64) as usize
    }

    fn drain(&mut self) {
        while let Some(action) = self.sender.next_action() {
            assert!(!self.finished, "{action:?} after the end");
            match action {
                Action::Type(bytes) => self.write(bytes),
                Action::Digest { item } => {
                    let content = &self.disk[item];
                    let end = Coming::End(item, content.len() as u64, digest(content));
                    self.inbox.push_back(end);
                    self.offsets[item] = 0;
                    if let Some(changed) = self.changes.remove(&item) {
                        self.disk[item] = changed;
                    }
                }
                Action::Read { item, max } => {
                    assert!(max > 0 && max <= 216 * 57, "{max}");
                    if let Some((failing, left)) = &mut self.read_fails
                        && *failing == item
                    {
                        if *left == 0 {
                            self.inbox
                                .push_back(Coming::Failed(item, "the disk is gone".to_owned()));
                            continue;
                        }
                        *left -= 1;
                    }
                    let at = self.offsets[item].min(self.disk[item].len());
                    let len = max.min(self.block_cap).min(self.disk[item].len() - at);
                    let block = self.disk[item][at..at + len].to_vec();
                    self.offsets[item] = at + len;
                    self.inbox.push_back(Coming::Block(item, block));
                }
                Action::Event(event) => {
                    match &event {
                        Event::Finished(report) => {
                            assert!(self.report.is_none(), "two reports");
                            self.report = Some(report.clone());
                        }
                        Event::Asked if !self.silent_user => {
                            let answer = Answer::Overwrite(self.overwrite);
                            self.inbox.push_back(Coming::Answer(answer));
                        }
                        _ => {}
                    }
                    self.feed.apply(event.clone(), self.now);
                    self.events.push(event);
                }
                Action::AskLarge { bytes, folder } => {
                    self.asked_large = Some((bytes, folder));
                    if !self.silent_user {
                        self.inbox.push_back(Coming::Answer(self.large));
                    }
                }
                Action::CheckSession => {
                    if self.far.died() {
                        self.gone = true;
                        self.sender.take(Input::SessionEnded, self.now);
                    }
                }
                Action::Finish => self.finished = true,
            }
        }
    }

    /// Checks what may be typed, gives it to the far end and takes what that
    /// shows apart at random.
    fn write(&mut self, bytes: Vec<u8>) {
        assert!(!self.gone, "typed after the session ended: {bytes:?}");
        let text = String::from_utf8(bytes.clone()).unwrap();
        // A write of nothing is not harmless everywhere.
        assert!(!bytes.is_empty(), "an empty line to type");
        assert!(!text.contains(&format!("@@{MARKER}:")));
        assert!(!text.contains(&format!("\x1b]5379;{MARKER}")));
        // Everything after the start line is guarded.
        if self.typed.len() >= 3 && bytes != [format::CTRL_C] {
            assert!(text.ends_with('\r'), "{text:?}");
            for line in text.split_terminator('\r') {
                assert!(line.starts_with('#'), "{line:?}");
            }
        }
        if bytes == [format::CTRL_C] {
            assert!(self.heard_start, "Ctrl+C before the receiver was heard");
        }
        let receiver = format::start(NONCE).receiver;
        let data_lines = text
            .split_terminator('\r')
            .filter(|_| bytes != receiver)
            .filter(|line| line.starts_with('#') && !line.contains(' '))
            .count();
        if data_lines > 0 {
            assert!(data_lines <= 216, "{data_lines}");
            assert!(!self.in_flight, "a second chunk before the first was read");
            self.in_flight = true;
        }
        self.typed.push(bytes.clone());
        let shown = self.far.take(&bytes);
        // Nothing but comments ever reaches a prompt, and no Ctrl+C.
        assert_eq!(self.far.ran_at_shell(), [""; 0], "{text:?}");
        assert_eq!(self.far.shell_interrupts(), 0, "{text:?}");
        let mut rest = shown.as_slice();
        while !rest.is_empty() {
            let size = 1 + self.random(40);
            let (part, after) = rest.split_at(size.min(rest.len()));
            let inbox = &mut self.inbox;
            self.scanner
                .feed(part, &mut |reply| inbox.push_back(Coming::Reply(reply)));
            rest = after;
        }
    }

    fn give(&mut self, coming: Coming) {
        let block;
        let input = match coming {
            Coming::Reply(reply) => {
                self.heard_start |= matches!(reply, Reply::Boot | Reply::Ready);
                let read = matches!(reply, Reply::Ack(..) | Reply::Ok(_) | Reply::Fail(..));
                if read && awaited(&self.sender, &reply) {
                    self.in_flight = false;
                }
                Input::Reply(reply)
            }
            Coming::Block(item, bytes) => {
                block = bytes;
                Input::Block {
                    item,
                    bytes: &block,
                }
            }
            Coming::End(item, len, digest) => Input::EndOfFile { item, len, digest },
            Coming::Failed(item, why) => Input::ReadFailed { item, why },
            Coming::Changed(item) => Input::Changed { item },
            Coming::Answer(answer) => {
                if matches!(answer, Answer::Overwrite(_)) {
                    self.feed.answered();
                }
                Input::Answer(answer)
            }
            Coming::Cancel => Input::Cancel,
            Coming::SessionEnded => {
                self.gone = true;
                Input::SessionEnded
            }
            Coming::PaneClosed => {
                self.gone = true;
                Input::PaneClosed
            }
            Coming::Deaf => Input::Deaf,
            Coming::Abandon => {
                self.gone = true;
                Input::Abandon
            }
            Coming::Early => {
                if let Some(deadline) = self.sender.deadline() {
                    self.now = self.now.max(deadline - Duration::from_millis(1));
                }
                Input::Time
            }
            Coming::Time => {
                if let Some(deadline) = self.sender.deadline() {
                    self.now = self.now.max(deadline);
                }
                Input::Time
            }
        };
        self.sender.take(input, self.now);
        self.drain();
    }

    fn step(&mut self) {
        let coming = self.inbox.pop_front().unwrap_or_else(|| {
            assert!(self.sender.deadline().is_some(), "nothing can happen");
            Coming::Time
        });
        self.give(coming);
    }

    fn finish(&mut self) -> Report {
        for _ in 0..100_000 {
            if self.finished {
                assert_eq!(self.sender.deadline(), None);
                return self.report.clone().expect("a report");
            }
            self.step();
        }
        panic!("the send does not end");
    }

    fn until(&mut self, state: State) {
        for _ in 0..1000 {
            if discriminant(&self.sender.state) == discriminant(&state) {
                return;
            }
            self.step();
        }
        panic!("{state:?} is not reached");
    }

    /// The same with the file at `place` as the current one.
    fn until_file(&mut self, state: State, place: usize) {
        for _ in 0..1000 {
            let there = match state {
                State::Probing(_) => self.sender.state == State::Probing(place),
                _ => {
                    discriminant(&self.sender.state) == discriminant(&state)
                        && self.sender.done == place
                }
            };
            if there {
                return;
            }
            self.step();
        }
        panic!("{state:?} of file {place} is not reached");
    }

    fn interrupts(&self) -> usize {
        let typed = self.typed.iter();
        typed.filter(|t| **t == [format::CTRL_C]).count()
    }

    fn failures(&self) -> Vec<(String, String)> {
        let report = self.report.as_ref().unwrap();
        report
            .failed
            .iter()
            .map(|(path, why)| {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                (name, why.clone())
            })
            .collect()
    }
}

/// Whether the engine waits for `reply`.
fn awaited(sender: &Sender, reply: &Reply) -> bool {
    let current = |index: u32| is(index, sender.done);
    let flight = &sender.flight;
    match (sender.state, reply) {
        (State::Done, _) => false,
        (_, Reply::Fail(0, _)) => true,
        (_, Reply::Cancelled | Reply::Bye) => true,
        (State::Boot, reply) => *reply == Reply::Boot,
        (State::Hello, reply) => matches!(reply, Reply::Dir(_) | Reply::Ready),
        (
            State::Probing(at),
            Reply::New(i) | Reply::Exists(i) | Reply::Other(i) | Reply::Fail(i, _),
        ) => is(*i, at),
        (State::Opening, Reply::Go(i) | Reply::Fail(i, _)) => current(*i),
        (State::Reading | State::Checking, Reply::Fail(i, _)) => current(*i),
        (State::Awaiting, Reply::Ack(i, n)) => {
            current(*i) && u64::from(*n) == flight.chunks && flight.acked < flight.chunks
        }
        (State::Awaiting, Reply::Fail(i, _)) => current(*i),
        (State::Awaiting | State::Aborting, Reply::Ok(i)) => current(*i) && flight.complete,
        (State::Aborting, Reply::Fail(i, _)) => current(*i) && flight.open,
        _ => false,
    }
}

fn failed(name: &str, why: &str) -> (String, String) {
    (name.to_owned(), why.to_owned())
}

/// Several files, one of more than two chunks, one empty, one there already,
/// and enough in all for the question.
fn several() -> Setup {
    let mut setup = Setup::new(&[
        ("big.bin", 216 * 57 * 2 + 100),
        ("there.txt", 500),
        ("empty", 0),
        ("zażółć 😀.txt", 58),
    ]);
    setup.limits.warn_bytes = 1000;
    setup
}

#[test]
fn several_files_arrive() {
    for seed in 1..60 {
        for (text, overwrite) in [(false, true), (true, false), (true, true)] {
            let setup = several();
            let mut run = setup.run();
            run.random = seed;
            run.overwrite = overwrite;
            run.block_cap = if seed % 2 == 0 { 1000 } else { usize::MAX };
            if text {
                run.far.options_mut().framing = Framing::Text;
            }
            run.far
                .storage_mut()
                .files
                .insert("there.txt".to_owned(), b"old".to_vec());
            let report = run.finish();
            let expected = Report {
                copied: 3,
                overwritten: u64::from(overwrite),
                skipped: u64::from(!overwrite),
                ..Report::default()
            };
            assert_eq!(report, expected);
            assert_eq!(failure_line(&report), None);
            for (name, content) in &setup.files {
                let kept = *name == "there.txt" && !overwrite;
                let content = if kept { &b"old"[..] } else { content };
                assert_eq!(run.far.storage().files[*name], content, "{name}");
            }
            assert!(run.far.ended() && run.far.echo());
            assert_eq!(run.interrupts(), 0);
            let end = format!("#{ID} x\r").into_bytes();
            assert_eq!(run.typed.last(), Some(&end));
            let total: u64 = setup.items().iter().map(|item| item.len).sum();
            let folder = "/home/me/project-a";
            let painted_once = run.far.options().painted_once;
            assert_eq!(run.sender.folder(), (!painted_once).then_some(folder));
            assert_eq!(run.asked_large, Some((total, Some(folder.to_owned()))));
            let status = run.feed.status();
            assert_eq!(status.phase, Phase::Finished);
            assert_eq!((status.files, status.files_done), (4, 4));
            assert_eq!((status.bytes, status.bytes_done), (total, total));
            assert_eq!(status.existing.as_ref(), [PathBuf::from("there.txt")]);
        }
    }
}

#[test]
fn progress_follows_what_was_read() {
    let mut run = Setup::new(&[("a", 216 * 57 * 2 + 1), ("b", 3)]).run();
    run.finish();
    let progress: Vec<(u64, u64)> = run
        .events
        .iter()
        .filter_map(|event| match event {
            Event::Progress {
                files_done,
                bytes_done,
            } => Some((*files_done, *bytes_done)),
            _ => None,
        })
        .collect();
    let (chunk, len) = (216 * 57, 216 * 57 * 2 + 1);
    let expected = [
        (0, chunk),
        (0, chunk * 2),
        (0, len),
        (1, len),
        (1, len + 3),
        (2, len + 3),
    ];
    assert_eq!(progress, expected);
    assert!(matches!(
        &run.events[0],
        Event::Planned { files: 2, existing, .. } if existing.is_empty()
    ));
}

#[test]
fn small_limits_are_made_whole() {
    let mut setup = Setup::new(&[("a", 10)]);
    setup.limits.line_bytes = 5;
    setup.limits.chunk_lines = 0;
    let mut run = setup.run();
    run.until(State::Reading);
    assert_eq!(run.sender.limits.line_bytes, 3);
    assert_eq!(run.sender.limits.chunk_lines, 1);
}

/// A row painted again, and a row painted once after two replies.
#[test]
fn replies_that_repeat_or_get_lost() {
    for (repaints, coalesces) in [(true, false), (false, true), (true, true)] {
        for framing in [Framing::Osc, Framing::Text] {
            let setup = several();
            let mut run = setup.run();
            run.far.options_mut().framing = framing;
            run.far.options_mut().repeat = repaints;
            run.far.options_mut().painted_once = coalesces;
            run.far
                .storage_mut()
                .files
                .insert("there.txt".to_owned(), Vec::new());
            let report = run.finish();
            assert_eq!((report.copied, report.overwritten), (3, 1));
            assert!(report.failed.is_empty() && report.cut_short.is_none());
            assert_eq!(run.interrupts(), 0);
        }
    }
}

#[test]
fn replies_out_of_order_are_ignored() {
    let mut run = Setup::new(&[("a", 216 * 57 * 2), ("b", 1)]).run();
    run.until(State::Awaiting);
    let typed = run.typed.len();
    for reply in [
        Reply::Ack(1, 2),
        Reply::Ack(2, 1),
        Reply::Ack(1, 0),
        Reply::Ok(1),
        Reply::Ok(2),
        Reply::Fail(2, Why::Write),
        Reply::Go(1),
        Reply::New(1),
        Reply::Ready,
        Reply::Boot,
        Reply::Dir("/x".to_owned()),
    ] {
        run.sender.take(Input::Reply(reply), run.now);
        run.drain();
    }
    assert_eq!(run.typed.len(), typed);
    let report = run.finish();
    assert_eq!(report.copied, 2);
}

/// A state to begin in with the file at `file`, and how to get there.
fn in_state(state: State, file: usize) -> Run {
    let mut setup = Setup::new(&[("a", 216 * 57 + 1), ("b", 3)]);
    setup.limits.warn_bytes = if state == State::Large { 1 } else { 1 << 30 };
    let mut run = setup.run();
    if state == State::Asking {
        run.far
            .storage_mut()
            .files
            .insert("a".to_owned(), Vec::new());
    }
    if state == State::Aborting {
        run.until_file(State::Reading, file);
        run.give(Coming::Cancel);
    } else if state == State::Done {
        run.finish();
    } else if state == State::Closing(true) {
        run.far.options_mut().lost = vec!["bye".to_owned()];
        run.until(state);
        run.inbox.clear();
        run.give(Coming::Time);
        assert_eq!(run.sender.state, state);
    } else if file > 0 {
        run.until_file(state, file);
    } else {
        run.until(state);
    }
    assert_eq!(discriminant(&run.sender.state), discriminant(&state));
    run
}

const STATES: [State; 14] = [
    State::Boot,
    State::Hello,
    State::Large,
    State::Probing(0),
    State::Asking,
    State::Digesting,
    State::Opening,
    State::Reading,
    State::Checking,
    State::Awaiting,
    State::Closing(false),
    State::Closing(true),
    State::Aborting,
    State::Done,
];

/// The states of a file, to be visited with the second one too.
const OF_A_FILE: [State; 7] = [
    State::Probing(1),
    State::Digesting,
    State::Opening,
    State::Reading,
    State::Checking,
    State::Awaiting,
    State::Aborting,
];

#[test]
fn every_input_in_every_state() {
    let mut inputs = vec![
        Coming::Answer(Answer::SendLarge),
        Coming::Answer(Answer::CopyCommand),
        Coming::Answer(Answer::Overwrite(true)),
        Coming::Answer(Answer::Overwrite(false)),
        Coming::Cancel,
        Coming::SessionEnded,
        Coming::PaneClosed,
        Coming::Deaf,
        Coming::Abandon,
        Coming::Early,
        Coming::Time,
    ];
    for item in [0, 1] {
        inputs.extend([
            Coming::Block(item, Vec::new()),
            Coming::Block(item, vec![1]),
            Coming::Block(item, vec![1; 20_000]),
            Coming::End(item, 216 * 57 + 1, [0; 32]),
            Coming::End(item, 0, [0; 32]),
            Coming::Failed(item, "no".to_owned()),
            Coming::Changed(item),
        ]);
    }
    let mut replies = vec![
        Reply::Boot,
        Reply::Dir(String::new()),
        Reply::Ready,
        Reply::Ack(1, 9),
        Reply::Ok(9),
        Reply::Fail(0, Why::Frame),
        Reply::Cancelled,
        Reply::Bye,
    ];
    for index in [1, 2] {
        replies.extend([
            Reply::New(index),
            Reply::Exists(index),
            Reply::Other(index),
            Reply::Go(index),
            Reply::Ack(index, 1),
            Reply::Ok(index),
            Reply::Fail(index, Why::Write),
        ]);
    }
    inputs.extend(replies.into_iter().map(Coming::Reply));
    let places = STATES
        .iter()
        .map(|&state| (state, 0))
        .chain(OF_A_FILE.iter().map(|&state| (state, 1)));
    for (state, file) in places {
        for input in &inputs {
            let case = format!("{state:?} of file {file}: {input:?}");
            let mut run = in_state(state, file);
            let sender = &run.sender;
            let before = (sender.state, sender.done, sender.deadline, run.typed.len());
            let unwanted = match input {
                Coming::Reply(reply) => !awaited(sender, reply),
                Coming::Early => true,
                _ => false,
            };
            run.give(input.clone());
            let sender = &run.sender;
            let after = (sender.state, sender.done, sender.deadline, run.typed.len());
            if unwanted {
                assert_eq!(before, after, "{case}");
            }
            if state == State::Done {
                assert_eq!(before, after, "{case}");
                continue;
            }
            if matches!(
                input,
                Coming::SessionEnded | Coming::PaneClosed | Coming::Abandon
            ) {
                assert!(run.finished, "{case}");
                assert_eq!(before.3, after.3, "{case}");
            }
            for _ in 0..100 {
                if !run.finished {
                    run.step();
                }
            }
            assert!(run.finished, "{case}");
        }
    }
}

#[test]
fn a_cancel_in_every_state() {
    for state in STATES {
        if state == State::Done {
            continue;
        }
        let mut run = in_state(state, 0);
        run.give(Coming::Cancel);
        run.give(Coming::Cancel);
        let report = run.finish();
        let late = matches!(state, State::Closing(_));
        assert_eq!(report.cancelled, !late, "{state:?}");
        assert!(!run.far.running(), "{state:?}: {:?}", run.far);
        assert!(run.interrupts() <= 1, "{state:?}");
        assert!(report.failed.is_empty(), "{state:?}: {report:?}");
        assert!(report.cut_short.is_none() && report.refused.is_none());
        let arrived = report.copied + report.overwritten;
        assert_eq!(arrived + report.cancelled_files, 2, "{state:?}: {report:?}");
        let there = run
            .far
            .storage()
            .files
            .values()
            .filter(|c| !c.is_empty())
            .count();
        assert_eq!(there as u64, arrived, "{state:?}");
    }
}

#[test]
fn a_cancel_within_a_file_waits_for_the_chunk() {
    let mut run = Setup::new(&[("a", 216 * 57 * 3)]).run();
    run.until(State::Awaiting);
    let typed = run.typed.len();
    run.give(Coming::Cancel);
    assert_eq!(run.typed.len(), typed);
    run.until(State::Aborting);
    assert_eq!(run.typed.len(), typed + 1);
    assert_eq!(run.interrupts(), 1);
    assert_eq!(run.finish().cancelled_files, 1);

    // The reply never comes.
    let mut run = Setup::new(&[("a", 216 * 57 * 3)]).run();
    run.far.options_mut().lost = vec!["ack".to_owned()];
    run.until(State::Awaiting);
    run.give(Coming::Cancel);
    assert_eq!(run.interrupts(), 0);
    let report = run.finish();
    assert!(report.cancelled);
    assert_eq!(run.interrupts(), 1);
    assert_eq!(report.refused, Some(Refusal::Far(Fault::Silent)));
}

#[test]
fn large_sends_are_asked_about() {
    let mut setup = Setup::new(&[("a", 100)]);
    setup.limits.warn_bytes = 99;
    for (answer, cancel) in [(Answer::CopyCommand, false), (Answer::SendLarge, true)] {
        let mut run = setup.run();
        run.large = answer;
        run.silent_user = cancel;
        if cancel {
            run.until(State::Large);
            run.give(Coming::Cancel);
        }
        let report = run.finish();
        assert!(report.cancelled);
        assert_eq!((report.copied, report.cancelled_files), (0, 1));
        assert!(run.far.storage().files.is_empty());
        assert!(!run.far.running());
    }
    setup.limits.warn_bytes = 100;
    let mut run = setup.run();
    assert_eq!(run.finish().copied, 1);
    assert_eq!(run.asked_large, None);
}

#[test]
fn a_question_that_is_not_answered() {
    for large in [true, false] {
        let mut setup = Setup::new(&[("a", 100)]);
        setup.limits.warn_bytes = if large { 1 } else { 1000 };
        let mut run = setup.run();
        run.silent_user = true;
        run.far
            .storage_mut()
            .files
            .insert("a".to_owned(), b"old".to_vec());
        let report = run.finish();
        assert!(report.cancelled);
        assert_eq!(report.refused, Some(Refusal::Far(Fault::Unanswered)));
        assert_eq!(
            failure_line(&report).unwrap(),
            "nothing was sent: the question was not answered in time"
        );
        assert_eq!(run.far.storage().files["a"], b"old");
        assert!(!run.far.running());
        assert_eq!(run.interrupts(), 0);
    }
}

#[test]
fn no_answer_to_the_start() {
    let setup = Setup::new(&[("a", 1)]);
    let mut run = setup.run_against(|options| options.silent = true);
    let report = run.finish();
    assert_eq!(run.typed.len(), 3, "Ctrl+E, Ctrl+U and one line");
    assert_eq!(run.typed[0], [format::CTRL_E]);
    assert_eq!(run.typed[1], [format::CTRL_U]);
    assert_eq!(run.interrupts(), 0);
    assert_eq!(
        failure_line(&report).unwrap(),
        "nothing was sent: no answer came; the shell there is not of the sh kind, or was \
         not at its prompt. One line was typed; if it runs later and typed text does not \
         show, press Enter"
    );
    assert!(report.failed.is_empty() && !report.cancelled);
}

/// The typed line may still run, so the hint is given all the same.
#[test]
fn a_cancel_that_hears_nothing() {
    let setup = Setup::new(&[("a", 1)]);
    let mut run = setup.run_against(|options| options.silent = true);
    run.give(Coming::Cancel);
    let report = run.finish();
    assert!(report.cancelled);
    assert_eq!(report.refused, Some(Refusal::Far(Fault::NoAnswer)));
    assert!(failure_line(&report).unwrap().ends_with("press Enter"));
    assert_eq!(run.typed.len(), 3);
}

#[test]
fn a_receiver_that_goes_quiet() {
    // Ctrl+C is typed before `ready` and inside a file, `x` between files.
    for (deaf_from, interrupts) in [("dir", 1), ("new:1", 0), ("go:2", 1), ("ok:2", 1)] {
        let setup = Setup::new(&[("a", 100), ("b", 100), ("c", 100)]);
        let mut run = setup.run_against(|options| options.mute_from = Some(deaf_from.to_owned()));
        let report = run.finish();
        assert_eq!(run.interrupts(), interrupts, "{deaf_from}");
        assert_eq!(report.unconfirmed_end, interrupts == 0);
        let fault = if interrupts == 0 {
            Fault::Silent
        } else {
            Fault::Stuck
        };
        let line = failure_line(&report).unwrap();
        assert!(line.contains("stty sane"), "{line}");
        if report.copied == 0 {
            assert_eq!(report.refused, Some(Refusal::Far(fault)));
            assert!(line.starts_with("nothing was sent: the far end stopped answering"));
        } else {
            assert_eq!(report.cut_short, Some(fault));
            assert_eq!(report.failed.len() as u64 + report.copied, 3);
            assert_eq!(
                run.failures()[1],
                failed("c", "the far end stopped answering")
            );
        }
    }
}

/// Between files the receiver is ended with `x`, never with Ctrl+C.
#[test]
fn a_question_about_a_name_that_is_not_answered() {
    let mut run = Setup::new(&[("a", 1)]).run();
    run.far.options_mut().lost = vec!["new".to_owned()];
    let report = run.finish();
    assert_eq!(report.refused, Some(Refusal::Far(Fault::Silent)));
    assert!(!report.unconfirmed_end);
    assert_eq!(run.interrupts(), 0);
    assert!(!run.far.running());
}

#[test]
fn a_stall_that_ctrl_c_ends() {
    let mut run = Setup::new(&[("a", 100), ("b", 100)]).run();
    run.far.options_mut().lost = vec!["go:2".to_owned()];
    let report = run.finish();
    assert_eq!(report.copied, 1);
    assert_eq!(report.cut_short, Some(Fault::Silent));
    assert_eq!(
        run.failures(),
        [failed("b", "the far end stopped answering")]
    );
    assert_eq!(run.interrupts(), 1);
}

#[test]
fn a_late_ok_counts() {
    let mut run = Setup::new(&[("a", 100)]).run();
    run.far.options_mut().lost = vec!["ack".to_owned(), "ok".to_owned()];
    run.until(State::Awaiting);
    run.give(Coming::Time);
    assert!(matches!(run.sender.state, State::Aborting));
    run.inbox.push_front(Coming::Reply(Reply::Ok(1)));
    let report = run.finish();
    assert_eq!((report.copied, report.failed.len()), (1, 0));
    assert_eq!(report.cut_short, Some(Fault::Silent));
}

#[test]
fn an_ok_that_never_comes() {
    let mut run = Setup::new(&[("a", 100), ("b", 100)]).run();
    run.far.options_mut().lost = vec!["ack".to_owned(), "ok".to_owned()];
    let report = run.finish();
    assert_eq!(report.cut_short, Some(Fault::Silent));
    assert_eq!(
        run.failures(),
        [
            failed(
                "a",
                "the far end stopped answering; it may or may not have arrived"
            ),
            failed("b", "the far end stopped answering"),
        ]
    );
}

const HINT: &str =
    "no end was confirmed; if typed text does not show, type stty sane and press Enter";

#[test]
fn a_goodbye_that_does_not_come() {
    let end = format!("#{ID} x\r").into_bytes();
    // The receiver has ended: the shell of the user is there again, and the
    // model fails the test on a Ctrl+C.
    let mut run = Setup::new(&[("a", 1)]).run();
    run.far.options_mut().lost = vec!["bye".to_owned()];
    let report = run.finish();
    assert_eq!(report.copied, 1);
    assert!(report.failed.is_empty() && report.cut_short.is_none());
    assert!(report.refused.is_none() && report.unconfirmed_end);
    assert_eq!(failure_line(&report).unwrap(), HINT);
    assert_eq!(run.interrupts(), 0);
    assert_eq!(run.typed.iter().filter(|typed| **typed == end).count(), 2);

    // With a file that failed, and nothing that arrived.
    let mut run = Setup::new(&[("a", 1)]).run();
    run.far.options_mut().lost = vec!["bye".to_owned()];
    run.far.storage_mut().others.insert("a".to_owned());
    let report = run.finish();
    assert_eq!(
        failure_line(&report).unwrap(),
        format!("nothing was sent: a: something that is not a file has this name there; {HINT}")
    );

    // A `bye` that answers the second `x`.
    let mut run = Setup::new(&[("a", 1)]).run();
    run.until(State::Closing(false));
    run.inbox.clear();
    run.give(Coming::Time);
    run.inbox.push_front(Coming::Reply(Reply::Bye));
    let report = run.finish();
    assert_eq!((report.copied, report.unconfirmed_end), (1, false));
    assert_eq!(failure_line(&report), None);
}

#[test]
fn a_receiver_that_cannot_run() {
    for (why, text) in [
        (Why::NoBase64, "the far shell has no base64 program"),
        (
            Why::NoSha256,
            "the far shell has no program for SHA-256 (sha256sum, shasum or openssl)",
        ),
        (
            Why::NoStty,
            "the far shell lacks a program that is needed (stty)",
        ),
        (
            Why::NoMktemp,
            "the far shell lacks a program that is needed (mktemp)",
        ),
        (
            Why::NoHead,
            "the far shell lacks a program that is needed (head)",
        ),
        (
            Why::NoTr,
            "the far shell lacks a program that is needed (tr)",
        ),
        (Why::NotWritable, "the folder there cannot be written to"),
    ] {
        let setup = Setup::new(&[("a", 1)]);
        let mut run = setup.run_against(|options| options.unfit = Some(why));
        let report = run.finish();
        assert_eq!(
            failure_line(&report).unwrap(),
            format!("nothing was sent: {text}")
        );
        // Nothing after the start; the start script tells of what it needs.
        let typed = match why {
            Why::NoStty | Why::NoBase64 => 3,
            _ => 4,
        };
        assert_eq!(run.typed.len(), typed, "{why:?}");
        assert!(report.failed.is_empty() && !report.cancelled);
    }
}

#[test]
fn a_folder_that_cannot_be_written_is_named() {
    for (folder, text) in [
        (
            "/home/me/project-a",
            "the folder project-a cannot be written to",
        ),
        ("/", "the folder / cannot be written to"),
        ("", "the folder there cannot be written to"),
    ] {
        let mut run = Setup::new(&[("a", 1)]).run();
        let options = run.far.options_mut();
        options.folder = folder.to_owned();
        let why = Why::NotWritable;
        options.refuses_to_open.insert("a".to_owned(), why);
        run.finish();
        assert_eq!(run.failures(), [failed("a", text)]);
    }
}

#[test]
fn a_file_that_fails_does_not_stop_the_others() {
    let damaged = "it arrived damaged and was removed";
    let unwritten = "it could not be written there";
    for (why, text) in [
        (Why::Decode, unwritten),
        (Why::Mismatch, damaged),
        (Why::Write, unwritten),
        (Why::Rename, unwritten),
        (Why::Name, unwritten),
        (Why::Frame, unwritten),
        (
            Why::Exists,
            "a file of this name appeared meanwhile and was left as it is",
        ),
    ] {
        for at_open in [true, false] {
            let mut run = Setup::new(&[("a", 100), ("b", 100), ("c", 100)]).run();
            let options = run.far.options_mut();
            let fails = if at_open {
                &mut options.refuses_to_open
            } else {
                &mut options.fails_to_store
            };
            fails.insert("b".to_owned(), why);
            let report = run.finish();
            assert_eq!(report.copied, 2);
            assert_eq!(run.failures(), [failed("b", text)]);
            assert_eq!(failure_line(&report), None);
        }
    }
}

#[test]
fn a_name_that_something_else_has() {
    let mut run = Setup::new(&[("a", 100), ("b", 1)]).run();
    run.far.storage_mut().others.insert("a".to_owned());
    let report = run.finish();
    assert_eq!(report.copied, 1);
    assert_eq!(
        run.failures(),
        [failed(
            "a",
            "something that is not a file has this name there"
        )]
    );
    assert!(!run.events.contains(&Event::Asked));

    let mut run = Setup::new(&[("a", 100)]).run();
    run.far.storage_mut().others.insert("a".to_owned());
    let report = run.finish();
    assert_eq!(
        failure_line(&report).unwrap(),
        "nothing was sent: a: something that is not a file has this name there"
    );
}

#[test]
fn a_file_that_changes_while_it_is_sent() {
    let len = 216 * 57 + 100;
    // Shorter and longer: at once, and within the second chunk.
    for changed_len in [0, 10, len - 1, len + 1, len * 2] {
        let mut setup = Setup::new(&[("a", len), ("b", 100)]);
        setup.limits.warn_bytes = 1 << 30;
        let mut run = setup.run();
        let mut content = setup.files[0].1.clone();
        content.resize(changed_len, 9);
        run.changes.insert(0, content);
        let report = run.finish();
        assert_eq!(report.copied, 1, "{changed_len}");
        assert_eq!(
            run.failures(),
            [failed("a", "it changed while it was being sent")],
            "{changed_len}"
        );
        assert!(!run.far.storage().files.contains_key("a"));
        assert_eq!(run.far.storage().files["b"], setup.files[1].1);
        assert_eq!(run.interrupts(), 0);
    }
}

#[test]
fn a_file_that_changed_before_it_was_announced() {
    let mut run = Setup::new(&[("a", 100), ("b", 100)]).run();
    run.disk[0].push(0);
    let report = run.finish();
    assert_eq!(report.copied, 1);
    assert_eq!(
        run.failures(),
        [failed("a", "it changed while it was being sent")]
    );
    let announced = format!("#{ID} f 1 ");
    let mut typed = run.typed.iter();
    assert!(!typed.any(|t| t.starts_with(announced.as_bytes())));
}

#[test]
fn a_file_that_cannot_be_read() {
    for reads in [0, 1, 2] {
        let mut run = Setup::new(&[("a", 216 * 57 * 3 + 5), ("b", 100)]).run();
        run.read_fails = Some((0, reads));
        let report = run.finish();
        assert_eq!(report.copied, 1, "{reads}");
        assert_eq!(
            run.failures(),
            [failed("a", "it could not be read: the disk is gone")]
        );
        assert!(!run.far.storage().files.contains_key("a"));
        assert_eq!(run.interrupts(), 0);
    }
    // The hashing itself.
    let mut run = Setup::new(&[("a", 100), ("b", 100)]).run();
    run.until(State::Digesting);
    run.inbox.clear();
    run.give(Coming::Failed(0, "denied".to_owned()));
    let report = run.finish();
    assert_eq!(report.copied, 1);
    assert_eq!(
        run.failures(),
        [failed("a", "it could not be read: denied")]
    );
}

#[test]
fn a_session_that_ends() {
    for (ending, fault, text) in [
        (
            Coming::SessionEnded,
            Fault::SessionEnded,
            "the session ended",
        ),
        (Coming::PaneClosed, Fault::PaneClosed, "the pane was closed"),
    ] {
        // Within the first file: nothing arrived.
        let mut run = Setup::new(&[("a", 216 * 57 * 2), ("b", 100)]).run();
        run.until(State::Awaiting);
        let typed = run.typed.len();
        run.give(ending.clone());
        assert!(run.finished);
        assert_eq!(run.typed.len(), typed);
        let report = run.report.clone().unwrap();
        assert_eq!(
            failure_line(&report),
            Some(format!("nothing was sent: {text}"))
        );
        assert!(report.failed.is_empty());

        // Within the second file.
        let mut run = Setup::new(&[("a", 1), ("b", 216 * 57 * 2), ("c", 1)]).run();
        while run.sender.done == 0 {
            run.step();
        }
        run.until(State::Reading);
        run.give(ending.clone());
        let report = run.report.clone().unwrap();
        assert_eq!(report.copied, 1);
        assert_eq!(report.cut_short, Some(fault));
        assert_eq!(run.failures(), [failed("b", text), failed("c", text)]);
    }
}

/// The session ends while the actions of one input are carried out.
#[test]
fn a_session_found_gone_before_typing() {
    let mut run = Setup::new(&[("a", 100)]).run();
    run.until(State::Opening);
    let go = run.inbox.pop_front();
    assert!(matches!(go, Some(Coming::Reply(Reply::Go(1)))));
    run.sender.take(Input::Reply(Reply::Go(1)), run.now);
    let read = run.sender.next_action();
    assert!(matches!(read, Some(Action::Read { item: 0, max: 100 })));
    let block = |bytes| Input::Block { item: 0, bytes };
    run.sender.take(block(&[0; 100]), run.now);
    let end = run.sender.next_action();
    assert!(matches!(end, Some(Action::Read { item: 0, max: 1 })));
    run.sender.take(block(&[]), run.now);
    assert_eq!(run.sender.next_action(), Some(Action::CheckSession));
    let typed = run.typed.len();
    run.give(Coming::SessionEnded);
    assert!(run.finished);
    assert_eq!(run.typed.len(), typed);
    // The data was never handed out, so the file cannot have arrived.
    let report = run.report.clone().unwrap();
    assert_eq!(report.refused, Some(Refusal::Far(Fault::SessionEnded)));
    assert!(report.failed.is_empty() && report.cut_short.is_none());

    // Handed out: it may have, also while a Ctrl+C is still to be typed.
    for stalled in [false, true] {
        let mut run = Setup::new(&[("a", 100)]).run();
        run.far.options_mut().lost = vec!["ack".to_owned(), "ok".to_owned()];
        run.until(State::Awaiting);
        if stalled {
            let deadline = run.sender.deadline().unwrap();
            run.sender.take(Input::Time, deadline);
        }
        run.give(Coming::SessionEnded);
        assert_eq!(run.interrupts(), 0);
        assert_eq!(
            run.failures(),
            [failed(
                "a",
                "the session ended; it may or may not have arrived"
            )]
        );
    }
}

/// The far end fails a file while the caller is still at work for it.
#[test]
fn an_answer_for_a_file_that_is_over() {
    let mut run = Setup::new(&[("a", 100), ("b", 100)]).run();
    run.until(State::Reading);
    let read = run.inbox.pop_front().unwrap();
    run.give(Coming::Reply(Reply::Fail(1, Why::Write)));
    run.far.abandon_file();
    let late = [
        read,
        Coming::Failed(0, "gone".to_owned()),
        Coming::Changed(0),
        Coming::End(0, 1, [0; 32]),
    ];
    for state in [State::Digesting, State::Reading] {
        run.until(state);
        for answer in &late {
            run.give(answer.clone());
            assert_eq!(
                (run.sender.state, run.sender.done),
                (state, 1),
                "{answer:?}"
            );
        }
    }
    let report = run.finish();
    assert_eq!(report.copied, 1);
    assert_eq!(
        run.failures(),
        [failed("a", "it could not be written there")]
    );
}

#[test]
fn a_read_error_is_named_however_the_send_ends() {
    let unread = failed("a", "it could not be read: the disk is gone");
    for ending in [Coming::Cancel, Coming::SessionEnded] {
        let mut run = Setup::new(&[("a", 216 * 57 * 3), ("b", 100)]).run();
        run.read_fails = Some((0, 1));
        while run.sender.flight.broken.is_none() {
            run.step();
        }
        run.give(ending.clone());
        let report = run.finish();
        if report.cancelled {
            assert_eq!(run.failures(), std::slice::from_ref(&unread));
            assert_eq!(report.cancelled_files, 1);
        } else {
            assert_eq!(
                run.failures(),
                [unread.clone(), failed("b", "the session ended")]
            );
        }
    }
}

#[test]
fn a_late_fail_is_recorded_for_the_file_in_flight() {
    for cancel in [false, true] {
        let mut run = Setup::new(&[("a", 216 * 57 * 2), ("b", 100)]).run();
        run.far.options_mut().lost = vec!["ack".to_owned()];
        run.until(State::Awaiting);
        if cancel {
            run.give(Coming::Cancel);
        }
        run.give(Coming::Time);
        assert_eq!(run.sender.state, State::Aborting);
        run.inbox
            .push_front(Coming::Reply(Reply::Fail(1, Why::Write)));
        let report = run.finish();
        let unwritten = failed("a", "it could not be written there");
        assert_eq!(run.failures()[0], unwritten);
        assert_eq!(report.cancelled_files, u64::from(cancel));
        assert_eq!(report.failed.len(), if cancel { 1 } else { 2 });
    }
}

#[test]
fn what_is_refused_beforehand() {
    let limits = Limits::default();
    let item = |name: &str, len| Item {
        source: PathBuf::from(format!("from/{name}")),
        name: FarName::new(name.as_ref()).unwrap(),
        len,
    };
    let text = |items: &[Item]| admit(items, &limits).unwrap_err().to_string();
    assert_eq!(text(&[]), "there is nothing to copy");
    let many: Vec<Item> = (0..101).map(|n| item(&n.to_string(), 1)).collect();
    assert_eq!(text(&many), "there are more than 100 files");
    assert_eq!(admit(&many[..100], &limits), Ok(()));
    let large = [item("a", 100 * MB), item("b", 1)];
    assert_eq!(text(&large), "the files are larger than 100 MB in all");
    assert_eq!(admit(&large[..1], &limits), Ok(()));
    assert_eq!(
        admit(&[item("a", u64::MAX), item("b", u64::MAX)], &limits),
        Err(Refusal::Far(Fault::TooLarge(100 * MB)))
    );
    assert!(matches!(
        admit(&[item("a", 1), item("a", 2)], &limits),
        Err(Refusal::SameName(_))
    ));
    assert_eq!(
        text(&[item("A.txt", 1), item("b", 1), item("a.txt", 2)]),
        "two of the files have the same name apart from the case of letters: A.txt and a.txt"
    );
    let folder = Fault::Folder(PathBuf::from("from/x"));
    assert_eq!(
        folder.to_string(),
        "'from/x' is a folder, and only files are sent"
    );

    // Given all the same, nothing is typed.
    let mut sender = Sender::new(many, NONCE, limits, Instant::now());
    let first = sender.next_action();
    assert!(matches!(
        first,
        Some(Action::Event(Event::Finished(Report {
            refused: Some(_),
            ..
        })))
    ));
    assert_eq!(sender.next_action(), Some(Action::Finish));
    assert_eq!(sender.next_action(), None);
    assert_eq!(sender.deadline(), None);
}

#[test]
fn the_default_limits() {
    let limits = Limits::default();
    assert_eq!((limits.chunk_lines, limits.line_bytes), (216, 57));
    assert_eq!(limits.max_files, 100);
    assert_eq!(limits.answer_wait, Duration::from_secs(120));
}

/// The faults of the far end that no test above brings on.
#[test]
fn a_far_end_that_stalls_damages_or_dies() {
    let setup = Setup::new(&[("a", 216 * 57 * 2), ("b", 100)]);
    let mut run = setup.run_against(|options| options.stall_after = Some(1));
    let report = run.finish();
    // All of the first file was typed, so it may be there for all one knows.
    assert_eq!(report.cut_short, Some(Fault::Silent));
    assert_eq!(
        run.failures()[0],
        failed(
            "a",
            "the far end stopped answering; it may or may not have arrived"
        )
    );
    assert_eq!(run.interrupts(), 1);
    assert!(run.far.echo());

    let mut run = setup.run_against(|options| {
        options.damaged.insert("a".to_owned());
        options.wrap = Some(7);
    });
    let report = run.finish();
    assert_eq!(report.copied, 1);
    assert_eq!(
        run.failures(),
        [failed("a", "it arrived damaged and was removed")]
    );

    for chunks in [0, 1] {
        let mut run = setup.run_against(|options| options.dies_after = Some(chunks));
        let report = run.finish();
        assert!(run.far.died());
        assert_eq!(report.refused, Some(Refusal::Far(Fault::SessionEnded)));
        assert_eq!(run.interrupts(), 0);
    }
}

#[test]
fn a_start_that_runs_after_the_send_was_given_up() {
    let mut run = Setup::new(&[("a", 1)]).run_against(|options| {
        options.late_start = Some(usize::MAX);
    });
    let report = run.finish();
    assert_eq!(report.refused, Some(Refusal::Far(Fault::NoAnswer)));
    // It runs now, waits without echo, and the Enter the user was told of
    // ends it.
    run.far.wake();
    assert!(run.far.running() && !run.far.echo());
    run.far.take(b"\r");
    assert!(run.far.ended() && run.far.echo());
    assert!(run.far.ran_at_shell().is_empty());
}

#[test]
fn a_replacement_that_finds_no_file_in_the_way() {
    let mut run = Setup::new(&[("a", 100), ("b", 100)]).run();
    run.far
        .storage_mut()
        .files
        .insert("a".to_owned(), Vec::new());
    let why = Why::Exists;
    run.far
        .options_mut()
        .refuses_to_open
        .insert("a".to_owned(), why);
    let report = run.finish();
    assert_eq!(report.copied, 1);
    assert_eq!(
        run.failures(),
        [failed(
            "a",
            "something that is not a file has this name there"
        )]
    );
}

/// The receiver answers a question about a name that it cannot take with a
/// failure of that file.
#[test]
fn a_question_that_is_answered_with_a_failure() {
    let mut run = Setup::new(&[("a", 100), ("b", 100)]).run();
    run.far
        .storage_mut()
        .files
        .insert("a".to_owned(), Vec::new());
    run.until(State::Probing(0));
    run.inbox.clear();
    run.give(Coming::Reply(Reply::Fail(1, Why::Name)));
    let report = run.finish();
    assert!(!run.events.contains(&Event::Asked));
    assert_eq!((report.copied, report.overwritten), (1, 0));
    assert_eq!(
        run.failures(),
        [failed("a", "it could not be written there")]
    );
    assert_eq!(run.interrupts(), 0);
}

#[test]
fn a_far_end_that_can_no_longer_be_heard() {
    // Inside a file: Ctrl+C, and the wait for `cancelled` is the usual one.
    let mut run = in_state(State::Awaiting, 0);
    run.inbox.clear();
    run.give(Coming::Deaf);
    assert_eq!(run.sender.state, State::Aborting);
    assert_eq!(run.interrupts(), 1);
    run.inbox.clear();
    let report = run.finish();
    assert_eq!(report.refused, Some(Refusal::Far(Fault::Stuck)));

    // Between files, where no stall would be told: the receiver is ended.
    for state in [State::Asking, State::Large, State::Probing(0)] {
        let mut run = in_state(state, 0);
        run.give(Coming::Deaf);
        let report = run.finish();
        assert_eq!(
            report.refused,
            Some(Refusal::Far(Fault::Silent)),
            "{state:?}"
        );
        assert_eq!(run.interrupts(), 0, "{state:?}");
    }
}

#[test]
fn an_abandoned_send_says_what_was_confirmed() {
    let mut run = in_state(State::Awaiting, 1);
    assert_eq!(run.sender.so_far().copied, 1);
    let typed = run.typed.len();
    run.give(Coming::Abandon);
    assert!(run.finished);
    assert_eq!(run.typed.len(), typed);
    let report = run.finish();
    assert!(report.cancelled && report.unconfirmed_end, "{report:?}");
    assert_eq!(report.copied, 1);
    // All of the second file was typed, so it may be there.
    assert_eq!(report.cancelled_files + report.failed.len() as u64, 1);
    assert!(report.refused.is_none() && report.cut_short.is_none());

    // With every file dealt with only the goodbye is missing.
    let mut run = in_state(State::Closing(false), 0);
    run.give(Coming::Abandon);
    let report = run.finish();
    assert_eq!((report.copied, report.cancelled), (2, false), "{report:?}");
    assert!(report.unconfirmed_end);
}

#[test]
fn nothing_that_was_still_to_be_typed_follows_a_deaf_far_end() {
    let pending = |sender: &mut Sender| {
        let actions = std::iter::from_fn(|| sender.next_action());
        let typed = actions.filter_map(|action| match action {
            Action::Type(bytes) => Some(bytes),
            _ => None,
        });
        typed.collect::<Vec<_>>()
    };

    // The keys and the line of the start.
    let now = Instant::now();
    let items = Setup::new(&[("a", 3)]).items();
    let mut sender = Sender::new(items, NONCE, Limits::default(), now);
    sender.take(Input::Deaf, now);
    assert_eq!(pending(&mut sender), Vec::<Vec<u8>>::new());

    // A chunk inside a file: only the Ctrl+C.
    let mut run = in_state(State::Checking, 0);
    let now = run.now;
    let end = Input::Block {
        item: 0,
        bytes: &[],
    };
    run.sender.take(end, now);
    assert_eq!(run.sender.state, State::Awaiting);
    run.sender.take(Input::Deaf, now);
    assert_eq!(pending(&mut run.sender), [vec![format::CTRL_C]]);
}

#[test]
fn a_file_that_may_have_arrived_is_never_told_as_nothing() {
    let file = |name: &str, why: &str| (PathBuf::from(name), why.to_owned());
    let unsure = "it may or may not have arrived";
    let cancelled = Report {
        cancelled: true,
        cancelled_files: 1,
        failed: vec![file("a", unsure)],
        ..Report::default()
    };
    assert_eq!(failure_line(&cancelled).unwrap(), format!("a: {unsure}"));
    let found = undone(&cancelled);
    assert_eq!(found.unsure, Some(Path::new("a")));
    assert_eq!((found.failed.len(), found.not_sent), (0, 1));

    let silent = "the far end stopped answering";
    let cut = Report {
        cut_short: Some(Fault::Silent),
        failed: vec![
            file("a", &format!("{silent}; {unsure}")),
            file("b", silent),
            file("c", "it changed"),
        ],
        ..Report::default()
    };
    let found = undone(&cut);
    assert_eq!(found.unsure, Some(Path::new("a")));
    assert_eq!(found.failed, [(Path::new("c"), "it changed")]);
    assert_eq!(found.not_sent, 1);
}
