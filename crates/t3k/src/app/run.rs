//! The turn of the loop: what the window reported, the wakes of the panes, what
//! each has, the copies and the frame; and the loop itself.

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::{Duration, Instant};

use t3k_core::PaneState;
use t3k_core::model::PaneId;

use super::focus;
use super::hidden;
use super::panes::{Slot, end_notice};
use super::route;
use super::window_commands::show_wanted_menu;
use super::{App, with_app};
use crate::frame::pacing::{
    Copies, ModalTick, PaneSchedule, Step, UNDRAWABLE_DELAY, copy_due, modal_tick,
};
use crate::frame::terminal::write_notice;
use crate::log;
use crate::render::{Presented, Redraw, RenderError};
use crate::win32::window::{self, Window};

/// Longest wait for the frame token inside a modal loop: about one refresh.
const MODAL_FRAME_WAIT: Duration = Duration::from_millis(10);

/// What the loop does next.
enum Turn {
    Quit,
    /// A frame was drawn; look for messages again.
    Again,
    Wait {
        for_frame: bool,
        timeout: Option<Duration>,
    },
}

impl App {
    fn apply_events(&mut self, now: Instant) {
        let window = Rc::clone(&self.win.window);
        let events = window.events();
        let mut relayout = false;
        if let Some(dpi) = events.dpi.take() {
            if let Err(error) = self.win.renderer.set_dpi(dpi) {
                self.render_failed(&error, now);
            }
            relayout = true;
        }
        // Zero means minimised: keep the old buffers and grid.
        if let Some((width, height)) = events.size.take()
            && width != 0
            && height != 0
            && (width, height) != self.win.renderer.size()
        {
            if let Err(error) = self.win.renderer.resize((width, height)) {
                self.render_failed(&error, now);
            }
            relayout = true;
        }
        if relayout {
            self.arrange();
        }
        // A menu takes keys the window never sees.
        if events.take_menu_closed() {
            self.win.keys.reset();
        }
        let input = events.take_input();
        let window_focus = events.focus.take();
        let gaining = window_focus == Some(true) && !self.win.focused;
        // A click that activates the window brings both in the same batch.
        let press = gaining
            .then(|| {
                route::focus_press(&self.win.router, &input, |mouse| {
                    self.win.focus_target(mouse)
                })
            })
            .flatten();
        let states = focus::before_input(self.win.focus_now(), window_focus, press);
        for to in states.into_iter().flatten() {
            self.set_focus(to);
        }
        if gaining {
            self.win.occlusion.clear();
        }
        for event in input {
            self.route(event, now);
        }
        for command in events.take_commands() {
            self.run_menu_command(command);
        }
        // The editor of the settings file could not be started.
        if let Some(error) = self.hub.take_notice() {
            self.show_error(self.win.focus, error);
        }
        // After the input, which takes the previous message away.
        let lost = events.take_lost_input();
        if lost > 0 {
            self.show_error(
                self.win.focus,
                format!("input was lost: {lost} messages did not fit into the queue"),
            );
        }
        let panes = &mut self.win.panes;
        self.host.wakes.take(|id| {
            if let Some(slot) = panes.get_mut(id) {
                slot.schedule.wake = true;
            }
        });
        // The flip model keeps the last frame for the compositor, so a paint
        // request only matters before the first frame and in modal loops.
        if events.paint.take() {
            self.win.occlusion.clear();
            if self.counters.frames == 0 || self.hub.in_modal() || events.in_modal() {
                self.win.renderer.invalidate();
            }
        }
    }

    /// Writes how a pane ended into it, once.
    fn show_end(&mut self, id: PaneId, state: PaneState) {
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        let notice = if slot.ended { None } else { end_notice(&state) };
        let failed = matches!(state, PaneState::Dead(_));
        slot.state = state;
        let Some(notice) = notice else {
            return;
        };
        slot.ended = true;
        // Nothing else writes to the terminal of a finished pane. After a panic
        // it must not be touched, and the line goes over the last copy instead.
        if slot
            .pane
            .update_term(|term| write_notice(term, &notice))
            .is_none()
        {
            slot.end_line = Some(notice.clone());
        }
        // There is nobody left to paste to.
        slot.control.cancel_paste();
        slot.screen.set_ended();
        if failed {
            log::record(&self.of_pane(id, &notice));
        }
        self.show_overlay(id);
        self.review_question();
    }

