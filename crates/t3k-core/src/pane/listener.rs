//! What the terminal tells the outside world: replies for the child and the
//! last-wins values for the UI.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::index::Point;
use alacritty_terminal::term::ClipboardType;
use alacritty_terminal::vte::ansi::Rgb;

use super::lock;
use crate::directory::DirectoryReport;
use crate::queue::REPLY_CAP;

/// A shell integration mark (OSC 133).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptMark {
    /// What followed `133;`.
    pub mark: Vec<u8>,
    /// Cursor position on the screen at the mark. `None` while a synchronized
    /// update holds the output back. It is not a stable line anchor: later
    /// output moves it.
    pub cursor: Option<Point>,
}

/// Values for the UI. Each one holds the latest occurrence only, so a fast
/// producer cannot make them grow.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Signals {
    /// `Some(None)` restores the default title.
    pub title: Option<Option<String>>,
    pub bell: bool,
    /// Text that a program asked to put on the clipboard (OSC 52).
    pub clipboard: Option<String>,
    /// OSC 7 or OSC 9;9, whichever came last.
    pub directory: Option<DirectoryReport>,
    /// OSC 9.
    pub notification: Option<Vec<u8>>,
    /// OSC 9;4.
    pub progress: Option<Vec<u8>>,
    /// OSC 777.
    pub notify: Option<Vec<u8>>,
    /// A program asked for the user's attention by a notification (OSC 9 or
    /// OSC 777, see [`asks_for_attention`](crate::osc::OscReport::asks_for_attention)).
    pub attention: bool,
    /// OSC 133.
    pub prompt_mark: Option<PromptMark>,
    /// A new prompt has begun (`133;A`). Kept apart from
    /// [`Signals::prompt_mark`], which holds only the latest mark: a shell
    /// writes further marks right after this one.
    pub new_prompt: bool,
    /// A failure that the pane survived, to be shown to the user.
    pub error: Option<String>,
    /// How the start of the shell differs from what was asked for, to be shown
    /// to the user. Set once, and apart from [`Signals::error`] so that a later
    /// failure does not replace it before it is read.
    pub notice: Option<String>,
}

impl Signals {
    /// [`Signals::notice`] and [`Signals::error`] as one text, for a place that
    /// shows one message at a time, where the second would hide the first.
    pub fn one_message(notice: Option<String>, error: Option<String>) -> Option<String> {
        match (notice, error) {
            (Some(notice), Some(error)) => Some(format!("{notice}; {error}")),
            (notice, error) => notice.or(error),
        }
    }

    /// Replaces the directory report, reusing the buffer of the one before.
    pub(super) fn keep_directory(&mut self, kind: fn(Vec<u8>) -> DirectoryReport, value: &[u8]) {
        let mut kept = self.directory.take().map_or_else(
            Vec::new,
            |(DirectoryReport::Url(bytes) | DirectoryReport::Path(bytes))| bytes,
        );
        kept.clear();
        kept.extend_from_slice(value);
        self.directory = Some(kind(kept));
    }
}

type ColorFormat = Arc<dyn Fn(Rgb) -> String + Send + Sync>;
type SizeFormat = Arc<dyn Fn(WindowSize) -> String + Send + Sync>;

/// A reply that is still to be turned into bytes.
pub(super) enum Reply {
    Text(String),
    Color(usize, ColorFormat),
    TextAreaSize(SizeFormat),
}

impl Reply {
    /// Bytes it will take, roughly, to keep the collection bounded.
    fn cost(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Color(..) | Self::TextAreaSize(_) => 32,
        }
    }
}

#[derive(Default)]
struct Replies {
    list: Vec<Reply>,
    cost: usize,
}

/// Shared between the terminal and the pane.
#[derive(Default)]
pub(super) struct EventSink {
    replies: Mutex<Replies>,
    signals: Mutex<Signals>,
    changed: AtomicBool,
}

impl EventSink {
    /// Moves the collected replies into `into`, which must be empty.
    pub(super) fn take_replies(&self, into: &mut Vec<Reply>) {
        let mut replies = lock(&self.replies);
        replies.cost = 0;
        std::mem::swap(&mut replies.list, into);
    }

    pub(super) fn update(&self, change: impl FnOnce(&mut Signals)) {
        change(&mut lock(&self.signals));
        self.changed.store(true, Ordering::SeqCst);
    }

    /// Whether signals changed since the last call.
    pub(super) fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::SeqCst)
    }

    pub(super) fn take_signals(&self) -> Signals {
        std::mem::take(&mut lock(&self.signals))
    }

    fn push_reply(&self, reply: Reply) {
        let mut replies = lock(&self.replies);
        let cost = reply.cost();
        if replies.cost + cost <= REPLY_CAP {
            replies.cost += cost;
            replies.list.push(reply);
        }
    }
}

/// The event listener of a pane's `Term`.
pub struct Listener(pub(super) Arc<EventSink>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            Event::PtyWrite(text) => self.0.push_reply(Reply::Text(text)),
            Event::ColorRequest(index, format) => {
                self.0.push_reply(Reply::Color(index, format));
            }
            Event::TextAreaSizeRequest(format) => {
                self.0.push_reply(Reply::TextAreaSize(format));
            }
            Event::Title(title) => self.0.update(|s| s.title = Some(Some(title))),
            Event::ResetTitle => self.0.update(|s| s.title = Some(None)),
            Event::Bell => self.0.update(|s| s.bell = true),
            Event::ClipboardStore(ClipboardType::Clipboard, text) => {
                self.0.update(|s| s.clipboard = Some(text));
            }
            // Windows has no selection clipboard, and a program that fills it
            // must not overwrite the real one. Reading the clipboard is denied
            // by the pane's OSC 52 setting. The rest concern drawing or the
            // crate's own event loop.
            Event::ClipboardStore(ClipboardType::Selection, _)
            | Event::ClipboardLoad(..)
            | Event::MouseCursorDirty
            | Event::CursorBlinkingChange
            | Event::Wakeup
            | Event::Exit
            | Event::ChildExit(_) => {}
        }
    }
}
