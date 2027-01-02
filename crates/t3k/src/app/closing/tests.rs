use t3k_core::input::{Mods, MouseButton};
use t3k_core::keys::{Bindings, Chord};
use t3k_core::model::Side;

use super::*;
use crate::app::commands;
use crate::app::control::ClickRules;
use crate::app::dispatch::Shortcuts;
use crate::app::event::{KeyStroke, MouseInput};
use crate::app::keymap::KeyRouter;
use crate::app::naming::{self, Naming};
use crate::app::pointer::Presses;
use crate::app::popups::Popup;
use crate::frame::chrome::{Hit, TabHit};

/// Every program runs and nothing is copied.
const EVERY_PROGRAM: Busy<'static> = Busy {
    running: &|_| true,
    copying: &|_| None,
    sending: &|_| false,
};

/// A window of two tabs of 1 x 2 panes; the first tab is shown.
struct Fixture {
    workspace: Workspace,
    window: WindowId,
    panes: Vec<PaneId>,
    ended: Vec<PaneId>,
    /// The panes files are copied for, with the names of the folders.
    copies: Vec<(PaneId, &'static str)>,
}

impl Fixture {
    fn new(tabs: usize) -> Self {
        let mut workspace = Workspace::new();
        let (window, panes) = commands::open(&mut workspace, tabs, (2, 1)).expect("a window");
        let first = workspace.window(window).expect("a window").tabs[0].id;
        workspace.activate(first).expect("activates");
        workspace.focus(panes[0]).expect("focuses");
        Self {
            workspace,
            window,
            panes,
            ended: Vec::new(),
            copies: Vec::new(),
        }
    }

    fn tab(&self, place: usize) -> TabId {
        self.workspace.window(self.window).expect("a window").tabs[place].id
    }

    fn copy_of(&self, pane: PaneId) -> Option<String> {
        let copy = self.copies.iter().find(|(own, _)| *own == pane)?;
        Some(copy.1.to_owned())
    }

    fn ask_with(&self, policy: ConfirmClose, target: Target) -> Option<Question> {
        Question::new(
            policy,
            &self.workspace,
            self.window,
            target,
            &Busy {
                running: &|pane| !self.ended.contains(&pane),
                copying: &|pane| self.copy_of(pane),
                sending: &|_| false,
            },
            &|pane| self.panes[..2].contains(&pane),
            &|_| "build".to_owned(),
        )
    }

    fn ask(&self, target: Target) -> Option<Question> {
        self.ask_with(ConfirmClose::Alive, target)
    }

    /// The question as a wide pane shows it.
    fn text(&self, target: Target) -> Option<String> {
        self.ask(target)
            .map(|question| question.text(200).to_owned())
    }

