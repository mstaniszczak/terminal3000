//! The pane loop driven by a fake PTY.

use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::{Osc52, TermMode};
use polling::Poller;

use super::pty::PtyIo;
use super::worker::{FINAL_WAKE_RETRIES_MS, READ_BATCH, insist_on_wake};
use super::*;
use crate::colors::Palette;
use crate::directory::DirectoryReport;
use crate::transfer::far::{Nonce, Reply, ReplyScanner};

const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct FakeState {
    output: VecDeque<u8>,
    /// Repeated for ever once `output` is empty.
    endless: Option<&'static [u8]>,
    written: Vec<u8>,
    /// Bytes the fake still accepts; `None` is no limit.
    budget: Option<usize>,
    exit: Option<Option<i32>>,
    reader_waits: bool,
    writer_waits: bool,
    poller: Option<Arc<Poller>>,
    panic_on_read: bool,
    panic_on_resize: bool,
    resizes: Vec<(u16, u16)>,
    dropped: bool,
    /// A read does not return while this is set.
    hold_reads: bool,
    /// The pane thread is inside a held read.
    read_held: bool,
    notice: Option<String>,
    /// Output produced by the next write that takes anything.
    answer: Option<Vec<u8>>,
    fail_reads: bool,
    fail_writes: bool,
}

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<FakeState>>);

impl Fake {
    fn state(&self) -> MutexGuard<'_, FakeState> {
        lock(&self.0)
    }

    fn notify(state: &FakeState) {
        if let Some(poller) = &state.poller {
            poller.notify().expect("notify");
        }
    }

    fn emit(&self, bytes: &[u8]) {
        let mut state = self.state();
        state.output.extend(bytes);
        if std::mem::take(&mut state.reader_waits) {
            Self::notify(&state);
        }
    }

    fn finish(&self, code: i32) {
        let mut state = self.state();
        state.exit = Some(Some(code));
        Self::notify(&state);
    }

    fn set_budget(&self, budget: Option<usize>) {
        let mut state = self.state();
        state.budget = budget;
        if std::mem::take(&mut state.writer_waits) {
            Self::notify(&state);
        }
    }

    fn written(&self) -> Vec<u8> {
        self.state().written.clone()
    }

    fn consumed(&self) -> bool {
        let state = self.state();
        state.output.is_empty() && state.reader_waits
    }
}

struct FakePty(Fake);

impl PtyIo for FakePty {
    fn take_notice(&mut self) -> Option<String> {
        self.0.state().notice.take()
    }

    fn register(&mut self, poller: &Arc<Poller>) -> io::Result<()> {
        self.0.state().poller = Some(Arc::clone(poller));
        Ok(())
    }

    fn deregister(&mut self, _: &Arc<Poller>) -> io::Result<()> {
        self.0.state().poller = None;
        Ok(())
    }

    // Like the real pipe: only an empty read arranges a wakeup, and reads are
    // shorter than what was asked for.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let start = Instant::now();
        let mut state = self.0.state();
        while state.hold_reads {
            state.read_held = true;
            drop(state);
            assert!(start.elapsed() < TIMEOUT, "the read was never released");
            std::thread::sleep(Duration::from_millis(1));
            state = self.0.state();
        }
        assert!(!state.panic_on_read, "the fake read failed on purpose");
        if state.fail_reads {
            return Err(io::Error::other("broken"));
        }
        if state.output.is_empty()
            && let Some(piece) = state.endless
        {
            state.output.extend(piece);
        }
        let n = buf.len().min(state.output.len()).min(7000);
        for (to, from) in buf.iter_mut().zip(state.output.drain(..n)) {
            *to = from;
        }
        state.reader_waits = n == 0;
        Ok(n)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut state = self.0.state();
        if state.fail_writes {
            return Err(io::Error::other("broken"));
        }
        let n = bytes.len().min(state.budget.unwrap_or(usize::MAX));
        if let Some(budget) = &mut state.budget {
            *budget -= n;
        }
        state.written.extend_from_slice(&bytes[..n]);
        state.writer_waits = n == 0;
        if n > 0
            && let Some(answer) = state.answer.take()
        {
            state.output.extend(answer);
        }
        Ok(n)
    }

    fn resize(&mut self, size: WindowSize) {
        let mut state = self.0.state();
        state.resizes.push((size.num_cols, size.num_lines));
        let fail = state.panic_on_resize;
        drop(state);
        assert!(!fail, "the fake resize failed on purpose");
    }

    fn child_exit(&mut self) -> Option<Option<i32>> {
        self.0.state().exit.take()
    }

    fn child_pid(&self) -> Option<u32> {
        None
    }
}

impl Drop for FakePty {
    fn drop(&mut self) {
        self.0.state().dropped = true;
    }
}

/// Counts wakes and lets a test sleep until the next one.
#[derive(Clone, Default)]
struct Wakes(Arc<(Mutex<usize>, Condvar)>);

impl Wakes {
    fn count(&self) -> usize {
        *lock(&self.0.0)
    }

    fn notifier(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let wakes = self.clone();
        move || {
            *lock(&wakes.0.0) += 1;
            wakes.0.1.notify_all();
            true
        }
    }

    /// Waits for `done`, looking again after every wake.
    fn until(&self, pane: &Pane, what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        loop {
            let seen = self.count();
            pane.take_dirty();
            if done() {
                return;
            }
            assert!(start.elapsed() < TIMEOUT, "timed out waiting for {what}");
            // The fallback covers conditions that no wake announces.
            let guard = lock(&self.0.0);
            drop(
                self.0
                    .1
                    .wait_timeout_while(guard, Duration::from_millis(10), |n| *n == seen),
            );
        }
    }
}

struct Setup {
    pane: Pane,
    fake: Fake,
    wakes: Wakes,
}

fn config() -> PaneConfig {
    PaneConfig::new(ShellCommand::new(r"C:\fake.exe", Vec::<String>::new()))
}

impl Pane {
    /// A pane that is launched at once.
    fn start<P, F>(
        config: PaneConfig,
        notify: impl Fn() -> bool + Send + Sync + 'static,
        open: F,
    ) -> Self
    where
        P: PtyIo + 'static,
        F: FnOnce(PaneSize) -> Result<P, String> + Send + 'static,
    {
        let pane = Self::prepare_with(config, notify, open);
        pane.launch();
        pane
    }
}

/// The sizes a terminal was opened with.
type Opened = Arc<Mutex<Vec<(u16, u16)>>>;

/// A pane that is not launched yet.
fn prepare() -> (Setup, Opened) {
    let (wakes, fake) = (Wakes::default(), Fake::default());
    let opened = Arc::new(Mutex::new(Vec::new()));
    let pane = Pane::prepare_with(config(), wakes.notifier(), {
        let (pty, opened) = (fake.clone(), Arc::clone(&opened));
        move |size| {
            let size = size.window_size();
            lock(&opened).push((size.num_cols, size.num_lines));
            Ok(FakePty(pty))
        }
    });
    (Setup { pane, fake, wakes }, opened)
}

fn start_with(config: PaneConfig, fake: Fake) -> Setup {
    let wakes = Wakes::default();
    let pty = fake.clone();
    let pane = Pane::start(config, wakes.notifier(), move |_| Ok(FakePty(pty)));
    Setup { pane, fake, wakes }
}

fn start() -> Setup {
    start_with(config(), Fake::default())
}

impl Setup {
    fn until(&self, what: &str, done: impl FnMut() -> bool) {
        self.wakes.until(&self.pane, what, done);
    }

    fn running(self) -> Self {
        self.until("the pane to run", || {
            self.pane.state() == PaneState::Running
        });
        self
    }

    /// Screen and history, one string per row.
    fn rows(&self) -> Vec<String> {
        self.pane
            .read_term(|term| {
                let grid = term.grid();
                (grid.topmost_line().0..=grid.bottommost_line().0)
                    .map(|line| {
                        let row: String = (0..grid.columns())
                            .map(|column| grid[Line(line)][Column(column)].c)
                            .collect();
                        row.trim_end().to_owned()
                    })
                    .collect()
            })
            .expect("the terminal is readable")
    }

    fn until_row(&self, wanted: &str) {
        self.until(wanted, || self.rows().iter().any(|row| row == wanted));
    }

    /// Waits without acknowledging, so that `take_dirty` still tells.
    fn until_consumed_without_ack(&self) {
        let start = Instant::now();
        while !self.fake.consumed() {
            assert!(start.elapsed() < TIMEOUT);
            std::thread::yield_now();
        }
    }

    fn finished(&self) -> PaneState {
        assert!(self.pane.wait_finished(TIMEOUT), "the pane did not finish");
        self.pane.state()
    }
}

fn numbered_lines(count: usize) -> Vec<u8> {
    (0..count)
        .flat_map(|i| format!("line-{i:06}\r\n").into_bytes())
        .collect()
}

