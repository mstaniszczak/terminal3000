//! The session file: what is read from it, what is written of a pane, and what
//! the application leaves in it. The windows never take the focus, and every
//! file is in a folder of the test.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc;

use t3k_core::settings::Settings as FileSettings;

use super::*;
use crate::app::event::{InputEvent, KeyStroke};
use crate::app::keyboard::vk;
use crate::app::layouts::fault;
use crate::app::panes::start_of;
use crate::app::preferences::{Editor, Preferences};
use crate::app::{ClipboardChoice, Serve, SessionFound, Settings as AppSettings, open_start};
use crate::frame::recovery::DeviceKind;

/// A directory of one test, removed with it.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Scratch {
    fn new(name: &str) -> Self {
        let directory = format!("t3k-session-test-{}-{name}", std::process::id());
        let scratch = Self(std::env::temp_dir().join(directory));
        fs::create_dir_all(&scratch.0).expect("a directory");
        scratch
    }

    fn file(&self) -> PathBuf {
        self.0.join(FILE_NAME)
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.0.join(name)).expect("the file")
    }
}

fn powershell() -> ShellCommand {
    crate::app::default_shell(Path::new(r"C:\Windows\System32"))
}

fn resolve(shell: &ShellRef) -> Result<ShellCommand, ResolveError> {
    FileSettings::default().resolve(shell, |program| {
        (program != "pwsh.exe").then(|| match program {
            "powershell.exe" => powershell().program,
            _ => PathBuf::from(r"C:\Windows\System32").join(program),
        })
    })
}

/// The settings of a file that has two profiles.
fn profiled() -> FileSettings {
    let text = br#"{"version":1,"profiles":{
        "tool":{"program":"C:\\tools\\sh.exe","args":["-i"]},
        "cmd":{"program":"C:\\tools\\other.exe"}}}"#;
    let (settings, problems) = t3k_core::settings::load(text);
    assert_eq!(problems.len(), 0);
    settings
}

fn loaded_with(file: &Path, settings: &FileSettings) -> Found {
    let own = PaneLaunch::shell(powershell());
    load(file, settings, &own, |shell| {
        settings.resolve(shell, |program| {
            resolve(&ShellRef::Profile(
                program.trim_end_matches(".exe").to_owned(),
            ))
            .ok()
            .map(|command| command.program)
        })
    })
}

fn loaded(file: &Path) -> Found {
    loaded_with(file, &FileSettings::default())
}

fn session_of(found: Found) -> Reopened {
    match found {
        Found::Session(session) => session,
        Found::Nothing => panic!("there is nothing"),
        Found::Rejected(rejected) => panic!("{}", rejected.message),
    }
}

fn rejected_of(found: Found) -> Rejected {
    match found {
        Found::Rejected(rejected) => rejected,
        _ => panic!("the file was taken"),
    }
}

fn one_pane(pane: &str) -> String {
    format!(r#"{{"version":1,"windows":[{{"tabs":[{{"root":{pane}}}]}}]}}"#)
}

#[test]
fn a_file_that_is_not_there_is_nothing() {
    let scratch = Scratch::new("missing");
    assert!(matches!(loaded(&scratch.file()), Found::Nothing));
}

#[test]
fn a_file_that_is_not_taken_is_said_and_kept_aside() {
    let scratch = Scratch::new("damaged");
    let cases = [
        ("{ \"version\": 1, ", "session.rejected.json"),
        (r#"{"version":99,"windows":[]}"#, "session.rejected-2.json"),
        (
            r#"{"version":1,"windows":[{"tabs":[{"root":{"cwd":"here"}}]}]}"#,
            "session.rejected-3.json",
        ),
    ];
    for (text, kept) in cases {
        fs::write(scratch.file(), text).expect("written");
        let Rejected { message, keep } = rejected_of(loaded(&scratch.file()));
        assert!(keep, "{message}");
        let start = format!("the session was not restored; the file is kept as {kept}: ");
        assert!(message.starts_with(&start), "{message}");
        assert!(!scratch.file().exists(), "{text} is still there");
        assert_eq!(scratch.read(kept), text);
    }
}

/// The program writes this file itself: it is not read as one written by hand.
#[test]
fn a_session_file_with_a_comment_or_a_trailing_comma_is_not_taken() {
    let scratch = Scratch::new("commented");
    let plain = one_pane("{}");
    for text in [
        format!("// mine\n{plain}"),
        plain.replace("}]}]}", "},]}]}"),
    ] {
        assert_ne!(text, plain);
        fs::write(scratch.file(), &text).expect("written");
        let Rejected { message, .. } = rejected_of(loaded(&scratch.file()));
        assert!(message.contains("line "), "{message}");
    }
}

/// Regression: what was wrong with a file that cannot be read came after its
/// whole path, most of the part of the message that is kept.
#[test]
fn a_file_that_cannot_be_read_is_said_with_the_reason_first() {
    let scratch = Scratch::new("bytes");
    fs::write(scratch.file(), [0xff, 0xfe, 0x00]).expect("written");
    let Rejected { message, .. } = rejected_of(loaded(&scratch.file()));
    assert!(
        message.ends_with("session.rejected.json: the text is not UTF-8; save the file as UTF-8"),
        "{message}"
    );
}

#[test]
fn what_cannot_be_put_aside_is_not_written_over() {
    let scratch = Scratch::new("folder");
    fs::create_dir(scratch.file()).expect("a folder");
    let Rejected { message, keep } = rejected_of(loaded(&scratch.file()));
    assert!(!keep, "{message}");
    assert!(message.contains("will not be saved"), "{message}");
    assert!(scratch.file().is_dir());
}

/// Regression: with every name taken, the message gave what was wrong with
/// the file and not why it could not be renamed.
#[test]
fn when_every_name_is_taken_that_is_said() {
    let scratch = Scratch::new("full");
    fs::write(scratch.0.join("session.rejected.json"), "old").expect("written");
    for number in 2..=KEPT_NAMES {
        let name = format!("session.rejected-{number}.json");
        fs::write(scratch.0.join(name), "old").expect("written");
    }
    fs::write(scratch.file(), "{").expect("written");
    let Rejected { message, keep } = rejected_of(loaded(&scratch.file()));
    assert!(!keep, "{message}");
    assert!(
        message.contains("cannot be renamed (20 rejected files are there already)"),
        "{message}"
    );
    assert_eq!(scratch.read(FILE_NAME), "{");
}

#[test]
fn a_line_to_run_in_the_file_is_not_run() {
    let scratch = Scratch::new("run");
    fs::write(scratch.file(), one_pane(r#"{"run":"del *"}"#)).expect("written");
    let session = session_of(loaded(&scratch.file()));
    let text = session::write(&session.layout, &FileSettings::default()).expect("written");
    assert!(!text.contains("del *"), "{text}");
    assert_eq!(session.launches.len(), 1);
    assert_eq!(session.launches[0].run, None);
    assert!(!session.launches[0].program);
    assert_eq!(session.launches[0].shell, powershell());
}

/// Regression: a command written out in the file was started with any program
/// and arguments, and counted as a shell from then on.
#[test]
fn a_program_that_the_settings_do_not_have_is_not_started() {
    let scratch = Scratch::new("object");
    let settings = profiled();
    let text = r#"{"version":1,"windows":[{"tabs":[{"root":{"split":"row","children":[
        {"shell":{"program":"C:\\Windows\\System32\\cmd.exe","args":["/c","del x"]},
         "cwd":"C:\\Windows"},
        {"shell":{"program":"C:\\tools\\sh.exe","args":["-i"]}},
        {"split":"column","children":[
            {"shell":{"program":"C:\\tools\\sh.exe","args":["-i","-c","del x"]}},
            {"shell":{"program":"C:\\Windows\\System32\\wsl.exe","args":["-d","Ubuntu"]}}
        ]},
        {"shell":{"program":"C:\\Windows\\System32\\wsl.exe","args":["-d","Ubuntu","--","rm"]},
         "cwd":"/home"}
    ]}}]}]}"#;
    fs::write(scratch.file(), text).expect("written");
    let session = session_of(loaded_with(&scratch.file(), &settings));
    let replaced = [0, 2, 4].map(|pane| (pane, copied("session.before.json", REPLACED)));
    assert_eq!(session.replaced, replaced);
    assert_eq!(scratch.read("session.before.json"), text);
    let programs: Vec<&Path> = session
        .launches
        .iter()
        .map(|launch| launch.shell.program.as_path())
        .collect();
    let default = powershell().program;
    assert_eq!(programs[0], default);
    assert_eq!(programs[1], Path::new(r"C:\tools\sh.exe"));
    assert_eq!(programs[2], default);
    assert_eq!(programs[3], Path::new(r"C:\Windows\System32\wsl.exe"));
    assert_eq!(programs[4], default);
    assert!(session.launches.iter().all(|launch| !launch.program));
    for number in [0, 2, 4] {
        assert_eq!(session.launches[number].shell, powershell());
    }
    // The folder stays where the default shell can be started in it.
    let windows = Directory::Windows(r"C:\Windows".into());
    assert_eq!(session.launches[0].folder, Folder::OfPane(windows));
    assert_eq!(session.launches[4].folder, Folder::Unsaid);
    let written = session::write(&session.layout, &settings).expect("written");
    assert!(
        !written.contains("del x") && !written.contains("\"rm\""),
        "{written}"
    );
}