    /// Whether the header of a pane or the label of a tab shows its title.
    fn chrome_shows_title(&self, id: PaneId) -> bool {
        self.win.chrome.has_header(id)
            || self.win.chrome.tab_bar().is_some()
                && self
                    .workspace
                    .locate(id)
                    .and_then(|(_, tab)| self.workspace.tab(tab))
                    .is_some_and(|tab| tab.focus == id && tab.name.is_none())
    }

    /// Acknowledges the wake of a pane and takes over what it has. With `copy`
    /// the changed rows are copied; without, they stay marked in the terminal.
    fn consume(&mut self, id: PaneId, copy: bool, now: Instant) {
        let taken = Instant::now();
        let focused = id == self.win.focus;
        let woken = self.host.wakes.take_time(id);
        let shown = self.win.panes.position(id).is_some();
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        slot.schedule.wake = false;
        if slot.pane.take_dirty() {
            slot.last_output = Some(now);
            if !shown && !slot.unseen {
                slot.unseen = true;
                // Once: the mark does not change while the pane goes on.
                self.win.chrome.mark();
            }
            self.counters.last_output = Some(now);
        }
        // Read before the copy, so that a finished state means final content.
        let state = slot.pane.state();
        let signals = slot.pane.take_signals();
        // The bell is not handled yet. A program may write the clipboard (OSC
        // 52); the core never lets it read it.
        if let Some(text) = signals.clipboard
            && let Err(error) = self.clipboard.set_from_program(&text, focused)
            // Said once while it stands, so that output cannot fill the log.
            && self.win.panes.get(id).is_some_and(|slot| slot.error.as_ref() != Some(&error))
        {
            self.show_error(id, error);
        }
        if let Some(title) = signals.title {
            let mut changed = false;
            if let Some(slot) = self.win.panes.get_mut(id) {
                changed = slot.title != title;
                slot.title = title;
            }
            if id == self.win.focus {
                self.win.update_title();
            }
            if changed && self.chrome_shows_title(id) {
                self.win.chrome.title_changed(now);
            }
        }
        if let Some(error) = signals.error {
            self.show_error(id, error);
        }
        self.show_end(id, state);
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        if !copy {
            slot.stale = true;
            return;
        }
        let screen = &mut slot.screen;
        // Refused after a panic: the last copy stays.
        let _ = slot.pane.update_term(|term| screen.sync(term));
        slot.stale = false;
        slot.schedule.view_changed = false;
        slot.changes += u64::from(!slot.screen.frame().damage.is_empty());
        if let Some(probe) = &mut self.probe
            && probe.pane == Some(id)
            && probe.watch.copied.is_none()
            && slot.screen.text_ends_with(&probe.watch.text)
        {
            probe.watch.echoed(woken, slot.written, taken);
        }
    }

    fn render_failed(&mut self, error: &RenderError, now: Instant) {
        let message = format!("drawing failed: {error}");
        log::record(&message);
        crate::warn(&message);
        self.win.renderer.discard();
        self.win.pacer.reset();
        if !self.retry.failed(now).is_zero() {
            self.win.problem = Some("drawing failed, trying again");
            self.win.update_title();
        }
    }

    fn try_draw(&mut self) -> Result<Presented, RenderError> {
        if self.win.renderer.is_broken() {
            self.win.renderer.rebuild()?;
            self.win.pacer.reset();
        }
        self.win.render(Redraw::Damaged)?;
        self.win.present()
    }