    fn stands(&self, question: &Question) -> bool {
        let busy = Busy {
            running: &|pane| !self.ended.contains(&pane),
            copying: &|pane| self.copy_of(pane),
            sending: &|_| false,
        };
        question.stands(&self.workspace, self.window, &busy)
    }
}

#[test]
fn commands_that_close_name_what_they_close() {
    let fixture = Fixture::new(2);
    let (workspace, pane) = (&fixture.workspace, fixture.panes[1]);
    let tab = fixture.tab(0);
    assert_eq!(
        Target::of(workspace, pane, Command::PaneClose),
        Some(Target::Pane(pane))
    );
    assert_eq!(
        Target::of(workspace, pane, Command::TabClose),
        Some(Target::Tab(tab))
    );
    for command in [Command::TabNew, Command::PaneZoom, Command::TabNext] {
        assert_eq!(Target::of(workspace, pane, command), None, "{command:?}");
    }
    // The close mark and the middle button give the focused pane of the tab,
    // shown or not; so does "Close tab" in the menu of a tab.
    let background = fixture.tab(1);
    let of_mouse = workspace.tab(background).expect("a tab").focus;
    let of_menu = Popup::Tab(background)
        .target(workspace, fixture.window)
        .expect("a pane");
    for pane in [of_mouse, of_menu] {
        assert_eq!(
            Target::of(workspace, pane, Command::TabClose),
            Some(Target::Tab(background))
        );
    }
}

#[test]
fn a_question_names_what_is_closed_and_counts_its_programs() {
    let mut fixture = Fixture::new(2);
    let [first, second, third, _] = fixture.panes[..] else {
        panic!("four panes");
    };
    assert_eq!(
        fixture.text(Target::Pane(second)).as_deref(),
        Some("Close this pane? Its program is still running. Enter = close, Esc = keep")
    );
    assert_eq!(
        fixture.ask(Target::Pane(second)).map(|q| q.on()),
        Some(second)
    );
    // A background tab is asked about on the focused pane of the shown one.
    let background = fixture.ask(Target::Tab(fixture.tab(1))).expect("asks");
    assert_eq!(background.on(), first);
    assert_eq!(
        background.text(200),
        "Close tab 2 \"build\" and end 2 programs? Enter = close, Esc = keep"
    );
    assert_eq!(
        fixture.text(Target::Window).as_deref(),
        Some("Close the window and end 4 programs? Enter = close, Esc = keep")
    );
    let hidden = fixture.ask(Target::Pane(third)).expect("asks");
    assert_eq!(hidden.on(), first);
    assert!(
        hidden
            .text(200)
            .starts_with("Close a pane that is not shown?")
    );
    // Only what runs is counted.
    fixture.ended = vec![third, second];
    assert_eq!(
        fixture.text(Target::Tab(fixture.tab(0))).as_deref(),
        Some("Close tab 1 \"build\" and end 1 program? Enter = close, Esc = keep")
    );
    assert!(fixture.text(Target::Window).expect("asks").contains(" 2 "));
}

#[test]
fn the_last_tab_is_said_to_be_the_last() {
    let fixture = Fixture::new(1);
    assert_eq!(
        fixture.text(Target::Tab(fixture.tab(0))).as_deref(),
        Some("Close the last tab \"build\" and end 2 programs? Enter = close, Esc = keep")
    );
}

#[test]
fn what_has_ended_closes_at_once() {
    let mut fixture = Fixture::new(2);
    fixture.ended = fixture.panes[..2].to_vec();
    assert!(fixture.ask(Target::Pane(fixture.panes[0])).is_none());
    assert!(fixture.ask(Target::Tab(fixture.tab(0))).is_none());
    // The other tab still runs.
    assert!(fixture.ask(Target::Window).is_some());
    fixture.ended = fixture.panes.clone();
    assert!(fixture.ask(Target::Window).is_none());
}

#[test]
fn never_asks_nothing() {
    let fixture = Fixture::new(2);
    for target in [
        Target::Pane(fixture.panes[0]),
        Target::Tab(fixture.tab(0)),
        Target::Window,
    ] {
        assert!(fixture.ask_with(ConfirmClose::Never, target).is_none());
    }
}

#[test]
fn a_name_from_a_program_fits_on_the_line() {
    assert_eq!(short("a\x1b\u{202E}b\n"), "ab");
    assert_eq!(
        short(&"ż".repeat(100)),
        format!("{}…", "ż".repeat(MAX_NAME))
    );
}

/// Each wording with the narrowest pane that shows it, widest first.
fn assert_tiers(question: &Question, tiers: &[&str]) {
    let mut wider = None;
    for &tier in tiers {
        let width = cells(tier);
        assert_eq!(question.text(width), tier, "{width} cells");
        if let Some(wider) = wider {
            assert_eq!(question.text(wider - 1), tier, "below {wider} cells");
        }
        wider = Some(width);
    }
    // The keys are named in the narrowest pane a split makes.
    for width in 10..=100 {
        let text = question.text(width);
        assert!(cells(text) <= width, "{width}: {text}");
        assert!(text.contains("Enter") && text.contains("Esc"), "{text}");
    }
    assert_eq!(question.text(0), BARE_KEYS);
}

const SHORTEST: [&str; 3] = [
    "Close? Enter = close, Esc = keep",
    "Close? Enter/Esc",
    "Enter/Esc?",
];

fn with_shortest<'a>(longer: &[&'a str]) -> Vec<&'a str> {
    longer.iter().copied().chain(SHORTEST).collect()
}

#[test]
fn a_question_is_worded_to_fit_its_pane() {
    let fixture = Fixture::new(2);
    assert_tiers(
        &fixture.ask(Target::Tab(fixture.tab(1))).expect("asks"),
        &with_shortest(&[
            "Close tab 2 \"build\" and end 2 programs? Enter = close, Esc = keep",
            "Close tab 2 and end 2 programs? Enter = close, Esc = keep",
            "Close tab 2? Enter = close, Esc = keep",
        ]),
    );
    assert_tiers(
        &fixture.ask(Target::Pane(fixture.panes[0])).expect("asks"),
        &with_shortest(&[
            "Close this pane? Its program is still running. Enter = close, Esc = keep",
            "Close this pane? Enter = close, Esc = keep",
        ]),
    );
    assert_tiers(
        &fixture.ask(Target::Window).expect("asks"),
        &with_shortest(&[
            "Close the window and end 4 programs? Enter = close, Esc = keep",
            "Close window? Enter = close, Esc = keep",
        ]),
    );
}

