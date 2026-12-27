//! Typing into all panes of a tab, with the application: windows that never
//! take the focus, a private clipboard, and the record of what each pane was
//! sent.

use std::cell::{RefCell, RefMut};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use t3k_core::ShellCommand;
use t3k_core::alacritty_terminal::term::TermMode;
use t3k_core::alacritty_terminal::vte::ansi::Processor;
use t3k_core::command::{Command, MoveTo};
use t3k_core::model::{PaneId, Side};

use super::super::event::{InputEvent, KeyStroke};
use super::super::keyboard::vk;
use super::super::preferences::{Editor, Preferences};
use super::super::{App, ClipboardChoice, Serve, Settings, start_tabs};
use super::*;
use crate::frame::recovery::DeviceKind;

/// The bytes of `two\rlines`, which the clipboard holds as two lines.
const PASTED: &str = "74 77 6f 0d 6c 69 6e 65 73";

/// The application of one window, with the directory of its settings file,
/// removed with it.
struct Fixture {
    app: Rc<RefCell<App>>,
    directory: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // A shell whose terminal is closed while it starts is not told to end
        // and would outlive the test, so each is waited for first.
        let started = Instant::now();
        while !self.shells_wait() && started.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.app().close();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Fixture {
    /// One pane, whose shell is a `cmd` that waits.
    fn new(name: &str) -> Self {
        let directory = format!("t3k-broadcast-test-{}-{name}", std::process::id());
        let directory = std::env::temp_dir().join(directory);
        std::fs::create_dir_all(&directory).expect("a directory");
        let file = directory.join("settings.json");
        std::fs::write(&file, "{}").expect("the settings file");
        let system = crate::win32::system_directory().expect("the system");
        let shell = ShellCommand::new(system.join("cmd.exe"), ["/d", "/k", "prompt $G"]);
        let settings = Settings {
            shells: vec![shell.clone()],
            cells: (120, 30),
            device: DeviceKind::Warp,
            activate: false,
            clipboard: ClipboardChoice::Private(Some("two\r\nlines".to_owned())),
            trace_input: true,
            preferences: Preferences::load(
                Some(file),
                Editor::Recorded(Vec::new()),
                Path::new(&system),
            ),
            serve: Serve::Nobody,
        };
        let app = start_tabs(settings, 1, 1, (1, 1), shell).expect("the application");
        Self { app, directory }
    }

    /// A tab of `panes` panes side by side that types into all of them.
    fn broadcasting(name: &str, panes: usize) -> Self {
        let fixture = Self::new(name);
        for _ in 1..panes {
            fixture.run(Command::PaneSplit(Side::Right));
        }
        fixture.run(Command::TabBroadcast);
        fixture
    }

    fn app(&self) -> RefMut<'_, App> {
        self.app.borrow_mut()
    }

    /// Whether every shell has written its prompt.
    fn shells_wait(&self) -> bool {
        let app = self.app();
        let prompts = |id| {
            app.terminal_lines(id)
                .iter()
                .any(|line| line.starts_with('>'))
        };
        app.win.panes.all().iter().all(|slot| prompts(slot.id()))
    }

    fn run(&self, command: Command) {
        self.app().run_command(command).expect("the command");
    }

    fn key(&self, vk: u16, mods: &str, text: &str, time: u32) {
        let stroke = KeyStroke {
            vk,
            mods: t3k_core::input::Mods {
                shift: mods.contains('S'),
                ctrl: mods.contains('C'),
                alt: mods.contains('A'),
                win: false,
            },
            count: 1,
            text: text.encode_utf16().collect(),
            unshifted: u32::from(vk),
            time,
            ..KeyStroke::default()
        };
        let now = Instant::now();
        self.app().route(InputEvent::Key(stroke), now);
    }

    /// Types `a`.
    fn type_a(&self) {
        self.key(u16::from(b'A'), "", "a", 0);
    }

    fn focused(&self) -> PaneId {
        self.app().focused_pane().expect("a pane")
    }

    /// All panes, in the order they were made.
    fn panes(&self) -> Vec<PaneId> {
        let app = self.app();
        let mut panes: Vec<PaneId> = app.win.panes.all().iter().map(|slot| slot.id()).collect();
        panes.sort_unstable();
        panes
    }

    /// What each pane was sent since the last look, in the order of
    /// [`Fixture::panes`].
    fn sent(&self) -> Vec<String> {
        let panes = self.panes();
        let mut app = self.app();
        panes
            .into_iter()
            .map(|id| {
                let slot = app.win.panes.get_mut(id).expect("the pane");
                let trace = slot.trace.as_mut().expect("a record");
                std::mem::take(trace).head_hex()
            })
            .collect()
    }

