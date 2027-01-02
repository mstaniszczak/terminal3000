//! The thread that carries out one transfer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use t3k_core::transfer::{self, Event, Feed, Request, Status};

use crate::win32::copy::WindowsFiles;

/// The side of the worker thread that tells what happens.
struct Reporter {
    feed: Arc<Mutex<Feed>>,
    wake: Box<dyn Fn() + Send>,
}

impl Reporter {
    fn emit(&self, event: Event) {
        let wake = lock(&self.feed).apply(event, Instant::now());
        if wake {
            (self.wake)();
        }
    }
}

fn lock(feed: &Mutex<Feed>) -> MutexGuard<'_, Feed> {
    feed.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A transfer running on its own thread. Dropping it cancels the transfer; the
/// thread then ends by itself.
///
/// Before the process exits, call [`Transfer::cancel`] and then
/// [`Transfer::wait`], for dropping does not wait. `false` from `wait` means the
/// thread still works: it is finishing a file written in place
/// ([`Status::finishing`] names it) or waits for the system. A process that
/// exits then may leave that file incomplete, or a temporary file in a Windows
/// folder.
pub struct Transfer {
    feed: Arc<Mutex<Feed>>,
    cancel: Arc<AtomicBool>,
    answer: Option<Sender<bool>>,
    /// Disconnected when the thread ends.
    ended: Receiver<()>,
    thread: Option<JoinHandle<()>>,
}

/// Starts a transfer. `wake` is called on the worker thread when
/// [`Transfer::status`] has something to tell; it must neither block nor panic.
pub fn start(request: Request, wake: impl Fn() + Send + 'static) -> Result<Transfer, String> {
    let feed = Arc::new(Mutex::new(Feed::default()));
    let cancel = Arc::new(AtomicBool::new(false));
    let (answer, answers) = mpsc::channel();
    let (end, ended) = mpsc::channel::<()>();
    let thread_feed = Arc::clone(&feed);
    let thread_cancel = Arc::clone(&cancel);
    let thread = thread::Builder::new()
        .name("copy".to_owned())
        .spawn(move || {
            // Dropped after the report, however the thread ends.
            let _end = end;
            let reporter = Reporter {
                feed: thread_feed,
                wake: Box::new(wake),
            };
            let mut request = request;
            let mut files = WindowsFiles::new(request.kind);
            request.kind = files.look_at(&request.destination);
            transfer::run(
                &mut files,
                &request,
                &answers,
                &thread_cancel,
                &mut |event| {
                    reporter.emit(event);
                },
            );
        })
        .map_err(|e| format!("starting the thread that copies files failed: {e}"))?;
    Ok(Transfer {
        feed,
        cancel,
        answer: Some(answer),
        ended,
        thread: Some(thread),
    })
}

impl Transfer {
    pub fn status(&self) -> Status {
        lock(&self.feed).status().clone()
    }

    /// Answers whether the existing files are to be overwritten. Ignored unless
    /// the question is open, so no answer can come before it.
    pub fn answer(&mut self, overwrite: bool) {
        if lock(&self.feed).answered()
            && let Some(answer) = &self.answer
        {
            // A thread that has ended needs no answer.
            let _ = answer.send(overwrite);
        }
    }

    /// Asks the thread to stop. It stops before the next file or part of one,
    /// except within an existing file that is written in place.
    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        lock(&self.feed).cancel_requested();
        // Ends the wait for an answer.
        self.answer = None;
    }

    /// Waits at most `limit` for the thread to end. `false` if it has not.
    pub fn wait(&mut self, limit: Duration) -> bool {
        if matches!(
            self.ended.recv_timeout(limit),
            Err(RecvTimeoutError::Timeout)
        ) {
            return false;
        }
        if let Some(thread) = self.thread.take() {
            // The engine has reported a panic.
            let _ = thread.join();
        }
        true
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        self.cancel();
    }
}
