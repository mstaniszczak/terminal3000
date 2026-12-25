//! The logic of the interactive mode that needs no window: what was delivered to
//! the hub during each modal state, and which key messages go on to
//! `DefWindowProc` in each variant of question 3.

use crate::json::Json;

/// What the UI thread is inside of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// No modal loop: the baseline.
    Idle,
    /// `DefWindowProc` of a press on the frame or of a system command.
    NcCall,
    SizeMove,
    /// The menu bar or the window menu.
    MenuBar,
    /// `TrackPopupMenuEx`.
    Popup,
}

const STATES: [State; 5] = [
    State::Idle,
    State::NcCall,
    State::SizeMove,
    State::MenuBar,
    State::Popup,
];

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Idle => "no_modal_loop",
            State::NcCall => "nc_call",
            State::SizeMove => "size_or_move",
            State::MenuBar => "menu_bar",
            State::Popup => "popup_menu",
        }
    }
}

/// Arrivals of one kind within an episode.
#[derive(Debug, Clone, Copy)]
struct Stream {
    count: u64,
    last_ms: f64,
    longest_gap_ms: f64,
}

impl Stream {
    fn new(now_ms: f64) -> Self {
        Self {
            count: 0,
            last_ms: now_ms,
            longest_gap_ms: 0.0,
        }
    }

    fn gap(&mut self, now_ms: f64) {
        self.longest_gap_ms = self.longest_gap_ms.max(now_ms - self.last_ms);
        self.last_ms = now_ms;
    }

    fn arrival(&mut self, now_ms: f64) {
        self.count += 1;
        self.gap(now_ms);
    }
}

#[derive(Debug, Clone, Copy)]
struct Episode {
    start_ms: f64,
    posted_at_start: u64,
    messages: Stream,
    ticks: Stream,
    max_latency_ms: f64,
}

/// What one episode saw. The gaps include the one before the first arrival and
/// the one after the last.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Report {
    pub state: State,
    pub duration_ms: f64,
    pub posted: u64,
    pub delivered: u64,
    pub longest_message_gap_ms: f64,
    pub max_latency_ms: f64,
    pub timer_ticks: u64,
    pub longest_tick_gap_ms: f64,
}

impl Report {
    pub fn json(&self) -> String {
        let mut json = Json::kind("hub");
        json.text("state", self.state.name())
            .ms("duration_ms", self.duration_ms)
            .raw("posted", self.posted)
            .raw("delivered", self.delivered)
            .ms("longest_message_gap_ms", self.longest_message_gap_ms)
            .ms("max_latency_ms", self.max_latency_ms)
            .raw("timer_ticks", self.timer_ticks)
            .ms("longest_tick_gap_ms", self.longest_tick_gap_ms);
        json.finish()
    }
}

/// Keeps one episode per state that is entered right now. `posted` is always the
/// number of messages the other thread has posted so far.
#[derive(Debug)]
pub struct Recorder {
    open: [Option<Episode>; 5],
    /// A state can be entered again from inside itself: a press on the title
    /// bar makes `DefWindowProc` send the system command that moves.
    depth: [u32; 5],
}

impl Recorder {
    pub fn new(now_ms: f64, posted: u64) -> Self {
        let mut recorder = Self {
            open: [None; 5],
            depth: [0; 5],
        };
        recorder.begin(State::Idle, now_ms, posted);
        recorder
    }

    fn begin(&mut self, state: State, now_ms: f64, posted: u64) {
        self.open[state as usize].get_or_insert(Episode {
            start_ms: now_ms,
            posted_at_start: posted,
            messages: Stream::new(now_ms),
            ticks: Stream::new(now_ms),
            max_latency_ms: 0.0,
        });
    }

    fn end(&mut self, state: State, now_ms: f64, posted: u64) -> Option<Report> {
        let mut episode = self.open[state as usize].take()?;
        episode.messages.gap(now_ms);
        episode.ticks.gap(now_ms);
        Some(Report {
            state,
            duration_ms: now_ms - episode.start_ms,
            posted: posted.saturating_sub(episode.posted_at_start),
            delivered: episode.messages.count,
            longest_message_gap_ms: episode.messages.longest_gap_ms,
            max_latency_ms: episode.max_latency_ms,
            timer_ticks: episode.ticks.count,
            longest_tick_gap_ms: episode.ticks.longest_gap_ms,
        })
    }