#[test]
fn a_wide_name_counts_two_cells_each() {
    let fixture = Fixture::new(1);
    let question = Question::new(
        ConfirmClose::Alive,
        &fixture.workspace,
        fixture.window,
        Target::Tab(fixture.tab(0)),
        &EVERY_PROGRAM,
        &|_| true,
        &|_| "中文項目".to_owned(),
    )
    .expect("asks");
    let full = "Close the last tab \"中文項目\" and end 2 programs? Enter = close, Esc = keep";
    assert_eq!(cells(full), full.chars().count() + 4);
    assert_tiers(
        &question,
        &with_shortest(&[
            full,
            "Close the last tab and end 2 programs? Enter = close, Esc = keep",
            "Close last tab? Enter = close, Esc = keep",
        ]),
    );
}

#[test]
fn a_name_stored_from_an_edit_is_the_one_asked_about() {
    let mut fixture = Fixture::new(2);
    let tab = fixture.tab(0);
    let mut naming =
        Some(Naming::new(naming::Target::Tab(tab), &fixture.workspace).expect("names"));
    let typed = InputEvent::Text {
        unit: u16::from(b'x'),
        repeat: 1,
    };
    naming::take(&mut naming, &mut KeyRouter::default(), &typed);
    naming
        .take()
        .expect("an edit")
        .store(&mut fixture.workspace)
        .expect("stores");
    let name = |tab| {
        let tab = fixture.workspace.tab(tab).expect("a tab");
        tab.name.clone().unwrap_or_default()
    };
    let question = Question::new(
        ConfirmClose::Alive,
        &fixture.workspace,
        fixture.window,
        Target::Tab(tab),
        &EVERY_PROGRAM,
        &|_| true,
        &name,
    )
    .expect("asks");
    assert!(question.text(200).starts_with("Close tab 1 \"x\" "));
}

#[test]
fn a_press_that_answers_starts_no_double_click_of_its_own() {
    let fixture = Fixture::new(2);
    let tab = fixture.tab(1);
    let rules = ClickRules {
        time_ms: 500,
        width: 4,
        height: 4,
    };
    let mut presses = Presses::default();
    let mut press = |button, hit, time| presses.press(rules, button, hit, (time, 1, 1));
    let close = Hit::Tabs(TabHit::Close(tab));
    let label = Hit::Tabs(TabHit::Tab(tab));
    // The close mark asks; a press on it or the label right after is no
    // second press of a double click.
    assert_eq!(press(MouseButton::Left, close, 0).double, None);
    assert_eq!(press(MouseButton::Left, close, 10).hit, close);
    assert_eq!(press(MouseButton::Left, label, 20).double, None);
    // Nor after a middle click, which asks too.
    assert_eq!(press(MouseButton::Middle, label, 30).double, None);
    assert_eq!(press(MouseButton::Left, label, 40).double, None);
    // A double click that answers is still one.
    assert!(press(MouseButton::Left, label, 50).double.is_some());
}

#[test]
fn a_question_stands_while_nothing_it_named_changes() {
    let mut fixture = Fixture::new(2);
    let [first, second, third, _] = fixture.panes[..] else {
        panic!("four panes");
    };
    let pane = fixture.ask(Target::Pane(second)).expect("asks");
    let tab = fixture.ask(Target::Tab(fixture.tab(1))).expect("asks");
    let window = fixture.ask(Target::Window).expect("asks");
    assert!(fixture.stands(&pane) && fixture.stands(&tab) && fixture.stands(&window));

    // A program elsewhere ends: only what counted it changes.
    fixture.ended = vec![third];
    assert!(fixture.stands(&pane));
    assert!(!fixture.stands(&tab) && !fixture.stands(&window));
    fixture.ended = vec![second];
    assert!(!fixture.stands(&pane) && !fixture.stands(&window));
    fixture.ended.clear();

    // Another tab is shown, or another pane has the focus.
    fixture.workspace.focus(third).expect("focuses");
    assert!(!fixture.stands(&pane) && !fixture.stands(&tab) && !fixture.stands(&window));
    fixture.workspace.focus(first).expect("focuses");
    assert!(fixture.stands(&pane));
    fixture.workspace.focus(second).expect("focuses");
    assert!(!fixture.stands(&pane));
}