#[test]
fn the_command_of_the_settings_and_the_default_shell_are_taken_as_written() {
    let scratch = Scratch::new("own");
    let pane = r#"{"shell":{"program":"C:\\tools\\mine.exe","args":["-l"]}}"#;
    fs::write(scratch.file(), one_pane(pane)).expect("written");
    let mine = ShellCommand::new(r"C:\tools\mine.exe", ["-l"]);
    let settings = FileSettings {
        shell: Some(ShellRef::Command(mine.clone())),
        ..FileSettings::default()
    };
    let session = session_of(loaded_with(&scratch.file(), &settings));
    assert!(session.replaced.is_empty());
    assert_eq!(session.launches[0].shell, mine);

    let own = PaneLaunch::shell(mine.clone());
    let found = load(&scratch.file(), &FileSettings::default(), &own, resolve);
    assert!(session_of(found).replaced.is_empty());
}

/// Regression: a folder of a session was asked for, so that a pane whose
/// folder was gone started no shell at all.
#[test]
fn a_folder_of_a_session_is_used_if_it_is_still_there() {
    let scratch = Scratch::new("gone");
    for (cwd, shell) in [
        (r"C:\\no-such-folder-t3k", "powershell"),
        ("/no/such/folder", "wsl:Ubuntu"),
    ] {
        let pane = format!(r#"{{"shell":"{shell}","cwd":"{cwd}"}}"#);
        fs::write(scratch.file(), one_pane(&pane)).expect("written");
        let session = session_of(loaded(&scratch.file()));
        let start = start_of(&session.launches[0]);
        assert!(
            matches!(
                start,
                StartDirectory::Preferred(_) | StartDirectory::PreferredLinux(_)
            ),
            "{start:?}"
        );
    }
}

#[test]
fn a_program_that_ran_instead_of_a_shell_is_not_run_again() {
    let tool = ShellCommand::new(r"C:\tools\wipe.exe", ["--all"]);
    let launch = PaneLaunch {
        program: true,
        run: Some("wipe it".to_owned()),
        ..PaneLaunch::shell(tool)
    };
    let settings = FileSettings::default();
    let (facts, _) = pane_facts(&launch, None, &powershell(), &settings, resolve);
    assert_eq!(
        facts.shell,
        Some(ShellRef::Profile("powershell".to_owned()))
    );
    assert_eq!(facts.run, None);
}

/// A session is opened under other settings than it was written under: a pane
/// must not get another shell for that. And a name is written where the
/// settings have one, which reading the file takes back.
#[test]
fn the_shell_of_every_pane_is_named() {
    let settings = profiled();
    let of = |shell: ShellCommand| {
        let resolve = |named: &ShellRef| {
            settings.resolve(named, |program| {
                Some(PathBuf::from(r"C:\Windows\System32").join(program))
            })
        };
        named_shell(&shell, &settings, resolve)
    };
    let name = |name: &str| Some(ShellRef::Profile(name.to_owned()));
    let tool = ShellCommand::new(r"C:\tools\sh.exe", ["-i"]);
    assert_eq!(of(tool), name("tool"));
    // A profile replaces the built-in one of its name.
    assert_eq!(
        of(ShellCommand::new(r"C:\tools\other.exe", [""; 0])),
        name("cmd")
    );
    let wsl =
        |args: &[&str]| ShellCommand::new(r"C:\Windows\System32\wsl.exe", args.iter().copied());
    assert_eq!(of(wsl(&[])), name("wsl"));
    assert_eq!(of(wsl(&["-d", "Ubuntu"])), name("wsl:Ubuntu"));
    let unnamed = ShellCommand::new(r"C:\tools\sh.exe", ["-x"]);
    assert_eq!(of(unnamed.clone()), Some(ShellRef::Command(unnamed)));
    // A file cannot name it, and a pane with no shell is better than a session
    // that cannot be read.
    let share = ShellCommand::new(r"\\server\tools\sh.exe", ["-l"]);
    assert_eq!(of(share), None);
}

/// Regression: a write that failed was still reported at the end, after a
/// later one had worked.
#[test]
fn a_write_that_works_takes_back_the_failure_of_an_earlier_one() {
    let scratch = Scratch::new("later-good");
    let mut keeper = Keeper::new(scratch.file(), true);
    fs::create_dir(scratch.file()).expect("in the way");
    keeper.write_now("one");
    assert!(keeper.failure.is_some());
    fs::remove_dir(scratch.file()).expect("removed");
    keeper.write_now("two");
    assert_eq!(keeper.failure, None);
    assert_eq!(scratch.read(FILE_NAME), "two");
}

/// Regression: what a session cannot say was logged at every write.
#[test]
fn what_the_file_cannot_say_is_told_once() {
    let scratch = Scratch::new("news");
    let mut keeper = Keeper::new(scratch.file(), true);
    let warnings = vec!["pane p1: the folder is not saved".to_owned()];
    assert_eq!(keeper.news(Vec::new()), None);
    assert_eq!(keeper.news(warnings.clone()), Some(&warnings[..]));
    assert_eq!(keeper.news(warnings.clone()), None);
    assert_eq!(keeper.news(Vec::new()), Some(&[][..]));
    assert_eq!(keeper.news(warnings.clone()), Some(&warnings[..]));
}

/// An application under the settings `text` that may keep a session in the
/// folder of `scratch`; `plain` is whether it was started plainly, not by a
/// command or with `--no-restore`. Its panes run `cmd` with `args`.
fn start_running(
    scratch: &Scratch,
    text: &str,
    plain: bool,
    args: &[&str],
    serve: Serve,
) -> (Rc<RefCell<App>>, SessionFound) {
    let file = scratch.0.join("settings.json");
    fs::write(&file, text).expect("the settings file");
    let system = crate::platform::system_directory().expect("the system");
    let shell = ShellCommand::new(system.join("cmd.exe"), args.iter().copied());
    let editor = Editor::Recorded(Vec::new());
    let settings = AppSettings {
        shells: vec![shell.clone()],
        cells: (90, 20),
        device: DeviceKind::Warp,
        activate: false,
        clipboard: ClipboardChoice::Private(None),
        trace_input: false,
        preferences: Preferences::load(Some(file), editor, &system),
        serve,
    };
    let file = Some(scratch.file());
    open_start(settings, shell, file, plain, None).expect("the application")
}

fn start_found(scratch: &Scratch, text: &str, plain: bool) -> (Rc<RefCell<App>>, SessionFound) {
    start_running(scratch, text, plain, &["/d", "/k"], Serve::Nobody)
}

/// [`start_found`] for a start that has nothing to complain about, and whether
/// it restored.
fn start(scratch: &Scratch, text: &str, plain: bool) -> (Rc<RefCell<App>>, bool) {
    let (app, found) = start_found(scratch, text, plain);
    assert_eq!(found.problem, None);
    (app, found.restored)
}

const ON: &str = r#"{"restore_session": true, "confirm_close": "never"}"#;
const OFF: &str = r#"{"confirm_close": "never"}"#;

/// The tabs of each window and the panes of each tab.
fn shape(app: &App) -> Vec<Vec<usize>> {
    let windows = app.workspace.windows().iter();
    windows
        .map(|window| {
            let tabs = window.tabs.iter();
            tabs.map(|tab| tab.tree.panes().count()).collect()
        })
        .collect()
}

/// What is shown over each pane that something is shown over.
fn shown(app: &App) -> Vec<String> {
    let windows = app.win.iter();
    let slots = windows.flat_map(|window| window.panes.all());
    slots.filter_map(|slot| slot.error.clone()).collect()
}

fn run(app: &mut App, command: Command) {
    app.run_command(command).expect("the command");
}

fn end(app: &Rc<RefCell<App>>) {
    let mut app = app.borrow_mut();
    assert!(app.close());
    assert_eq!(app.take_session_failure(), None);
}

/// Two tabs, the second split, and the window closed.
fn leave_two_tabs(scratch: &Scratch) {
    let (app, restored) = start(scratch, ON, true);
    assert!(!restored);
    {
        let mut app = app.borrow_mut();
        run(&mut app, Command::TabNew);
        run(&mut app, Command::PaneSplit(t3k_core::model::Side::Right));
        run(&mut app, Command::WindowClose);
    }
    end(&app);
}

#[test]
fn what_was_open_as_the_last_window_closed_comes_back() {
    let scratch = Scratch::new("window");
    leave_two_tabs(&scratch);
    let written = scratch.read(FILE_NAME);
    assert!(!written.contains("\"run\""), "{written}");

    let (app, restored) = start(&scratch, ON, true);
    assert!(restored);
    assert_eq!(shape(&app.borrow()), [[1, 2]]);
    // What is open is what the file says, so another end changes nothing.
    assert_eq!(app.borrow().session_text(), Ok(Some(written.clone())));
    run(&mut app.borrow_mut(), Command::WindowClose);
    end(&app);
    assert_eq!(scratch.read(FILE_NAME), written);
}

#[test]
fn several_windows_and_a_maximized_one_come_back() {
    let scratch = Scratch::new("windows");
    let text = r#"{"version":1,"windows":[
        {"size":{"columns":80,"rows":20},"tabs":[{"name":"one","root":{}}]},
        {"size":{"columns":70,"rows":18},"maximized":true,"active_tab":2,
         "tabs":[{"root":{}},{"root":{"split":"column","children":[{},{}]}}]}]}"#;
    fs::write(scratch.file(), text).expect("written");
    let (app, restored) = start(&scratch, ON, true);
    assert!(restored);
    let written = {
        let app = app.borrow();
        assert_eq!(shape(&app), [vec![1], vec![1, 2]]);
        let maximized: Vec<bool> = app.win.iter().map(|window| window.maximized).collect();
        assert_eq!(maximized, [false, true]);
        app.session_text().expect("described").expect("open")
    };
    assert!(written.contains("\"maximized\": true"), "{written}");
    assert!(written.contains("\"active_tab\": 2"), "{written}");
    assert!(
        written.contains("\"columns\": 70, \"rows\": 18"),
        "{written}"
    );
    end(&app);
}

