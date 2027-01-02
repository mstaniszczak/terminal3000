//! The turn of the loop: what the windows reported, the wakes of the panes, what
//! each has, the copies and the frames; and the loop itself. Every window is
//! served in each turn and has its own pace; one wait is for all of them.

use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::{Duration, Instant};

use t3k_core::PaneState;
use t3k_core::model::{PaneId, WindowId};
use t3k_core::settings::Ending;

use super::attention::now_ms;
use super::conpty;
use super::event::{InputEvent, MouseKind};
use super::focus;
use super::hidden;
use super::layouts::Restored;
use super::panes::{Slot, end_notice};
use super::route;
use super::serving::{find_pane, front, is_over, may_copy};
use super::window_commands::show_wanted_menu;
use super::{App, Arrangement, with_app};
use crate::frame::pacing::{
    Copies, ModalTick, PaneSchedule, Step, UNDRAWABLE_DELAY, copy_due, modal_tick,
};
use crate::frame::terminal::write_notice;
use crate::log;
use crate::platform::input;
use crate::platform::types::ModalDraw;
use crate::platform::window::{self, MAX_WAIT_FRAMES};
use crate::render::{Presented, Redraw, RenderError};

/// Longest wait for the frame token inside a modal loop: about one refresh.
const MODAL_FRAME_WAIT: Duration = Duration::from_millis(10);

/// What the loop does next.
enum Turn {
    Quit,
    /// A frame was drawn; look for messages again.
    Again,
    /// For messages and the frame tokens the windows wait for.
    Wait(Option<Duration>),
}

/// What a window did in a turn.
enum Served {
    Drew,
    /// Nothing, and it wants to be served again at this moment.
    Waits(Option<Instant>),
}

fn earliest(moments: impl IntoIterator<Item = Option<Instant>>) -> Option<Instant> {
    moments.into_iter().flatten().min()
}

impl App {
    /// Does `act` for the window `id` and serves the one served before again.
    /// `None` without doing anything if there is no such window.
    pub fn in_window<T>(&mut self, id: WindowId, act: impl FnOnce(&mut Self) -> T) -> Option<T> {
        let before = self.win.serve(id)?;
        let done = act(self);
        self.win.serve(before);
        Some(done)
    }

    /// Does `act` for every window, one after the other.
    pub(super) fn in_each_window(&mut self, mut act: impl FnMut(&mut Self)) {
        let mut place = 0;
        while let Some(id) = self.win.id_at(place) {
            self.in_window(id, &mut act);
            place += 1;
        }
    }

    /// Does `act` for the window a message to the user belongs in: the one used
    /// last.
    pub(super) fn in_front<T>(&mut self, act: impl FnOnce(&mut Self) -> T) -> T {
        let open = self.win.iter().filter(|window| !window.closed);
        let front = front(open.map(|window| window.id), self.front);
        let before = front.and_then(|front| self.win.serve(front));
        let done = act(self);
        if let Some(before) = before {
            self.win.serve(before);
        }
        done
    }

    /// Takes over the newest size of the window. Returns whether what it draws
    /// into changed.
    pub(super) fn apply_size(&mut self, now: Instant) -> bool {
        let window = Rc::clone(&self.win.window);
        // Zero means minimised: keep the old buffers and grid.
        let Some(size) = window
            .events()
            .size
            .take()
            .filter(|&(width, height)| width != 0 && height != 0)
        else {
            return false;
        };
        self.win.maximized = window.is_maximized();
        if !self.win.maximized {
            self.win.restored = Some(Restored {
                size,
                cell: self.win.surface.metrics(),
                dpi: self.win.surface.dpi(),
            });
        }
        if size == self.win.surface.size() {
            return false;
        }
        if let Err(error) = self.win.surface.resize(&mut self.engine, size) {
            self.render_failed(&error, now);
        }
        true
    }

    /// Gives every window the size and the family of the text, if either is
    /// another one than the one in use: by the way a change of DPI takes, so
    /// that every pane gets its new grid. Once for all the steps of zooming that
    /// came in since the last call, so that the fonts are made only for the size
    /// arrived at.
    pub(super) fn settle_text_size(&mut self, now: Instant) {
        let sized = self.engine.set_text_size(self.text_size.points());
        let faced = self.engine.set_font_family(self.prefs.font_family());
        if sized || faced {
            self.apply_fonts(now);
        }
        // Fonts made just now, or for another DPI, may be without the family
        // that was chosen.
        self.report_font_failure();
    }