    /// Entering a modal state ends the baseline, whose report is returned.
    pub fn enter(&mut self, state: State, now_ms: f64, posted: u64) -> Option<Report> {
        let baseline = self.end(State::Idle, now_ms, posted);
        self.depth[state as usize] += 1;
        self.begin(state, now_ms, posted);
        baseline
    }

    /// The report of the state left; with none left the baseline starts anew.
    pub fn leave(&mut self, state: State, now_ms: f64, posted: u64) -> Option<Report> {
        let depth = &mut self.depth[state as usize];
        *depth = depth.saturating_sub(1);
        if *depth > 0 {
            return None;
        }
        let report = self.end(state, now_ms, posted);
        if self.open.iter().all(Option::is_none) {
            self.begin(State::Idle, now_ms, posted);
        }
        report
    }

    pub fn message(&mut self, now_ms: f64, latency_ms: f64) {
        for episode in self.open.iter_mut().flatten() {
            episode.messages.arrival(now_ms);
            episode.max_latency_ms = episode.max_latency_ms.max(latency_ms);
        }
    }

    pub fn tick(&mut self, now_ms: f64) {
        for episode in self.open.iter_mut().flatten() {
            episode.ticks.arrival(now_ms);
        }
    }

    pub fn finish(&mut self, now_ms: f64, posted: u64) -> Vec<Report> {
        STATES
            .iter()
            .filter_map(|&state| self.end(state, now_ms, posted))
            .collect()
    }
}

/// Which messages of question 3 are kept from `DefWindowProc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// Everything passes: what Windows does by itself.
    PassAll,
    /// Only the `SC_KEYMENU` of Alt or F10 alone is dropped, as `t3k` does now.
    DropCommand,
    /// Only the key messages of Alt and F10 are dropped.
    DropKeys,
    /// Both.
    DropBoth,
}

impl Variant {
    pub fn name(self) -> &'static str {
        match self {
            Variant::PassAll => "1_pass_all",
            Variant::DropCommand => "2_drop_sc_keymenu",
            Variant::DropKeys => "3_drop_alt_f10_keys",
            Variant::DropBoth => "4_drop_both",
        }
    }
}

pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_KEYUP: u32 = 0x0101;
pub const WM_CHAR: u32 = 0x0102;
pub const WM_SYSKEYDOWN: u32 = 0x0104;
pub const WM_SYSKEYUP: u32 = 0x0105;
pub const WM_SYSCHAR: u32 = 0x0106;
pub const WM_SYSCOMMAND: u32 = 0x0112;
pub const SC_KEYMENU: usize = 0xF100;
const VK_MENU: usize = 0x12;
const VK_F10: usize = 0x79;