#[test]
fn closing_the_only_pane_leaves_no_session() {
    let scratch = Scratch::new("pane");
    leave_two_tabs(&scratch);
    let (app, _) = start(&scratch, ON, true);
    {
        let mut app = app.borrow_mut();
        for _ in 0..3 {
            run(&mut app, Command::PaneClose);
        }
        assert!(app.workspace.windows().is_empty());
    }
    end(&app);
    assert!(!scratch.file().exists());
    let (app, restored) = start(&scratch, ON, true);
    assert!(!restored);
    end(&app);
}

/// Takes longer than a program must run for its pane to close by itself.
#[test]
fn a_shell_that_is_left_with_exit_leaves_no_session() {
    let scratch = Scratch::new("exit");
    let settings = r#"{"restore_session": true, "close_on_exit": "success"}"#;
    let line = ["/d", "/c", "ping -n 6 127.0.0.1 >nul"];
    let (app, _) = start_running(&scratch, settings, true, &line, Serve::Nobody);
    {
        let mut app = app.borrow_mut();
        let id = app.focused_pane().expect("a pane");
        app.slot(id).expect("the pane").pane.launch();
        let pane = &app.slot(id).expect("the pane").pane;
        assert!(pane.wait_finished(Duration::from_secs(60)), "no end");
        let state = pane.state();
        app.show_end(id, state);
        assert!(app.close_ended(), "the pane stayed");
        assert!(app.workspace.windows().is_empty());
    }
    end(&app);
    assert!(!scratch.file().exists());
}