#[test]
fn a_question_does_not_outlive_a_change_of_the_layout() {
    let change = |act: &dyn Fn(&mut Fixture), place: usize| {
        let mut fixture = Fixture::new(2);
        let target = match place {
            0 => Target::Pane(fixture.panes[1]),
            1 => Target::Tab(fixture.tab(1)),
            _ => Target::Window,
        };
        let question = fixture.ask(target).expect("asks");
        act(&mut fixture);
        fixture.stands(&question)
    };
    // What is asked about goes away: no stale identifier is left.
    let closes_pane = |f: &mut Fixture| drop(f.workspace.close_pane(f.panes[1]));
    let closes_tab = |f: &mut Fixture| drop(f.workspace.close_tab(f.tab(1)));
    let splits = |f: &mut Fixture| {
        let new = f.workspace.new_pane_id().expect("an id");
        drop(f.workspace.split(f.panes[0], Side::Down, new));
        drop(f.workspace.focus(f.panes[0]));
    };
    assert!(!change(&closes_pane, 0));
    assert!(!change(&closes_pane, 2));
    assert!(!change(&closes_tab, 1));
    assert!(!change(&closes_tab, 2));
    assert!(!change(&splits, 0));
    assert!(!change(&splits, 2));
    assert!(change(&splits, 1));
}

fn stroke(chord: &str) -> KeyStroke {
    let chord = Chord::parse(chord).expect("a chord");
    KeyStroke {
        vk: chord.vk,
        count: 1,
        mods: Mods {
            shift: chord.shift,
            ctrl: chord.ctrl,
            alt: chord.alt,
            win: false,
        },
        ..KeyStroke::default()
    }
}

/// A waiting question in front of the shortcuts of a window.
struct Keys {
    fixture: Fixture,
    closing: Closing,
    router: KeyRouter,
    bindings: Bindings,
}

impl Keys {
    fn new() -> Self {
        let mut keys = Self {
            fixture: Fixture::new(2),
            closing: Closing::default(),
            router: KeyRouter::default(),
            bindings: Bindings::new(&[]),
        };
        keys.ask();
        keys.closing.presented();
        keys
    }

    fn ask(&mut self) {
        let question = self.fixture.ask(Target::Window).expect("asks");
        self.closing.ask(question);
    }

    fn give(&mut self, event: &InputEvent) -> Taken {
        let mut shortcuts = Shortcuts {
            router: &mut self.router,
            bindings: &self.bindings,
            workspace: &self.fixture.workspace,
            window: self.fixture.window,
            pane: self.fixture.panes[0],
            copying: false,
            far_end: false,
        };
        self.closing.input(event, |key| shortcuts.route(key, false))
    }

    fn press(&mut self, chord: &str) -> Taken {
        self.give(&InputEvent::Key(stroke(chord)))
    }
}

#[test]
fn only_enter_agrees() {
    let mut keys = Keys::new();
    assert_eq!(keys.press("Enter"), Taken::Close);
    let others = [
        "Escape",
        "A",
        "Space",
        "Ctrl+C",
        "Ctrl+Enter",
        "Alt+Enter",
        "Shift+Enter",
    ];
    for chord in others {
        assert_eq!(keys.press(chord), Taken::Keep, "{chord}");
    }
    // The Windows key makes another key of Enter as well.
    let mut win = stroke("Enter");
    win.mods.win = true;
    assert_eq!(keys.give(&InputEvent::Key(win)), Taken::Keep);
    // The shortcuts of a pane answer too.
    assert_eq!(keys.press("Ctrl+Shift+V"), Taken::Keep);
    // So does a shortcut that has nothing to do here.
    assert_eq!(keys.press("Alt+5"), Taken::Keep);
    assert_eq!(
        keys.press("Ctrl+Shift+W"),
        Taken::Run(Command::PaneClose, 1)
    );
    assert_eq!(keys.press("Ctrl+Tab"), Taken::Run(Command::TabNext, 1));
    assert!(!Taken::Close.passes() && !Taken::Keep.passes() && !Taken::Wait.passes());
}

#[test]
fn an_enter_before_the_question_is_seen_or_a_held_key_says_nothing() {
    let mut keys = Keys::new();
    keys.ask();
    assert_eq!(keys.press("Enter"), Taken::Wait);
    keys.closing.presented();
    let mut held = stroke("Enter");
    held.repeat = true;
    assert_eq!(keys.give(&InputEvent::Key(held)), Taken::Wait);
    assert_eq!(keys.press("Enter"), Taken::Close);
}

