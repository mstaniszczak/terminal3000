//! The pane thread: one loop that moves bytes between the PTY and the
//! terminal.
//!
//! One iteration: wait, take the inbox, write, read one batch and parse it,
//! expire a synchronized update, check the child.

use std::any::Any;
use std::io::{self, ErrorKind};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use alacritty_terminal::term::{self, Term};
use alacritty_terminal::vte::ansi::Processor;
use polling::{Events, Poller};

use super::listener::{Listener, PromptMark, Reply};
use super::pty::PtyIo;
use super::{PaneState, Shared, lock};
use crate::colors::default_color;
use crate::directory::DirectoryReport;
use crate::keyboard_guard::KeyboardGuard;
use crate::osc::{CLIPBOARD_CAP, OscReport, OscScanner, ScanSink};
use crate::queue::WriteQueue;
use crate::resize::HostResize;
use crate::size::PaneSize;

/// Most bytes read in one iteration, so that the inbox is looked at often.
pub(super) const READ_BATCH: usize = 64 * 1024;
/// Most bytes parsed under one terminal lock.
const PARSE_SLICE: usize = 16 * 1024;
/// After the child has ended, output is read until it pauses this long...
const DRAIN_QUIET: Duration = Duration::from_millis(50);
/// ...but no longer than this. A terminal that has not written anything yet
/// is waited for this long: the console host writes something for every
/// child, and under load the first of it can come after a child that was
/// quick to end.
const DRAIN_LIMIT: Duration = Duration::from_millis(500);
/// Capacity kept in the scratch buffers.
const KEEP_CAPACITY: usize = 64 * 1024;
/// How soon a wake that could not be delivered is tried again while the pane
/// runs.
const WAKE_RETRY: Duration = Duration::from_millis(50);
/// Pauses between the tries after the final state, which nothing follows.
pub(super) const FINAL_WAKE_RETRIES_MS: [u64; 9] = [10, 20, 50, 100, 200, 500, 1000, 1000, 1000];
/// Longest part kept of a panic message, in characters.
const MAX_PANIC_MESSAGE: usize = 80;

/// Body of the pane thread. Always ends by publishing a final state.
pub(super) fn run_pane<P, F>(shared: &Shared, size: PaneSize, open: F)
where
    P: PtyIo,
    F: FnOnce(PaneSize, &dyn Fn() -> bool) -> Result<P, String>,
{
    let mut pty = None;
    let state = catch_unwind(AssertUnwindSafe(|| run(shared, size, open, &mut pty)))
        .unwrap_or_else(|payload| {
            shared.poisoned.store(true, Ordering::SeqCst);
            PaneState::Dead(format!(
                "the pane thread panicked: {}",
                panic_message(&*payload)
            ))
        });
    shared.publish_final(state);

    // Closed after the state is out: closing a ConPTY can block on some
    // Windows builds, and the user should see the outcome anyway.
    let closed = catch_unwind(AssertUnwindSafe(move || {
        if let (Some(mut pty), Some(poller)) = (pty, &shared.poller) {
            let result = pty.deregister(poller);
            drop(pty);
            result
        } else {
            Ok(())
        }
    }));
    shared.mark_closed();
    let error = match closed {
        Ok(Ok(())) => None,
        Ok(Err(err)) => Some(format!("cannot close the terminal: {err}")),
        Err(payload) => Some(format!(
            "closing the terminal panicked: {}",
            panic_message(&*payload)
        )),
    };
    if let Some(error) = error {
        shared.events.update(|signals| signals.error = Some(error));
        shared.wake_ui();
    }
    insist_on_wake(
        || shared.wake_is_lost(),
        std::thread::sleep,
        || shared.wake_ui(),
    );
}

/// Tries a lost wake for the final state again. The pane thread has nothing else
/// left to do, and the tries are bounded.
pub(super) fn insist_on_wake(
    lost: impl Fn() -> bool,
    mut sleep: impl FnMut(Duration),
    mut wake: impl FnMut(),
) {
    for pause in FINAL_WAKE_RETRIES_MS {
        if !lost() {
            return;
        }
        sleep(Duration::from_millis(pause));
        wake();
    }
}