#[test]
fn flood_of_many_batches_arrives_without_input() {
    const LINES: usize = 30_000;
    let mut config = config();
    config.scrollback = 40_000;
    let setup = start_with(config, Fake::default()).running();
    let mut output = numbered_lines(LINES);
    output.extend_from_slice(b"END");
    assert!(output.len() > 5 * READ_BATCH);
    setup.fake.emit(&output);
    setup.until_row("END");

    let rows = setup.rows();
    for (i, row) in rows.iter().take(LINES).enumerate() {
        assert_eq!(row, &format!("line-{i:06}"));
    }
    assert!(setup.fake.written().is_empty());
}

#[test]
fn replies_are_written_in_the_order_asked() {
    let setup = start().running();
    setup.pane.write_input(b"typed").expect("input");
    setup.until("the input", || setup.fake.written() == b"typed");

    // Device attributes, cursor position, foreground colour, size in cells and
    // pixels, then a colour that was changed.
    setup
        .fake
        .emit(b"\x1b[c\x1b[6n\x1b]10;?\x07\x1b[18t\x1b[14t\x1b]4;1;#102030\x07\x1b]4;1;?\x1b\\");
    let expected = concat!(
        "typed",
        "\x1b[?6c",
        "\x1b[1;1R",
        "\x1b]10;rgb:cccc/cccc/cccc\x07",
        "\x1b[8;24;80t",
        "\x1b[4;384;640t",
        "\x1b]4;1;rgb:1010/2020/3030\x1b\\",
    );
    setup.until("the replies", || {
        setup.fake.written().len() >= expected.len()
    });
    assert_eq!(String::from_utf8_lossy(&setup.fake.written()), expected);
}

#[test]
fn colour_queries_are_answered_from_the_palette_in_force() {
    let mut palette = Palette::default();
    let rgb = |r, g, b| alacritty_terminal::vte::ansi::Rgb { r, g, b };
    assert!(palette.set("foreground", rgb(0x10, 0x20, 0x30)));
    assert!(palette.set("background", rgb(0xfd, 0xf6, 0xe3)));
    let config = PaneConfig {
        palette,
        ..config()
    };
    let setup = start_with(config, Fake::default()).running();

    // The text, the paper, the cursor, which has no colour of its own, an ANSI
    // colour and one of the cube.
    let queries = b"\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07\x1b]4;1;?\x07\x1b]4;16;?\x07";
    setup.fake.emit(queries);
    let first = concat!(
        "\x1b]10;rgb:1010/2020/3030\x07",
        "\x1b]11;rgb:fdfd/f6f6/e3e3\x07",
        "\x1b]12;rgb:1010/2020/3030\x07",
        "\x1b]4;1;rgb:c5c5/0f0f/1f1f\x07",
        "\x1b]4;16;rgb:0000/0000/0000\x07",
    );
    setup.until("the replies", || setup.fake.written().len() >= first.len());
    assert_eq!(String::from_utf8_lossy(&setup.fake.written()), first);

    assert!(palette.set("cursor", rgb(1, 2, 3)));
    assert!(palette.set("red", rgb(4, 5, 6)));
    setup.pane.set_palette(palette);
    // What a program has set itself stays over the palette.
    setup
        .fake
        .emit(b"\x1b]11;#000102\x07\x1b]11;?\x07\x1b]12;?\x07\x1b]4;1;?\x07");
    let second = concat!(
        "\x1b]11;rgb:0000/0101/0202\x07",
        "\x1b]12;rgb:0101/0202/0303\x07",
        "\x1b]4;1;rgb:0404/0505/0606\x07",
    );
    let all = first.len() + second.len();
    setup.until("the later replies", || setup.fake.written().len() >= all);
    assert_eq!(
        String::from_utf8_lossy(&setup.fake.written()[first.len()..]),
        second
    );
}

#[test]
fn input_queue_is_limited() {
    let setup = start();
    setup.fake.set_budget(Some(0));
    let chunk: Vec<u8> = (0..=255).cycle().take(1024 * 1024).collect();
    for _ in 0..8 {
        setup.pane.write_input(&chunk).expect("within the limit");
    }
    assert_eq!(
        setup.pane.write_input(b"x"),
        Err(InputError::QueueFull {
            len: 1,
            queued: INPUT_QUEUE_CAP
        })
    );

    setup.fake.set_budget(None);
    setup.until("the input", || {
        setup.fake.state().written.len() == INPUT_QUEUE_CAP
    });
    assert!(setup.fake.written().chunks(chunk.len()).all(|c| c == chunk));
    setup.pane.write_input(b"x").expect("room again");
    setup.until("the last byte", || {
        setup.fake.state().written.len() == INPUT_QUEUE_CAP + 1
    });
}

#[test]
fn unread_replies_are_limited() {
    let setup = start().running();
    setup.fake.set_budget(Some(0));
    let mut queries = b"\x1b[c".repeat(100_000);
    queries.extend_from_slice(b"END");
    setup.fake.emit(&queries);
    setup.until_row("END");

    setup.fake.set_budget(None);
    setup.pane.write_input(b"Z").expect("input");
    setup.until("the input after the replies", || {
        setup.fake.state().written.last() == Some(&b'Z')
    });
    let replies = setup.fake.written().len() - 1;
    assert!(replies <= crate::REPLY_CAP, "{replies}");
    assert!(replies > crate::REPLY_CAP - 5, "{replies}");
    assert_eq!(replies % 5, 0, "replies are dropped whole");
}

/// More than the input queue holds: every byte arrives, in the order asked,
/// while the fake takes only a little at a time.
#[test]
fn a_large_paste_arrives_whole_and_in_order() {
    let setup = start().running();
    setup.fake.set_budget(Some(0));
    let paste: Vec<u8> = (0..=255).cycle().take(INPUT_QUEUE_CAP + 4096).collect();
    setup.pane.write_input(b"before").expect("input");
    setup.pane.write_paste(paste.clone()).expect("paste");
    // Keys typed while the paste is on its way are taken and follow it.
    setup.pane.write_input(b"after").expect("input");
    assert!(matches!(
        setup.pane.write_paste(b"second".to_vec()),
        Err(InputError::PasteBusy { queued }) if queued == paste.len()
    ));

    let expected = [&b"before"[..], &paste, b"after"].concat();
    for _ in 0..4 {
        setup.fake.set_budget(Some(expected.len() / 4));
        setup.until("a part of the paste", || {
            setup.fake.state().budget == Some(0)
        });
    }
    setup.fake.set_budget(None);
    setup.until("the rest of the paste", || {
        setup.fake.state().written.len() == expected.len()
    });
    assert!(
        setup.fake.written() == expected,
        "bytes lost or out of order"
    );
    setup
        .pane
        .write_paste(b"second".to_vec())
        .expect("free again");
    setup.until("the second paste", || {
        setup.fake.state().written.ends_with(b"aftersecond")
    });
}

/// The pane thread is held in a read, so that it takes what was typed before,
/// the paste and what was typed after in one go. Only then does the place of
/// the paste within that input matter.
#[test]
fn a_paste_keeps_its_place_in_input_taken_at_once() {
    let setup = start().running();
    {
        let mut state = setup.fake.state();
        state.hold_reads = true;
        Fake::notify(&state);
    }
    let start = Instant::now();
    while !setup.fake.state().read_held {
        assert!(start.elapsed() < TIMEOUT, "the pane did not read");
        std::thread::yield_now();
    }
    setup.pane.write_input(b"before").expect("input");
    setup.pane.write_paste(b"PASTE".to_vec()).expect("paste");
    setup.pane.write_input(b"after").expect("input");
    assert!(setup.fake.written().is_empty(), "taken too early");
    setup.fake.state().hold_reads = false;

    let expected = b"beforePASTEafter";
    setup.until("all of it", || {
        setup.fake.state().written.len() == expected.len()
    });
    assert_eq!(setup.fake.written(), expected);
}

#[test]
fn a_paste_is_bounded() {
    let setup = start().running();
    assert_eq!(
        setup.pane.write_paste(vec![0; PASTE_CAP + 1]),
        Err(InputError::PasteTooLarge { len: PASTE_CAP + 1 })
    );
    setup.pane.write_paste(Vec::new()).expect("nothing to do");
    setup.pane.request_shutdown();
    setup.finished();
    assert_eq!(
        setup.pane.write_paste(b"x".to_vec()),
        Err(InputError::Closed)
    );
}