#[test]
fn typed_text_the_mouse_and_the_focus_keep_what_was_asked_about() {
    let mut keys = Keys::new();
    let text = |unit| InputEvent::Text { unit, repeat: 1 };
    assert_eq!(keys.give(&text(u16::from(b'y'))), Taken::Keep);
    // A character of two units answers once it is whole.
    assert_eq!(keys.give(&text(0xD83D)), Taken::Wait);
    assert_eq!(keys.give(&text(0xDE00)), Taken::Keep);
    let mut injected = stroke("A");
    injected.vk = vk::PACKET;
    injected.text = vec![u16::from(b'y')];
    assert_eq!(keys.give(&InputEvent::Key(injected)), Taken::Keep);

    let mouse = |kind| {
        InputEvent::Mouse(MouseInput {
            kind,
            x: 1,
            y: 1,
            mods: Mods::default(),
            time: 0,
        })
    };
    for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
        assert_eq!(
            keys.give(&mouse(MouseKind::Down(button))),
            Taken::KeepAndPass
        );
        assert_eq!(keys.give(&mouse(MouseKind::Up(button))), Taken::Pass);
    }
    assert_eq!(keys.give(&mouse(MouseKind::Move)), Taken::Pass);
    assert_eq!(keys.give(&InputEvent::FocusLost), Taken::KeepAndPass);
    assert_eq!(keys.give(&InputEvent::CaptureLost), Taken::Pass);
    // A modifier alone says nothing.
    let mut shift = stroke("A");
    shift.vk = vk::SHIFT;
    assert_eq!(keys.give(&InputEvent::Key(shift)), Taken::Pass);
}

#[test]
fn without_a_question_everything_passes() {
    let mut keys = Keys::new();
    assert!(keys.closing.take().is_some());
    assert_eq!(keys.press("Enter"), Taken::Pass);
    assert_eq!(keys.give(&InputEvent::FocusLost), Taken::Pass);
}

#[test]
fn after_an_answer_the_key_is_gone_and_the_next_one_works_once() {
    let mut keys = Keys::new();
    assert_eq!(keys.press("Escape"), Taken::Keep);
    // What the caller does with an answer.
    keys.router.reset();
    keys.closing.take();
    let mut shortcuts = Shortcuts {
        router: &mut keys.router,
        bindings: &keys.bindings,
        workspace: &keys.fixture.workspace,
        window: keys.fixture.window,
        pane: keys.fixture.panes[0],
        copying: false,
        far_end: false,
    };
    let event = |chord: &str| {
        let stroke = stroke(chord);
        KeyEvent {
            vk: stroke.vk,
            mods: stroke.mods,
            ..KeyEvent::default()
        }
    };
    let mut repeat = event("Escape");
    repeat.repeat = true;
    assert_eq!(shortcuts.route(&repeat, false), Route::Swallow);
    assert_eq!(shortcuts.route(&event("A"), false), Route::Program);
    assert_eq!(
        shortcuts.route(&event("Ctrl+Shift+E"), false),
        Route::Run(Command::PaneSplit(Side::Right))
    );
}

/// A tab is closed through its own focused pane, not through the one the user
/// is in.
#[test]
fn what_is_closed_is_closed_for_its_own_pane() {
    let fixture = Fixture::new(2);
    let workspace = &fixture.workspace;
    let window = workspace.windows()[0].id;
    let pane = fixture.panes[1];
    assert_eq!(
        Target::Pane(pane).closed_by(workspace, window),
        Some((pane, Command::PaneClose))
    );
    for place in 0..2 {
        let tab = fixture.tab(place);
        let focus = workspace.tab(tab).expect("a tab").focus;
        assert_eq!(
            Target::Tab(tab).closed_by(workspace, window),
            Some((focus, Command::TabClose)),
            "tab {place}"
        );
        // And that is the target the command names again.
        assert_eq!(
            Target::of(workspace, focus, Command::TabClose),
            Some(Target::Tab(tab))
        );
    }
    let shown = workspace.tab(fixture.tab(0)).expect("a tab").focus;
    let other = workspace.tab(fixture.tab(1)).expect("a tab").focus;
    assert_ne!(shown, other);
    // A window is closed through the pane that has its focus.
    assert_eq!(
        Target::Window.closed_by(workspace, window),
        Some((shown, Command::WindowClose))
    );
    assert_eq!(
        Target::of(workspace, shown, Command::WindowClose),
        Some(Target::Window)
    );
}

/// The question is about the window it was asked in: what happens in another
/// one is nothing to it, and it names only its own programs.
#[test]
fn a_question_about_a_window_is_about_that_one_only() {
    let mut workspace = Workspace::new();
    let mut open = || {
        let pane = workspace.new_pane_id().expect("an identifier");
        (workspace.open_window(pane).expect("a window").0, pane)
    };
    let ((first, _), (second, pane)) = (open(), open());
    let ask = |workspace: &Workspace, window| {
        Question::new(
            ConfirmClose::Alive,
            workspace,
            window,
            Target::Window,
            &EVERY_PROGRAM,
            &|_| true,
            &|_| String::new(),
        )
        .expect("a question")
    };
    let question = ask(&workspace, second);
    assert_eq!(question.on(), pane);
    assert!(question.text(200).contains("end 1 program?"));
    assert!(question.stands(&workspace, second, &EVERY_PROGRAM));
    // The other window gets a tab, then it goes.
    let more = workspace.new_pane_id().expect("an identifier");
    workspace.open_tab(first, more, true).expect("a tab");
    assert!(question.stands(&workspace, second, &EVERY_PROGRAM));
    workspace.close_window(first).expect("closed");
    assert!(question.stands(&workspace, second, &EVERY_PROGRAM));
    workspace.close_window(second).expect("closed");
    assert!(!question.stands(&workspace, second, &EVERY_PROGRAM));
}

