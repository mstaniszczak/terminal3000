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
//!
//! Alerts also decide where the focus goes when the user enters a tab or asks
//! for the next pane that waits, never on their own, and they flash the taskbar
//! button of a window that is not in front.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use t3k_core::alerts::{
    Alert, Event, Status, Why, longest_waiting, next_waiting, reduce, summarize,
};
use t3k_core::command::Command;
use t3k_core::model::{Effects, PaneId, TabId, WindowId};

use super::App;
use super::actions::Executed;
use super::commands::Change;
use super::focus::Focus;
use super::windows::AppWindow;
use crate::frame::chrome::AlertMark;
use crate::log;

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
    /// The focused pane of every window.
    pub focus: Vec<(WindowId, PaneId)>,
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
    /// The notifications its programs have printed, as far as they were taken.
    notices: u32,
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

    /// The shell has begun a new prompt: no session runs in it any more. A
    /// notification stays: it is often printed right before the prompt, as by
    /// `long-build; printf '\e]9;done\a'`.
    pub fn prompt(&mut self, at: u64) -> bool {
        self.prompts = self.prompts.saturating_add(1);
        let status = self.alert.status();
        if matches!(
            status,
            Status::Waiting {
                why: Why::Signal,
                ..
            }
        ) {
            return false;
        }
        self.clear(at)
    }

    /// A program printed a notification at `at`; `watched` as for
    /// [`PaneAlert::event`].
    pub fn notice(&mut self, at: u64, watched: bool) -> bool {
        self.notices = self.notices.saturating_add(1);
        let before = mark_of(self.alert.status());
        if !self.alert.signal(at) {
            return false;
        }
        self.heard = true;
        if watched {
            self.alert.seen();
        }
        mark_of(self.alert.status()) != before
    }

    /// The user ends what is shown.
    pub fn dismiss(&mut self) -> bool {
        self.changing(|alert| {
            alert.dismiss();
        })
    }

    /// Whether the pane waits for the user or has failed.
    pub fn wants_user(&self) -> bool {
        self.mark().wants_user()
    }

    /// What is shown of the pane.
    pub fn mark(&self) -> AlertMark {
        mark_of(self.alert.status())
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
            let before = slot.alert.mark();
            if slot.alert.event(&event, at, watched) {
                app.alert_changed(pane, before);
            }
        });
    }

    /// A program in `pane`, a pane of the window being served, printed a
    /// notification.
    pub(super) fn notified(&mut self, pane: PaneId) {
        let watched = self.watched() == Some(pane);
        let Some(slot) = self.win.panes.get_mut(pane).filter(|slot| !slot.ended) else {
            return;
        };
        let before = slot.alert.mark();
        if slot.alert.notice(now_ms(), watched) {
            self.alert_changed(pane, before);
        }
    }

    /// What is shown of `pane`, a pane of the window being served, has changed;
    /// `before` is what was shown of it. A pane that begins to want the user,
    /// or wants them for another reason, as one that waited and has now failed,
    /// asks for the window.
    fn alert_changed(&mut self, pane: PaneId, before: AlertMark) {
        self.win.chrome.mark();
        let slot = self.win.panes.get(pane);
        let now = slot.map_or(AlertMark::default(), |slot| slot.alert.mark());
        if now == before || !now.wants_user() {
            self.settle_flash();
        } else if self.prefs.settings().alerts.flash_taskbar
            && !self.win.window.is_in_front(self.win.focused)
        {
            // Nothing is done while the button flashes already.
            self.win.window.set_flashing(true);
        }
    }

    /// Stops the flashing of the window being served once none of its panes
    /// wants the user. A flag check while nothing flashes.
    pub(super) fn settle_flash(&mut self) {
        if self.win.window.is_flashing()
            && !self
                .win
                .panes
                .all()
                .iter()
                .any(|slot| slot.alert.wants_user())
        {
            self.win.window.set_flashing(false);
        }
    }

    fn status_of(&self, pane: PaneId) -> (PaneId, Status) {
        let status = self.slot(pane).map(|slot| slot.alert.status());
        (pane, status.unwrap_or_default())
    }

    /// The user's `command` for `pane` has made the change `effects`, which is
    /// about to be applied: see [`App::enter_front_tabs`].
    pub(super) fn enter_after(&mut self, command: Command, pane: PaneId, effects: &Effects) {
        match command {
            Command::TabNext
            | Command::TabPrevious
            | Command::TabGo(_)
            | Command::TabClose
            | Command::PaneClose => self.enter_front_tabs(effects, None),
            // The focus goes with the pane; a tab that it leaves behind in
            // front is entered.
            Command::PaneMove(_) => self.enter_front_tabs(effects, Some(pane)),
            // The others stay in their tab or name the pane to go to.
            _ => {}
        }
    }

    /// The user has switched tabs, closed the one in front or taken it away.
    /// In every window in which another tab comes to the front by this, the
    /// focus of that tab goes to its pane that has waited longest, if one
    /// does. A tab that holds `about`, the pane the change is about, keeps the
    /// focus the change gave it.
    pub(super) fn enter_front_tabs(&mut self, effects: &Effects, about: Option<PaneId>) {
        for &id in &effects.relayout {
            let mut views = self.win.iter();
            let shown = views.find(|view| view.id == id);
            let Some(left) = shown.and_then(|view| view.shown_tab) else {
                continue;
            };
            let Some(window) = self.workspace.window(id) else {
                continue;
            };
            let front = window.tabs.iter().find(|tab| tab.id == window.active);
            let Some(tab) = front.filter(|tab| tab.id != left) else {
                continue;
            };
            if about.is_some_and(|about| tab.tree.panes().any(|pane| pane == about)) {
                continue;
            }
            let panes = tab.tree.panes().map(|pane| self.status_of(pane));
            if let Some(waiting) = longest_waiting(panes)
                && let Err(error) = self.workspace.focus(waiting)
            {
                log::record(&format!("focusing the waiting pane failed: {error}"));
            }
        }
    }

    /// Takes the user to the next pane that waits, after `current`, in any tab
    /// of any window. With none waiting nothing happens.
    pub(super) fn go_to_next_waiting(&mut self, current: PaneId) -> Result<Executed, String> {
        let windows = self.workspace.windows().iter();
        let tabs = windows.flat_map(|window| &window.tabs);
        let panes = tabs.flat_map(|tab| tab.tree.panes());
        let next = next_waiting(Some(current), panes.map(|pane| self.status_of(pane)));
        let Some(next) = next else {
            return Ok(Executed::Nothing);
        };
        let there = self.workspace.locate(next).map(|(window, _)| window);
        let effects = self.workspace.focus(next).map_err(|e| e.to_string())?;
        self.clear_refusals();
        let applied = self.apply_change(Change {
            effects,
            raise: there.filter(|&there| there != self.win.id),
            ..Change::default()
        });
        if let Err(error) = &applied {
            self.show_error(self.win.focus, error.clone());
        }
        applied.map(|()| Executed::Done)
    }

    /// Ends what the alerts show of `pane`, a pane of the window being served.
    pub(super) fn dismiss_alert(&mut self, pane: PaneId) -> Executed {
        let Some(slot) = self.win.panes.get_mut(pane) else {
            return Executed::Nothing;
        };
        if !slot.alert.dismiss() {
            return Executed::Nothing;
        }
        self.win.chrome.mark();
        self.settle_flash();
        Executed::Done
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
        // The system ends the flashing of a window that comes to the front.
        if to.window {
            self.win.window.flash_ended();
        }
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

    /// For the developer driver: the most notifications a shown pane has had.
    pub fn shown_notices(&self) -> u32 {
        let shown = self.win.panes.shown().iter();
        shown.map(|slot| slot.alert.notices).max().unwrap_or(0)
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
            focus: Vec::new(),
            panes: Vec::new(),
            tabs: Vec::new(),
            timer: self.blink.deadline().is_some(),
            dimmed: self.blink.dimmed(),
        };
        let windows = self.workspace.windows().iter();
        for id in windows.map(|window| window.id).collect::<Vec<_>>() {
            self.in_window(id, |app| {
                view.focus.push((id, app.win.focus));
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