#[test]
fn the_start_notice_survives_a_later_failure() {
    let fake = Fake::default();
    fake.state().notice = Some("started elsewhere".to_owned());
    let setup = start_with(config(), fake).running();
    setup.fake.set_budget(Some(10));
    setup.pane.write_paste(vec![b'p'; 100]).expect("paste");
    setup.until("the first bytes", || setup.fake.state().written.len() == 10);
    setup.fake.finish(0);
    assert_eq!(setup.finished(), PaneState::Exited(Some(0)));
    let signals = setup.pane.take_signals();
    assert_eq!(signals.notice.as_deref(), Some("started elsewhere"));
    assert_eq!(
        Signals::one_message(signals.notice, signals.error).as_deref(),
        Some("started elsewhere; the paste was cut off: 90 bytes of it were not sent")
    );
    let alone = Some("alone".to_owned());
    assert_eq!(Signals::one_message(alone.clone(), None), alone);
    assert_eq!(Signals::one_message(None, alone.clone()), alone);
    assert_eq!(Signals::one_message(None, None), None);
}

#[test]
fn a_paste_cut_off_by_the_end_of_the_child_is_reported() {
    let setup = start().running();
    setup.fake.set_budget(Some(10));
    setup.pane.write_paste(vec![b'p'; 100]).expect("paste");
    setup.until("the first bytes", || setup.fake.state().written.len() == 10);
    setup.fake.finish(0);
    assert_eq!(setup.finished(), PaneState::Exited(Some(0)));
    let mut error = None;
    setup.until("the report", || {
        error = error.take().or_else(|| setup.pane.take_signals().error);
        error.is_some()
    });
    assert_eq!(
        error.as_deref(),
        Some("the paste was cut off: 90 bytes of it were not sent")
    );
}

/// The next report of a pane.
fn next_error(setup: &Setup) -> Option<String> {
    let mut error = None;
    setup.until("a report", || {
        error = error.take().or_else(|| setup.pane.take_signals().error);
        error.is_some()
    });
    error
}

/// Keys typed during a paste wait behind it, Ctrl+C does not: what is left of
/// the paste is given up, its end marker is still written and the other keys
/// keep their order.
#[test]
fn ctrl_c_interrupts_a_paste_that_is_being_written() {
    let setup = start().running();
    setup.fake.set_budget(Some(0));
    let paste = [&b"\x1b[200~"[..], &[b'p'; 3 * 1024 * 1024], b"\x1b[201~"].concat();
    let total = paste.len();
    setup.pane.write_paste(paste).expect("paste");
    setup.fake.set_budget(Some(1024 * 1024 + 6));
    setup.until("the first part", || setup.fake.state().budget == Some(0));
    setup.pane.write_input(b"ab").expect("input");
    setup.pane.write_input(b"\x03").expect("input");

    assert_eq!(
        next_error(&setup).as_deref(),
        Some("paste interrupted: 1.0 of 3.0 MB were sent")
    );
    setup.fake.set_budget(None);
    let sent = 1024 * 1024 + 6;
    let after = b"\x1b[201~ab\x03";
    setup.until("the rest", || {
        setup.fake.state().written.len() >= sent + after.len()
    });
    let written = setup.fake.written();
    assert_eq!(written.len(), sent + after.len(), "of {total} bytes");
    assert_eq!(&written[sent..], after);

    // The paste is over: another one is taken, and keys follow it as before. It
    // is counted as written shortly after the program has it.
    setup.until("room for a paste", || {
        setup.pane.write_paste(b"next".to_vec()).is_ok()
    });
    setup.pane.write_input(b"z").expect("input");
    setup.until("the next paste", || {
        setup.fake.state().written.ends_with(b"\x03nextz")
    });
}

/// The paste and the Ctrl+C can reach the pane thread together: nothing of the
/// paste is written then.
#[test]
fn ctrl_c_taken_together_with_a_paste_leaves_nothing_of_it() {
    let setup = start().running();
    {
        let mut state = setup.fake.state();
        state.hold_reads = true;
        Fake::notify(&state);
    }
    let start = Instant::now();
    while !setup.fake.state().read_held {
        assert!(start.elapsed() < TIMEOUT, "the pane did not read");
        std::thread::yield_now();
    }
    setup.pane.write_input(b"before").expect("input");
    setup.pane.write_paste(b"PASTE".to_vec()).expect("paste");
    setup.pane.write_input(b"\x03").expect("input");
    // The interrupted paste is still on its way as far as the handle knows.
    assert!(matches!(
        setup.pane.write_paste(b"second".to_vec()),
        Err(InputError::PasteBusy { .. })
    ));
    setup.fake.state().hold_reads = false;

    setup.until("all of it", || {
        setup.fake.state().written.ends_with(b"\x03")
    });
    assert_eq!(setup.fake.written(), b"before\x03");
    assert_eq!(
        next_error(&setup).as_deref(),
        Some("paste interrupted: 0 of 5 bytes were sent")
    );
}

#[test]
fn ctrl_c_without_a_paste_leaves_the_next_one_alone() {
    let setup = start().running();
    setup.pane.write_input(b"\x03\x03").expect("input");
    setup.pane.write_paste(b"PASTE".to_vec()).expect("paste");
    setup.pane.write_input(b"a\x03b").expect("input");
    setup.until("all of it", || setup.fake.state().written.ends_with(b"b"));
    assert_eq!(setup.fake.written(), b"\x03\x03PASTEa\x03b");
    assert_eq!(setup.pane.take_signals().error, None);
}

/// Only input that is nothing but interrupts interrupts.
#[test]
fn other_input_waits_behind_a_paste() {
    let setup = start().running();
    setup.fake.set_budget(Some(2));
    setup.pane.write_paste(b"PASTE".to_vec()).expect("paste");
    setup.until("the first bytes", || setup.fake.state().written.len() == 2);
    setup.pane.write_input(b"\x1b\x03").expect("input");
    setup.fake.set_budget(None);
    setup.until("all of it", || {
        setup.fake.state().written.ends_with(b"\x03")
    });
    assert_eq!(setup.fake.written(), b"PASTE\x1b\x03");
}

/// A child that the Ctrl+C ends leaves the end marker unwritten; that is not a
/// paste cut off, and the report of the interruption stands.
#[test]
fn a_child_ended_by_the_interrupt_leaves_its_report() {
    let setup = start().running();
    setup.fake.set_budget(Some(10));
    let paste = [&b"\x1b[200~"[..], &[b'p'; 100], b"\x1b[201~"].concat();
    setup.pane.write_paste(paste).expect("paste");
    setup.until("the first bytes", || setup.fake.state().written.len() == 10);
    setup.pane.write_input(b"\x03").expect("input");
    let told = next_error(&setup);
    assert_eq!(
        told.as_deref(),
        Some("paste interrupted: 10 of 112 bytes were sent")
    );
    setup.fake.finish(0);
    assert_eq!(setup.finished(), PaneState::Exited(Some(0)));
    assert_eq!(setup.pane.take_signals().error, None);
}

#[test]
fn a_paste_cut_off_after_an_interrupted_one_is_reported() {
    let setup = start().running();
    setup.fake.set_budget(Some(10));
    setup.pane.write_paste(vec![b'p'; 100]).expect("paste");
    setup.until("the first bytes", || setup.fake.state().written.len() == 10);
    setup.pane.write_input(b"\x03").expect("input");
    assert_eq!(
        next_error(&setup).as_deref(),
        Some("paste interrupted: 10 of 100 bytes were sent")
    );
    setup.fake.set_budget(None);
    setup.until("the key", || setup.fake.state().written.ends_with(b"\x03"));
    setup.fake.set_budget(Some(0));
    setup.until("room for a paste", || {
        setup.pane.write_paste(b"next".to_vec()).is_ok()
    });
    assert_eq!(setup.pane.times().ran_for(), None);
    setup.fake.finish(0);
    assert_eq!(setup.finished(), PaneState::Exited(Some(0)));
    assert_eq!(
        setup.pane.take_signals().error.as_deref(),
        Some("the paste was cut off: 4 bytes of it were not sent")
    );
    assert!(setup.pane.times().ran_for().is_some());
}

#[test]
fn shutdown_while_flooded() {
    let fake = Fake::default();
    fake.state().endless = Some(b"flood flood flood\r\n");
    let setup = start_with(config(), fake).running();
    setup.until("output", || {
        setup.rows().iter().any(|row| row.starts_with("flood"))
    });
    setup.pane.request_shutdown();
    assert_eq!(setup.finished(), PaneState::Exited(None));
    assert_eq!(setup.pane.write_input(b"x"), Err(InputError::Closed));
    setup.until("the PTY to close", || setup.fake.state().dropped);
    // The terminal stays readable after a clean end.
    assert!(setup.pane.read_term(|_| ()).is_some());
}