#[test]
fn a_copy_is_named_beside_the_program_that_runs() {
    let mut fixture = Fixture::new(2);
    let [first, second, third, _] = fixture.panes[..] else {
        panic!("four panes");
    };
    fixture.copies = vec![(second, "project-a")];
    assert_eq!(
        fixture.text(Target::Pane(second)).as_deref(),
        Some(
            "Close this pane? Its program is still running and a copy to project-a \
             would be cancelled. Enter = close, Esc = keep"
        )
    );
    assert_eq!(
        fixture.text(Target::Tab(fixture.tab(0))).as_deref(),
        Some(
            "Close tab 1 \"build\", end 2 programs and cancel a copy to project-a? \
             Enter = close, Esc = keep"
        )
    );
    assert_eq!(
        fixture.text(Target::Window).as_deref(),
        Some(
            "Close the window, end 4 programs and cancel a copy to project-a? \
             Enter = close, Esc = keep"
        )
    );
    // A copy elsewhere is nothing to the pane or the tab that is closed.
    assert_eq!(
        fixture.text(Target::Pane(first)).as_deref(),
        Some("Close this pane? Its program is still running. Enter = close, Esc = keep")
    );
    assert!(
        !fixture
            .text(Target::Tab(fixture.tab(1)))
            .expect("asks")
            .contains("copy")
    );
    fixture.copies = vec![(second, "project-a"), (third, "project-b")];
    assert_eq!(
        fixture.text(Target::Window).as_deref(),
        Some("Close the window, end 4 programs and cancel 2 copies? Enter = close, Esc = keep")
    );
    assert_eq!(
        fixture.text(Target::Pane(third)).as_deref(),
        Some(
            "Close a pane that is not shown? Its program is still running and a copy to \
             project-b would be cancelled. Enter = close, Esc = keep"
        )
    );
}

#[test]
fn a_running_copy_asks_where_no_program_runs() {
    let mut fixture = Fixture::new(2);
    let [first, second, third, _] = fixture.panes[..] else {
        panic!("four panes");
    };
    fixture.ended = fixture.panes.clone();
    fixture.copies = vec![(second, "project-a")];
    assert_eq!(
        fixture.text(Target::Pane(second)).as_deref(),
        Some("A copy to project-a is running. Close and cancel it? Enter = close, Esc = keep")
    );
    assert_eq!(
        fixture.text(Target::Tab(fixture.tab(0))).as_deref(),
        Some("Close tab 1 \"build\" and cancel a copy to project-a? Enter = close, Esc = keep")
    );
    assert_eq!(
        fixture.text(Target::Window).as_deref(),
        Some("Close the window and cancel a copy to project-a? Enter = close, Esc = keep")
    );
    // Where nothing is copied either, there is nothing to ask.
    assert!(fixture.ask(Target::Pane(first)).is_none());
    assert!(fixture.ask(Target::Tab(fixture.tab(1))).is_none());
    // The value that turns questions off asks nothing.
    for target in [Target::Pane(second), Target::Window] {
        assert!(fixture.ask_with(ConfirmClose::Never, target).is_none());
    }
    fixture.copies = vec![(third, "project-b")];
    assert_eq!(
        fixture.text(Target::Pane(third)).as_deref(),
        Some(
            "Close a pane that is not shown? A copy to project-b is running there and would \
             be cancelled. Enter = close, Esc = keep"
        )
    );
}

