//! What the alerts of Claude Code say of each pane, what a tab and a header
//! show of it, and the blinking of the tabs that want the user.
//!
//! The state of a pane is an [`Alert`] of `t3k-core`, kept with the pane. It is
//! fed by [`App::alert_event`], by what the user types and pastes into the pane,
//! by the pane becoming the focused one of the active window, and by the end of
//! its program or a new prompt of its shell.
//!
//! A tab shows the summary of its panes. It blinks while one of them that is not
//! looked at wants the user, in the colour of those. All tabs of all windows
//! blink in step, by one deadline of the loop, which exists only while such a tab
//! is in view on a window that can be seen. A change of phase writes the tab bar
//! anew and nothing else.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use t3k_core::alerts::{Alert, Event, Status, reduce, summarize};
use t3k_core::model::{PaneId, TabId};

use super::App;
use super::focus::Focus;
use super::windows::AppWindow;
use crate::frame::chrome::AlertMark;

/// How long a blinking tab stays lit, and as long dimmed.
const BLINK: Duration = Duration::from_millis(600);

/// The time for the alerts: milliseconds since the Unix epoch by the clock of
/// the system, which the hook processes stamp their events with.
pub(super) fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |time| {
        u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
    })
}

/// What a tab or header shows of a status.
pub(super) fn mark_of(status: Status) -> AlertMark {
    match status {
        Status::Waiting { .. } => AlertMark::Waiting,
        Status::Failed { .. } => AlertMark::Failed,
        Status::Done => AlertMark::Done,
        Status::Empty | Status::Idle | Status::Working | Status::Background => AlertMark::None,
    }
}

/// What a tab of these panes shows, and whether it may blink: it does while a
/// pane other than `watched`, the one that is looked at, wants the user, and it
/// then shows what those panes say. Otherwise it shows what all of them say.
pub(super) fn tab_alert(
    panes: impl Iterator<Item = (PaneId, Status)>,
    watched: Option<PaneId>,
) -> (AlertMark, bool) {
    let (mut all, mut others) = (Status::Empty, Status::Empty);
    for (pane, status) in panes {
        all = summarize([all, status]);
        if Some(pane) != watched {
            others = summarize([others, status]);
        }
    }
    let others = mark_of(others);
    if others.wants_user() {
        (others, true)
    } else {
        (mark_of(all), false)
    }
}

/// A pane as a script of the developer driver names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptPane {
    /// By its place among the shown panes of the addressed window, from 0.
    Place(usize),
    /// By its identifier, as the reports have it, so that a hidden one can be
    /// named.
    Id(u32),
}

/// What the developer driver reports of the alerts.
pub struct AlertView {
    /// Every pane, in the order of the tabs.
    pub panes: Vec<(PaneId, Status)>,
    /// Every tab: its mark and whether it blinks.
    pub tabs: Vec<(TabId, AlertMark, bool)>,
    /// The blinking has a deadline.
    pub timer: bool,
    pub dimmed: bool,
}

/// The alert state of one pane. Every change tells whether what is shown of the
/// pane changed with it.
#[derive(Debug, Default)]
pub(super) struct PaneAlert {
    alert: Alert,
    /// An event has been taken, so that what is typed in the pane matters.
    heard: bool,
    /// The prompts the shell has begun.
    prompts: u32,
}

impl PaneAlert {
    pub fn status(&self) -> Status {
        self.alert.status()
    }

    /// An event whose hook started at `at`; `watched` says that the pane is
    /// looked at as it arrives.
    pub fn event(&mut self, event: &Event, at: u64, watched: bool) -> bool {
        self.heard = true;
        self.changing(|alert| {
            alert.apply(event, at);
            if watched {
                alert.seen();
            }
        })
    }

    /// The user has typed or pasted into the pane. The time is only taken for a
    /// pane that has had an event, as this is on the way of every key.
    pub fn typed(&mut self, now: impl FnOnce() -> u64) -> bool {
        self.heard
            && self.changing(|alert| {
                alert.typed(now());
            })
    }

    /// The pane has become the focused one of the active window.
    pub fn seen(&mut self) -> bool {
        self.changing(|alert| {
            alert.seen();
        })
    }

    /// The shell has begun a new prompt: no session runs in it any more.
    pub fn prompt(&mut self, at: u64) -> bool {
        self.prompts = self.prompts.saturating_add(1);
        self.clear(at)
    }

    /// The program of the session has ended.
    pub fn clear(&mut self, at: u64) -> bool {
        self.changing(|alert| {
            alert.clear(at);
        })
    }

    fn changing(&mut self, change: impl FnOnce(&mut Alert)) -> bool {
        let before = mark_of(self.alert.status());
        change(&mut self.alert);
        mark_of(self.alert.status()) != before
    }
}

/// The phase every blinking tab is in, and when it changes next.
#[derive(Debug, Default)]
pub(super) struct Blink {
    next: Option<Instant>,
    dimmed: bool,
}

impl Blink {
    pub fn dimmed(&self) -> bool {
        self.dimmed
    }

    /// The moment to wake up at, while something blinks.
    pub fn deadline(&self) -> Option<Instant> {
        self.next
    }

    /// `wanted` says that a tab in view blinks. Returns whether the phase has
    /// changed, so that tab bars have to be written anew. Blinking begins lit,
    /// and a blink that ends leaves everything lit.
    pub fn step(&mut self, wanted: bool, now: Instant) -> bool {
        if !wanted {
            self.next = None;
            return std::mem::take(&mut self.dimmed);
        }
        let Some(next) = self.next else {
            self.next = now.checked_add(BLINK);
            return false;
        };
        if now < next {
            return false;
        }
        self.dimmed = !self.dimmed;
        // In step with the phases before, unless the loop was held up.
        let in_step = next.checked_add(BLINK).filter(|&at| at > now);
        self.next = in_step.or_else(|| now.checked_add(BLINK));
        true
    }
}

