//! What the application keeps of one pane, and how panes are made and retired.

use std::rc::Rc;
use std::time::{Duration, Instant};

use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::model::PaneId;
use t3k_core::{Pane, PaneConfig, PaneSize, PaneState, ShellCommand};

use super::control::{ClickRules, Control};
use super::hidden::Waiting;
use super::table::{CLOSE_OVERDUE, ClosingPanes, PaneTable};
use super::trace::InputTrace;
use super::wakes::Wakes;
use crate::branding::APP_ID;
use crate::frame::geometry::CellMetrics;
use crate::frame::pacing::PaneSchedule;
use crate::frame::terminal::Screen;
use crate::frame::{PaneFrame, Rgb};
use crate::log;
use crate::win32::hub::Hub;

/// Longest wait for all panes to close when the window goes.
const CLOSE_WAIT: Duration = Duration::from_secs(2);

/// One pane and everything the window keeps for it.
pub(super) struct Slot {
    pub(super) pane: Pane,
    /// What runs in it; a split of this pane starts the same.
    pub(super) shell: ShellCommand,
    /// The bytes sent to the program, if they are recorded.
    pub(super) trace: Option<InputTrace>,
    /// When bytes were last handed to the pane.
    pub(super) written: Option<Instant>,
    pub(super) control: Control,
    pub(super) screen: Screen,
    pub(super) schedule: PaneSchedule,
    /// The terminal has changes that were not copied while nothing was drawn.
    pub(super) stale: bool,
    /// The size last asked of the pane, and the one to ask for with the next
    /// frame.
    pub(super) grid: PaneSize,
    pub(super) pending_grid: Option<PaneSize>,
    pub(super) state: PaneState,
    pub(super) title: Option<String>,
    /// A failure the pane survived; goes with the next key press.
    pub(super) error: Option<String>,
    /// Why the last command for this pane was refused; goes with the next key
    /// press or the next command that is done.
    pub(super) refusal: Option<String>,
    /// How the pane ended, if that cannot be written into its terminal.
    pub(super) end_line: Option<String>,
    pub(super) ended: bool,
    pub(super) last_output: Option<Instant>,
    /// Output arrived that the user has not seen: the pane was not shown.
    pub(super) unseen: bool,
    /// The colour its screen is tinted with.
    pub(super) tint: Option<Rgb>,
    /// Copies that changed something on the screen.
    pub(super) changes: u64,
}

impl AsRef<PaneFrame> for Slot {
    fn as_ref(&self) -> &PaneFrame {
        self.screen.frame()
    }
}

impl AsMut<PaneFrame> for Slot {
    fn as_mut(&mut self) -> &mut PaneFrame {
        self.screen.frame_mut()
    }
}

impl Waiting for Slot {
    fn schedule(&self) -> &PaneSchedule {
        &self.schedule
    }

    fn schedule_mut(&mut self) -> &mut PaneSchedule {
        &mut self.schedule
    }

    fn stale(&self) -> bool {
        self.stale
    }

    fn mark_seen(&mut self, now: Instant) {
        // What it printed and was not copied yet is copied when it is shown.
        if self.pane.take_dirty() {
            self.stale = true;
            self.last_output = Some(now);
        }
        self.unseen = false;
    }
}

/// Makes and retires panes: what the process keeps of them beside the tables
/// of the windows. Their identifiers come from the model.
pub(super) struct PaneHost {
    pub(super) wakes: Wakes,
    closing: ClosingPanes,
    clicks: ClickRules,
    trace_input: bool,
    /// The limit of the history of the panes made from now on.
    pub(super) scrollback: usize,
}

impl PaneHost {
    /// `hub` is told when a pane has something new.
    pub(super) fn new(hub: Rc<Hub>, clicks: ClickRules, trace_input: bool) -> Self {
        Self {
            wakes: Wakes::new(hub),
            closing: ClosingPanes::default(),
            clicks,
            trace_input,
            scrollback: 0,
        }
    }

    /// Makes the new pane `id` of `panes`, which does not show it yet, and
    /// starts its shell. A shell that cannot start is a pane that says so.
    pub(super) fn add(
        &mut self,
        panes: &mut PaneTable<Slot>,
        id: PaneId,
        shell: ShellCommand,
        grid: PaneSize,
    ) -> Result<(), String> {
        self.prepare(panes, id, shell, grid)?;
        if let Some(slot) = panes.get(id) {
            slot.pane.launch();
        }
        Ok(())
    }

    /// Like [`PaneHost::add`], but the shell is still to be launched. What is
    /// written to the pane before that waits for the shell.
    pub(super) fn prepare(
        &mut self,
        panes: &mut PaneTable<Slot>,
        id: PaneId,
        shell: ShellCommand,
        grid: PaneSize,
    ) -> Result<(), String> {
        let config = pane_config(shell.clone(), grid, self.scrollback);
        let mut slot = Slot {
            pane: Pane::prepare(config, self.wakes.notifier(id)),
            shell,
            trace: self.trace_input.then(InputTrace::default),
            written: None,
            control: Control::new(self.clicks),
            screen: Screen::new(),
            schedule: PaneSchedule::woken(),
            stale: false,
            grid,
            pending_grid: None,
            state: PaneState::Starting,
            title: None,
            error: None,
            refusal: None,
            end_line: None,
            ended: false,
            last_output: None,
            unseen: false,
            tint: None,
            changes: 0,
        };
        // Tells this pane's frame from another of the same geometry that is
        // shown in its place, such as a pane of another tab.
        slot.screen.frame_mut().key = id.get();
        if let Err(slot) = panes.insert(id, slot) {
            self.closing.add(slot.pane, Instant::now());
            return Err(format!("pane {id} exists already"));
        }
        Ok(())
    }