#[test]
fn a_question_about_a_copy_is_worded_to_fit_its_pane() {
    let mut fixture = Fixture::new(2);
    let pane = fixture.panes[0];
    fixture.copies = vec![(pane, "project-a")];
    assert_tiers(
        &fixture.ask(Target::Pane(pane)).expect("asks"),
        &with_shortest(&[
            "Close this pane? Its program is still running and a copy to project-a would be \
             cancelled. Enter = close, Esc = keep",
            "Close this pane and cancel its copy? Enter = close, Esc = keep",
            "Close and cancel the copy? Enter = close, Esc = keep",
        ]),
    );
    assert_tiers(
        &fixture.ask(Target::Window).expect("asks"),
        &with_shortest(&[
            "Close the window, end 4 programs and cancel a copy to project-a? Enter = close, \
             Esc = keep",
            "Close the window, end 4 programs and cancel a copy? Enter = close, Esc = keep",
            "Close window, cancel copy? Enter = close, Esc = keep",
        ]),
    );
    fixture.ended = fixture.panes.clone();
    assert_tiers(
        &fixture.ask(Target::Pane(pane)).expect("asks"),
        &with_shortest(&[
            "A copy to project-a is running. Close and cancel it? Enter = close, Esc = keep",
            "A copy is running. Close and cancel it? Enter = close, Esc = keep",
            "Close and cancel the copy? Enter = close, Esc = keep",
        ]),
    );
    assert_tiers(
        &fixture.ask(Target::Tab(fixture.tab(0))).expect("asks"),
        &with_shortest(&[
            "Close tab 1 \"build\" and cancel a copy to project-a? Enter = close, Esc = keep",
            "Close tab 1 and cancel a copy? Enter = close, Esc = keep",
            "Close tab 1, cancel copy? Enter = close, Esc = keep",
        ]),
    );
}

#[test]
fn a_question_no_longer_stands_once_the_copy_it_named_is_over() {
    let mut fixture = Fixture::new(2);
    let [first, second, ..] = fixture.panes[..] else {
        panic!("four panes");
    };
    fixture.copies = vec![(second, "project-a")];
    let question = fixture.ask(Target::Pane(second)).expect("asks");
    assert!(fixture.stands(&question));
    // A copy elsewhere is nothing to it.
    fixture.copies.push((first, "project-b"));
    assert!(fixture.stands(&question));
    fixture.copies = vec![(second, "project-b")];
    assert!(!fixture.stands(&question));
    fixture.copies.clear();
    assert!(!fixture.stands(&question));
    // And one that named none does not stand once a copy has started.
    let question = fixture.ask(Target::Window).expect("asks");
    fixture.copies = vec![(second, "project-a")];
    assert!(!fixture.stands(&question));
}

#[test]
fn a_question_asked_anew_stays_with_nothing_left_to_lose() {
    let mut fixture = Fixture::new(2);
    fixture.ended = fixture.panes.clone();
    let anew = |fixture: &Fixture, target| {
        let busy = Busy {
            running: &|pane| !fixture.ended.contains(&pane),
            copying: &|pane| fixture.copy_of(pane),
            sending: &|_| false,
        };
        let shown = |_| true;
        let name = |_| "work".to_owned();
        Question::again(
            &fixture.workspace,
            fixture.window,
            target,
            &busy,
            &shown,
            &name,
        )
    };
    let pane = fixture.panes[1];
    for (target, full) in [
        (Target::Pane(pane), "Close this pane?"),
        (Target::Tab(fixture.tab(1)), "Close tab 2 \"work\"?"),
        (Target::Window, "Close the window?"),
    ] {
        // None of them would have been asked in the first place.
        assert!(fixture.ask(target).is_none(), "{target:?}");
        let question = anew(&fixture, target).expect("stays");
        let full = format!("{full} Enter = close, Esc = keep");
        assert_eq!(question.text(200), full);
        assert_eq!(question.text(5), "Enter/Esc?");
        assert!(fixture.stands(&question));
    }
    // Gone is gone.
    fixture.workspace.close_pane(pane).expect("closes");
    assert!(anew(&fixture, Target::Pane(pane)).is_none());
}

#[test]
fn a_pane_that_files_are_sent_through_is_asked_about_by_that() {
    let mut fixture = Fixture::new(2);
    fixture.ended = fixture.panes.clone();
    let sent = fixture.panes[0];
    for target in [
        Target::Pane(sent),
        Target::Tab(fixture.tab(0)),
        Target::Window,
    ] {
        let busy = Busy {
            running: &|_| false,
            copying: &|_| None,
            sending: &|pane| pane == sent,
        };
        let question = Question::new(
            ConfirmClose::Alive,
            &fixture.workspace,
            fixture.window,
            target,
            &busy,
            &|_| true,
            &|_| "work".to_owned(),
        )
        .expect("a question");
        let text = question.text(200);
        assert!(text.contains("Files are being sent"), "{text}");
        assert!(!text.contains("running"), "{text}");
        assert!(text.ends_with("Enter = close, Esc = keep"), "{text}");
    }
}

#[test]
fn a_send_does_not_hide_that_programs_end_too() {
    let fixture = Fixture::new(2);
    let sent = fixture.panes[0];
    for (target, programs) in [
        (Target::Pane(sent), "Its program is still running."),
        (Target::Tab(fixture.tab(0)), " and end "),
        (Target::Window, " and end "),
    ] {
        let busy = Busy {
            running: &|_| true,
            copying: &|_| None,
            sending: &|pane| pane == sent,
        };
        let question = Question::new(
            ConfirmClose::Alive,
            &fixture.workspace,
            fixture.window,
            target,
            &busy,
            &|_| true,
            &|_| "work".to_owned(),
        )
        .expect("a question");
        let text = question.text(200);
        assert!(text.contains(programs), "{text}");
        assert!(text.contains("Files are being sent"), "{text}");
    }
}