/// Regression: a run that a command had started, or one with `--no-restore`,
/// replaced the saved session with what it had open, or removed it.
#[test]
fn a_start_that_is_not_plain_leaves_the_session_alone() {
    let scratch = Scratch::new("not-plain");
    leave_two_tabs(&scratch);
    let written = scratch.read(FILE_NAME);
    // Closing the only pane, which would remove it, and the window.
    for command in [Command::PaneClose, Command::WindowClose, Command::AppExit] {
        let (app, restored) = start(&scratch, ON, false);
        assert!(!restored);
        {
            let mut app = app.borrow_mut();
            assert_eq!(shape(&app), [[1]]);
            assert!(app.session.is_none());
            let now = Instant::now();
            app.stir_session();
            assert_eq!(app.session_tick(now), None);
            assert_eq!(app.session_tick(now + SAVE_AFTER), None);
            app.end_of_session(SessionEnd::Asked);
            app.end_of_session(SessionEnd::Stays);
            run(&mut app, command);
        }
        end(&app);
        assert_eq!(scratch.read(FILE_NAME), written, "{command:?}");
    }
    let (app, restored) = start(&scratch, ON, true);
    assert!(restored);
    assert_eq!(shape(&app.borrow()), [[1, 2]]);
    end(&app);
}

/// A damaged file is for the start that would read it: any other does not so
/// much as rename it, also when the settings are read again.
#[test]
fn a_start_that_is_not_plain_does_not_look_at_the_session() {
    let scratch = Scratch::new("unread");
    fs::write(scratch.file(), "{ half").expect("written");
    let (app, found) = start_found(&scratch, ON, false);
    assert_eq!(found.problem, None);
    {
        let mut app = app.borrow_mut();
        assert_eq!(shown(&app), [""; 0]);
        run(&mut app, Command::SettingsReload);
        run(&mut app, Command::WindowClose);
    }
    end(&app);
    assert_eq!(scratch.read(FILE_NAME), "{ half");
    assert!(!scratch.0.join("session.rejected.json").exists());
}

/// A plain start with the setting off saves from the time it is turned on.
#[test]
fn the_setting_turned_on_by_a_reload_starts_saving() {
    let scratch = Scratch::new("reload-on");
    let (app, _) = start(&scratch, OFF, true);
    {
        let mut app = app.borrow_mut();
        run(&mut app, Command::TabNew);
        fs::write(scratch.0.join("settings.json"), ON).expect("written");
        run(&mut app, Command::SettingsReload);
        run(&mut app, Command::WindowClose);
    }
    end(&app);
    let (app, restored) = start(&scratch, ON, true);
    assert!(restored);
    assert_eq!(shape(&app.borrow()), [[1, 1]]);
    end(&app);
}

/// The same with a file that cannot be read, which is put aside first.
#[test]
fn a_damaged_file_is_kept_when_the_setting_is_turned_on() {
    let scratch = Scratch::new("turned-on");
    fs::write(scratch.file(), r#"{"version":99}"#).expect("written");
    let (app, _) = start(&scratch, OFF, true);
    assert!(scratch.file().exists());
    {
        let mut app = app.borrow_mut();
        fs::write(scratch.0.join("settings.json"), ON).expect("written");
        run(&mut app, Command::SettingsReload);
        run(&mut app, Command::PaneClose);
        assert!(app.close());
        // Regression: found out as the program ended, this was not said.
        let said = app.take_session_failure().expect("something to say");
        assert!(
            said.starts_with(
                "the old session.json cannot be read; the file is kept as session.rejected.json: "
            ),
            "{said}"
        );
    }
    assert_eq!(scratch.read("session.rejected.json"), r#"{"version":99}"#);
    assert!(!scratch.file().exists());
}

/// Regression: a write that failed as a logoff began was still reported at the
/// end, after the logoff was given up and the file was as it should be.
#[test]
fn a_failure_before_a_cancelled_logoff_is_not_said_at_the_end() {
    let scratch = Scratch::new("cancelled-failure");
    let (app, _) = start(&scratch, ON, true);
    {
        let mut app = app.borrow_mut();
        fs::create_dir(scratch.file()).expect("in the way");
        app.end_of_session(SessionEnd::Asked);
        assert!(app.session.as_ref().expect("a keeper").failure.is_some());
        app.end_of_session(SessionEnd::Stays);
        fs::remove_dir(scratch.file()).expect("removed");
        run(&mut app, Command::PaneClose);
    }
    end(&app);
    assert!(!scratch.file().exists());
}

#[test]
fn a_write_on_the_side_that_works_takes_back_an_earlier_failure() {
    let scratch = Scratch::new("aside-good");
    let mut keeper = Keeper::new(scratch.file(), true);
    keeper.failure = Some("the session was not saved".to_owned());
    keeper.write_aside("two".to_owned(), None);
    keeper.join();
    assert_eq!(keeper.failure, None);
    assert_eq!(scratch.read(FILE_NAME), "two");
}

/// Regression: a window of which no pane could be made stayed on the screen
/// with nothing in it, beside the windows that opened.
#[test]
fn a_window_of_which_no_pane_can_be_made_is_closed() {
    let text = r#"{"version":1,"windows":[
        {"tabs":[{"name":"first","root":{}}]},
        {"tabs":[{"name":"second","root":{}}]}]}"#;
    for (broken, left) in [(0, "second"), (1, "first")] {
        let scratch = Scratch::new(&format!("empty-window-{broken}"));
        fs::write(scratch.file(), text).expect("written");
        fault::PANE.set(Some(broken));
        let (app, found) = start_found(&scratch, ON, true);
        fault::PANE.set(None);
        assert!(found.restored);
        {
            let app = app.borrow();
            assert_eq!(shape(&app), [[1]]);
            // Closed here, and taken away at the next turn of the loop.
            let windows = app.win.iter();
            let closed: Vec<bool> = windows.map(|window| window.closed).collect();
            assert_eq!(closed, [broken == 0, broken == 1]);
            let said = shown(&app);
            assert!(
                said.len() == 1 && said[0].contains(&format!("window {} tab 1", broken + 1)),
                "{said:?}"
            );
            let written = app.session_text().expect("described").expect("open");
            assert!(written.contains(left), "{written}");
        }
        end(&app);
    }
}