/// `requested` marks the `SC_KEYMENU` the program sends itself.
pub fn passes(
    variant: Variant,
    message: u32,
    wparam: usize,
    lparam: isize,
    requested: bool,
) -> bool {
    let drop_command = matches!(variant, Variant::DropCommand | Variant::DropBoth);
    let drop_keys = matches!(variant, Variant::DropKeys | Variant::DropBoth);
    match message {
        WM_SYSCOMMAND => {
            let alone = wparam & 0xFFF0 == SC_KEYMENU && lparam == 0;
            !(drop_command && alone && !requested)
        }
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
            !(drop_keys && (wparam == VK_MENU || wparam == VK_F10))
        }
        // The terminal program gets Alt+letter; only Alt+Space stays with the
        // system.
        WM_SYSCHAR => variant == Variant::PassAll || wparam == usize::from(b' '),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_modal_episode_counts_what_arrived_and_what_was_posted() {
        let mut recorder = Recorder::new(0.0, 0);
        recorder.message(10.0, 1.0);
        let baseline = recorder
            .enter(State::SizeMove, 100.0, 9)
            .expect("the baseline ends");
        assert_eq!(
            (baseline.state, baseline.posted, baseline.delivered),
            (State::Idle, 9, 1)
        );
        assert_eq!(baseline.longest_message_gap_ms, 90.0);
        recorder.message(116.0, 2.0);
        recorder.tick(150.0);
        recorder.message(400.0, 250.0);
        let report = recorder
            .leave(State::SizeMove, 420.0, 30)
            .expect("it was open");
        assert_eq!(
            report,
            Report {
                state: State::SizeMove,
                duration_ms: 320.0,
                posted: 21,
                delivered: 2,
                longest_message_gap_ms: 284.0,
                max_latency_ms: 250.0,
                timer_ticks: 1,
                longest_tick_gap_ms: 270.0,
            }
        );
        // The baseline is running again.
        let rest = recorder.finish(500.0, 35);
        assert_eq!(rest.len(), 1);
        assert_eq!((rest[0].state, rest[0].posted), (State::Idle, 5));
    }

    #[test]
    fn nested_states_are_reported_on_their_own() {
        let mut recorder = Recorder::new(0.0, 0);
        assert!(recorder.enter(State::NcCall, 1.0, 0).is_some());
        assert!(recorder.enter(State::SizeMove, 2.0, 0).is_none());
        recorder.message(3.0, 0.0);
        let inner = recorder.leave(State::SizeMove, 4.0, 1).expect("open");
        let outer = recorder.leave(State::NcCall, 5.0, 1).expect("open");
        assert_eq!((inner.delivered, outer.delivered), (1, 1));
        assert!(recorder.leave(State::NcCall, 6.0, 1).is_none());
    }

    /// Regression: the inner leave ended the episode of the outer one.
    #[test]
    fn a_state_entered_twice_ends_with_the_outer_leave() {
        let mut recorder = Recorder::new(0.0, 0);
        recorder.enter(State::NcCall, 1.0, 0);
        assert!(recorder.enter(State::NcCall, 2.0, 0).is_none());
        assert!(recorder.leave(State::NcCall, 3.0, 0).is_none());
        recorder.message(4.0, 0.0);
        let report = recorder.leave(State::NcCall, 5.0, 1).expect("still open");
        assert_eq!((report.duration_ms, report.delivered), (4.0, 1));
    }

    #[test]
    fn each_variant_drops_what_it_names() {
        let alt_alone = (WM_SYSCOMMAND, SC_KEYMENU, 0);
        let alt_space = (WM_SYSCOMMAND, SC_KEYMENU, 32);
        let alt_up = (WM_SYSKEYUP, VK_MENU, 0);
        let f10 = (WM_SYSKEYDOWN, VK_F10, 0);
        let f4 = (WM_SYSKEYDOWN, 0x73, 0);
        let close = (WM_SYSCOMMAND, 0xF060, 0);
        let check = |variant, (message, wparam, lparam): (u32, usize, isize)| {
            passes(variant, message, wparam, lparam, false)
        };
        for variant in [
            Variant::PassAll,
            Variant::DropCommand,
            Variant::DropKeys,
            Variant::DropBoth,
        ] {
            let command = matches!(variant, Variant::DropCommand | Variant::DropBoth);
            let keys = matches!(variant, Variant::DropKeys | Variant::DropBoth);
            assert_eq!(check(variant, alt_alone), !command, "{variant:?}");
            assert_eq!(check(variant, alt_up), !keys, "{variant:?}");
            assert_eq!(check(variant, f10), !keys, "{variant:?}");
            // Alt+Space, Alt+F4 and closing always work.
            assert!(check(variant, alt_space));
            assert!(check(variant, f4));
            assert!(check(variant, close));
            assert!(check(variant, (WM_SYSCHAR, 32, 0)));
            assert_eq!(
                check(variant, (WM_SYSCHAR, usize::from(b'f'), 0)),
                variant == Variant::PassAll
            );
            // What the program asks for itself is never dropped.
            assert!(passes(variant, WM_SYSCOMMAND, SC_KEYMENU, 0, true));
        }
    }
}