#[test]
fn the_short_wordings_about_a_send_say_what_closing_does() {
    let fixture = Fixture::new(2);
    let sent = fixture.panes[0];
    let question = |target, running: bool| {
        let busy = Busy {
            running: &|_| running,
            copying: &|_| None,
            sending: &|pane| pane == sent,
        };
        Question::new(
            ConfirmClose::Alive,
            &fixture.workspace,
            fixture.window,
            target,
            &busy,
            &|_| true,
            &|_| "work".to_owned(),
        )
        .expect("a question")
    };
    let pane = question(Target::Pane(sent), false);
    assert_eq!(pane.text(40), "Close and cancel the send? Enter/Esc");
    assert_eq!(pane.text(30), "Close, stop send? Enter/Esc");
    assert_eq!(pane.text(20), "Close? Enter/Esc");
    let pane = question(Target::Pane(sent), true);
    assert_eq!(pane.text(45), "Close, end program, cancel send? Enter/Esc");
    assert_eq!(pane.text(30), "Close and end all? Enter/Esc");
    let window = question(Target::Window, true);
    assert_eq!(
        window.text(45),
        "Close, end programs, cancel send? Enter/Esc"
    );
    let tab = question(Target::Tab(fixture.tab(0)), true);
    assert_eq!(
        tab.text(70),
        "Close tab, end programs, cancel send? Enter = close, Esc = keep"
    );
}

/// Ending the program is asked about once, for the panes of every window.
#[test]
fn a_question_about_the_program_counts_every_window() {
    let mut fixture = Fixture::new(2);
    let pane = fixture.workspace.new_pane_id().expect("an id");
    fixture.workspace.open_window(pane).expect("a window");
    assert_eq!(
        Target::of(&fixture.workspace, fixture.panes[0], Command::AppExit),
        Some(Target::Program)
    );
    let question = fixture.ask(Target::Program).expect("asks");
    assert_tiers(
        &question,
        &[
            "Exit and end 5 programs? Enter = close, Esc = keep",
            "Exit? Enter = close, Esc = keep",
            "Close? Enter/Esc",
            "Enter/Esc?",
        ],
    );
    fixture.copies.push((pane, "build"));
    assert!(!fixture.stands(&question));
    assert_eq!(
        fixture.text(Target::Program).as_deref(),
        Some("Exit, end 5 programs and cancel a copy to build? Enter = close, Esc = keep")
    );
    fixture.ended = fixture.panes.clone();
    fixture.ended.push(pane);
    assert_eq!(
        fixture.text(Target::Program).as_deref(),
        Some("Exit and cancel a copy to build? Enter = close, Esc = keep")
    );
    fixture.copies.clear();
    assert_eq!(fixture.text(Target::Program), None);
}

/// Files that are sent through a pane of any window are what ending the program
/// would cancel.
#[test]
fn a_question_about_the_program_says_that_a_send_ends() {
    let mut fixture = Fixture::new(2);
    let sent = fixture.workspace.new_pane_id().expect("an id");
    fixture.workspace.open_window(sent).expect("a window");
    let question = |running: bool| {
        let busy = Busy {
            running: &|_| running,
            copying: &|_| None,
            sending: &|pane| pane == sent,
        };
        Question::new(
            ConfirmClose::Alive,
            &fixture.workspace,
            fixture.window,
            Target::Program,
            &busy,
            &|_| true,
            &|_| "work".to_owned(),
        )
        .expect("a question")
    };
    assert_tiers(
        &question(true),
        &[
            "Exit and end 5 programs? Files are being sent and would be cancelled. \
             Enter = close, Esc = keep",
            "Exit and end 5 programs? Files are being sent. Enter = close, Esc = keep",
            "Exit, end programs, cancel send? Enter = close, Esc = keep",
            "Exit, end programs, cancel send? Enter/Esc",
            "Close and end all? Enter/Esc",
            "Close? Enter/Esc",
            "Enter/Esc?",
        ],
    );
    assert_tiers(
        &question(false),
        &[
            "Exit? Files are being sent and would be cancelled. Enter = close, Esc = keep",
            "Exit? Files are being sent. Enter = close, Esc = keep",
            "Exit, cancel send? Enter = close, Esc = keep",
            "Exit, cancel send? Enter/Esc",
            "Close, stop send? Enter/Esc",
            "Close? Enter/Esc",
            "Enter/Esc?",
        ],
    );
}