/// Fonts and colours are settings: the session does not hold them, a restored
/// pane gets those in force, and a reload that turns the session off or on
/// applies them as any other.
#[test]
fn a_restored_pane_has_the_font_and_the_colours_of_the_settings() {
    const LOOKS: &str = r##""font_family": "Courier New", "colors": {"background": "#102030"}"##;
    let scratch = Scratch::new("looks");
    leave_two_tabs(&scratch);
    let on = format!(r#"{{"restore_session": true, "confirm_close": "never", {LOOKS}}}"#);
    let (app, restored) = start(&scratch, &on, true);
    assert!(restored);
    let background = |app: &App| app.palette().background;
    {
        let mut app = app.borrow_mut();
        assert_eq!(app.font_family(), "Courier New");
        let chosen = background(&app);
        assert_eq!((chosen.r, chosen.g, chosen.b), (0x10, 0x20, 0x30));
        let written = app.session_text().expect("described").expect("open");
        for setting in ["font", "Courier", "background", "#102030"] {
            assert!(!written.contains(setting), "{setting}: {written}");
        }

        let off = r##"{"confirm_close": "never", "colors": {"background": "#203040"}}"##;
        fs::write(scratch.0.join("settings.json"), off).expect("written");
        run(&mut app, Command::SettingsReload);
        app.settle_text_size(Instant::now());
        let other = background(&app);
        assert_eq!((other.r, other.g, other.b), (0x20, 0x30, 0x40));
        assert_ne!(app.font_family(), "Courier New");

        fs::write(scratch.0.join("settings.json"), &on).expect("written");
        run(&mut app, Command::SettingsReload);
        app.settle_text_size(Instant::now());
        assert_eq!(background(&app), chosen);
        assert_eq!(app.font_family(), "Courier New");
        run(&mut app, Command::WindowClose);
    }
    end(&app);
}

#[test]
fn a_damaged_file_gives_the_usual_start_and_says_so() {
    let scratch = Scratch::new("at-start");
    fs::write(scratch.file(), "{ half").expect("written");
    let (app, found) = start_found(&scratch, ON, true);
    assert!(!found.restored);
    let problem = found.problem.expect("a problem");
    assert_eq!(shape(&app.borrow()), [[1]]);
    assert_eq!(shown(&app.borrow()), [problem]);
    run(&mut app.borrow_mut(), Command::WindowClose);
    end(&app);
    assert_eq!(scratch.read("session.rejected.json"), "{ half");
    assert!(scratch.read(FILE_NAME).contains("\"version\": 1"));
}

/// Regression: a session that could not be opened ended the program, at this
/// start and at every later one.
#[test]
fn a_session_that_cannot_be_opened_is_put_aside_for_the_usual_start() {
    let scratch = Scratch::new("cannot");
    leave_two_tabs(&scratch);
    let written = scratch.read(FILE_NAME);
    fault::RESTORE.set(true);
    let (app, found) = start_found(&scratch, ON, true);
    fault::RESTORE.set(false);
    assert!(!found.restored);
    assert_eq!(
        found.problem.as_deref(),
        Some(
            "the session was not restored; the file is kept as session.rejected.json: a window \
             cannot be made"
        )
    );
    assert_eq!(shape(&app.borrow()), [[1]]);
    assert_eq!(scratch.read("session.rejected.json"), written);
    end(&app);
}

#[test]
fn a_session_of_which_no_pane_can_be_made_is_put_aside_too() {
    let scratch = Scratch::new("none");
    fs::write(scratch.file(), one_pane("{}")).expect("written");
    fault::PANE.set(Some(0));
    let (app, found) = start_found(&scratch, ON, true);
    fault::PANE.set(None);
    assert!(!found.restored);
    assert!(found.problem.expect("a problem").ends_with("no console"));
    assert_eq!(shape(&app.borrow()), [[1]]);
    end(&app);
}

#[test]
fn what_opened_of_a_session_stays_and_the_rest_is_said() {
    let scratch = Scratch::new("part");
    leave_two_tabs(&scratch);
    fault::PANE.set(Some(1));
    let (app, found) = start_found(&scratch, ON, true);
    fault::PANE.set(None);
    assert!(found.restored);
    assert_eq!(shape(&app.borrow()), [[1, 1]]);
    assert_eq!(
        shown(&app.borrow()),
        [
            "the session was restored without window 1 tab 2 pane 1, which could not be opened: \
          no console"
        ]
    );
    run(&mut app.borrow_mut(), Command::WindowClose);
    end(&app);
    let (app, _) = start(&scratch, ON, true);
    assert_eq!(shape(&app.borrow()), [[1, 1]]);
    end(&app);
}

#[test]
fn a_pane_whose_program_was_replaced_says_so() {
    let scratch = Scratch::new("replaced");
    let text = r#"{"version":1,"windows":[{"tabs":[{"root":{"split":"row","children":[
        {},
        {"shell":{"program":"C:\\Windows\\System32\\cmd.exe","args":["/c","del x"]}}
    ]}}]}]}"#;
    fs::write(scratch.file(), text).expect("written");
    let (app, restored) = start(&scratch, ON, true);
    assert!(restored);
    assert_eq!(
        shown(&app.borrow()),
        [copied("session.before.json", REPLACED)]
    );
    assert_eq!(scratch.read("session.before.json"), text);
    let written = app
        .borrow()
        .session_text()
        .expect("described")
        .expect("open");
    assert!(!written.contains("del x"), "{written}");
    end(&app);
}