    /// Has the terminal of `id` take `sequence`, as from the program. ConPTY
    /// does not hand every mode on, so it is given to the terminal itself; the
    /// pane publishes its modes once the shell has printed something after.
    fn set_mode(&self, id: PaneId, sequence: &[u8], mode: TermMode) {
        {
            let app = self.app();
            let pane = &app.slot(id).expect("the pane").pane;
            pane.launch();
            pane.update_term(|term| {
                let mut parser: Processor = Processor::new();
                parser.advance(term, sequence);
            })
            .expect("a terminal");
        }
        let started = Instant::now();
        loop {
            {
                let app = self.app();
                let pane = &app.slot(id).expect("the pane").pane;
                if pane.mode().contains(mode) {
                    return;
                }
                pane.write_input(b"\r").expect("written");
            }
            assert!(started.elapsed() < Duration::from_secs(60), "no mode");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn prompt(&self, id: PaneId) -> Option<String> {
        let app = self.app();
        let slot = app.slot(id).expect("the pane");
        slot.control.prompt().map(str::to_owned)
    }

    /// The question of `id` is on the screen at the message time 0.
    fn presented(&self, id: PaneId) {
        let mut app = self.app();
        let slot = app.win.panes.get_mut(id).expect("the pane");
        slot.control.presented(0);
    }

    fn broadcasts(&self) -> bool {
        let id = self.focused();
        self.app().slot(id).expect("the pane").broadcast
    }
}

#[test]
fn what_is_typed_reaches_every_pane_of_the_tab_and_no_other() {
    let fixture = Fixture::new("typed");
    fixture.run(Command::PaneSplit(Side::Right));
    fixture.run(Command::PaneSplit(Side::Down));
    fixture.run(Command::TabNew);
    fixture.run(Command::TabGo(1));
    fixture.sent();

    // Off by default.
    assert!(!fixture.broadcasts());
    let focused = fixture.focused();
    fixture.type_a();
    let alone: Vec<&str> = fixture
        .panes()
        .iter()
        .map(|&id| if id == focused { "61" } else { "" })
        .collect();
    assert_eq!(fixture.sent(), alone);

    // By its shortcut, which is not itself sent anywhere.
    fixture.key(u16::from(b'A'), "CS", "\x01", 0);
    assert!(fixture.broadcasts());
    assert_eq!(fixture.sent(), ["", "", "", ""]);
    fixture.type_a();
    // The last pane is that of the other tab.
    assert_eq!(fixture.sent(), ["61", "61", "61", ""]);

    // Composed text too, and the panes a zoom hides.
    fixture.run(Command::PaneZoom);
    let text = InputEvent::Text {
        unit: u16::from(b'z'),
        repeat: 2,
    };
    fixture.app().route(text, Instant::now());
    assert_eq!(fixture.sent(), ["7a 7a", "7a 7a", "7a 7a", ""]);

    // It stays while another tab is shown, which takes no part.
    fixture.run(Command::TabNext);
    fixture.type_a();
    assert_eq!(fixture.sent(), ["", "", "", "61"]);
    fixture.run(Command::TabPrevious);
    assert!(fixture.broadcasts());

    // A pane whose program has ended is skipped.
    let ended = fixture.panes()[0];
    assert_ne!(ended, fixture.focused());
    fixture
        .app()
        .win
        .panes
        .get_mut(ended)
        .expect("a pane")
        .ended = true;
    fixture.type_a();
    assert_eq!(fixture.sent(), ["", "61", "61", ""]);

    fixture.run(Command::TabBroadcast);
    assert!(!fixture.broadcasts());
    fixture.type_a();
    assert_eq!(
        fixture.sent().iter().filter(|sent| *sent == "61").count(),
        1
    );
}

#[test]
fn a_pane_made_by_a_split_joins_in_and_one_pane_turns_it_off() {
    let fixture = Fixture::broadcasting("split", 2);
    fixture.run(Command::PaneSplit(Side::Down));
    fixture.sent();
    fixture.type_a();
    assert_eq!(fixture.sent(), ["61", "61", "61"]);
    // The others go to tabs of their own, which do not broadcast.
    fixture.run(Command::PaneMove(MoveTo::NewTab));
    fixture.run(Command::TabGo(1));
    assert!(fixture.broadcasts());
    fixture.run(Command::PaneMove(MoveTo::NewTab));
    fixture.run(Command::TabGo(1));
    assert!(!fixture.broadcasts());
    // One pane has nothing to turn on.
    fixture.run(Command::TabBroadcast);
    assert!(!fixture.broadcasts());
    fixture.sent();
    fixture.type_a();
    assert_eq!(
        fixture.sent().iter().filter(|sent| *sent == "61").count(),
        1
    );
}

#[test]
fn a_paste_into_all_panes_is_asked_about_once() {
    let fixture = Fixture::broadcasting("paste", 3);
    fixture.sent();
    let focused = fixture.focused();
    fixture.run(Command::Paste);
    for id in fixture.panes() {
        let question = (id == focused)
            .then(|| "Paste 2 lines into 3 panes? Enter = paste, Esc = cancel".to_owned());
        // A narrow pane words it shorter.
        assert_eq!(fixture.prompt(id).is_some(), question.is_some());
        if let Some(question) = question {
            assert_eq!(fixture.prompt(id), Some(question));
        }
    }
    assert_eq!(fixture.sent(), ["", "", ""]);

    fixture.presented(focused);
    fixture.key(vk::RETURN, "", "\r", 10_000);
    assert_eq!(fixture.prompt(focused), None);
    assert_eq!(fixture.sent(), [PASTED, PASTED, PASTED]);
}

#[test]
fn a_cancelled_paste_reaches_no_pane() {
    let fixture = Fixture::broadcasting("cancelled", 2);
    fixture.sent();
    let focused = fixture.focused();
    fixture.run(Command::Paste);
    fixture.presented(focused);
    fixture.key(vk::ESCAPE, "", "\x1b", 10_000);
    assert_eq!(fixture.prompt(focused), None);
    assert_eq!(fixture.sent(), ["", ""]);
}

#[test]
fn turning_it_off_takes_the_question_about_all_panes_away() {
    let fixture = Fixture::broadcasting("off", 2);
    fixture.sent();
    let focused = fixture.focused();
    fixture.run(Command::Paste);
    assert!(fixture.prompt(focused).is_some());
    fixture.run(Command::TabBroadcast);
    assert_eq!(fixture.prompt(focused), None);
    assert_eq!(fixture.sent(), ["", ""]);
}

#[test]
fn input_from_elsewhere_leaves_the_question_of_a_pane_alone() {
    let fixture = Fixture::broadcasting("question", 3);
    fixture.sent();
    let focused = fixture.focused();
    let asked = fixture.panes()[0];
    assert_ne!(asked, focused);
    let (yes, answer) = std::sync::mpsc::sync_channel(1);
    {
        let mut app = fixture.app();
        let slot = app.win.panes.get_mut(asked).expect("a pane");
        assert!(
            slot.control
                .ask_overwrite(vec!["Overwrite?".to_owned()], yes)
        );
        slot.control.presented(0);
    }
    fixture.key(vk::RETURN, "", "\r", 10_000);
    assert_eq!(fixture.sent(), ["", "0d", "0d"]);
    // Nor does a paste into all panes go there.
    fixture.run(Command::Paste);
    assert_eq!(
        fixture
            .prompt(focused)
            .as_deref()
            .map(|text| text.contains("into 2 panes")),
        Some(true)
    );
    fixture.presented(focused);
    fixture.key(vk::RETURN, "", "\r", 20_000);
    assert_eq!(fixture.sent(), ["", PASTED, PASTED]);
    assert_eq!(fixture.prompt(asked).as_deref(), Some("Overwrite?"));
    assert!(answer.try_recv().is_err());
}

/// Two panes whose programs differ: the first asked for bracketed paste and
/// application cursor keys, the second for neither.
#[test]
fn every_pane_gets_the_input_as_its_own_program_asked() {
    let fixture = Fixture::broadcasting("modes", 2);
    let [first, second] = fixture.panes()[..] else {
        panic!("two panes");
    };
    let asked = TermMode::BRACKETED_PASTE | TermMode::APP_CURSOR;
    fixture.set_mode(first, b"\x1b[?2004h\x1b[?1h", asked);
    assert!(
        !fixture
            .app()
            .slot(second)
            .expect("a pane")
            .pane
            .mode()
            .intersects(asked)
    );
    fixture.run(Command::PaneFocus(Side::Left));
    assert_eq!(fixture.focused(), first);
    fixture.sent();

    // Up, the key beside the number pad.
    let up = KeyStroke {
        vk: vk::UP,
        scancode: 0x48,
        extended: true,
        count: 1,
        ..KeyStroke::default()
    };
    let now = Instant::now();
    fixture.app().route(InputEvent::Key(up), now);
    assert_eq!(fixture.sent(), ["1b 4f 41", "1b 5b 41"]);

    // The pane pasted from needs no question, the other one does.
    fixture.run(Command::Paste);
    assert!(fixture.prompt(first).is_some());
    fixture.presented(first);
    fixture.key(vk::RETURN, "", "\r", 10_000);
    let bracketed = format!("1b 5b 32 30 30 7e {PASTED} 1b 5b 32 30 31 7e");
    assert_eq!(fixture.sent(), [bracketed.as_str(), PASTED]);
}

#[test]
fn a_paste_that_would_fill_memory_is_refused() {
    assert_eq!(too_much(PASTE_CAP / 4, 4), None);
    assert!(too_much(PASTE_CAP / 4 + 1, 4).is_some());
    assert!(too_much(usize::MAX, 64).is_some());
}

#[test]
fn input_from_elsewhere_leaves_a_message_nobody_saw() {
    let fixture = Fixture::broadcasting("message", 2);
    let focused = fixture.focused();
    let panes = fixture.panes();
    let other = *panes.iter().find(|&&id| id != focused).expect("another");
    let set = |text: &str| {
        let mut app = fixture.app();
        app.win.panes.get_mut(other).expect("a pane").error = Some(text.to_owned());
    };
    let message = || {
        let app = fixture.app();
        app.win.panes.get(other).expect("a pane").error.clone()
    };
    // On the screen it goes, as it would by typing there.
    set("seen");
    fixture.type_a();
    assert_eq!(message(), None);
    // Behind a zoom it waits to be read.
    fixture.run(Command::PaneZoom);
    set("not seen");
    fixture.type_a();
    assert_eq!(message().as_deref(), Some("not seen"));
}