    fn draw(&mut self, now: Instant) {
        match self.try_draw() {
            Ok(Presented::Shown) => {
                if let Some(probe) = &mut self.probe
                    && probe.watch.copied.is_some()
                    && probe.watch.presented.is_none()
                {
                    probe.watch.presented = Some(Instant::now());
                }
                self.win.pacer.presented();
                for slot in self.win.panes.shown_mut() {
                    slot.control.presented();
                }
                self.win.closing.presented();
                if self.retry.failing() {
                    self.win.problem = None;
                    self.win.update_title();
                }
                self.retry.succeeded();
                self.win.occlusion.clear();
                self.counters.frame(Instant::now());
                self.counters.took_focus |= self.win.window.is_foreground();
            }
            Ok(Presented::Occluded) => {
                self.counters.occluded_presents += 1;
                self.win.pacer.presented();
                self.win.occlusion.covered(now);
            }
            Err(error) => self.render_failed(&error, now),
        }
        if let Some(failure) = self.win.renderer.take_glyph_failure()
            && !self.glyph_failure_logged
        {
            // Once: output must not be able to fill the log.
            self.glyph_failure_logged = true;
            log::record(&failure);
            crate::warn(&failure);
        }
    }

    /// Copies what is new in every pane that is due and draws it.
    fn frame(&mut self, now: Instant) {
        let started = self.frame_times.is_some().then(Instant::now);
        // At most one new size per frame while a border is dragged.
        self.counters.pty_resizes += self.win.flush_grids();
        copy_due(self, now);
        // A copy may have brought a new title.
        self.refresh_chrome();
        if self.win.needs_frame() {
            self.draw(now);
            if let Some(started) = started
                && let Some(times) = &mut self.frame_times
            {
                times.push(started.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }

    /// Asks, when it is time, whether a covered window can be seen again.
    fn check_occlusion(&mut self, now: Instant) {
        if self.win.occlusion.due().is_none_or(|due| now < due) {
            return;
        }
        match self.win.renderer.test_occlusion() {
            Ok(Presented::Shown) => {
                self.win.occlusion.clear();
                self.win.renderer.invalidate();
            }
            Ok(Presented::Occluded) => {
                self.counters.occluded_presents += 1;
                self.win.occlusion.covered(now);
            }
            Err(error) => {
                self.win.occlusion.clear();
                self.render_failed(&error, now);
            }
        }
    }

    /// Looks at the woken panes that are not shown, when their time has come:
    /// their title, end, errors and whether they printed, without a copy.
    fn look_at_hidden(&mut self, now: Instant) {
        hidden::take_due(&self.win.panes, &mut self.hidden, now, &mut self.due);
        if self.due.is_empty() {
            return;
        }
        self.counters.hidden_looks += 1;
        let due = std::mem::take(&mut self.due);
        for &id in &due {
            self.consume(id, false, now);
        }
        self.due = due;
    }

    fn turn(&mut self) -> Turn {
        let now = Instant::now();
        self.apply_events(now);
        if self.close_requested() || self.win.closed && self.quit_with_last_window {
            return Turn::Quit;
        }
        for index in 0..self.win.panes.len() {
            let due = self.win.panes.all().get(index).and_then(|slot| {
                let due = slot.control.deadline()?;
                (now >= due).then(|| slot.id())
            });
            if let Some(id) = due {
                self.control_pane(id, None, now);
            }
        }
        self.look_at_hidden(now);
        self.host.reap(now);
        self.check_occlusion(now);
        let blocked = self.retry.blocked(now);
        let drawable = !self.win.closed
            && !self.win.window.is_minimised()
            && blocked.is_none()
            && !self.win.occlusion.active();
        if drawable {
            self.win.undrawable.clear();
            hidden::wake_stale(&mut self.win.panes);
        } else {
            let woken = self.win.panes.shown().iter().any(|slot| slot.schedule.wake);
            if self.win.undrawable.turn(woken, UNDRAWABLE_DELAY, now) {
                self.counters.pty_resizes += self.win.flush_grids();
                for index in 0..self.win.panes.shown().len() {
                    let woken = self.win.panes.shown().get(index);
                    if let Some(id) = woken.filter(|s| s.schedule.wake).map(|s| s.id()) {
                        self.consume(id, false, now);
                    }
                }
            }
        }
        self.win.chrome.take_due_titles(now);
        self.refresh_chrome();
        let needs_frame = drawable && self.win.needs_frame();
        let wanted = drawable
            && (needs_frame
                || self
                    .win
                    .panes
                    .shown()
                    .iter()
                    .any(|slot| slot.schedule.wanted(slot.schedule.wake, needs_frame, now)));
        // Without a device there is no token to wait for.
        let paced = !self.win.renderer.is_broken();
        match self.win.pacer.step(wanted, paced, now) {
            Step::Draw => {
                self.frame(now);
                Turn::Again
            }
            Step::Wait { for_frame } => {
                // A pane posts no other wake while this one waits.
                let held = self
                    .win
                    .panes
                    .shown()
                    .iter()
                    .filter_map(|slot| slot.schedule.deadline(drawable, now))
                    .min();
                let scrolling = self
                    .win
                    .panes
                    .all()
                    .iter()
                    .filter_map(|slot| slot.control.deadline())
                    .min();
                let deadline = [
                    self.win.undrawable.deadline(),
                    self.hidden.deadline(),
                    self.host.reap_deadline(),
                    self.win.chrome.title_deadline(),
                    blocked,
                    self.win.occlusion.due(),
                    held,
                    scrolling,
                ]
                .into_iter()
                .flatten()
                .min()
                .map(|at| at.saturating_duration_since(now));
                Turn::Wait {
                    for_frame: for_frame.is_some(),
                    timeout: [deadline, for_frame].into_iter().flatten().min(),
                }
            }
        }
    }

    /// What happens inside a modal loop of the system, where `turn` is not
    /// called. Returns whether to be called again: something waits to be drawn.
    pub(super) fn modal_step(&mut self) -> bool {
        let now = Instant::now();
        self.apply_events(now);
        self.look_at_hidden(now);
        self.check_occlusion(now);
        self.win.chrome.take_due_titles(now);
        self.refresh_chrome();
        let more = !self.win.closed && self.modal_frame(now);
        // The hidden panes are looked at from here too while this loop runs,
        // and a title that is held back is shown from here.
        more || self.hidden.deadline().is_some() || self.win.chrome.title_deadline().is_some()
    }

    /// Draws one frame inside a modal loop, if one is due. Returns whether
    /// something still waits to be drawn.
    fn modal_frame(&mut self, now: Instant) -> bool {
        let unread_of =
            |slot: &Slot| slot.schedule.wake || slot.stale || slot.schedule.view_changed;
        let unread = self.win.panes.shown().iter().any(|slot| unread_of(slot));
        let needs_frame = self.win.needs_frame();
        match modal_tick(
            self.win.window.is_minimised(),
            self.win.occlusion.active() || self.retry.blocked(now).is_some(),
            unread || needs_frame,
            needs_frame
                || self
                    .win
                    .panes
                    .shown()
                    .iter()
                    .any(|slot| slot.schedule.wanted(unread_of(slot), needs_frame, now)),
        ) {
            ModalTick::Stop => return false,
            ModalTick::Later => return true,
            ModalTick::Draw => {}
        }
        for slot in self.win.panes.shown_mut() {
            slot.schedule.wake |= slot.stale;
        }
        let paced = !self.win.renderer.is_broken();
        if paced
            && !self.win.pacer.ready()
            && let Some(object) = self.win.renderer.waitable()
            && window::wait_one(object, MODAL_FRAME_WAIT)
        {
            self.win.pacer.signalled();
        }
        if self.win.pacer.step(true, paced, now) == Step::Draw {
            self.frame(now);
        }
        self.win.panes.shown().iter().any(|slot| slot.schedule.wake) || self.win.needs_frame()
    }

    fn sleep(&mut self, for_frame: bool, timeout: Option<Duration>) -> Result<(), String> {
        let object = if for_frame {
            self.win.renderer.waitable()
        } else {
            None
        };
        if window::wait(object, timeout)? {
            self.win.pacer.signalled();
        }
        Ok(())
    }
}

impl Copies for App {
    fn pane(&self, position: usize) -> Option<PaneId> {
        self.win.panes.id_at(position)
    }

    fn schedule(&mut self, id: PaneId) -> Option<&mut PaneSchedule> {
        self.win.panes.get_mut(id).map(|slot| &mut slot.schedule)
    }

    fn copy(&mut self, id: PaneId, now: Instant) -> bool {
        self.consume(id, true, now);
        self.win
            .panes
            .position(id)
            .is_some_and(|position| self.win.pane_needs_frame(position))
    }
}

/// What the caller of [`message_loop`] wants next.
pub enum Tick {
    /// Go on, and call again no later than this.
    Continue(Option<Instant>),
    /// Behave for this long as a modal loop of the system does.
    Modal(Duration),
    Stop,
}

/// Runs `body`, the loop of the window. A panic in it becomes the error the
/// program ends with, so that it does not end without a word and the pane is
/// still closed. The panic hook has logged the panic by then.
fn catching_panic(body: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    // Nothing is drawn or changed with what the panic left behind: the caller
    // only closes the pane.
    catch_unwind(AssertUnwindSafe(body))
        .unwrap_or_else(|_| Err(log::panic_notice("the window loop")))
}

/// Runs the window until it is closed or `tick` says to stop.
pub fn message_loop(
    app: &RefCell<App>,
    window: &Window,
    mut tick: impl FnMut(&mut App) -> Result<Tick, String>,
) -> Result<(), String> {
    catching_panic(|| pump_and_draw(app, window, &mut tick))
}

fn pump_and_draw(
    app: &RefCell<App>,
    window: &Window,
    tick: &mut impl FnMut(&mut App) -> Result<Tick, String>,
) -> Result<(), String> {
    loop {
        let woke = Instant::now();
        let mut messages = 0;
        let open = window::pump(&mut messages);
        let pumped = woke.elapsed();
        // Before a loop that was told to quit is taken for a normal end.
        if let Some(failure) = with_app(app, |app| app.take_failure())? {
            return Err(failure);
        }
        if !open {
            return Ok(());
        }
        let next = with_app(app, |app| {
            app.counters.messages += messages;
            tick(app)
        })??;
        let wake_at = match next {
            Tick::Stop => return Ok(()),
            Tick::Modal(duration) => {
                // No borrow is held: the modal handler takes its own.
                window.simulate_modal_loop(duration)?;
                continue;
            }
            Tick::Continue(deadline) => deadline,
        };
        let turn = with_app(app, |app| {
            // Without `tick`, which is the developer command measuring.
            let start = Instant::now();
            let turn = app.turn();
            let busy = pumped + start.elapsed();
            app.counters.longest_busy = app.counters.longest_busy.max(busy);
            turn
        })?;
        // With nothing borrowed: the popup runs a modal loop.
        if show_wanted_menu(app)? {
            continue;
        }
        match turn {
            Turn::Quit => return Ok(()),
            Turn::Again => {}
            Turn::Wait { for_frame, timeout } => {
                let until = wake_at.map(|at| at.saturating_duration_since(Instant::now()));
                let timeout = [timeout, until].into_iter().flatten().min();
                // Nothing is dispatched during the wait, so the borrow is safe.
                with_app(app, |app| app.sleep(for_frame, timeout))??;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: a panic in the loop ended the program without a word and
    /// without closing the pane.
    #[test]
    fn a_panic_of_the_loop_is_an_error() {
        assert_eq!(catching_panic(|| Ok(())), Ok(()));
        assert_eq!(catching_panic(|| Err("x".to_owned())), Err("x".to_owned()));
        let error =
            catching_panic(|| std::panic::resume_unwind(Box::new("secret"))).expect_err("an error");
        assert!(error.starts_with("the window loop panicked"), "{error}");
        assert!(!error.contains("secret"), "{error}");
    }
}