impl App {
    /// An event of a hook for `pane`: `line` as
    /// [`reduce`](t3k_core::alerts::reduce) wrote it, stamped `at` by the
    /// process that was started for it. A line that cannot be read, a pane that
    /// is not there and one whose program has ended are left alone.
    pub(super) fn alert_event(&mut self, pane: PaneId, at: u64, line: &str) {
        let Some(window) = self.window_of(pane) else {
            return;
        };
        self.in_window(window, |app| {
            let watched = app.watched() == Some(pane);
            let Some(slot) = app.win.panes.get_mut(pane).filter(|slot| !slot.ended) else {
                return;
            };
            let marker = &app.prefs.settings().alerts.wait_marker;
            let Some(event) = Event::parse(line, marker) else {
                return;
            };
            if slot.alert.event(&event, at, watched) {
                app.win.chrome.mark();
            }
        });
    }

    /// The focused pane of the window being served while the window is the
    /// active one.
    pub(super) fn watched(&self) -> Option<PaneId> {
        // A focus that is just moving to another window is not reported yet.
        let active = self.win.focused && self.win.window.may_be_active();
        active.then_some(self.win.focus)
    }

    /// The focus of the window being served has changed: of a pane, of the
    /// window or both.
    pub(super) fn alerts_follow_focus(&mut self, from: Focus, to: Focus) {
        // `to` is in place by now. A window that a command is taking the user
        // away from is still flagged as focused and is not the active one.
        let watched = self.watched() == Some(to.pane);
        let Some(slot) = self.win.panes.get_mut(to.pane) else {
            return;
        };
        let seen = watched && slot.alert.seen();
        // Its tab blinks only while the window is not the active one.
        let blinks_elsewhere =
            from.window != to.window && mark_of(slot.alert.status()).wants_user();
        if seen || blinks_elsewhere {
            self.win.chrome.mark();
        }
    }

    /// Starts, steps or stops the blinking by what the tab bars of the windows
    /// show. Returns whether a bar has to be written for it. A bar that cannot
    /// be seen is left as it is, until it can.
    pub(super) fn step_blink(&mut self, now: Instant) -> bool {
        let drawable = self.retry.blocked(now).is_none();
        let seen = |window: &AppWindow| {
            drawable
                && !window.closed
                && !window.window.is_minimised()
                && !window.occlusion.active()
        };
        let wanted = self
            .win
            .iter()
            .any(|window| window.chrome.blinks() && seen(window));
        if self.blink.step(wanted, now) && wanted {
            self.counters.blink_ticks += 1;
        }
        let dimmed = self.blink.dimmed();
        let mut behind = false;
        for window in self.win.iter_mut() {
            if window.chrome.blinks() && seen(window) {
                behind |= window.chrome.follow_blink(dimmed);
            }
        }
        behind
    }

    /// For the developer driver: the prompts that every shown pane has begun at
    /// least.
    pub fn shown_prompts(&self) -> u32 {
        let shown = self.win.panes.shown().iter();
        shown.map(|slot| slot.alert.prompts).min().unwrap_or(0)
    }

    /// For the developer driver: whether the program of the focused pane has
    /// ended and that has been taken over.
    pub fn focused_ended(&self) -> bool {
        let slot = self.win.panes.get(self.win.focus);
        slot.is_some_and(|slot| slot.ended)
    }

    /// For the developer driver: `inputs` of hooks, as Claude Code would give
    /// them, delivered to `pane` in turn, `count` of them in all, each as if
    /// its hook had started `offset_ms` from now. An input that the hook
    /// process would not send on is delivered as it is.
    pub fn script_alert(
        &mut self,
        pane: ScriptPane,
        offset_ms: i64,
        count: u32,
        inputs: &[String],
    ) -> Result<(), String> {
        let pane = match pane {
            ScriptPane::Place(place) => self.win.panes.id_at(place),
            ScriptPane::Id(number) => PaneId::new(number),
        };
        let pane = pane.ok_or("there is no such pane")?;
        let lines = inputs
            .iter()
            .map(|input| reduce(input).unwrap_or_else(|| input.clone()));
        let lines: Vec<String> = lines.collect();
        for line in lines.iter().cycle().take(count as usize) {
            self.alert_event(pane, now_ms().saturating_add_signed(offset_ms), line);
        }
        Ok(())
    }

    /// The moment the blinking tabs next change.
    pub fn blink_deadline(&self) -> Option<Instant> {
        self.blink.deadline()
    }

    pub fn alert_view(&mut self) -> AlertView {
        let mut view = AlertView {
            panes: Vec::new(),
            tabs: Vec::new(),
            timer: self.blink.deadline().is_some(),
            dimmed: self.blink.dimmed(),
        };
        let windows = self.workspace.windows().iter();
        for id in windows.map(|window| window.id).collect::<Vec<_>>() {
            self.in_window(id, |app| {
                let watched = app.watched();
                let blink = app.prefs.settings().alerts.blink;
                let Some(window) = app.workspace.window(id) else {
                    return;
                };
                for tab in &window.tabs {
                    let status = |pane| {
                        let slot = app.win.panes.get(pane);
                        (
                            pane,
                            slot.map(|slot| slot.alert.status()).unwrap_or_default(),
                        )
                    };
                    let (mark, wanting) = tab_alert(tab.tree.panes().map(status), watched);
                    view.tabs.push((tab.id, mark, wanting && blink));
                    view.panes.extend(tab.tree.panes().map(status));
                }
            });
        }
        view
    }
}

#[cfg(test)]
mod tests;