/// The text of a panic as it may be shown and logged. A panic message can quote
/// data, terminal output included, so it is cut before anything it quotes,
/// shortened and kept to one line.
fn panic_message(payload: &(dyn Any + Send)) -> String {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or_default();
    let quoted = message.find(['`', '"', '\'']).unwrap_or(message.len());
    let kept: String = message[..quoted]
        .chars()
        .take(MAX_PANIC_MESSAGE)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    match kept.trim_end() {
        "" => "unknown cause".to_owned(),
        kept => kept.to_owned(),
    }
}

fn run<P, F>(shared: &Shared, size: PaneSize, open: F, slot: &mut Option<P>) -> PaneState
where
    P: PtyIo,
    F: FnOnce(PaneSize, &dyn Fn() -> bool) -> Result<P, String>,
{
    let Some(poller) = &shared.poller else {
        return PaneState::Dead("the pane has no poller".to_owned());
    };
    let latest = {
        let mut inbox = lock(&shared.inbox);
        if inbox.shutdown {
            return PaneState::Exited(None);
        }
        inbox.resize.take()
    };
    // The shell starts with the size the pane has by now, not the one it was
    // made with, so that nothing is resized under its first output.
    let size = latest.unwrap_or(size);
    if latest.is_some() {
        shared.with_term_mut(|term| term.resize(size));
        shared.wake_ui();
    }
    let closing = || lock(&shared.inbox).shutdown;
    let pty = match open(size, &closing) {
        Ok(pty) => slot.insert(pty),
        // A pane closed while it was opened ends as closed, not as failed.
        Err(_) if closing() => return PaneState::Exited(None),
        Err(reason) => return PaneState::Dead(reason),
    };
    lock(&shared.times).launched = Some(Instant::now());
    if let Some(notice) = pty.take_notice() {
        shared
            .events
            .update(|signals| signals.notice = Some(notice));
        // Announced by the wake that says the pane runs.
        shared.events.take_changed();
    }
    shared
        .child_pid
        .store(pty.child_pid().unwrap_or(0), Ordering::SeqCst);
    let worker = Worker {
        shared,
        poller,
        pty,
        events: Events::new(),
        output: Output {
            scanner: OscScanner::default(),
            guard: KeyboardGuard::default(),
            parser: Processor::new(),
            replies: Vec::new(),
            read_wired: false,
            held_wired: false,
            queue: WriteQueue::default(),
            size,
            resizer: HostResize::default(),
        },
        read_buffer: vec![0; READ_BATCH].into_boxed_slice(),
        has_output: false,
        input: Vec::new(),
    };
    worker.run().unwrap_or_else(PaneState::Dead)
}

/// The side of the loop that changes the terminal.
struct Output {
    scanner: OscScanner,
    /// Between the scanner and the parser: every byte the terminal gets has
    /// passed it.
    guard: KeyboardGuard,
    parser: Processor,
    /// Scratch list, empty between slices.
    replies: Vec<Reply>,
    /// A wire was open while the latest batch was read.
    read_wired: bool,
    /// A synchronized update holds output back that was read so.
    held_wired: bool,
    queue: WriteQueue,
    size: PaneSize,
    resizer: HostResize,
}

impl Output {
    /// Parses one slice. Returns whether anything visible changed.
    fn parse(&mut self, shared: &Shared, term: &mut Term<Listener>, bytes: &[u8]) -> bool {
        let mut sink = Sink {
            guard: &mut self.guard,
            parser: &mut self.parser,
            term,
            shared,
            forwarded: 0,
        };
        self.scanner.scan(bytes, &mut sink);
        let forwarded = sink.forwarded;
        // Nothing changed if every byte is still held back by a synchronized
        // update.
        let visible = self.parser.sync_bytes_count() < forwarded;
        self.after_parse(shared, term);
        visible
    }