/// Regression: a profile that had been removed from the settings had the whole
/// session rejected.
#[test]
fn a_pane_of_a_removed_profile_gets_the_default_shell() {
    let scratch = Scratch::new("removed-profile");
    let text = r#"{"version":1,"windows":[{"tabs":[{"root":{"split":"row","children":[
        {"name":"kept"},
        {"name":"gone","shell":"removed","cwd":"/home/user"},
        {"name":"there","shell":"old","cwd":"C:\\Windows"}
    ]}}]}]}"#;
    fs::write(scratch.file(), text).expect("written");
    let session = session_of(loaded(&scratch.file()));
    let replaced = [(1, "removed"), (2, "old")].map(|(pane, name)| {
        let said = copied("session.before.json", &removed_profile(name));
        (pane, said)
    });
    assert_eq!(session.replaced, replaced);
    // One copy, however many panes, of the bytes that were read.
    assert_eq!(scratch.read("session.before.json"), text);
    assert_eq!(copies(&scratch), ["session.before.json"]);
    assert!(
        session
            .launches
            .iter()
            .all(|launch| launch.shell == powershell())
    );
    // A folder of a distribution is none for the default shell.
    assert!(matches!(session.launches[1].folder, Folder::Unsaid));
    assert!(matches!(session.launches[2].folder, Folder::OfPane(_)));

    let (app, restored) = start(&scratch, ON, true);
    assert!(restored);
    assert_eq!(shape(&app.borrow()), [[3]]);
    let mut said = shown(&app.borrow());
    said.sort();
    // This was the second restore of the same file.
    assert_eq!(
        said,
        [
            "a copy is kept as session.before-2.json: the session names the profile \"old\", \
             which your settings do not have; the default shell was started instead",
            "a copy is kept as session.before-2.json: the session names the profile \
             \"removed\", which your settings do not have; the default shell was started instead",
        ]
    );
    assert_eq!(scratch.read("session.before-2.json"), text);
    let written = app.borrow().session_text().expect("described");
    let written = written.expect("open");
    assert!(!written.contains("removed"), "{written}");
    assert!(scratch.file().exists());
    assert!(!scratch.0.join("session.rejected.json").exists());
    end(&app);
}

/// `message` of a replaced pane when the copy of the file is `name`.
fn copied(name: &str, message: &str) -> String {
    format!("a copy is kept as {name}: {message}")
}

/// The names of the copies in the folder, in order.
fn copies(scratch: &Scratch) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(&scratch.0)
        .expect("the folder")
        .map(|entry| entry.expect("an entry").file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| name.starts_with(BEFORE) || name.ends_with(".tmp"))
        .collect();
    names.sort();
    names
}

/// A session whose one pane gets the default shell, as the bytes of a file that
/// the program did not write: they are kept as they are.
const GONE: &str = "\u{feff}{ \"version\":1,\r\n\"windows\":[{\"tabs\":[{\"root\":\
                    {\"shell\":\"gone\"}}]}]}\r\n\r\n";

