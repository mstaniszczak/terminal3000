//! The key-to-present probe of `dev grid --latency`: what is typed, when, how
//! the echo of each key is told from any other, and the thread that posts the
//! keys. A thread of its own posts them, so that a key can arrive while the UI
//! thread is busy drawing, as a real one does.

use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::platform::window::Waker;

/// Longest part of the typed text the screen is checked for.
const SUFFIX: usize = 8;
/// Keys are apart by at least this long, and by less than this much more.
const GAP_MIN_MS: u64 = 20;
const GAP_SPREAD_MS: u64 = 100;

/// The letters that are typed, one after another through the alphabet. A frame
/// shows the echo of the latest one exactly when the text on the screen ends
/// with the last few typed: before it arrives the text ends with the letter
/// before, which is another one.
#[derive(Debug, Default)]
pub struct Typist {
    typed: u32,
    recent: String,
}

impl Typist {
    /// The virtual-key code of the next letter and what the screen ends with
    /// once it is echoed.
    pub fn key(&mut self) -> (u16, &str) {
        let letter = b'a' + (self.typed % 26) as u8;
        self.typed += 1;
        if self.recent.len() >= SUFFIX {
            self.recent.remove(0);
        }
        self.recent.push(char::from(letter));
        (u16::from(letter.to_ascii_uppercase()), &self.recent)
    }

    /// An echo never came: what is on the screen now is unknown.
    pub fn lost(&mut self) {
        self.recent.clear();
    }
}

/// Irregular gaps between keys, the same in every run.
#[derive(Debug)]
pub struct Gaps(u64);

impl Default for Gaps {
    fn default() -> Self {
        Self(0x9E37_79B9_7F4A_7C15)
    }
}

impl Gaps {
    pub fn next_gap(&mut self) -> Duration {
        // xorshift64.
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        Duration::from_millis(GAP_MIN_MS + self.0 % GAP_SPREAD_MS)
    }
}

/// The moments of one key, from posting it to showing its echo.
#[derive(Debug, Clone, Copy)]
pub struct Moments {
    pub posted: Instant,
    /// Its message was taken from the queue.
    pub taken: Instant,
    /// Its bytes were handed to the pane.
    pub written: Instant,
    /// The UI thread received the wake that announced the echo: the round trip
    /// through ConPTY and the program is over.
    pub received: Instant,
    /// The echo was copied, in the frame that had to wait for its slot.
    pub copied: Instant,
    /// The first frame with the echo had been presented.
    pub presented: Instant,
}

/// Names of [`Moments::parts`].
pub const PARTS: [&str; 7] = [
    "queued",
    "write",
    "echo",
    "frame_wait",
    "present",
    "taken_to_present",
    "posted_to_present",
];

impl Moments {
    /// The durations in milliseconds, in the order of [`PARTS`].
    pub fn parts(&self) -> [f64; 7] {
        let ms =
            |from: Instant, to: Instant| to.saturating_duration_since(from).as_secs_f64() * 1e3;
        [
            ms(self.posted, self.taken),
            ms(self.taken, self.written),
            ms(self.written, self.received),
            ms(self.received, self.copied),
            ms(self.copied, self.presented),
            ms(self.taken, self.presented),
            ms(self.posted, self.presented),
        ]
    }
}

/// Posts keys to the window, each after its gap. The thread ends when this is
/// dropped.
pub struct Injector {
    keys: Option<SyncSender<(u16, Duration)>>,
    posted: Option<Receiver<Result<Instant, String>>>,
    thread: Option<JoinHandle<()>>,
}

impl Injector {
    pub fn new(window: Waker) -> Result<Self, String> {
        // One key is on its way at a time.
        let (keys, orders) = sync_channel::<(u16, Duration)>(1);
        let (report, posted) = sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("t3k-keys".to_owned())
            .spawn(move || {
                for (vk, gap) in orders {
                    std::thread::sleep(gap);
                    let at = Instant::now();
                    let result = window.post_key(vk, false, false).map(|()| at);
                    if report.send(result).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| format!("cannot start the thread for keys: {e}"))?;
        Ok(Self {
            keys: Some(keys),
            posted: Some(posted),
            thread: Some(thread),
        })
    }

    pub fn send(&self, vk: u16, gap: Duration) -> Result<(), String> {
        self.keys
            .as_ref()
            .ok_or("the thread for keys is gone")?
            .try_send((vk, gap))
            .map_err(|e| format!("cannot order a key: {e}"))
    }

    /// When the key that was sent last was posted, once it has been.
    pub fn posted(&self) -> Result<Option<Instant>, String> {
        let gone = || "the thread for keys is gone".to_owned();
        match self.posted.as_ref().ok_or_else(gone)?.try_recv() {
            Ok(result) => result.map(Some),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(gone()),
        }
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        // Both ends go first, so that the thread cannot wait on either.
        drop(self.keys.take());
        drop(self.posted.take());
        if let Some(thread) = self.thread.take() {
            // It sleeps at most one gap. A panic of it has been logged.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_changes_what_the_screen_ends_with() {
        let mut typist = Typist::default();
        let mut screen = String::from("ECHO-READY");
        for index in 0..500 {
            let (vk, suffix) = typist.key();
            let suffix = suffix.to_owned();
            assert_eq!(u32::from(vk), u32::from(b'A') + index % 26);
            assert_eq!(suffix.len(), SUFFIX.min(index as usize + 1));
            assert!(!screen.ends_with(&suffix), "{index}");
            screen.push(suffix.chars().last().expect("a letter"));
            assert!(screen.ends_with(&suffix), "{index}");
        }
    }

    #[test]
    fn a_lost_echo_shortens_what_is_looked_for() {
        let mut typist = Typist::default();
        for _ in 0..10 {
            typist.key();
        }
        typist.lost();
        assert_eq!(typist.key().1, "k");
        assert_eq!(typist.key().1, "kl");
    }

    #[test]
    fn gaps_are_irregular_bounded_and_repeatable() {
        let gaps = |count| {
            let mut gaps = Gaps::default();
            (0..count).map(|_| gaps.next_gap()).collect::<Vec<_>>()
        };
        let first = gaps(1000);
        assert_eq!(first, gaps(1000));
        let range =
            Duration::from_millis(GAP_MIN_MS)..Duration::from_millis(GAP_MIN_MS + GAP_SPREAD_MS);
        assert!(first.iter().all(|gap| range.contains(gap)));
        let mut different = first.clone();
        different.sort();
        different.dedup();
        assert!(different.len() > 50, "{}", different.len());
    }

    #[test]
    fn the_parts_of_a_key_add_up() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let moments = Moments {
            posted: at(0),
            taken: at(2),
            written: at(3),
            received: at(6),
            copied: at(10),
            presented: at(17),
        };
        let parts = moments.parts();
        for (part, expected) in parts.iter().zip([2.0, 1.0, 3.0, 4.0, 7.0, 15.0, 17.0]) {
            assert!((part - expected).abs() < 1e-9, "{parts:?}");
        }
    }
}