#[test]
fn dropping_the_handle_closes_the_pty() {
    let fake = Fake::default();
    let Setup { pane, fake, .. } = start_with(config(), fake).running();
    drop(pane);
    let start = Instant::now();
    while !fake.state().dropped {
        assert!(start.elapsed() < TIMEOUT, "the PTY stayed open");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn dead_reason(state: PaneState) -> String {
    match state {
        PaneState::Dead(reason) => reason,
        other => panic!("expected a dead pane, got {other:?}"),
    }
}

#[test]
fn panic_in_the_loop_kills_only_the_pane() {
    let setup = start().running();
    setup.fake.state().panic_on_read = true;
    setup.fake.emit(b"x");
    let reason = dead_reason(setup.finished());
    assert!(
        reason.contains("the fake read failed on purpose"),
        "{reason}"
    );
    assert!(setup.pane.read_term(|_| ()).is_none());
    assert_eq!(setup.pane.write_input(b"x"), Err(InputError::Closed));
    setup.pane.resize(PaneSize::new(10, 10));
    setup.pane.request_shutdown();
    setup.until("the PTY to close", || setup.fake.state().dropped);
}

/// `alacritty_terminal` 0.26.0 removes from the wrong stack when more than
/// 4096 keyboard modes are pushed, and panicked while the terminal was locked.
#[test]
fn many_keyboard_mode_pushes_do_not_harm_the_pane() {
    let mut config = config();
    config.kitty_keyboard = true;
    let setup = start_with(config, Fake::default()).running();
    let mut output = b"\x1b[>1u".repeat(4100);
    output.extend_from_slice(b"\x1b[?u\x1b[<uEND");
    setup.fake.emit(&output);
    setup.until_row("END");
    setup.until("the reply", || setup.fake.written() == b"\x1b[?1u");
    assert!(setup.pane.mode().contains(TermMode::DISAMBIGUATE_ESC_CODES));
    assert_eq!(setup.pane.state(), PaneState::Running);
}

#[test]
fn keyboard_modes_are_ignored_unless_enabled() {
    let setup = start().running();
    let mut output = b"\x1b[>1u".repeat(4100);
    output.extend_from_slice(b"END");
    setup.fake.emit(&output);
    setup.until_row("END");
    assert!(
        !setup
            .pane
            .mode()
            .intersects(TermMode::KITTY_KEYBOARD_PROTOCOL)
    );
}

#[test]
fn what_a_pane_is_told_before_its_launch_waits_for_it() {
    let (setup, opened) = prepare();
    setup.pane.write_input(b"first ").expect("input");
    setup.pane.write_paste(b"pasted ".to_vec()).expect("paste");
    setup.pane.write_input(b"last").expect("input");
    setup.pane.resize(PaneSize::new(90, 20));
    setup.pane.resize(PaneSize::new(100, 30));
    assert_eq!(setup.pane.state(), PaneState::Starting);
    assert_eq!(setup.pane.times(), PaneTimes::default());
    assert_eq!((setup.wakes.count(), lock(&opened).len()), (0, 0));

    setup.pane.launch();
    setup.pane.write_input(b", then more").expect("input");
    let expected = b"first pasted last, then more";
    setup.until("the input", || setup.fake.written() == expected);
    // Started with the latest size, and not resized after that.
    assert_eq!(*lock(&opened), [(100, 30)]);
    assert!(setup.fake.state().resizes.is_empty());
    let size = setup
        .pane
        .read_term(|term| (term.columns(), term.screen_lines()));
    assert_eq!(size, Some((100, 30)));
    let times = setup.pane.times();
    assert!(times.launched.is_some() && times.launched <= times.settled);

    // Launched once only.
    setup.pane.launch();
    assert_eq!(lock(&opened).len(), 1);
}

/// Text that comes after a resize used to land on another row than the console
/// host writes it to.
#[test]
fn a_resize_keeps_the_top_row_where_the_console_host_has_it() {
    let setup = start().running();
    setup.fake.emit(b"one\r\n> ");
    setup.until_row(">");
    setup.pane.resize(PaneSize::new(80, 40));
    setup.pane.resize(PaneSize::new(100, 10));
    setup.until("the resize", || {
        setup.pane.read_term(|term| term.screen_lines()) == Some(10)
    });
    // Also behind the alternate screen, through a size at which it does not fit.
    setup.fake.emit(b"\x1b[?1049h\x1b[Hfull");
    setup.until_row("full");
    setup.pane.resize(PaneSize::new(100, 1));
    setup.until("the small size", || {
        setup.pane.read_term(|term| term.screen_lines()) == Some(1)
    });
    setup.pane.resize(PaneSize::new(100, 30));
    setup.until("the large size", || {
        setup.pane.read_term(|term| term.screen_lines()) == Some(30)
    });
    setup.fake.emit(b"\x1b[?1049lEND");
    setup.until_row("> END");
    let rows = setup.rows();
    assert_eq!(rows[..2], ["one", "> END"], "{rows:?}");
    assert_eq!(rows.len(), 30, "nothing is left in the scrollback");
}

/// Without it the wait for all panes at the exit runs out.
#[test]
fn a_pane_closed_before_its_launch_is_closed_at_once() {
    let (setup, opened) = prepare();
    setup.pane.write_input(b"never read").expect("input");
    setup.pane.request_shutdown();
    assert!(setup.pane.wait_finished(Duration::ZERO));
    assert!(setup.pane.wait_closed(Duration::ZERO));
    assert_eq!(setup.pane.state(), PaneState::Exited(None));
    assert_eq!(setup.wakes.count(), 1);
    assert_eq!(setup.pane.write_input(b"x"), Err(InputError::Closed));

    setup.pane.launch();
    setup.pane.request_shutdown();
    assert_eq!(setup.pane.state(), PaneState::Exited(None));
    // What would have opened the terminal is gone without having run.
    assert!(lock(&opened).is_empty());
    assert_eq!(Arc::strong_count(&opened), 1);
}

#[test]
fn a_shell_that_cannot_start_is_a_state_after_a_later_launch_too() {
    let wakes = Wakes::default();
    let pane = Pane::prepare_with(config(), wakes.notifier(), |_| {
        Err::<FakePty, _>("no such shell".to_owned())
    });
    pane.write_input(b"typed").expect("input");
    assert_eq!(pane.state(), PaneState::Starting);
    pane.launch();
    assert!(pane.wait_closed(TIMEOUT));
    assert_eq!(pane.state(), PaneState::Dead("no such shell".to_owned()));
    let times = pane.times();
    assert!(times.launched.is_none() && times.settled.is_some());
}

#[test]
fn a_pane_closed_while_it_opens_learns_of_it_and_ends_as_closed() {
    let wakes = Wakes::default();
    let (opening, is_opening) = std::sync::mpsc::sync_channel(1);
    let (close, closed) = std::sync::mpsc::sync_channel(1);
    let (told, learnt) = std::sync::mpsc::sync_channel(1);
    let pane = Pane::prepare_opening(config(), wakes.notifier(), move |_, closing| {
        let before = closing();
        opening.send(()).expect("the test waits");
        closed.recv_timeout(TIMEOUT).expect("the pane is closed");
        told.send((before, closing())).expect("the test waits");
        Err::<FakePty, _>("not started".to_owned())
    });
    pane.launch();
    is_opening.recv_timeout(TIMEOUT).expect("opening");
    pane.request_shutdown();
    close.send(()).expect("the pane thread waits");
    assert_eq!(learnt.recv_timeout(TIMEOUT), Ok((false, true)));
    assert!(pane.wait_closed(TIMEOUT));
    assert_eq!(pane.state(), PaneState::Exited(None));
}

#[test]
fn start_failure_is_a_state() {
    let wakes = Wakes::default();
    let pane = Pane::start(config(), wakes.notifier(), |_| {
        Err::<FakePty, _>("no such shell".to_owned())
    });
    assert!(pane.wait_finished(TIMEOUT));
    assert_eq!(pane.state(), PaneState::Dead("no such shell".to_owned()));
    wakes.until(&pane, "a wake", || wakes.count() > 0);
}

#[test]
fn start_panic_is_a_state() {
    let pane = Pane::start(
        config(),
        || true,
        |_| -> Result<FakePty, String> { panic!("open failed on purpose") },
    );
    assert!(pane.wait_finished(TIMEOUT));
    assert!(dead_reason(pane.state()).contains("open failed on purpose"));
}

#[test]
fn panicking_notifier_does_not_stop_the_pane() {
    let calls = Arc::new(AtomicUsize::new(0));
    let fake = Fake::default();
    let pty = fake.clone();
    let pane = Pane::start(
        config(),
        {
            let calls = Arc::clone(&calls);
            move || -> bool {
                calls.fetch_add(1, Ordering::SeqCst);
                panic!("notifier failed on purpose");
            }
        },
        move |_| Ok(FakePty(pty)),
    );
    fake.emit(b"still here");
    fake.finish(0);
    assert!(pane.wait_finished(TIMEOUT));
    assert_eq!(pane.state(), PaneState::Exited(Some(0)));
    assert!(calls.load(Ordering::SeqCst) >= 2, "a lost wake is retried");
}

#[test]
fn one_wake_until_the_ui_answers() {
    let fake = Fake::default();
    let wakes = Wakes::default();
    let pty = fake.clone();
    let pane = Pane::start(config(), wakes.notifier(), move |_| Ok(FakePty(pty)));
    let setup = Setup { pane, fake, wakes };
    // Nothing acknowledges here, so the wake for "running" stays the only one.
    for i in 0..50 {
        setup.fake.emit(format!("row-{i}\r\n").as_bytes());
    }
    let start = Instant::now();
    while !setup.rows().iter().any(|row| row == "row-49") {
        assert!(start.elapsed() < TIMEOUT);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(setup.wakes.count(), 1);
    assert!(setup.pane.take_dirty());

    setup.fake.emit(b"after");
    while setup.wakes.count() < 2 {
        assert!(start.elapsed() < TIMEOUT);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(setup.wakes.count(), 2);
}

#[test]
fn synchronized_update_holds_the_wake_until_it_ends() {
    let setup = start().running();
    // The update expires after 150 ms, so the check only counts when it was
    // made well before that.
    let mut checked = false;
    for attempt in 0..50 {
        setup.until("idle", || setup.fake.consumed());
        setup.pane.take_dirty();
        let begun = Instant::now();
        // A piece is read before it is parsed, so it is known to be parsed
        // only once the piece after it has been read.
        setup.fake.emit(b"\x1b[?2026h\x1b[?2004h");
        setup.until_consumed_without_ack();
        setup.fake.emit(format!("held-{attempt}").as_bytes());
        setup.until_consumed_without_ack();
        // The wake for the start of the update has been delivered by now.
        let wakes = setup.wakes.count();
        setup.pane.take_dirty();
        // Parsed after the acknowledgement: any wake it causes shows below.
        setup.fake.emit(b" more");
        setup.until_consumed_without_ack();
        setup.fake.emit(b"\r\n");
        setup.until_consumed_without_ack();
        let dirty = setup.pane.take_dirty();
        let woken = setup.wakes.count() != wakes;
        let mode = setup.pane.mode();
        let in_time = begun.elapsed() < Duration::from_millis(100);
        setup.fake.emit(b"\x1b[?2026l");
        let row = format!("held-{attempt} more");
        setup.until_row(&row);
        assert!(setup.pane.mode().contains(TermMode::BRACKETED_PASTE));
        setup.fake.emit(b"\x1b[?2004l");
        if in_time {
            assert!(!dirty, "dirty while the update was held");
            assert!(!woken, "woken while the update was held");
            assert!(!mode.contains(TermMode::BRACKETED_PASTE));
            checked = true;
            break;
        }
    }
    assert!(checked, "never fast enough to check");
}

#[test]
fn unfinished_synchronized_update_expires() {
    let setup = start().running();
    setup.fake.emit(b"\x1b[?2026hlate");
    setup.until_row("late");
}

#[test]
fn child_exit_drains_the_output() {
    let mut config = config();
    config.scrollback = 40_000;
    let setup = start_with(config, Fake::default()).running();
    {
        // Output and exit at once, more than one batch of it.
        let mut state = setup.fake.state();
        state.output.extend(numbered_lines(20_000));
        state.output.extend(b"last words");
        state.exit = Some(Some(7));
        state.reader_waits = false;
        Fake::notify(&state);
    }
    assert_eq!(setup.finished(), PaneState::Exited(Some(7)));
    assert_eq!(setup.rows().last().map(String::as_str), Some("last words"));
}

#[test]
fn the_first_output_is_waited_for_after_a_quick_child() {
    let setup = start().running();
    setup.fake.finish(7);
    // Longer than a pause that ends the reading, shorter than its limit.
    std::thread::sleep(Duration::from_millis(200));
    setup.fake.emit(b"last words");
    assert_eq!(setup.finished(), PaneState::Exited(Some(7)));
    assert_eq!(setup.rows().first().map(String::as_str), Some("last words"));
}

#[test]
fn a_child_that_wrote_nothing_ends_all_the_same() {
    let setup = start().running();
    let asked = Instant::now();
    setup.fake.finish(0);
    assert_eq!(setup.finished(), PaneState::Exited(Some(0)));
    assert!(
        asked.elapsed() < Duration::from_secs(3),
        "{:?}",
        asked.elapsed()
    );
}

#[test]
fn child_exit_ends_even_if_output_never_pauses() {
    let fake = Fake::default();
    fake.state().endless = Some(b"more\r\n");
    let setup = start_with(config(), fake).running();
    setup.fake.finish(0);
    assert_eq!(setup.finished(), PaneState::Exited(Some(0)));
}

#[test]
fn latest_size_wins_and_reaches_both_sides() {
    let setup = start().running();
    for columns in 90..=100 {
        setup.pane.resize(PaneSize::new(columns, 30));
    }
    let size = || {
        setup
            .pane
            .read_term(|term| (term.columns(), term.screen_lines()))
    };
    setup.until("the size", || size() == Some((100, 30)));
    setup.until("the PTY size", || {
        setup.fake.state().resizes.last() == Some(&(100, 30))
    });
    let applied = setup.pane.resize(PaneSize {
        columns: 0,
        rows: 5000,
        cell_width: 8,
        cell_height: 16,
    });
    assert_eq!((applied.columns, applied.rows), (2, 1000));
    setup.until("the clamped size", || size() == Some((2, 1000)));
}

#[test]
fn failed_pty_resize_is_reported_and_survived() {
    let setup = start().running();
    setup.fake.state().panic_on_resize = true;
    setup.pane.resize(PaneSize::new(100, 30));
    let mut error = None;
    setup.until("the error", || {
        error = error.take().or_else(|| setup.pane.take_signals().error);
        error.is_some()
    });
    let error = error.expect("set above");
    assert!(
        error.contains("the fake resize failed on purpose"),
        "{error}"
    );
    setup.fake.emit(b"alive");
    setup.until_row("alive");
    assert_eq!(setup.pane.state(), PaneState::Running);
}

#[test]
fn signals_keep_the_latest_values() {
    let setup = start().running();
    setup.fake.emit(
        concat!(
            "\x1b]0;first\x07\x1b]2;second\x1b\\\x07",
            "\x1b]7;file://host/dir\x07\x1b]9;9;C:\\work\x07",
            "\x1b]9;hello\x07\x1b]9;4;1;50\x07\x1b]777;notify;t;b\x07",
            "\x1b]52;c;Y29waWVk\x07",
            "ab\r\ncd\x1b]133;B\x07ef END",
        )
        .as_bytes(),
    );
    setup.until_row("cdef END");
    let signals = setup.pane.take_signals();
    assert_eq!(signals.title, Some(Some("second".to_owned())));
    assert!(signals.bell);
    assert_eq!(signals.clipboard.as_deref(), Some("copied"));
    assert_eq!(
        signals.directory,
        Some(DirectoryReport::Path(b"C:\\work".to_vec()))
    );
    assert_eq!(signals.notification.as_deref(), Some(&b"hello"[..]));
    assert_eq!(signals.progress.as_deref(), Some(&b"1;50"[..]));
    assert_eq!(signals.notify.as_deref(), Some(&b"notify;t;b"[..]));
    assert_eq!(
        signals.prompt_mark,
        Some(PromptMark {
            mark: b"B".to_vec(),
            cursor: Some(Point::new(Line(1), Column(2))),
        })
    );
    assert_eq!(setup.pane.take_signals(), Signals::default());
}

#[test]
fn the_start_of_a_prompt_is_not_lost_behind_later_marks() {
    let setup = start().running();
    // As a shell writes them: the mark of the input follows at once.
    setup
        .fake
        .emit(b"\x1b]133;D\x07\x1b]133;A;k=v\x07> \x1b]133;B\x07\r\nEND");
    setup.until_row("END");
    let signals = setup.pane.take_signals();
    assert!(signals.new_prompt);
    assert_eq!(
        signals.prompt_mark.map(|mark| mark.mark),
        Some(b"B".to_vec())
    );
    // The other marks begin no prompt, and nor does a word that starts so.
    setup
        .fake
        .emit(b"\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;AB\x07\r\nMORE");
    setup.until_row("MORE");
    assert!(!setup.pane.take_signals().new_prompt);
}

#[test]
fn the_last_directory_report_wins_however_the_output_is_split() {
    let url = "\x1b]7;file:///C:/a\x07";
    let path = "\x1b]9;9;C:\\b\x1b\\";
    let as_url = DirectoryReport::Url(b"file:///C:/a".to_vec());
    let as_path = DirectoryReport::Path(b"C:\\b".to_vec());
    let setup = start().running();
    let mut case = 0;
    for (stream, expected) in [
        ([url, path].concat(), as_path),
        ([path, url].concat(), as_url),
    ] {
        for split in 0..=stream.len() {
            case += 1;
            let (first, second) = stream.as_bytes().split_at(split);
            // The mark shows that the first piece has been read on its own.
            let mark = format!("{case}:");
            setup
                .fake
                .emit(&[format!("\r\n{mark}").as_bytes(), first].concat());
            setup.until("the first piece", || {
                setup.rows().iter().any(|row| row.starts_with(&mark))
            });
            setup.fake.emit(&[second, b"."].concat());
            setup.until("the second piece", || {
                setup.rows().contains(&format!("{mark}."))
            });
            assert_eq!(
                setup.pane.take_signals().directory,
                Some(expected.clone()),
                "split at {split} of {stream:?}"
            );
        }
    }
}

#[test]
fn an_over_long_directory_report_is_dropped_whole() {
    let setup = start().running();
    let long = "d".repeat(crate::OSC_CAP);
    setup.fake.emit(
        format!("\x1b]9;9;C:\\kept\x07\x1b]7;file:///C:/{long}\x07\x1b]9;9;C:\\{long}\x07END")
            .as_bytes(),
    );
    setup.until_row("END");
    assert_eq!(
        setup.pane.take_signals().directory,
        Some(DirectoryReport::Path(b"C:\\kept".to_vec()))
    );
}

#[test]
fn failed_wake_delivery_is_retried_on_the_next_change() {
    let calls = Arc::new(AtomicUsize::new(0));
    let fake = Fake::default();
    let pty = fake.clone();
    let pane = Pane::start(
        config(),
        {
            let calls = Arc::clone(&calls);
            // Only the first delivery fails.
            move || calls.fetch_add(1, Ordering::SeqCst) > 0
        },
        move |_| Ok(FakePty(pty)),
    );
    let called = |times: usize| {
        let start = Instant::now();
        while calls.load(Ordering::SeqCst) < times {
            assert!(start.elapsed() < TIMEOUT, "no call number {times}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    // Nothing is acknowledged here. The first call is for "running".
    called(1);
    fake.emit(b"next");
    called(2);
    // That one was delivered, so no more follow until the UI answers.
    fake.emit(b" change");
    fake.finish(0);
    assert!(pane.wait_finished(TIMEOUT));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn only_the_clipboard_selection_is_copied() {
    let setup = start().running();
    // "selected", to the primary and the secondary selection.
    setup
        .fake
        .emit(b"\x1b]52;p;c2VsZWN0ZWQ=\x07\x1b]52;s;c2VsZWN0ZWQ=\x07END");
    setup.until_row("END");
    assert_eq!(setup.pane.take_signals(), Signals::default());

    // "copied", then a selection that must not replace it.
    setup
        .fake
        .emit(b"\x1b]52;c;Y29waWVk\x07\x1b]52;p;c2VsZWN0ZWQ=\x07\r\nEND2");
    setup.until_row("END2");
    let signals = setup.pane.take_signals();
    assert_eq!(signals.clipboard.as_deref(), Some("copied"));
}

#[test]
fn clipboard_cannot_be_read() {
    assert_eq!(term_config(&config()).osc52, Osc52::OnlyCopy);

    let setup = start().running();
    // "secret" is put on the clipboard and taken by the UI.
    setup.fake.emit(b"\x1b]52;c;c2VjcmV0\x07END");
    setup.until_row("END");
    assert_eq!(
        setup.pane.take_signals().clipboard.as_deref(),
        Some("secret")
    );

    setup.fake.emit(b"\x1b]52;c;?\x07\x1b]52;p;?\x1b\\\r\nEND2");
    setup.until_row("END2");
    assert_eq!(setup.pane.take_signals(), Signals::default());
    assert_eq!(setup.rows()[..2], ["END", "END2"]);
    // A reply would be written ahead of this.
    setup.pane.write_input(b"Z").expect("input");
    setup.until("the input", || setup.fake.written().ends_with(b"Z"));
    assert_eq!(setup.fake.written(), b"Z");
}

#[test]
fn oversized_clipboard_copy_is_reported() {
    let setup = start().running();
    let mut output = b"\x1b]52;c;".to_vec();
    output.extend(std::iter::repeat_n(b'Q', crate::CLIPBOARD_CAP));
    output.extend_from_slice(b"\x07END");
    setup.fake.emit(&output);
    setup.until_row("END");
    let signals = setup.pane.take_signals();
    assert_eq!(signals.clipboard, None);
    let error = signals.error.expect("the drop is reported");
    let length = "52;c;".len() + crate::CLIPBOARD_CAP;
    assert!(error.contains(&format!(" {length} bytes")), "{error}");
    assert!(error.contains("clipboard"), "{error}");
    assert!(!error.contains('Q'), "no payload in the message: {error}");
    assert_eq!(setup.pane.state(), PaneState::Running);
}

#[test]
fn oversized_sequences_leave_no_trace() {
    let setup = start().running();
    let mut output = b"\x1b]0;".to_vec();
    output.extend(std::iter::repeat_n(b't', 100_000));
    output.extend_from_slice(b"\x07\x1b]9;");
    output.extend(std::iter::repeat_n(b'n', 100_000));
    output.extend_from_slice(b"\x1b\\END");
    setup.fake.emit(&output);
    setup.until_row("END");
    assert_eq!(setup.pane.take_signals(), Signals::default());
    assert_eq!(setup.rows().first().map(String::as_str), Some("END"));
}

/// A notifier that fails its first `failures` calls, and counts all of them.
fn flaky_notifier(
    failures: usize,
) -> (Arc<AtomicUsize>, impl Fn() -> bool + Send + Sync + 'static) {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let notify = move || counted.fetch_add(1, Ordering::SeqCst) >= failures;
    (calls, notify)
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < TIMEOUT, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Regression: the wake for the final state was lost if its delivery failed,
/// because nothing follows it that would try again.
#[test]
fn a_lost_wake_of_the_final_state_is_tried_again() {
    // The wake for the final state and the first two tries after it fail; no
    // change follows that would wake the UI otherwise.
    let (calls, notify) = flaky_notifier(3);
    let pane = Pane::start(config(), notify, |_| {
        Err::<FakePty, _>("no terminal".to_owned())
    });
    assert!(pane.wait_closed(TIMEOUT));
    assert_eq!(pane.state(), PaneState::Dead("no terminal".to_owned()));
    until("a delivered wake", || calls.load(Ordering::SeqCst) >= 4);
}

#[test]
fn the_tries_after_the_final_state_end() {
    // Never delivered: one try after each pause, then no more.
    let mut pauses = Vec::new();
    let mut tries = 0;
    insist_on_wake(|| true, |pause| pauses.push(pause), || tries += 1);
    assert_eq!(tries, FINAL_WAKE_RETRIES_MS.len());
    assert_eq!(pauses, FINAL_WAKE_RETRIES_MS.map(Duration::from_millis));
    assert!(pauses.iter().sum::<Duration>() < Duration::from_secs(5));

    // Delivered by the second try: nothing after it.
    let tries = AtomicUsize::new(0);
    insist_on_wake(
        || tries.load(Ordering::SeqCst) < 2,
        |_| {},
        || {
            tries.fetch_add(1, Ordering::SeqCst);
        },
    );
    assert_eq!(tries.load(Ordering::SeqCst), 2);
}

/// Regression: the whole panic message became the state of the pane and was
/// logged, and such a message can quote terminal text.
#[test]
fn a_panic_message_is_shortened_before_anything_it_quotes() {
    let reason = |message: String| {
        let pane = Pane::start(
            config(),
            || true,
            move |_| -> Result<FakePty, String> { std::panic::panic_any(message) },
        );
        assert!(pane.wait_finished(TIMEOUT));
        dead_reason(pane.state())
    };
    for quoting in ["got `secret`", "got \"secret\"", "got 'secret'"] {
        assert_eq!(reason(quoting.to_owned()), "the pane thread panicked: got");
    }
    assert_eq!(
        reason("two\r\nlines".to_owned()),
        "the pane thread panicked: two  lines"
    );
    assert_eq!(
        reason("ą".repeat(100_000)),
        format!("the pane thread panicked: {}", "ą".repeat(80))
    );
    assert_eq!(
        reason("\"secret\"".to_owned()),
        "the pane thread panicked: unknown cause"
    );
}

/// Regression: a program that went quiet after a failed delivery left the UI
/// without its last output.
#[test]
fn a_lost_wake_is_tried_again_without_further_output() {
    let fake = Fake::default();
    let (calls, notify) = flaky_notifier(3);
    let pty = fake.clone();
    let pane = Pane::start(config(), notify, move |_| Ok(FakePty(pty)));
    until("the retries", || calls.load(Ordering::SeqCst) >= 4);
    assert_eq!(pane.state(), PaneState::Running);
    assert!(pane.take_dirty());
    // Once delivered it is not repeated.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(calls.load(Ordering::SeqCst), 4);
}

#[test]
fn a_finished_pane_is_closed_and_a_running_one_is_not() {
    let setup = start().running();
    assert!(!setup.pane.wait_closed(Duration::ZERO));
    setup.pane.request_shutdown();
    assert!(setup.pane.wait_closed(TIMEOUT));
    assert!(setup.fake.state().dropped);
    assert_eq!(setup.pane.state(), PaneState::Exited(None));
}

#[test]
fn a_panic_while_changing_the_terminal_leaves_it_unreadable() {
    let setup = start().running();
    assert_eq!(setup.pane.update_term(|term| term.columns()), Some(80));
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        setup
            .pane
            .update_term(|_| std::panic::resume_unwind(Box::new("half done")))
    }));
    assert!(panicked.is_err());
    assert!(setup.pane.update_term(|_| ()).is_none());
    assert!(setup.pane.read_term(|_| ()).is_none());
}

const NONCE: Nonce = Nonce([0x01, 0x23, 0x45, 0x67, 0x89, 0xab]);

/// A reply of the far end that carries `NONCE`.
fn frame(payload: &str) -> String {
    format!("@@T3K:0123456789ab:{payload}:@@")
}

fn open_wire(pane: &Pane) -> Result<(Wire, Receiver<Heard>), WireError> {
    let (sender, heard) = channel();
    let wire = pane.open_wire(
        ReplyScanner::new(NONCE),
        Box::new(move |value| {
            let _ = sender.send(value);
        }),
    )?;
    Ok((wire, heard))
}

fn next(heard: &Receiver<Heard>) -> Heard {
    heard.recv_timeout(TIMEOUT).expect("nothing was heard")
}

/// Every way into the pane from outside a wire.
fn assert_shut_out(pane: &Pane) {
    for input in [&b"a"[..], b"\x03", b"\x1b[I", b"\x1b[<0;1;1M"] {
        assert_eq!(pane.write_input(input), Err(InputError::Wired));
    }
    for paste in [&b"paste"[..], b"\x1b[200~paste\x1b[201~"] {
        assert_eq!(pane.write_paste(paste.to_vec()), Err(InputError::Wired));
    }
}

#[test]
fn a_wire_shuts_out_every_other_writer() {
    let setup = start().running();
    let (wire, _heard) = open_wire(&setup.pane).expect("open");
    assert_shut_out(&setup.pane);
    wire.write(b"line\n").expect("written");
    setup.until("the line", || setup.fake.written() == b"line\n");
    drop(wire);
    setup.pane.write_input(b"a").expect("open again");
    setup
        .pane
        .write_paste(b"paste".to_vec())
        .expect("open again");
    setup.until("the input", || setup.fake.written() == b"line\napaste");
}

#[test]
fn the_terminal_answers_no_query_while_wired() {
    let setup = start().running();
    let (wire, _heard) = open_wire(&setup.pane).expect("open");
    setup
        .fake
        .emit(b"\x1b[c\x1b[6n\x1b]10;?\x07\x1b[18t\x1b[14t\x1b]4;1;#102030\x07\x1b]4;1;?\x1b\\END");
    setup.until_row("END");
    wire.write(b"x\r").expect("written");
    setup.until("the line", || !setup.fake.written().is_empty());
    assert_eq!(setup.fake.written(), b"x\r");
    drop(wire);
    setup.fake.emit(b"\x1b[6n");
    setup.until("the answer", || setup.fake.written() == b"x\r\x1b[1;4R");
}

#[test]
fn a_reply_split_over_reads_is_heard_once_and_still_shown() {
    let setup = start().running();
    let (_wire, heard) = open_wire(&setup.pane).expect("open");
    let text = frame("ack:1:2");
    for piece in text.as_bytes().chunks(5) {
        setup.fake.emit(piece);
        setup.until_consumed_without_ack();
    }
    assert_eq!(next(&heard), Heard::Reply(Reply::Ack(1, 2)));
    setup.until_row(&text);
    assert!(heard.try_recv().is_err());
}

/// The pane thread is inside a read when the wire is opened: what that read
/// returns is scanned already.
#[test]
fn output_read_after_the_wire_is_opened_is_heard() {
    let setup = start().running();
    setup.fake.state().hold_reads = true;
    setup.fake.emit(b"$ ");
    setup.until("the held read", || setup.fake.state().read_held);
    let (_wire, heard) = open_wire(&setup.pane).expect("open");
    setup.fake.emit(frame("boot").as_bytes());
    setup.fake.state().hold_reads = false;
    assert_eq!(next(&heard), Heard::Reply(Reply::Boot));
}

#[test]
fn a_far_end_that_answers_at_once_is_heard() {
    let setup = start().running();
    for _ in 0..50 {
        let (wire, heard) = open_wire(&setup.pane).expect("open");
        setup.fake.state().answer = Some(frame("ready").into_bytes());
        wire.write(b"start\n").expect("written");
        assert_eq!(next(&heard), Heard::Reply(Reply::Ready));
    }
}

#[test]
fn a_wire_is_refused_while_input_waits_or_one_is_open() {
    let setup = start().running();
    setup.fake.set_budget(Some(0));
    setup.pane.write_input(b"typed").expect("accepted");
    assert_eq!(open_wire(&setup.pane).err(), Some(WireError::InputWaiting));
    setup.fake.set_budget(None);
    setup.until("the input", || setup.fake.written() == b"typed");

    setup.fake.set_budget(Some(0));
    setup
        .pane
        .write_paste(b"pasted".to_vec())
        .expect("accepted");
    assert_eq!(open_wire(&setup.pane).err(), Some(WireError::InputWaiting));
    setup.fake.set_budget(None);
    setup.until("the paste", || setup.fake.written() == b"typedpasted");

    // The count goes down just after the write that the fake has seen.
    let mut opened = None;
    setup.until("the wire", || {
        opened = open_wire(&setup.pane).ok();
        opened.is_some()
    });
    assert_eq!(open_wire(&setup.pane).err(), Some(WireError::AlreadyOpen));
    // The refusal left the first one as it was.
    assert_shut_out(&setup.pane);
    let (_wire, heard) = opened.expect("opened");
    setup.fake.emit(frame("bye").as_bytes());
    assert_eq!(next(&heard), Heard::Reply(Reply::Bye));
}

#[test]
fn a_wire_is_refused_by_a_pane_that_does_not_run() {
    let (unlaunched, _) = prepare();
    assert_eq!(
        open_wire(&unlaunched.pane).err(),
        Some(WireError::NotRunning)
    );

    let exited = start().running();
    exited.fake.finish(0);
    exited.finished();
    assert_eq!(open_wire(&exited.pane).err(), Some(WireError::NotRunning));

    let closed = start().running();
    closed.pane.request_shutdown();
    assert_eq!(open_wire(&closed.pane).err(), Some(WireError::NotRunning));
}

#[test]
fn the_end_of_the_child_is_told_once() {
    let setup = start().running();
    let (wire, heard) = open_wire(&setup.pane).expect("open");
    setup.fake.emit(frame("bye").as_bytes());
    setup.fake.finish(0);
    assert_eq!(setup.finished(), PaneState::Exited(Some(0)));
    assert_eq!(
        heard.try_iter().collect::<Vec<_>>(),
        [Heard::Reply(Reply::Bye), Heard::Closed]
    );
    // The pane has let go of the callback, with the wire still held.
    assert_eq!(
        heard.recv_timeout(TIMEOUT),
        Err(RecvTimeoutError::Disconnected)
    );
    assert_eq!(wire.write(b"line\n"), Err(InputError::Closed));
    assert_eq!(setup.pane.write_input(b"a"), Err(InputError::Closed));
}

#[test]
fn closing_or_failing_a_wired_pane_is_told_once() {
    let closed = start().running();
    let (wire, heard) = open_wire(&closed.pane).expect("open");
    closed.pane.request_shutdown();
    assert_eq!(wire.write(b"line\n"), Err(InputError::Closed));
    closed.finished();
    closed.pane.request_shutdown();
    assert_eq!(heard.try_iter().collect::<Vec<_>>(), [Heard::Closed]);

    let dropped = start().running();
    let (_wire, heard) = open_wire(&dropped.pane).expect("open");
    drop(dropped.pane);
    assert_eq!(next(&heard), Heard::Closed);
    assert_eq!(
        heard.recv_timeout(TIMEOUT),
        Err(RecvTimeoutError::Disconnected)
    );

    let failed = start().running();
    let (_wire, heard) = open_wire(&failed.pane).expect("open");
    failed.fake.state().panic_on_read = true;
    failed.fake.emit(b"x");
    assert!(matches!(failed.finished(), PaneState::Dead(_)));
    assert_eq!(heard.try_iter().collect::<Vec<_>>(), [Heard::Closed]);
}

#[test]
fn dropping_a_wire_is_not_an_end_of_the_pane() {
    let setup = start().running();
    let (wire, heard) = open_wire(&setup.pane).expect("open");
    drop(wire);
    setup.fake.emit(frame("bye").as_bytes());
    setup.fake.finish(0);
    setup.finished();
    assert!(heard.try_iter().next().is_none());
}

#[test]
fn a_flood_of_replies_silences_the_wire() {
    let setup = start().running();
    let (wire, heard) = open_wire(&setup.pane).expect("open");
    let most = frame("boot").repeat(1024);
    // As many as one batch may have, twice: the limit is not one of the wire.
    for _ in 0..2 {
        setup.fake.emit(most.as_bytes());
        for _ in 0..1024 {
            assert_eq!(next(&heard), Heard::Reply(Reply::Boot));
        }
    }
    setup.fake.emit(frame("boot").repeat(1500).as_bytes());
    for _ in 0..1024 {
        assert_eq!(next(&heard), Heard::Reply(Reply::Boot));
    }
    assert_eq!(next(&heard), Heard::Overrun);
    setup.fake.emit(frame("bye").as_bytes());
    setup.fake.emit(b"\r\nEND");
    setup.until_row("END");
    assert!(heard.try_recv().is_err());
    // It still writes, and is still told of the end.
    wire.write(b"\x03").expect("written");
    setup.until("the key", || setup.fake.written() == b"\x03");
    setup.fake.finish(0);
    setup.finished();
    assert_eq!(heard.try_iter().collect::<Vec<_>>(), [Heard::Closed]);
}

#[test]
fn writes_of_a_wire_arrive_whole_and_in_order() {
    let setup = start().running();
    let (wire, _heard) = open_wire(&setup.pane).expect("open");
    setup.fake.set_budget(Some(0));
    let chunk = |byte: u8| {
        let mut line = vec![byte; 77];
        line.push(b'\n');
        line.repeat(216)
    };
    let mut expected = Vec::new();
    for &byte in b"abc" {
        wire.write(&chunk(byte)).expect("accepted");
        expected.extend(chunk(byte));
    }
    assert!(chunk(b'a').len() > 16 * 1024);
    assert!(matches!(
        wire.write(&vec![b'x'; INPUT_QUEUE_CAP + 1]),
        Err(InputError::QueueFull { .. })
    ));
    // A query while the chunks are written in parts goes unanswered.
    setup.fake.set_budget(Some(1000));
    setup.fake.emit(b"\x1b[6nEND");
    setup.until_row("END");
    assert_shut_out(&setup.pane);
    setup.fake.set_budget(None);
    setup.until("the chunks", || {
        setup.fake.written().len() >= expected.len()
    });
    assert_eq!(setup.fake.written(), expected);
}

#[test]
fn what_a_dropped_wire_has_written_is_sent_first() {
    let setup = start().running();
    let (wire, _heard) = open_wire(&setup.pane).expect("open");
    setup.fake.set_budget(Some(0));
    wire.write(b"cancel\n").expect("accepted");
    drop(wire);
    setup.pane.write_input(b"typed").expect("open again");
    setup.fake.set_budget(None);
    setup.until("both", || setup.fake.written() == b"cancel\ntyped");
}

#[test]
fn a_panic_of_the_thread_that_holds_a_wire_opens_the_pane() {
    let setup = start().running();
    let (wire, _heard) = open_wire(&setup.pane).expect("open");
    let holder = std::thread::spawn(move || {
        let _wire = wire;
        std::panic::resume_unwind(Box::new("the holder failed"));
    });
    assert!(holder.join().is_err());
    setup.pane.write_input(b"a").expect("open again");
    setup.until("the input", || setup.fake.written() == b"a");
    open_wire(&setup.pane).map(drop).expect("open again");
}

#[test]
fn a_panic_of_the_listener_does_not_end_the_pane() {
    let setup = start().running();
    let (sender, heard) = channel::<Heard>();
    let wire = setup
        .pane
        .open_wire(
            ReplyScanner::new(NONCE),
            Box::new(move |_| {
                let _owned = &sender;
                std::panic::resume_unwind(Box::new("deaf"))
            }),
        )
        .expect("open");
    setup.fake.emit(frame("boot").as_bytes());
    let mut error = None;
    setup.until("the error", || {
        error = setup.pane.take_signals().error;
        error.is_some()
    });
    assert_eq!(error.as_deref(), Some("sending through the pane failed"));
    assert_eq!(setup.pane.state(), PaneState::Running);
    assert_eq!(
        heard.recv_timeout(TIMEOUT),
        Err(RecvTimeoutError::Disconnected)
    );
    assert_shut_out(&setup.pane);
    drop(wire);
    setup.pane.write_input(b"a").expect("open again");
}

/// Regression: the pane thread was past the inbox when the wire wrote and was
/// dropped, and its answer to a query went out ahead of the written bytes.
#[test]
fn no_answer_gets_ahead_of_what_a_dropped_wire_has_written() {
    // The wire is opened before the read that returns the query, or during it.
    for opened_first in [true, false] {
        let setup = start().running();
        let early = opened_first.then(|| open_wire(&setup.pane).expect("open"));
        setup.fake.state().hold_reads = true;
        setup.fake.emit(b"\x1b[6n");
        setup.until("the held read", || setup.fake.state().read_held);
        let (wire, _heard) = early.unwrap_or_else(|| open_wire(&setup.pane).expect("open"));
        wire.write(b"L").expect("written");
        drop(wire);
        setup.fake.state().hold_reads = false;
        setup.until("the line", || setup.fake.written().ends_with(b"L"));
        assert_eq!(setup.fake.written(), b"L", "opened first: {opened_first}");
    }
}

/// Regression: a query held back by a synchronized update was answered if the
/// wire it arrived under was dropped before the update ended.
#[test]
fn a_query_read_while_wired_is_not_answered_after_the_drop() {
    let setup = start().running();
    let (wire, _heard) = open_wire(&setup.pane).expect("open");
    setup.fake.emit(b"\x1b[?2026h\x1b[6n");
    setup.until_consumed_without_ack();
    drop(wire);
    setup.fake.emit(b"\x1b[?2026lEND");
    setup.until_row("END");
    assert_eq!(setup.fake.written(), b"");
    // The next query is answered as ever.
    setup.fake.emit(b"\x1b[6n");
    setup.until("the answer", || setup.fake.written() == b"\x1b[1;4R");
}

#[test]
fn a_failed_read_or_write_of_the_terminal_is_told_to_the_wire() {
    for reading in [true, false] {
        let setup = start().running();
        let (wire, heard) = open_wire(&setup.pane).expect("open");
        if reading {
            setup.fake.state().fail_reads = true;
            setup.fake.emit(b"x");
        } else {
            setup.fake.state().fail_writes = true;
            wire.write(b"line\n").expect("accepted");
        }
        let reason = dead_reason(setup.finished());
        let what = if reading { "read from" } else { "write to" };
        assert!(reason.contains(what), "{reason}");
        assert_eq!(heard.try_iter().collect::<Vec<_>>(), [Heard::Closed]);
        assert_eq!(wire.write(b"line\n"), Err(InputError::Closed));
    }
}

#[test]
fn the_drop_of_a_wire_waits_for_the_listener() {
    let setup = start().running();
    let (entered, inside) = channel();
    let (release, released) = channel::<()>();
    let wire = setup
        .pane
        .open_wire(
            ReplyScanner::new(NONCE),
            Box::new(move |value| {
                let _ = entered.send(value);
                let _ = released.recv_timeout(TIMEOUT);
            }),
        )
        .expect("open");
    setup.fake.emit(frame("boot").as_bytes());
    assert_eq!(next(&inside), Heard::Reply(Reply::Boot));
    let (done, dropped) = channel();
    let dropper = std::thread::spawn(move || {
        drop(wire);
        let _ = done.send(());
    });
    assert_eq!(
        dropped.recv_timeout(Duration::from_millis(100)),
        Err(RecvTimeoutError::Timeout)
    );
    release.send(()).expect("the listener waits");
    dropped.recv_timeout(TIMEOUT).expect("dropped");
    dropper.join().expect("the dropping thread");
    // The callback is gone with the wire, so it can hear nothing more.
    assert_eq!(inside.try_recv(), Err(TryRecvError::Disconnected));
}

/// The wire is dropped while the read that returns the query still goes on, and
/// has written nothing: only that it was open as the read began tells.
#[test]
fn a_query_read_as_the_wire_is_dropped_is_not_answered() {
    let setup = start().running();
    // The pane thread waits, so its next read begins under the wire.
    setup.until_consumed_without_ack();
    let (wire, _heard) = open_wire(&setup.pane).expect("open");
    setup.fake.state().hold_reads = true;
    setup.fake.emit(b"\x1b[6nEND");
    setup.until("the held read", || setup.fake.state().read_held);
    drop(wire);
    setup.fake.state().hold_reads = false;
    setup.until_row("END");
    // An answer would be queued ahead of this.
    setup.pane.write_input(b"x").expect("open again");
    setup.until("the input", || setup.fake.written().ends_with(b"x"));
    assert_eq!(setup.fake.written(), b"x");
}
