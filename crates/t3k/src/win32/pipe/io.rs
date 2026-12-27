//! One end of a pipe with overlapped input and output: one operation at a time,
//! and buffers that stay put until it has ended.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows::Win32::Foundation::{
    ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, WAIT_TIMEOUT, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};
use windows::Win32::System::Pipes::ConnectNamedPipe;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows::core::{Error, PCWSTR, Result};

/// Bytes taken from the pipe by one read.
const CHUNK: usize = 8 * 1024;
/// How long [`PipeIo::write_now`] gives a write that the system takes at once.
const SOON: Duration = Duration::from_millis(10);

/// Takes ownership of a handle that Windows just returned.
///
/// # Safety
/// `handle` must be a valid handle that nothing else closes.
pub(super) unsafe fn owned(handle: HANDLE) -> OwnedHandle {
    // SAFETY: guaranteed by the caller.
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

pub(super) fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// A new event without a name, not signalled. One that is not `manual_reset`
/// goes back to that state when a wait has seen it.
pub(super) fn event(manual_reset: bool) -> std::result::Result<OwnedHandle, String> {
    // SAFETY: no attributes and no name; the new handle has no other owner.
    unsafe {
        CreateEventW(None, manual_reset, false, PCWSTR::null())
            .map(|handle| owned(handle))
            .map_err(|e| format!("CreateEventW failed: {e}"))
    }
}

pub(super) fn signal(event: &OwnedHandle) {
    // SAFETY: the handle is borrowed from its owner. The call cannot fail for
    // an open event.
    let _ = unsafe { SetEvent(raw(event)) };
}

/// A time limit for a wait, rounded up and below the value that means "for
/// ever".
pub(super) fn milliseconds(duration: Duration) -> u32 {
    u32::try_from(duration.as_nanos().div_ceil(1_000_000))
        .unwrap_or(u32::MAX)
        .min(INFINITE - 1)
}

/// What became of a connect that was started.
pub(super) enum Connect {
    /// The event is signalled when a client has come.
    Pending,
    /// A client was there already; no operation is pending.
    Connected,
}

pub(super) struct PipeIo {
    pipe: OwnedHandle,
    /// Signalled when the pending operation has ended.
    event: OwnedHandle,
    /// On the heap, as the system writes to it while the value moves.
    overlapped: Box<OVERLAPPED>,
    pending: bool,
    /// Where reads arrive.
    input: Box<[u8]>,
    /// What writes take from. Only changed while nothing is pending.
    output: Vec<u8>,
}

impl PipeIo {
    /// `pipe` must be open for overlapped use and `event` reset by hand.
    pub fn new(pipe: OwnedHandle, event: OwnedHandle) -> Self {
        Self {
            pipe,
            event,
            overlapped: Box::default(),
            pending: false,
            input: vec![0; CHUNK].into_boxed_slice(),
            output: Vec::new(),
        }
    }

    pub fn pipe(&self) -> HANDLE {
        raw(&self.pipe)
    }

    pub fn event(&self) -> HANDLE {
        raw(&self.event)
    }

    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// The first `length` bytes of what the last read brought.
    pub fn received(&self, length: usize) -> &[u8] {
        self.input.get(..length).unwrap_or(&self.input)
    }

    pub fn output_len(&self) -> usize {
        self.output.len()
    }

    /// Sets what the following writes send.
    pub fn set_output(&mut self, output: Vec<u8>) {
        self.cancel();
        self.output = output;
    }

    /// Makes the structure ready for the next operation.
    fn prepare(&mut self) -> *mut OVERLAPPED {
        self.cancel();
        *self.overlapped = OVERLAPPED {
            hEvent: raw(&self.event),
            ..Default::default()
        };
        &mut *self.overlapped
    }

    /// Notes whether the operation that `started` reports on is under way. One
    /// that ended at once signals the event as a later end would.
    fn started(&mut self, started: Result<()>) -> Result<()> {
        match started {
            Err(error) if error.code() != ERROR_IO_PENDING.to_hresult() => Err(error),
            _ => {
                self.pending = true;
                Ok(())
            }
        }
    }

    /// Waits, on the server end, for a client.
    pub fn connect(&mut self) -> Result<Connect> {
        let overlapped = self.prepare();
        // SAFETY: the pipe is open, and the structure lives in `self` until the
        // operation has ended: `drop` and `prepare` cancel and wait first.
        match unsafe { ConnectNamedPipe(raw(&self.pipe), Some(overlapped)) } {
            Err(error) if error.code() == ERROR_PIPE_CONNECTED.to_hresult() => {
                Ok(Connect::Connected)
            }
            started => self.started(started).map(|()| Connect::Pending),
        }
    }

    pub fn read(&mut self) -> Result<()> {
        let overlapped = self.prepare();
        // SAFETY: the buffer and the structure are on the heap, owned by
        // `self`, and neither is used or freed before the operation has ended.
        let started = unsafe {
            ReadFile(
                raw(&self.pipe),
                Some(&mut self.input),
                None,
                Some(overlapped),
            )
        };
        self.started(started)
    }

    /// Writes a few bytes without waiting for the other end, which has room
    /// for them unless it stopped reading long ago. A pending operation is
    /// cancelled.
    pub fn write_now(&mut self, bytes: Vec<u8>) -> bool {
        let length = bytes.len();
        self.set_output(bytes);
        let written =
            self.write(0).is_ok() && matches!(self.wait(SOON), Some(Ok(moved)) if moved == length);
        self.cancel();
        written
    }

    /// Writes the output from byte `from` on.
    pub fn write(&mut self, from: usize) -> Result<()> {
        let overlapped = self.prepare();
        let rest = self.output.get(from..).unwrap_or_default();
        // SAFETY: as in `read`; the output is not changed while pending.
        let started = unsafe { WriteFile(raw(&self.pipe), Some(rest), None, Some(overlapped)) };
        self.started(started)
    }

    /// The end of the pending operation, if it has ended: the bytes it moved or
    /// why it failed.
    pub fn poll(&mut self) -> Option<Result<usize>> {
        if !self.pending {
            return None;
        }
        let mut moved = 0;
        // SAFETY: the pipe and the structure of the pending operation, and a
        // live out pointer; the call does not wait.
        let result =
            unsafe { GetOverlappedResult(raw(&self.pipe), &*self.overlapped, &mut moved, false) };
        self.finished(result, moved)
    }

    /// Like [`PipeIo::poll`], but waits up to `limit` for the end.
    pub fn wait(&mut self, limit: Duration) -> Option<Result<usize>> {
        if !self.pending {
            return None;
        }
        let mut moved = 0;
        // SAFETY: as in `poll`; the wait is on the event in the structure.
        let result = unsafe {
            GetOverlappedResultEx(
                raw(&self.pipe),
                &*self.overlapped,
                &mut moved,
                milliseconds(limit),
                false,
            )
        };
        self.finished(result, moved)
    }

    fn finished(&mut self, result: Result<()>, moved: u32) -> Option<Result<usize>> {
        if let Err(error) = &result
            && is_unfinished(error)
        {
            return None;
        }
        self.pending = false;
        Some(result.map(|()| moved as usize))
    }

    /// Ends a pending operation; on return the system no longer uses the
    /// buffers.
    pub fn cancel(&mut self) {
        if !self.pending {
            return;
        }
        let mut moved = 0;
        // SAFETY: the pipe and the structure of the pending operation. The
        // second call returns once the operation has ended, cancelled or not.
        unsafe {
            // Fails when there is nothing left to cancel.
            let _ = CancelIoEx(raw(&self.pipe), Some(&*self.overlapped));
            let _ = GetOverlappedResult(raw(&self.pipe), &*self.overlapped, &mut moved, true);
        }
        self.pending = false;
    }
}

fn is_unfinished(error: &Error) -> bool {
    error.code() == ERROR_IO_INCOMPLETE.to_hresult()
        || error.code() == WIN32_ERROR(WAIT_TIMEOUT.0).to_hresult()
}

impl Drop for PipeIo {
    fn drop(&mut self) {
        self.cancel();
    }
}