    /// Turns collected replies into bytes and publishes the modes.
    fn after_parse(&mut self, shared: &Shared, term: &Term<Listener>) {
        shared.events.take_replies(&mut self.replies);
        // An answer would land inside what a wire sends, or get ahead of what
        // it has written and this thread has not taken yet. Output read while a
        // wire was open is not answered later either.
        if !self.replies.is_empty() {
            let inbox = lock(&shared.inbox);
            if self.read_wired
                || self.held_wired
                || inbox.wire_unsent
                || shared.wired.load(Ordering::SeqCst)
            {
                self.replies.clear();
            }
        }
        for reply in self.replies.drain(..) {
            let text = match reply {
                Reply::Text(text) => text,
                Reply::Color(index, format) => {
                    let changed = (index < term::color::COUNT)
                        .then(|| term.colors()[index])
                        .flatten();
                    format(changed.unwrap_or_else(|| default_color(index)))
                }
                Reply::TextAreaSize(format) => format(self.size.text_area_window_size()),
            };
            // Over the cap the reply is dropped, by design.
            self.queue.push_reply(text.as_bytes());
        }
        self.replies.shrink_to(256);
        // What a synchronized update holds back has not reached the terminal.
        let held = self.parser.sync_bytes_count() > 0;
        self.held_wired = held && (self.held_wired || self.read_wired);
        if !held {
            self.resizer.after_output(term, self.guard.alternate_left());
        }
        shared.mode.store(term.mode().bits(), Ordering::Release);
    }
}

/// Connects the OSC scanner to the ANSI processor.
struct Sink<'a> {
    guard: &'a mut KeyboardGuard,
    parser: &'a mut Processor,
    term: &'a mut Term<Listener>,
    shared: &'a Shared,
    forwarded: usize,
}

impl ScanSink for Sink<'_> {
    fn forward(&mut self, bytes: &[u8]) {
        let (parser, term) = (&mut *self.parser, &mut *self.term);
        let forwarded = &mut self.forwarded;
        self.guard.feed(bytes, |bytes| {
            *forwarded += bytes.len();
            parser.advance(term, bytes);
        });
    }

    fn report(&mut self, report: OscReport<'_>) {
        fn keep(slot: &mut Option<Vec<u8>>, value: &[u8]) {
            let kept = slot.get_or_insert_default();
            kept.clear();
            kept.extend_from_slice(value);
        }

        let cursor = (self.parser.sync_bytes_count() == 0).then(|| self.term.grid().cursor.point);
        let attention = report.asks_for_attention();
        self.shared.events.update(|signals| {
            signals.attention |= attention;
            match report {
                OscReport::WorkingDirectory(url) => {
                    signals.keep_directory(DirectoryReport::Url, url)
                }
                OscReport::CurrentDirectory(path) => {
                    signals.keep_directory(DirectoryReport::Path, path)
                }
                OscReport::Notification(value) => keep(&mut signals.notification, value),
                OscReport::Progress(value) => keep(&mut signals.progress, value),
                OscReport::Notify(value) => keep(&mut signals.notify, value),
                OscReport::ClipboardDropped { len } => {
                    signals.error = Some(format!(
                        "a clipboard copy was ignored: its OSC 52 sequence of {len} bytes exceeds \
                     the limit of {CLIPBOARD_CAP} bytes"
                    ));
                }
                OscReport::PromptMark(value) => {
                    signals.new_prompt |= value == b"A" || value.starts_with(b"A;");
                    signals.prompt_mark = Some(PromptMark {
                        mark: value.to_vec(),
                        cursor,
                    });
                }
            }
        });
    }
}

struct Worker<'a, P> {
    shared: &'a Shared,
    poller: &'a Arc<Poller>,
    pty: &'a mut P,
    events: Events,
    output: Output,
    read_buffer: Box<[u8]>,
    /// Whether the terminal has written anything yet.
    has_output: bool,
    /// Swapped with the inbox, to take input without copying under its lock.
    input: Vec<u8>,
}

