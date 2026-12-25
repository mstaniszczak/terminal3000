//! Coalescing of "something changed" signals from a pane to the UI.

use std::sync::atomic::{AtomicBool, Ordering};

/// `dirty` says that there is something new to read; `pending` says that the
/// UI has already been told and has not answered yet.
#[derive(Debug, Default)]
pub(crate) struct WakeFlags {
    dirty: AtomicBool,
    pending: AtomicBool,
}

impl WakeFlags {
    /// Records a change. Returns `true` if the UI has to be woken.
    pub(crate) fn mark(&self) -> bool {
        self.dirty.store(true, Ordering::SeqCst);
        !self.pending.swap(true, Ordering::SeqCst)
    }

    /// Takes back a wake that could not be delivered.
    pub(crate) fn retract(&self) {
        self.pending.store(false, Ordering::SeqCst);
    }

    /// Acknowledges the wake and returns whether anything changed.
    ///
    /// The acknowledgement comes first: a change made between the two steps
    /// is then reported by a new wake, never lost.
    pub(crate) fn take_dirty(&self) -> bool {
        self.pending.store(false, Ordering::SeqCst);
        self.dirty.swap(false, Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_wake_until_acknowledged() {
        let flags = WakeFlags::default();
        assert!(!flags.take_dirty());
        assert!(flags.mark());
        assert!(!flags.mark());
        assert!(!flags.mark());
        assert!(flags.take_dirty());
        assert!(!flags.take_dirty());
        assert!(flags.mark());
    }

    #[test]
    fn no_change_is_lost_between_threads() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicUsize;
        use std::sync::mpsc;

        const CHANGES: usize = 100_000;
        let flags = Arc::new(WakeFlags::default());
        let produced = Arc::new(AtomicUsize::new(0));
        let (wake, woken) = mpsc::channel();

        let producer = std::thread::spawn({
            let flags = Arc::clone(&flags);
            let produced = Arc::clone(&produced);
            move || {
                for _ in 0..CHANGES {
                    produced.fetch_add(1, Ordering::SeqCst);
                    if flags.mark() {
                        // The receiver outlives the producer.
                        let _ = wake.send(());
                    }
                }
            }
        });

        let mut seen = 0;
        while seen < CHANGES {
            woken
                .recv_timeout(std::time::Duration::from_secs(30))
                .expect("a change was not announced");
            flags.take_dirty();
            seen = produced.load(Ordering::SeqCst);
        }
        producer.join().expect("producer");
    }
}