#[test]
fn a_restore_that_replaces_nothing_keeps_no_copy() {
    let scratch = Scratch::new("no-copy");
    fs::write(scratch.file(), one_pane(r#"{"shell":"cmd"}"#)).expect("written");
    assert_eq!(session_of(loaded(&scratch.file())).replaced, []);
    assert_eq!(copies(&scratch), [""; 0]);
}

#[test]
fn a_run_without_a_session_keeps_no_copy() {
    for (name, settings, plain) in [("copy-off", OFF, true), ("copy-command", ON, false)] {
        let scratch = Scratch::new(name);
        fs::write(scratch.file(), GONE).expect("written");
        let (app, restored) = start(&scratch, settings, plain);
        assert!(!restored);
        run(&mut app.borrow_mut(), Command::WindowClose);
        end(&app);
        assert_eq!(copies(&scratch), [""; 0]);
        assert_eq!(scratch.read(FILE_NAME), GONE);
    }
}

/// Regression: a mistyped profile name in the settings cost the saved shell of
/// every pane that had it, at the next save.
#[test]
fn the_copy_outlasts_the_save_that_records_the_default_shell() {
    let scratch = Scratch::new("outlasts");
    fs::write(scratch.file(), GONE).expect("written");
    let (app, restored) = start(&scratch, ON, true);
    assert!(restored);
    run(&mut app.borrow_mut(), Command::WindowClose);
    end(&app);
    assert!(!scratch.read(FILE_NAME).contains("gone"));
    assert_eq!(scratch.read("session.before.json"), GONE);
    assert_eq!(copies(&scratch), ["session.before.json"]);
}

#[test]
fn every_restore_that_replaces_takes_the_next_name_up_to_the_last() {
    let scratch = Scratch::new("copies");
    // Something else has one of the names.
    fs::create_dir(scratch.0.join("session.before-2.json")).expect("a folder");
    fs::write(scratch.file(), GONE).expect("written");
    let said = |scratch: &Scratch| {
        let session = session_of(loaded(&scratch.file()));
        assert_eq!(session.launches.len(), 1);
        session.replaced[0].1.clone()
    };
    let message = removed_profile("gone");
    for number in [1].into_iter().chain(3..=KEPT_NAMES) {
        let name = match number {
            1 => "session.before.json".to_owned(),
            _ => format!("session.before-{number}.json"),
        };
        assert_eq!(said(&scratch), copied(&name, &message));
        assert_eq!(scratch.read(&name), GONE);
    }
    assert_eq!(
        said(&scratch),
        format!(
            "no copy of the session could be kept (20 earlier copies are there already): {message}"
        )
    );
    // Nothing was written over, and no temporary file is left.
    assert_eq!(copies(&scratch).len(), 20);
    assert_eq!(scratch.read("session.before.json"), GONE);
    assert_eq!(scratch.read(FILE_NAME), GONE);
}

#[test]
fn a_copy_that_cannot_be_written_does_not_stop_the_restore() {
    let scratch = Scratch::new("unwritten");
    // A name that leaves no room for that of the file the copy is written to.
    let file = scratch.0.join(format!("{}.json", "s".repeat(246)));
    fs::write(&file, GONE).expect("written");
    let session = session_of(loaded(&file));
    assert_eq!(session.launches.len(), 1);
    let said = &session.replaced[0].1;
    assert!(
        said.starts_with("no copy of the session could be kept ("),
        "{said}"
    );
    assert!(said.ends_with(&removed_profile("gone")), "{said}");
    assert_eq!(copies(&scratch), [""; 0]);
}

/// The name is what the file says, which may be anything.
#[test]
fn a_long_profile_name_is_cut_in_the_message() {
    let said = removed_profile(&format!("a\u{202e}\n{}", "b".repeat(1000)));
    assert!(
        said.contains(&format!("\"a{}…\"", "b".repeat(39))),
        "{said}"
    );
}

/// Three windows: two tabs, the second split; one tab; one tab.
fn three_windows(scratch: &Scratch, settings: &str) -> Rc<RefCell<App>> {
    let (app, _) = start(scratch, settings, true);
    {
        let mut app = app.borrow_mut();
        run(&mut app, Command::TabNew);
        run(&mut app, Command::PaneSplit(t3k_core::model::Side::Right));
        run(&mut app, Command::WindowNew);
        run(&mut app, Command::WindowNew);
        assert_eq!(shape(&app), [vec![1, 2], vec![1], vec![1]]);
    }
    app
}

#[test]
fn the_exit_command_saves_every_window() {
    let scratch = Scratch::new("exit-all");
    let app = three_windows(&scratch, ON);
    let written = {
        let mut app = app.borrow_mut();
        let written = app.session_text().expect("described").expect("open");
        run(&mut app, Command::AppExit);
        assert!(app.workspace.windows().is_empty());
        assert!(app.win.iter().all(|window| window.closed));
        assert_eq!(app.close_question(), None);
        written
    };
    end(&app);
    assert_eq!(scratch.read(FILE_NAME), written);
    let (app, restored) = start(&scratch, ON, true);
    assert!(restored);
    assert_eq!(shape(&app.borrow()), [vec![1, 2], vec![1], vec![1]]);
    end(&app);
}

#[test]
fn the_exit_command_asks_once_for_everything() {
    const ASKING: &str = r#"{"restore_session": true}"#;
    let scratch = Scratch::new("exit-asks");
    leave_two_tabs(&scratch);
    let before = scratch.read(FILE_NAME);
    let (app, _) = start(&scratch, ASKING, true);
    {
        let mut app = app.borrow_mut();
        run(&mut app, Command::WindowNew);
        run(&mut app, Command::WindowNew);
        let asking = |app: &mut App| {
            let mut asked = Vec::new();
            app.in_each_window(|app| {
                if let Some((_, _, about)) = app.close_question() {
                    // As a pane that is wide enough shows it.
                    let question = app.win.closing.question().expect("a question");
                    asked.push((app.win.id, question.text(200).to_owned(), about));
                }
            });
            asked
        };
        let here = app.win.id;
        let mut others = app.workspace.windows().iter().map(|window| window.id);
        let other = others.find(|&id| id != here).expect("another window");
        // A question of another window is not left beside the one about all.
        app.in_window(other, |app| run(app, Command::WindowClose));
        assert_eq!(asking(&mut app).len(), 1);
        run(&mut app, Command::AppExit);
        let asked = asking(&mut app);
        assert_eq!(asked.len(), 1, "{asked:?}");
        let (on, text, about) = &asked[0];
        assert_eq!((*on, about.as_str()), (here, "program"));
        assert!(text.starts_with("Exit and end 5 programs?"), "{text}");
        // Asking again is no yes.
        run(&mut app, Command::AppExit);
        assert_eq!(asking(&mut app), asked);
        assert_eq!(app.workspace.windows().len(), 3);
        // Nor does another window ask beside it.
        app.in_window(other, |app| run(app, Command::AppExit));
        let asked = asking(&mut app);
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert_eq!(asked[0].0, other);

        // What is opened in another window is counted anew.
        run(&mut app, Command::TabNew);
        let again = asking(&mut app);
        assert_eq!(again.len(), 1, "{again:?}");
        assert!(
            again[0].1.starts_with("Exit and end 6 programs?"),
            "{again:?}"
        );

        // Any other answer keeps every window.
        app.in_window(other, |app| {
            assert!(app.question_takes(&key(vk::ESCAPE)));
        });
        assert!(asking(&mut app).is_empty());
        assert_eq!(app.workspace.windows().len(), 3);
    }
    // Nothing was written.
    assert_eq!(scratch.read(FILE_NAME), before);
    end(&app);
}

fn key(vk: u16) -> InputEvent {
    InputEvent::Key(KeyStroke {
        vk,
        count: 1,
        ..KeyStroke::default()
    })
}

#[test]
fn a_yes_to_the_exit_question_ends_everything() {
    let scratch = Scratch::new("exit-yes");
    let app = three_windows(&scratch, r#"{"restore_session": true}"#);
    let written = {
        let mut app = app.borrow_mut();
        let written = app.session_text().expect("described").expect("open");
        run(&mut app, Command::AppExit);
        assert_eq!(app.workspace.windows().len(), 3);
        app.win.closing.presented();
        assert!(app.question_takes(&key(vk::RETURN)));
        assert!(app.workspace.windows().is_empty());
        written
    };
    end(&app);
    assert_eq!(scratch.read(FILE_NAME), written);
}

/// A pane of another window than the one with the question stays, as one of
/// that window would. Takes longer than a program must run for its pane to
/// close by itself.
#[test]
fn a_pane_of_another_window_stays_while_the_exit_question_stands() {
    let scratch = Scratch::new("exit-ended");
    let settings = r#"{"restore_session": true, "close_on_exit": "success"}"#;
    let line = ["/d", "/c", "ping -n 6 127.0.0.1 >nul"];
    let (app, _) = start_running(&scratch, settings, true, &line, Serve::Nobody);
    let written = {
        let mut app = app.borrow_mut();
        run(&mut app, Command::WindowNew);
        run(&mut app, Command::WindowNew);
        let here = app.win.id;
        let mut others = app.workspace.windows().iter().map(|window| window.id);
        let other = others.find(|&id| id != here).expect("another window");
        run(&mut app, Command::AppExit);
        assert!(app.close_question().is_some());
        let id = app.in_window(other, |app| app.focused_pane());
        let id = id.flatten().expect("a pane");
        app.in_window(other, |app| {
            app.slot(id).expect("the pane").pane.launch();
            let pane = &app.slot(id).expect("the pane").pane;
            assert!(pane.wait_finished(Duration::from_secs(60)), "no end");
            let state = pane.state();
            app.show_end(id, state);
        });
        assert!(!app.close_ended(), "the pane went");
        assert_eq!(shape(&app), [[1], [1], [1]]);
        assert!(app.close_question().is_some());

        app.win.closing.presented();
        assert!(app.question_takes(&key(vk::ESCAPE)));
        assert_eq!(app.close_question(), None);
        assert!(!app.close_ended(), "the pane went");
        assert_eq!(shape(&app), [[1], [1], [1]]);

        let written = app.session_text().expect("described").expect("open");
        run(&mut app, Command::AppExit);
        app.win.closing.presented();
        assert!(app.question_takes(&key(vk::RETURN)));
        assert!(app.workspace.windows().is_empty());
        written
    };
    end(&app);
    assert_eq!(scratch.read(FILE_NAME), written);
}

/// With the setting off the command closes everything and writes nothing.
#[test]
fn the_exit_command_without_a_session_only_closes() {
    let scratch = Scratch::new("exit-off");
    leave_two_tabs(&scratch);
    let written = scratch.read(FILE_NAME);
    let app = three_windows(&scratch, OFF);
    {
        let mut app = app.borrow_mut();
        run(&mut app, Command::AppExit);
        assert!(app.workspace.windows().is_empty());
    }
    end(&app);
    assert_eq!(scratch.read(FILE_NAME), written);
}

#[test]
fn with_the_setting_off_the_file_is_neither_opened_nor_touched() {
    let scratch = Scratch::new("off");
    leave_two_tabs(&scratch);
    let written = scratch.read(FILE_NAME);
    let (app, restored) = start(&scratch, OFF, true);
    assert!(!restored);
    {
        let mut app = app.borrow_mut();
        app.stir_session();
        assert_eq!(app.session_tick(Instant::now()), None);
        app.end_of_session(SessionEnd::Asked);
        run(&mut app, Command::WindowClose);
    }
    end(&app);
    assert_eq!(scratch.read(FILE_NAME), written);
}

#[test]
fn the_end_of_the_logon_session_writes_at_once_and_holds_the_file() {
    let scratch = Scratch::new("logoff");
    let (app, _) = start(&scratch, ON, true);
    let written = {
        let mut app = app.borrow_mut();
        run(&mut app, Command::TabNew);
        app.end_of_session(SessionEnd::Asked);
        let written = scratch.read(FILE_NAME);
        assert_eq!(app.session_text(), Ok(Some(written.clone())));
        // What goes as Windows stops the programs stays in the file.
        run(&mut app, Command::TabClose);
        app.end_of_session(SessionEnd::Ends);
        run(&mut app, Command::PaneClose);
        written
    };
    end(&app);
    assert_eq!(scratch.read(FILE_NAME), written);
}

#[test]
fn a_session_that_goes_on_after_all_is_saved_as_before() {
    let scratch = Scratch::new("cancelled");
    let (app, _) = start(&scratch, ON, true);
    {
        let mut app = app.borrow_mut();
        app.end_of_session(SessionEnd::Asked);
        app.end_of_session(SessionEnd::Stays);
        run(&mut app, Command::PaneClose);
    }
    end(&app);
    assert!(!scratch.file().exists());
}

/// Regression: the name was given up before the file was written, so that a
/// program started just then read the old one.
#[test]
fn the_end_writes_the_session_before_it_gives_the_name_up() {
    let scratch = Scratch::new("name");
    let own = crate::platform::pipe::default_name().expect("a name");
    let name = format!("{own}.session-test.{}", std::process::id());
    let (app, _) = start_running(&scratch, ON, true, &["/d", "/k"], Serve::Named(name));
    run(&mut app.borrow_mut(), Command::WindowClose);
    end(&app);
    let app = app.borrow();
    let keeper = app.session.as_ref().expect("a keeper");
    assert_eq!(keeper.written_while_served, Some(true));
}

#[test]
fn the_session_is_written_a_while_after_something_happened() {
    let scratch = Scratch::new("later");
    let (app, _) = start(&scratch, ON, true);
    {
        let mut app = app.borrow_mut();
        let start = Instant::now();
        // Nothing happened: nothing is waited for.
        assert_eq!(app.session_tick(start), None);
        app.stir_session();
        assert_eq!(app.session_tick(start), Some(start + SAVE_AFTER));
        assert!(!scratch.file().exists());
        assert_eq!(app.session_tick(start + SAVE_AFTER), None);
        app.session.as_mut().expect("a keeper").join();
        assert_eq!(app.session_text(), Ok(Some(scratch.read(FILE_NAME))));

        // What is in the file already is not written again.
        fs::remove_file(scratch.file()).expect("removed");
        app.stir_session();
        app.session_tick(start);
        app.session_tick(start + SAVE_AFTER);
        app.session.as_mut().expect("a keeper").join();
        assert!(!scratch.file().exists());
    }
    end(&app);
}

/// Regression: a write that found the one before still running was not tried
/// again until something else happened.
#[test]
fn a_write_that_has_to_wait_sets_its_own_time() {
    let scratch = Scratch::new("waits");
    let (app, _) = start(&scratch, ON, true);
    {
        let mut app = app.borrow_mut();
        let (release, blocked) = mpsc::channel::<()>();
        let writer = thread::spawn(move || blocked.recv().is_ok());
        app.session.as_mut().expect("a keeper").writer = Some(writer);
        let start = Instant::now();
        app.stir_session();
        app.session_tick(start);
        let due = start + SAVE_AFTER;
        assert_eq!(app.session_tick(due), Some(due + SAVE_AFTER));
        release.send(()).expect("released");
        app.session.as_mut().expect("a keeper").join();
        assert_eq!(app.session_tick(due + SAVE_AFTER), None);
        app.session.as_mut().expect("a keeper").join();
        assert!(scratch.file().exists());
    }
    end(&app);
}