impl<P: PtyIo> Worker<'_, P> {
    /// Returns the final state, or why the pane has to die.
    fn run(mut self) -> Result<PaneState, String> {
        self.pty
            .register(self.poller)
            .map_err(|err| format!("cannot watch the terminal: {err}"))?;
        self.shared.publish_running();

        // Do not block before the first look: the child may have ended before
        // it was watched.
        let mut more = true;
        loop {
            let timeout = if more {
                Some(Duration::ZERO)
            } else {
                let sync = self
                    .sync_deadline()
                    .map(|deadline| deadline.saturating_duration_since(Instant::now()));
                let retry = self.shared.wake_is_lost().then_some(WAKE_RETRY);
                sync.into_iter().chain(retry).min()
            };
            self.wait(timeout)?;
            if self.shared.wake_is_lost() {
                self.shared.wake_ui();
            }
            if !self.take_inbox() {
                return Ok(PaneState::Exited(None));
            }
            self.write()?;
            // A full batch may have left data behind, and only an empty read
            // arranges a wakeup.
            more = self.read()? == READ_BATCH;
            if self
                .sync_deadline()
                .is_some_and(|deadline| Instant::now() >= deadline)
            {
                self.end_sync()?;
            }
            if let Some(code) = self.pty.child_exit() {
                lock(&self.shared.times).exited = Some(Instant::now());
                self.drain()?;
                return Ok(PaneState::Exited(code));
            }
        }
    }

    fn wait(&mut self, timeout: Option<Duration>) -> Result<(), String> {
        self.events.clear();
        match self.poller.wait(&mut self.events, timeout) {
            Ok(_) => Ok(()),
            Err(err) if err.kind() == ErrorKind::Interrupted => Ok(()),
            Err(err) => Err(format!("cannot wait for the terminal: {err}")),
        }
    }

    /// Applies the requests of the handle. Returns `false` on shutdown.
    fn take_inbox(&mut self) -> bool {
        let (resize, paste, interrupt) = {
            let mut inbox = lock(&self.shared.inbox);
            if inbox.shutdown {
                return false;
            }
            std::mem::swap(&mut inbox.input, &mut self.input);
            // Queued below, before anything else is answered.
            inbox.wire_unsent = false;
            let interrupt = std::mem::take(&mut inbox.interrupt);
            (inbox.resize.take(), inbox.paste.take(), interrupt)
        };
        match paste {
            Some((after, paste)) => {
                let (before, rest) = self.input.split_at(after.min(self.input.len()));
                self.output.queue.push_input(before);
                self.output.queue.push_paste(&paste);
                self.output.queue.push_input(rest);
            }
            None => self.output.queue.push_input(&self.input),
        }
        self.input.clear();
        self.input.shrink_to(KEEP_CAPACITY);
        // After all of this batch is queued, the paste that came with it too.
        if interrupt {
            self.interrupt_paste();
        }
        if let Some(size) = resize {
            self.resize(size);
        }
        true
    }

    /// Gives up what has not been written of the paste and says so.
    fn interrupt_paste(&mut self) {
        let Some(cut) = self.output.queue.interrupt_paste() else {
            return;
        };
        self.shared.paste_interrupted.store(true, Ordering::SeqCst);
        self.shared
            .paste_queued
            .fetch_sub(cut.dropped, Ordering::SeqCst);
        let told = interrupted_message(cut.sent, cut.total);
        self.shared
            .events
            .update(|signals| signals.error = Some(told));
        self.shared.events.take_changed();
        self.shared.wake_ui();
    }

    fn resize(&mut self, size: PaneSize) {
        if size == self.output.size {
            return;
        }
        self.output.size = size;
        let (resizer, scrollback) = (&mut self.output.resizer, self.shared.scrollback);
        self.shared
            .with_term_mut(|term| resizer.resize(term, size, scrollback));
        let pty = &mut *self.pty;
        let resized = catch_unwind(AssertUnwindSafe(|| pty.resize(size.window_size())));
        if let Err(payload) = resized {
            let error = format!("cannot resize the terminal: {}", panic_message(&*payload));
            self.shared
                .events
                .update(|signals| signals.error = Some(error));
            self.shared.events.take_changed();
        }
        self.shared.wake_ui();
    }

    /// Writes until nothing is left or the pipe accepts nothing.
    fn write(&mut self) -> Result<(), String> {
        loop {
            let front = self.output.queue.front();
            if front.is_empty() {
                return Ok(());
            }
            match self.pty.write(front) {
                Ok(0) => return Ok(()),
                Ok(written) => {
                    let consumed = self.output.queue.consume(written);
                    self.shared
                        .input_queued
                        .fetch_sub(consumed.input, Ordering::SeqCst);
                    self.shared
                        .paste_queued
                        .fetch_sub(consumed.paste, Ordering::SeqCst);
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(err) if err.kind() == ErrorKind::WouldBlock => return Ok(()),
                Err(err) => return Err(format!("cannot write to the terminal: {err}")),
            }
        }
    }

    /// Reads one batch and parses it. Returns its length.
    fn read(&mut self) -> Result<usize, String> {
        // Looked at before and after, for a wire that is dropped or opened
        // while the read goes on.
        let wired = self.shared.wired.load(Ordering::SeqCst);
        let filled = fill(self.pty, &mut self.read_buffer)
            .map_err(|err| format!("cannot read from the terminal: {err}"))?;
        self.output.read_wired = wired || self.shared.wired.load(Ordering::SeqCst);
        self.has_output |= filled > 0;
        // Taken out so that writing between slices can borrow `self`.
        let buffer = std::mem::take(&mut self.read_buffer);
        if filled > 0 {
            self.listen(&buffer[..filled]);
        }
        let result = self.parse(&buffer[..filled]);
        self.read_buffer = buffer;
        result.map(|()| filled)
    }

    /// Lets an open wire hear a batch of output, before the terminal parses it.
    fn listen(&self, bytes: &[u8]) {
        // All that a pane without a wire does here is find no tap. A callback
        // that panicked is taken out, and dropped without the lock: what it
        // owns learns that nothing more will be heard.
        let failed = lock(&self.shared.tap).take_if(|tap| !tap.hear(bytes));
        if failed.is_some() {
            drop(failed);
            self.shared.events.update(|signals| {
                signals.error = Some("sending through the pane failed".to_owned());
            });
        }
    }

    fn parse(&mut self, bytes: &[u8]) -> Result<(), String> {
        for slice in bytes.chunks(PARSE_SLICE) {
            let shared = self.shared;
            let output = &mut self.output;
            let visible = shared.with_term_mut(|term| output.parse(shared, term, slice));
            // Replies leave after each slice, in order.
            self.write()?;
            if shared.events.take_changed() || visible {
                shared.wake_ui();
            }
        }
        Ok(())
    }

    fn sync_deadline(&self) -> Option<Instant> {
        self.output.parser.sync_timeout().sync_timeout()
    }

    /// Releases the output held back by a synchronized update.
    fn end_sync(&mut self) -> Result<(), String> {
        let shared = self.shared;
        let output = &mut self.output;
        shared.with_term_mut(|term| {
            output.parser.stop_sync(term);
            output.after_parse(shared, term);
        });
        self.write()?;
        shared.events.take_changed();
        shared.wake_ui();
        Ok(())
    }

    /// Reads what the terminal still holds after the child has ended. The end
    /// of the stream cannot be told from a pause, so a pause ends it.
    fn drain(&mut self) -> Result<(), String> {
        let start = Instant::now();
        let mut last_data = start;
        while self.take_inbox() {
            let filled = self.read()?;
            let now = Instant::now();
            if filled > 0 {
                last_data = now;
            }
            let paused = self.has_output && now.duration_since(last_data) >= DRAIN_QUIET;
            if (filled == 0 && paused) || now.duration_since(start) >= DRAIN_LIMIT {
                break;
            }
            if filled < READ_BATCH {
                let limit = start + DRAIN_LIMIT;
                let until = if self.has_output {
                    (last_data + DRAIN_QUIET).min(limit)
                } else {
                    limit
                };
                self.wait(Some(until.saturating_duration_since(now)))?;
            }
        }
        if self.sync_deadline().is_some() {
            self.end_sync()?;
        }
        Ok(())
    }
}

/// What a pane says about a paste of `total` bytes of which `sent` were written
/// before it was interrupted.
pub(super) fn interrupted_message(sent: usize, total: usize) -> String {
    const MB: usize = 1024 * 1024;
    // A small one would read as 0.0 MB.
    if total < MB / 10 {
        return format!("paste interrupted: {sent} of {total} bytes were sent");
    }
    let tenths = |bytes: usize| bytes as f64 / MB as f64;
    format!(
        "paste interrupted: {:.1} of {:.1} MB were sent",
        tenths(sent),
        tenths(total)
    )
}

/// Reads until the buffer is full or nothing is there.
fn fill(pty: &mut impl PtyIo, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match pty.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(err) if err.kind() == ErrorKind::WouldBlock => break,
            Err(err) => return Err(err),
        }
    }
    Ok(filled)
}