    /// Says over the focused pane of the window in front why the panes are not
    /// drawn in the chosen family, if fonts made since the last call are not.
    fn report_font_failure(&mut self) {
        if let Some(failure) = self.engine.take_font_failure() {
            self.in_front(|app| app.show_error(app.win.focus, failure));
        }
    }

    fn apply_fonts(&mut self, now: Instant) {
        self.in_each_window(|app| {
            app.cancel_gesture();
            if let Err(error) = app.win.surface.refit(&mut app.engine) {
                app.render_failed(&error, now);
            }
            // No message of the window brings the new cells to the size it
            // goes back to when it is no longer maximized.
            let (cell, dpi) = (app.win.surface.metrics(), app.win.surface.dpi());
            if let Some(restored) = &mut app.win.restored
                && restored.dpi == dpi
            {
                restored.cell = cell;
            }
            app.arrange();
        });
    }

    /// Takes over what the window reported since the last call.
    fn apply_events(&mut self, now: Instant) {
        let window = Rc::clone(&self.win.window);
        let events = window.events();
        let mut relayout = false;
        if let Some(dpi) = events.dpi.take() {
            if let Err(error) = self.win.surface.set_dpi(&mut self.engine, dpi) {
                self.render_failed(&error, now);
            }
            relayout = true;
        }
        relayout |= self.apply_size(now);
        if relayout {
            self.arrange();
            self.stir_session();
        }
        // A menu takes keys the window never sees.
        if events.take_menu_closed() {
            self.win.keys.reset();
        }
        let input = events.take_input();
        if !input.is_empty() {
            self.stir_session();
        }
        let pressed = |event: &InputEvent| match event {
            InputEvent::Key(_) => true,
            InputEvent::Mouse(mouse) => matches!(mouse.kind, MouseKind::Down(_)),
            _ => false,
        };
        if input.iter().any(pressed) {
            self.keep_session_on();
        }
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
            self.front = self.win.id;
        }
        for event in input {
            self.route(event, now);
        }
        for command in events.take_commands() {
            self.run_menu_command(command);
            self.stir_session();
        }
        // After the input, which takes the previous message away.
        let lost = events.take_lost_input();
        if lost > 0 {
            self.show_error(
                self.win.focus,
                format!("input was lost: {lost} messages did not fit into the queue"),
            );
        }
        // The flip model keeps the last frame for the compositor, so a paint
        // request only matters before the first frame and in modal loops.
        if events.paint.take() {
            self.win.occlusion.clear();
            if self.win.frames == 0 || self.hub.in_modal() || events.in_modal() {
                self.win.surface.invalidate();
            }
        }
    }

    /// Notes which panes woke, in whichever window they are.
    fn take_wakes(&mut self) {
        let windows = &mut self.win;
        let mut woke = false;
        self.host.wakes.take(|id| {
            woke = true;
            let tables = windows.iter_mut().map(|window| &mut window.panes);
            if let Some(slot) = find_pane(tables, id) {
                slot.schedule.wake = true;
            }
        });
        // A pane may have moved to another folder.
        if woke {
            self.stir_session();
        }
    }

    /// Shows what another thread had to say: the editor of the settings file
    /// could not be started.
    fn take_notice(&mut self) {
        if let Some(error) = self.hub.take_notice() {
            self.in_front(|app| app.show_error(app.win.focus, error));
        }
    }

    /// Says that one of the two files of the newer console host is missing.
    /// To be called after the other messages of the start.
    pub(super) fn report_conpty(&mut self) {
        let told = std::env::current_exe()
            .ok()
            .and_then(|exe| conpty::half_a_pair(exe.parent()?));
        if let Some(told) = told {
            self.in_front(|app| app.show_if_quiet(app.win.focus, told));
        }
    }

    /// Shows `told` in `pane` unless the pane has a message already, which it
    /// would replace: it has room for one. Then only the log gets `told`.
    pub(super) fn show_if_quiet(&mut self, pane: PaneId, told: String) {
        if self
            .win
            .panes
            .get(pane)
            .is_some_and(|slot| slot.error.is_none())
        {
            self.show_error(pane, told);
        } else {
            log::record(&told);
        }
    }

    /// Writes how a pane ended into it, once.
    pub(super) fn show_end(&mut self, id: PaneId, state: PaneState) {
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        let notice = if slot.ended { None } else { end_notice(&state) };
        let Some(notice) = notice else {
            slot.state = state;
            return;
        };
        // Decided once, by what holds when the end is seen.
        let closes = self.closes_itself(id, &state);
        let failed = matches!(state, PaneState::Dead(_));
        let win = &mut *self.win;
        let Some(slot) = win.panes.get_mut(id) else {
            return;
        };
        slot.state = state;
        slot.ended = true;
        // A program that has ended waits for nobody.
        if slot.alert.clear(now_ms()) {
            win.chrome.mark();
            self.settle_flash();
        }
        let win = &mut *self.win;
        let Some(slot) = win.panes.get_mut(id) else {
            return;
        };
        if closes {
            self.ended.push(id);
        }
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
        slot.far_end = None;
        slot.screen.set_ended();
        if failed {
            log::record(&self.of_pane(id, &notice));
        }
        self.show_overlay(id);
        self.review_question();
    }

    /// Whether a pane whose program has ended as `state` says closes by itself,
    /// by the settings in force and by what still needs the pane.
    fn closes_itself(&self, id: PaneId, state: &PaneState) -> bool {
        let Some(slot) = self.win.panes.get(id) else {
            return false;
        };
        self.arrangement == Arrangement::Model
            && self.prefs.settings().close_on_exit.closes(&Ending {
                state,
                ran_for: slot.pane.times().ran_for(),
                copying: self.transfers.busy(id),
                asked: self.asked_about(id),
            })
    }

    /// Puts the text that the program of a pane copies on the clipboard, if the
    /// user looks at that pane.
    fn copy_from_program(&mut self, id: PaneId, text: &str) -> Result<(), String> {
        // A focus that is just moving to another window is not reported yet.
        let active = self.win.focused && self.win.window.may_be_active();
        let allowed = may_copy(id, self.win.focus, active);
        self.clipboard.set_from_program(text, allowed)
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
    pub(super) fn consume(&mut self, id: PaneId, copy: bool, now: Instant) {
        let taken = Instant::now();
        let win = &mut *self.win;
        let woken = self.host.wakes.take_time(id);
        let shown = win.panes.position(id).is_some();
        let Some(slot) = win.panes.get_mut(id) else {
            return;
        };
        slot.schedule.wake = false;
        if slot.pane.take_dirty() {
            slot.last_output = Some(now);
            if !shown && !slot.unseen {
                slot.unseen = true;
                // Once: the mark does not change while the pane goes on.
                win.chrome.mark();
            }
            self.counters.last_output = Some(now);
        }
        // Read before the copy, so that a finished state means final content.
        let state = slot.pane.state();
        let signals = slot.pane.take_signals();
        // Back at the prompt of the shell: Claude Code does not run there.
        if signals.new_prompt && slot.alert.prompt(now_ms()) {
            win.chrome.mark();
            self.settle_flash();
        }
        // After the prompt, which a notification of the same burst stands
        // beside.
        if signals.attention {
            self.notified(id);
        }
        // The bell is not handled yet. A program may write the clipboard (OSC
        // 52); the core never lets it read it.
        if let Some(text) = signals.clipboard
            && let Err(error) = self.copy_from_program(id, &text)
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
        // Kept for later use only: nothing that is drawn shows it.
        if let Some(report) = signals.directory
            && let Some(slot) = self.win.panes.get_mut(id)
        {
            self.host.keep_directory(slot, &report);
        }
        if let Some(error) = t3k_core::Signals::one_message(signals.notice, signals.error) {
            self.show_error(id, error);
        }
        self.show_end(id, state);
        // Before the copy, which shows the underline: the text under a pointer
        // that rests with Ctrl held may be other text now.
        if copy && self.win.links.looks_at(id) {
            self.relook_link();
        }
        let Some(slot) = self.win.panes.get_mut(id) else {
            return;
        };
        if !copy {
            slot.stale = true;
            return;
        }
        let screen = &mut slot.screen;
        let grid = (screen.frame().cols(), screen.frame().rows());
        // Refused after a panic: the last copy stays.
        let _ = slot.pane.update_term(|term| screen.sync(term));
        let regridded = grid != (screen.frame().cols(), screen.frame().rows());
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
        // A pointer that rests beyond the old grid is on a cell of the new one
        // only now, as after a zoom to smaller text.
        if regridded {
            self.relook_link();
        }
    }

    /// Drawing failed in one of the windows. They share the device, so all give
    /// up what they hold of it, and drawing is tried again for all of them.
    fn render_failed(&mut self, error: &RenderError, now: Instant) {
        let message = format!("drawing failed: {error}");
        log::record(&message);
        crate::warn(&message);
        for window in self.win.iter_mut() {
            window.surface.release();
            window.pacer.reset();
        }
        self.engine.discard();
        if !self.retry.failed(now).is_zero() {
            self.set_problem(Some("drawing failed, trying again"));
        }
    }

    fn set_problem(&mut self, problem: Option<&'static str>) {
        for window in self.win.iter_mut() {
            window.problem = problem;
            window.update_title();
        }
    }

    /// Whether there is nothing to draw with until something is made anew.
    fn is_broken(&self) -> bool {
        self.engine.is_broken() || !self.win.surface.is_current()
    }

    fn try_draw(&mut self) -> Result<Presented, RenderError> {
        if self.is_broken() {
            // Once for all windows; each remakes its own swap chain.
            if self.engine.is_broken() {
                self.engine.rebuild()?;
            }
            self.win.surface.restore(&mut self.engine)?;
            self.win.pacer.reset();
        }
        self.win.render(&mut self.engine, Redraw::Damaged)?;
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
                self.win.questions_presented(input::tick_count());
                if self.retry.failing() {
                    self.set_problem(None);
                }
                self.retry.succeeded();
                self.win.occlusion.clear();
                if self.win.frames == 0 {
                    self.win.window.content_shown();
                    // Only now: it takes milliseconds that the first frame
                    // must not wait for.
                    self.accept_drops();
                }
                self.win.frames += 1;
                if self.start_times.timing == Some(self.win.id) {
                    self.time_frame();
                }
                self.counters.frame(Instant::now());
                let bar = self.win.chrome.tab_bar();
                if let Some(rects) = self.win.surface.last_present() {
                    self.counters.presented(rects, bar);
                }
                self.counters.took_focus |= self.win.window.is_foreground();
            }
            Ok(Presented::Occluded) => {
                self.win.questions_hidden();
                self.counters.occluded_presents += 1;
                self.win.pacer.presented();
                self.win.occlusion.covered(now);
            }
            Err(error) => self.render_failed(&error, now),
        }
        if let Some(failure) = self.engine.take_glyph_failure()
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
        // Released after a failure in some window: there is nothing to ask
        // with, and asking would count as a failure of its own. The next draw
        // makes the swap chain anew and learns whether the window is covered.
        if !self.win.surface.is_current() {
            self.win.occlusion.clear();
            self.win.surface.invalidate();
            return;
        }
        match self.win.surface.test_occlusion() {
            Ok(Presented::Shown) => {
                self.win.occlusion.clear();
                self.win.surface.invalidate();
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

    /// The window that holds a pane.
    pub(super) fn window_of(&self, pane: PaneId) -> Option<WindowId> {
        let mut windows = self.win.iter();
        let window = windows.find(|window| window.panes.get(pane).is_some())?;
        Some(window.id)
    }

    /// Looks at the woken panes that are not shown, when their time has come:
    /// their title, end, errors and whether they printed, without a copy.
    fn look_at_hidden(&mut self, now: Instant) {
        let tables = self.win.iter().map(|window| &window.panes);
        hidden::take_due(tables, &mut self.hidden, now, &mut self.due);
        if self.due.is_empty() {
            return;
        }
        self.counters.hidden_looks += 1;
        let due = std::mem::take(&mut self.due);
        for &id in &due {
            if let Some(window) = self.window_of(id) {
                self.in_window(window, |app| app.consume(id, false, now));
            }
        }
        self.due = due;
    }

    /// Calls the controllers of the panes that wait for a moment that has come.
    fn tick_controls(&mut self, now: Instant) {
        for index in 0..self.win.panes.len() {
            let due = self.win.panes.all().get(index).and_then(|slot| {
                let due = slot.control.deadline()?;
                (now >= due).then(|| slot.id())
            });
            if let Some(id) = due {
                self.control_pane(id, None, now);
            }
        }
    }

    fn turn(&mut self) -> Turn {
        let now = Instant::now();
        self.drop_closed_windows();
        self.in_each_window(|app| app.apply_events(now));
        self.take_notice();
        self.take_wakes();
        self.in_each_window(Self::answer_close_request);
        let closed = self.win.iter().map(|window| window.closed);
        if is_over(closed, self.quit_with_last_window) {
            return Turn::Quit;
        }
        // Before the requests: what a session reported is there when a request
        // moves the focus.
        self.take_events();
        self.take_requests();
        self.take_foreground(now);
        self.take_transfers(now);
        self.in_each_window(|app| app.tick_controls(now));
        self.look_at_hidden(now);
        self.host.reap(now);
        // Once all that may zoom is through: keys, menus and requests.
        self.settle_text_size(now);
        // A slice of the searches that are not through, so that what it finds
        // is drawn by this very turn.
        let mut searching = false;
        self.in_each_window(|app| searching |= app.search_step());
        let mut drew = false;
        let mut due = None;
        self.in_each_window(|app| match app.serve(now) {
            Served::Drew => drew = true,
            Served::Waits(at) => due = earliest([due, at]),
        });
        // By what the tab bars have just been written with.
        let blinked = self.step_blink(now);
        // Only here: panes are looked over above, and in a modal loop of the
        // system no window is taken apart.
        let closed = self.close_ended();
        self.launch_ready(now);
        let session = self.session_tick(now);
        if drew || closed || blinked {
            return Turn::Again;
        }
        let due = earliest([
            due,
            self.hidden.deadline(),
            self.host.reap_deadline(),
            self.launches.deadline(),
            self.drops.deadline(),
            self.transfers.deadline(),
            self.blink.deadline(),
            searching.then_some(now),
            session,
        ]);
        Turn::Wait(due.map(|at| at.saturating_duration_since(now)))
    }

    /// Draws the window if it is time to, or says when it is to be served next.
    fn serve(&mut self, now: Instant) -> Served {
        self.win.awaits_token = false;
        self.check_occlusion(now);
        let blocked = self.retry.blocked(now);
        let drawable = !self.win.closed
            && !self.win.window.is_minimised()
            && blocked.is_none()
            && !self.win.occlusion.active();
        if drawable {
            // Only a frame counts a question as seen again, and nothing else
            // may have changed while the window was out of sight.
            if std::mem::take(&mut self.win.reshow) {
                self.win.surface.invalidate();
            }
            self.win.undrawable.clear();
            hidden::wake_stale(&mut self.win.panes);
        } else {
            self.win.questions_hidden();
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
        // The pane under a resting drag may have changed.
        self.settle_drag();
        let needs_frame = drawable && self.win.needs_frame();
        let mut shown = self.win.panes.shown().iter();
        let wanted = drawable
            && (needs_frame
                || shown.any(|slot| slot.schedule.wanted(slot.schedule.wake, needs_frame, now)));
        // Without a device there is no token to wait for.
        let paced = !self.is_broken();
        let for_frame = match self.win.pacer.step(wanted, paced, now) {
            Step::Draw => {
                self.frame(now);
                return Served::Drew;
            }
            Step::Wait { for_frame } => for_frame,
        };
        self.win.awaits_token = for_frame.is_some();
        // A pane posts no other wake while this one waits.
        let shown = self.win.panes.shown().iter();
        let held = shown.filter_map(|slot| slot.schedule.deadline(drawable, now));
        let all = self.win.panes.all().iter();
        let scrolling = all.filter_map(|slot| slot.control.deadline());
        Served::Waits(earliest([
            self.win.undrawable.deadline(),
            self.win.chrome.title_deadline(),
            blocked,
            self.win.occlusion.due(),
            held.min(),
            scrolling.min(),
            for_frame.and_then(|left| now.checked_add(left)),
        ]))
    }

    /// What happens inside a modal loop of the system, where `turn` is not
    /// called. Returns when to be called again, if at all: soon while something
    /// waits to be drawn, and at the next change while tabs only blink.
    pub(super) fn modal_step(&mut self) -> ModalDraw {
        let now = Instant::now();
        self.in_each_window(|app| app.apply_events(now));
        self.take_notice();
        self.take_wakes();
        // Unlike requests, which change the windows, an event is taken in any
        // loop.
        self.take_events();
        self.take_foreground(now);
        self.take_transfers(now);
        self.look_at_hidden(now);
        self.settle_text_size(now);
        // First, so that a change that is due is drawn by this very call.
        self.step_blink(now);
        let mut more = false;
        self.in_each_window(|app| {
            more |= app.search_step();
            app.check_occlusion(now);
            app.win.chrome.take_due_titles(now);
            app.refresh_chrome();
            app.settle_drag();
            more |= !app.win.closed && app.modal_frame(now);
            // A title that is held back is shown from here too while this loop
            // runs.
            more |= app.win.chrome.title_deadline().is_some();
        });
        more |= self.step_blink(now);
        self.launch_ready(now);
        // And the hidden panes are looked at from here, and those that wait are
        // launched.
        let soon = more
            || self.hidden.deadline().is_some()
            || self.launches.deadline().is_some()
            || self.drops.waits()
            || self.transfers.deadline().is_some();
        match self.blink.deadline() {
            _ if soon => ModalDraw::Again,
            Some(at) => ModalDraw::Later(at.saturating_duration_since(now)),
            None => ModalDraw::Idle,
        }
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
        let paced = !self.is_broken();
        // Only the window in the modal loop is waited for: with every other one
        // the wait would grow.
        let wait = if self.win.window.events().in_modal() {
            MODAL_FRAME_WAIT
        } else {
            Duration::ZERO
        };
        if paced && !self.win.pacer.ready() {
            let token = self.win.surface.waitable();
            if token.is_some_and(|token| window::wait_one(token, wait)) {
                self.win.pacer.signalled();
            }
        }
        if self.win.pacer.step(true, paced, now) == Step::Draw {
            self.frame(now);
        }
        self.win.panes.shown().iter().any(|slot| slot.schedule.wake) || self.win.needs_frame()
    }

    /// Waits for messages, for the frame tokens the windows wait for and no
    /// longer than `timeout`.
    fn sleep(&mut self, timeout: Option<Duration>) -> Result<(), String> {
        let windows = self.win.iter().enumerate();
        let mut tokens = windows
            .filter(|(_, window)| window.awaits_token)
            .filter_map(|(place, window)| Some((place, window.surface.waitable()?)))
            // A window beyond them draws when the wait for its token has taken
            // too long.
            .take(MAX_WAIT_FRAMES);
        let Some((place, token)) = tokens.next() else {
            return window::wait_any(&[], timeout).map(drop);
        };
        let mut places = [place; MAX_WAIT_FRAMES];
        let mut handles = [token; MAX_WAIT_FRAMES];
        let mut used = 1;
        for (place, token) in tokens {
            (places[used], handles[used]) = (place, token);
            used += 1;
        }
        let Some(first) = window::wait_any(&handles[..used], timeout)? else {
            return Ok(());
        };
        // The wait takes one token. Others may be there already, and their
        // windows need not wait for another turn.
        let mut signalled = [false; MAX_WAIT_FRAMES];
        signalled[first] = true;
        for at in first + 1..used {
            signalled[at] = window::wait_one(handles[at], Duration::ZERO);
        }
        for (place, _) in places.into_iter().zip(signalled).filter(|&(_, yes)| yes) {
            if let Some(window) = self.win.at_mut(place) {
                window.pacer.signalled();
            }
        }
        Ok(())
    }

    /// Counts the messages of a pump: the window of each, as a number.
    fn count_messages(&mut self, taken: &[isize]) {
        self.counters.messages += taken.len() as u64;
        for window in self.win.iter_mut() {
            let own = window.window.hwnd().0 as isize;
            window.messages += taken.iter().filter(|&&hwnd| hwnd == own).count() as u64;
        }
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

/// Runs the windows until they are closed or `tick` says to stop.
pub fn message_loop(
    app: &RefCell<App>,
    mut tick: impl FnMut(&mut App) -> Result<Tick, String>,
) -> Result<(), String> {
    catching_panic(|| pump_and_draw(app, &mut tick))
}

fn pump_and_draw(
    app: &RefCell<App>,
    tick: &mut impl FnMut(&mut App) -> Result<Tick, String>,
) -> Result<(), String> {
    // Kept, so that a turn allocates nothing.
    let mut taken = Vec::new();
    loop {
        let woke = Instant::now();
        taken.clear();
        let open = window::pump_each(|hwnd| taken.push(hwnd));
        let pumped = woke.elapsed();
        // Before a loop that was told to quit is taken for a normal end.
        if let Some(failure) = with_app(app, |app| app.take_failure())? {
            return Err(failure);
        }
        if !open {
            return Ok(());
        }
        let next = with_app(app, |app| {
            app.count_messages(&taken);
            tick(app)
        })??;
        let wake_at = match next {
            Tick::Stop => return Ok(()),
            Tick::Modal(duration) => {
                // No borrow is held: the modal handler takes its own.
                with_app(app, |app| app.window())?.simulate_modal_loop(duration)?;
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
            Turn::Wait(timeout) => {
                let until = wake_at.map(|at| at.saturating_duration_since(Instant::now()));
                let timeout = [timeout, until].into_iter().flatten().min();
                // Nothing is dispatched during the wait, so the borrow is safe.
                with_app(app, |app| app.sleep(timeout))??;
            }
        }
    }
}

#[cfg(test)]
mod rules_tests;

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