    /// Takes a pane out of `panes` and tells it to close, without waiting.
    /// Returns whether there was one.
    pub(super) fn remove(&mut self, panes: &mut PaneTable<Slot>, id: PaneId) -> bool {
        let Some(slot) = panes.remove(id) else {
            return false;
        };
        self.retire(slot);
        true
    }

    /// Tells a pane that is in no table any more to close, without waiting.
    pub(super) fn retire(&mut self, slot: Slot) {
        self.closing.add(slot.pane, Instant::now());
    }

    /// Lets go of the removed panes that have closed, when it is time to look.
    pub(super) fn reap(&mut self, now: Instant) {
        let overdue = self.closing.reap(now);
        if overdue > 0 {
            // Each pane is counted here once; it is still looked at.
            log::record(&format!(
                "{overdue} closed pane(s) have not ended after {} s and are still held",
                CLOSE_OVERDUE.as_secs()
            ));
        }
    }

    /// When [`PaneHost::reap`] is next wanted; `None` while nothing is closing.
    pub(super) fn reap_deadline(&self) -> Option<Instant> {
        self.closing.deadline()
    }

    /// Removed panes that have not been seen to have closed.
    pub(super) fn closing(&self) -> usize {
        self.closing.len()
    }

    /// Removes every pane of `panes` and waits for all that are closing.
    /// Returns whether all their terminals were closed in time.
    pub(super) fn close(&mut self, panes: &mut PaneTable<Slot>) -> bool {
        while let Some(id) = panes.all().first().map(|slot| slot.id()) {
            if !self.remove(panes, id) {
                break;
            }
        }
        self.wait_closed()
    }

    /// Waits for the panes that were removed, with one limit for all.
    pub(super) fn wait_closed(&self) -> bool {
        self.closing.wait_all(CLOSE_WAIT)
    }
}

/// The terminal modes of a pane; none for one that is not there.
pub(super) fn mode_of(panes: &PaneTable<Slot>, id: PaneId) -> TermMode {
    panes
        .get(id)
        .map_or_else(TermMode::empty, |slot| slot.pane.mode())
}

fn pane_config(shell: ShellCommand, size: PaneSize, scrollback: usize) -> PaneConfig {
    let mut config = PaneConfig::new(shell);
    config.size = size;
    config.scrollback = scrollback;
    config.env = vec![
        ("COLORTERM".to_owned(), "truecolor".to_owned()),
        ("TERM_PROGRAM".to_owned(), APP_ID.to_owned()),
    ];
    config
}

/// The grid that fits into a client area of `size` pixels.
pub(super) fn grid_size(cell: CellMetrics, size: (u32, u32)) -> PaneSize {
    let (columns, rows) = cell.grid(size.0, size.1);
    let pixels = |value: u32| u16::try_from(value).unwrap_or(u16::MAX);
    PaneSize {
        columns,
        rows,
        cell_width: pixels(cell.width),
        cell_height: pixels(cell.height),
    }
    .clamped()
}

/// The line that tells how a pane ended.
pub(super) fn end_notice(state: &PaneState) -> Option<String> {
    match state {
        PaneState::Exited(Some(code)) => Some(format!("[process exited with code {code}]")),
        PaneState::Exited(None) => Some("[process ended]".to_owned()),
        PaneState::Dead(reason) => Some(format!("[the pane failed: {reason}]")),
        PaneState::Starting | PaneState::Running => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::geometry::{FontUnits, em_pixels};

    #[test]
    fn the_child_is_told_about_the_terminal() {
        let config = pane_config(
            ShellCommand::new(r"C:\a.exe", Vec::<String>::new()),
            PaneSize::new(100, 40),
            123,
        );
        assert_eq!(config.size, PaneSize::new(100, 40));
        assert_eq!(config.scrollback, 123);
        assert_eq!(
            config.env,
            [
                ("COLORTERM".to_owned(), "truecolor".to_owned()),
                ("TERM_PROGRAM".to_owned(), APP_ID.to_owned())
            ]
        );
        assert!(!config.kitty_keyboard);
    }

    #[test]
    fn the_grid_follows_the_client_area() {
        let units = FontUnits {
            units_per_em: 2048,
            advance: 1200,
            ascent: 1900,
            descent: 480,
            line_gap: 0,
            underline_position: -200,
            underline_thickness: 100,
            strikeout_position: 600,
            strikeout_thickness: 100,
        };
        let cell = CellMetrics::new(units, em_pixels(11.0, 96), 96);
        let grid = grid_size(cell, (1085, 548));
        assert_eq!((grid.columns, grid.rows), (120, 30));
        assert_eq!((grid.cell_width, grid.cell_height), (9, 18));
        // The smallest grid a ConPTY takes.
        let grid = grid_size(cell, (1, 1));
        assert_eq!((grid.columns, grid.rows), (2, 1));
    }

    #[test]
    fn end_states_have_a_line() {
        assert_eq!(end_notice(&PaneState::Running), None);
        assert_eq!(end_notice(&PaneState::Starting), None);
        assert_eq!(
            end_notice(&PaneState::Exited(Some(0))).as_deref(),
            Some("[process exited with code 0]")
        );
        assert_eq!(
            end_notice(&PaneState::Exited(None)).as_deref(),
            Some("[process ended]")
        );
        assert_eq!(
            end_notice(&PaneState::Dead("no shell".to_owned())).as_deref(),
            Some("[the pane failed: no shell]")
        );
    }
}
