use std::path::PathBuf;

use super::*;
use crate::frame::geometry::{FontUnits, em_pixels};

/// Two windows: tabs, nested splits, names, colours, jump slots, a focus that
/// is not the first pane, a program in place of a shell, lines to run and
/// folders written as inside WSL.
const LAYOUT: &str = r#"{
  "version": 1,
  "windows": [
    {
      "size": { "columns": 160, "rows": 40 },
      "active_tab": 2,
      "tabs": [
        { "name": "project-a", "color": "blue", "root": { "split": "row", "children": [
          { "size": 2, "name": "editor", "shell": "cmd", "cwd": "D:\\work\\project-a" },
          { "size": 1, "split": "column", "children": [
            { "color": "orange", "jump": 1, "focus": true, "shell": "powershell",
              "run": "npm run dev" },
            { "shell": { "program": "C:\\tools\\watch.exe", "args": ["--all", "two words"] } }
          ] }
        ] } },
        { "root": { "split": "row", "children": [
          { "cwd": "\\\\wsl.localhost\\Ubuntu\\home\\user", "shell": "wsl" },
          { "cwd": "/home/user/project-a", "shell": "wsl" },
          { "cwd": "~", "shell": "wsl:Debian" },
          {}
        ] } }
      ]
    },
    {
      "maximized": true,
      "size": { "columns": 100, "rows": 30 },
      "tabs": [ { "root": { "jump": 2, "run": "git status" } } ]
    }
  ]
}"#;

fn settings() -> Settings {
    Settings::default()
}

fn layout_of(text: &str) -> Layout {
    layout::parse(text.as_bytes(), &settings()).expect("a layout")
}

fn default_shell() -> ShellCommand {
    super::super::default_shell(std::path::Path::new(r"C:\Windows\System32"))
}

fn resolve(shell: &ShellRef) -> Result<ShellCommand, ResolveError> {
    settings().resolve(shell, |program| {
        (program != "pwsh.exe").then(|| match program {
            "powershell.exe" => default_shell().program,
            _ => PathBuf::from(r"C:\Windows\System32").join(program),
        })
    })
}

fn launched(layout: &Layout) -> Result<Vec<PaneLaunch>, Failure> {
    launches(layout, &PaneLaunch::shell(default_shell()), resolve)
}

/// A stand-in for the application, whose window number `fails_at` cannot be
/// made.
#[derive(Default)]
struct Fake {
    workspace: Workspace,
    fails_at: Option<usize>,
    made: Vec<WindowId>,
    released: Vec<WindowId>,
}

impl Maker for Fake {
    type Made = WindowId;

    fn workspace(&mut self) -> &mut Workspace {
        &mut self.workspace
    }

    fn make(&mut self, at: usize, id: WindowId) -> Result<WindowId, String> {
        if self.fails_at == Some(at) {
            return Err("no more windows".to_owned());
        }
        self.made.push(id);
        Ok(id)
    }

    fn release(&mut self, made: WindowId) {
        self.released.push(made);
    }
}

fn four_windows() -> Layout {
    let window = r#"{"tabs":[{"root":{}}]}"#;
    layout_of(&format!(
        r#"{{"version":1,"windows":[{window},{window},{window},{window}]}}"#
    ))
}

fn window_id(number: u32) -> WindowId {
    WindowId::new(number).expect("not zero")
}

#[test]
fn a_window_that_cannot_be_made_leaves_nothing_of_the_layout() {
    let layout = four_windows();
    let mut fake = Fake {
        fails_at: Some(2),
        ..Fake::default()
    };
    let refused = open_all(&mut fake, &layout, |_, _| Ok(())).expect_err("the third window");
    assert_eq!(refused.code, ErrorCode::Internal);
    assert!(
        refused.message.contains("no more windows"),
        "{}",
        refused.message
    );
    assert_eq!(fake.made, [window_id(1), window_id(2)]);
    assert_eq!(fake.released, fake.made);
    assert!(fake.workspace.windows().is_empty());
    assert_eq!(fake.workspace.pane_count(), 0);
    // Not even identifiers were used up.
    assert_eq!(fake.workspace.next_window_id(), Some(window_id(1)));

    fake.fails_at = None;
    let (opening, made) = open_all(&mut fake, &layout, |_, _| Ok(())).expect("all four");
    assert_eq!(made.len(), 4);
    assert_eq!(fake.workspace.windows().len(), 4);
    assert!(opening.warnings.is_empty());
}

#[test]
fn a_jump_slot_that_is_taken_stays_and_is_told() {
    let layout = layout_of(r#"{"version":1,"windows":[{"tabs":[{"root":{"jump":1}}]}]}"#);
    let mut fake = Fake::default();
    open_all(&mut fake, &layout, |_, _| Ok(())).expect("opens");
    let (opening, _) = open_all(&mut fake, &layout, |_, _| Ok(())).expect("opens again");
    let Answer::Opened { warnings, .. } = Answer::opened(&opening) else {
        panic!("not the answer of an opening");
    };
    assert_eq!(warnings, ["jump slot 1 stays with p1; p2 does not get it"]);
}

#[test]
fn nothing_is_made_of_a_layout_that_is_not_taken() {
    let layout = four_windows();
    let mut fake = Fake::default();
    let refused = failure(ErrorCode::NoRoom, "no", Vec::new());
    let result = open_all(&mut fake, &layout, |_, _| Err(refused.clone()));
    assert_eq!(result.map(|_| ()), Err(refused));
    assert!(fake.made.is_empty());
    assert!(fake.workspace.windows().is_empty());
}

#[test]
fn a_layout_past_the_limit_of_panes_opens_nothing() {
    let pane = "{}";
    let tab = format!(
        r#"{{"root":{{"split":"row","children":[{}]}}}}"#,
        vec![pane; 50].join(",")
    );
    let text = format!(
        r#"{{"version":1,"windows":[{{"tabs":[{}]}}]}}"#,
        vec![tab; 5].join(",")
    );
    let mut fake = Fake::default();
    let layout = layout_of(&text);
    let first = open_all(&mut fake, &layout, |_, _| Ok(())).expect("250 panes");
    drop(first);
    let refused = open_all(&mut fake, &layout, |_, _| Ok(())).expect_err("500 panes");
    assert_eq!(refused.code, ErrorCode::Limit);
    assert_eq!(fake.workspace.pane_count(), 250);
    assert_eq!(fake.made.len(), 1);
}

#[test]
fn every_pane_that_cannot_be_started_is_named_with_its_place() {
    // The distribution of the command is not that of the folder; `wsl.com` is
    // read as WSL and is not the program that takes a folder of it.
    let layout = layout_of(
        r#"{"version":1,"windows":[{"tabs":[{"root":{}},{"root":{"split":"row","children":[
            {"shell":{"program":"C:\\Windows\\System32\\wsl.exe","args":["-d","Debian"]},
             "cwd":"\\\\wsl.localhost\\Ubuntu\\home"},
            {"split":"column","children":[{"shell":"pwsh"},
             {"shell":{"program":"C:\\tools\\wsl.com","args":[]},"cwd":"~"}]}
        ]}}]}]}"#,
    );
    let refused = launched(&layout).expect_err("three panes");
    assert_eq!(refused.code, ErrorCode::BadLayout);
    let places: Vec<&str> = refused.problems.iter().map(|p| p.at.as_str()).collect();
    assert_eq!(
        places,
        [
            "windows[0].tabs[1].root.children[0].cwd",
            "windows[0].tabs[1].root.children[1].children[0].shell",
            "windows[0].tabs[1].root.children[1].children[1].cwd",
        ]
    );
    let texts: Vec<&str> = refused.problems.iter().map(|p| p.text.as_str()).collect();
    assert!(texts[0].contains("Debian"), "{texts:?}");
    assert!(texts[1].contains("pwsh"), "{texts:?}");
    assert!(texts[2].contains("is not wsl.exe"), "{texts:?}");

    // A folder written as inside WSL is for a WSL shell: the reader says so.
    let cmd = br#"{"version":1,"windows":[{"tabs":[{"root":{"shell":"cmd","cwd":"~"}}]}]}"#;
    let problems = layout::parse(cmd, &settings()).expect_err("not a folder of cmd");
    assert_eq!(problems[0].at, "windows[0].tabs[0].root.cwd");

    let inside = layout_of(
        r#"{"version":1,"windows":[{"tabs":[{"root":{"split":"row","children":[
            {"shell":"wsl","cwd":"~"},{"shell":"wsl:Debian","cwd":"/home/user/project-a"}
        ]}}]}]}"#,
    );
    let starts = launched(&inside).expect("a WSL shell takes them");
    let told: Vec<StartDirectory> = starts.iter().map(start_of).collect();
    assert_eq!(
        told,
        [
            StartDirectory::Linux("~".to_owned()),
            StartDirectory::Linux("/home/user/project-a".to_owned()),
        ]
    );

    let only_shell = layout_of(r#"{"version":1,"windows":[{"tabs":[{"root":{"shell":"pwsh"}}]}]}"#);
    let refused = launched(&only_shell).expect_err("no such program");
    assert_eq!(refused.code, ErrorCode::UnknownShell);
    assert_eq!(refused.problems.len(), 1);
}

#[test]
fn a_pane_of_a_layout_is_told_the_folder_of_the_file_or_none() {
    let layout = layout_of(
        r#"{"version":1,"windows":[{"tabs":[{"root":{"split":"row","children":[
            {"cwd":"D:\\work\\project-a"},{},{"shell":"wsl"}
        ]}}]}]}"#,
    );
    let starts = launched(&layout).expect("every pane");
    let folders: Vec<&Folder> = starts.iter().map(|launch| &launch.folder).collect();
    let asked = Folder::Asked(r"D:\work\project-a".to_owned());
    // Not that of the pane beside it, nor where `open` was typed.
    assert_eq!(folders, [&asked, &Folder::Unsaid, &Folder::Unsaid]);
}

#[test]
fn only_so_many_problems_are_listed() {
    let problem = Problem {
        at: "a".to_owned(),
        text: "b".to_owned(),
    };
    let refused = not_opened(ErrorCode::BadLayout, "why", vec![problem; 130]);
    assert_eq!(refused.problems.len(), MAX_PROBLEMS + 1);
    assert_eq!(refused.problems[MAX_PROBLEMS].text, "and 30 more");
}

/// The model and the facts of its panes, as the application keeps them after
/// `layout` was opened.
fn opened(layout: &Layout) -> (Workspace, BTreeMap<PaneId, PaneFacts>) {
    let starts = launched(layout).expect("every pane");
    let mut fake = Fake::default();
    let (opening, _) = open_all(&mut fake, layout, |_, _| Ok(())).expect("opens");
    let panes = opening
        .windows
        .iter()
        .flat_map(|window| &window.tabs)
        .flat_map(|tab| &tab.panes);
    let facts = panes
        .zip(&starts)
        .map(|(&(pane, spec), launch)| {
            // What is started in a pane is what the layout says there.
            assert_eq!(launch.run, spec.run);
            let asked = spec.cwd.clone().map_or(Folder::Unsaid, Folder::Asked);
            assert_eq!(launch.folder, asked);
            let (facts, warning) = pane_facts(launch, None, &default_shell(), &settings());
            assert_eq!(warning, None);
            (pane, facts)
        })
        .collect();
    (fake.workspace, facts)
}

#[test]
fn what_is_saved_opens_to_the_same_again() {
    let layout = layout_of(LAYOUT);
    let (workspace, panes) = opened(&layout);
    let windows = |id: WindowId| {
        let spec = &layout.windows[usize::try_from(id.get()).expect("small") - 1];
        WindowFacts {
            size: spec.size,
            maximized: spec.maximized,
        }
    };
    let saved = describe(&workspace, None, &windows, &panes).expect("described");
    let text = layout::write(&saved, &settings()).expect("written");
    assert_eq!(layout_of(&text), layout, "{text}");
}

#[test]
fn a_save_is_of_one_window_or_of_all() {
    let layout = layout_of(LAYOUT);
    let (workspace, panes) = opened(&layout);
    let facts = |_| WindowFacts::default();
    let windows = |window| {
        describe(&workspace, window, &facts, &panes)
            .map(|layout| layout.windows)
            .map_err(|refused| refused.code)
    };
    assert_eq!(windows(None).map(|all| all.len()), Ok(2));
    let second = windows(Some(window_id(2))).expect("the second");
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].tabs.len(), 1);
    assert_eq!(windows(Some(window_id(9))), Err(ErrorCode::NoSuchWindow));
}

fn inside(distro: &str, path: &str) -> Directory {
    Directory::Wsl {
        distro: distro.to_owned(),
        path: path.to_owned(),
    }
}

/// A pane of the built-in profile `name` that was told `folder`.
fn pane_of(name: &str, folder: Folder) -> PaneLaunch {
    PaneLaunch {
        profile: Some(name.to_owned()),
        folder,
        ..PaneLaunch::shell(resolve(&ShellRef::Profile(name.to_owned())).expect(name))
    }
}

/// The folder a layout says of the pane, and whether a warning comes with it.
/// What is written has to open.
fn saved(launch: &PaneLaunch, current: Option<Directory>) -> (Option<String>, bool) {
    let (facts, warning) = pane_facts(launch, current.as_ref(), &default_shell(), &settings());
    if let Some(cwd) = &facts.cwd {
        let spec = PaneSpec {
            shell: facts.shell.clone(),
            cwd: Some(cwd.clone()),
            ..PaneSpec::default()
        };
        let own = PaneLaunch::shell(default_shell());
        pane_launch(&spec, &own, resolve, None).expect(cwd);
    }
    (facts.cwd, warning.is_some())
}

fn written(folder: &str) -> (Option<String>, bool) {
    (Some(folder.to_owned()), false)
}

#[test]
fn a_wsl_pane_is_saved_with_a_folder_that_opens_in_its_distribution() {
    let told_nothing = pane_of("wsl", Folder::Unsaid);
    let home = || inside("Ubuntu", "/home/user");
    let network = r"\\wsl.localhost\Ubuntu\home\user";

    // The distribution is the default one, or the one the command names.
    assert_eq!(saved(&told_nothing, Some(home())), written("/home/user"));
    let named = pane_of("wsl:Ubuntu", Folder::Unsaid);
    assert_eq!(saved(&named, Some(home())), written("/home/user"));
    for folder in ["~", "/home/user"] {
        let asked = pane_of("wsl", Folder::Asked(folder.to_owned()));
        assert_eq!(saved(&asked, None), written(folder));
        assert_eq!(saved(&asked, Some(home())), written("/home/user"));
        let carried = pane_of("wsl", Folder::OfPaneInWsl(folder.to_owned()));
        assert_eq!(saved(&carried, None), written(folder));
        // Gone to a drive, it keeps the form it was followed in.
        let drive = inside("Ubuntu", "/mnt/d/project-a");
        assert_eq!(saved(&carried, Some(drive)), written("/mnt/d/project-a"));
    }

    // Told a folder of a distribution by name, which need not be the default.
    let asked = pane_of("wsl", Folder::Asked(network.to_owned()));
    assert_eq!(saved(&asked, None), written(network));
    assert_eq!(saved(&asked, Some(home())), written(network));
    let followed = pane_of("wsl", Folder::OfPane(home()));
    assert_eq!(saved(&followed, None), written(network));
    let named = pane_of("wsl:Ubuntu", Folder::OfPane(home()));
    assert_eq!(saved(&named, None), written("/home/user"));

    // A folder on a drive stays one, unless one inside WSL was asked for.
    let mounted = || inside("Ubuntu", "/mnt/d/work");
    assert_eq!(saved(&told_nothing, Some(mounted())), written(r"D:\work"));
    let asked = pane_of("wsl", Folder::Asked("/mnt/d/work".to_owned()));
    assert_eq!(saved(&asked, Some(mounted())), written("/mnt/d/work"));
    let drive = pane_of("wsl", Folder::Asked(r"D:\work".to_owned()));
    assert_eq!(saved(&drive, None), written(r"D:\work"));

    // The reader takes a folder of any distribution for a WSL shell; a shell
    // that names another one could not be opened in it, so it is left out.
    let other = pane_of("wsl:Debian", Folder::Unsaid);
    let debian = Some(&ShellRef::Profile("wsl:Debian".to_owned()));
    assert_eq!(
        layout::check_written_cwd(network, debian, &settings()),
        Ok(())
    );
    assert_eq!(saved(&other, Some(home())), (None, true));
}

#[test]
fn a_pane_is_saved_with_the_folder_it_is_in_now() {
    let launch = PaneLaunch {
        folder: Folder::Asked(r"C:\start".to_owned()),
        ..PaneLaunch::shell(default_shell())
    };
    // Where a command was typed is not told to a shell that names its own.
    let own = PaneLaunch {
        shell: ShellCommand::new(r"C:\x\pwsh.exe", ["-wd", r"C:\old"]),
        folder: Folder::TypedIn(r"C:\typed".to_owned()),
        ..PaneLaunch::shell(default_shell())
    };
    assert_eq!(saved(&own, None), (None, false));
    let facts = |launch: &PaneLaunch, current: Option<Directory>| {
        let (facts, warning) = pane_facts(launch, current.as_ref(), &default_shell(), &settings());
        (facts.cwd, warning)
    };
    assert_eq!(facts(&launch, None), (Some(r"C:\start".to_owned()), None));
    let here = Directory::Windows(r"C:\work\project-a".into());
    assert_eq!(
        facts(&launch, Some(here)),
        (Some(r"C:\work\project-a".to_owned()), None)
    );
    let wsl = |path: &str| inside("Ubuntu", path);
    assert_eq!(
        facts(&launch, Some(wsl("/home/user"))),
        (Some(r"\\wsl.localhost\Ubuntu\home\user".to_owned()), None)
    );
    assert_eq!(
        facts(&launch, Some(wsl("/mnt/d/work"))),
        (Some(r"D:\work".to_owned()), None)
    );

    // The command prompt cannot start in a network folder, so none is saved.
    let cmd = PaneLaunch {
        profile: Some("cmd".to_owned()),
        ..PaneLaunch::shell(resolve(&ShellRef::Profile("cmd".to_owned())).expect("cmd"))
    };
    let (cwd, warning) = facts(&cmd, Some(wsl("/home/user")));
    assert_eq!(cwd, None);
    assert!(
        warning.is_some_and(|w| w.contains(r"\home\user")),
        "a warning"
    );
}

#[test]
fn a_shell_is_saved_as_it_was_asked_for() {
    let written = |launch: &PaneLaunch| written_shell(launch, &default_shell(), &settings());
    let cmd = resolve(&ShellRef::Profile("cmd".to_owned())).expect("cmd");
    assert_eq!(written(&PaneLaunch::shell(default_shell())), None);
    let asked = PaneLaunch {
        profile: Some("cmd".to_owned()),
        ..PaneLaunch::shell(cmd.clone())
    };
    assert_eq!(written(&asked), Some(ShellRef::Profile("cmd".to_owned())));
    // A profile that the settings no longer have is written out.
    let gone = PaneLaunch {
        profile: Some("project-a".to_owned()),
        ..PaneLaunch::shell(cmd.clone())
    };
    assert_eq!(written(&gone), Some(ShellRef::Command(cmd.clone())));
    let program = PaneLaunch {
        program: true,
        ..PaneLaunch::shell(default_shell())
    };
    assert_eq!(written(&program), Some(ShellRef::Command(default_shell())));
    assert_eq!(
        written(&PaneLaunch::shell(cmd.clone())),
        Some(ShellRef::Command(cmd))
    );
}

fn units() -> FontUnits {
    FontUnits {
        units_per_em: 2048,
        advance: 1200,
        ascent: 1900,
        descent: 480,
        line_gap: 0,
        underline_position: -200,
        underline_thickness: 100,
        strikeout_position: 600,
        strikeout_thickness: 100,
    }
}

fn measure() -> Measure {
    Measure {
        cell: CellMetrics::new(units(), em_pixels(11.0, 96), 96),
        dpi: 96,
        options: ChromeOptions::default(),
    }
}

#[test]
fn a_size_in_cells_is_the_room_below_the_tab_bar() {
    let measure = measure();
    let layout = layout_of(LAYOUT);
    let room = (4000, 3000);
    let screen = screen(room);
    let default = (120, 30);
    let window = &layout.windows[0];
    let extent = measure.extent(window, default, screen);
    assert_eq!(extent.shown, extent.normal);
    assert!(measure.bar(room, 2) > 0);
    assert_eq!(
        extent.normal,
        (
            160 * measure.cell.width,
            40 * measure.cell.height + measure.bar(room, 2)
        )
    );
    assert_eq!(Some(measure.cells(extent.normal, 2)), window.size);
    assert_eq!(measure.client((160, 40), 2, room), extent.normal);

    // Never larger than the screen has room for.
    let small = measure.extent(window, default, self::screen((900, 500)));
    assert_eq!(small.normal, (900, 500));

    // A maximized one opens with what such a window gets, which is more than
    // the room for one with a frame, and keeps its own size for later.
    let maximized = measure.extent(&layout.windows[1], default, screen);
    assert!(maximized.maximized);
    assert_eq!(maximized.shown, screen.full);
    let below = 30 * measure.cell.height;
    assert_eq!(
        maximized.normal,
        (100 * measure.cell.width, below + measure.bar(room, 1))
    );

    // Without a size, the one a new window has.
    let plain = layout_of(r#"{"version":1,"windows":[{"tabs":[{"root":{}}]}]}"#);
    let extent = measure.extent(&plain.windows[0], default, screen);
    assert_eq!(measure.cells(extent.normal, 1).columns, 120);
    assert_eq!(measure.cells(extent.normal, 1).rows, 30);

    // What a layout cannot say is brought to what it can.
    let tiny = measure.cells((1, 1), 1);
    assert_eq!((tiny.columns, tiny.rows), (20, 5));
}

#[test]
fn panes_that_do_not_fit_open_nothing() {
    let measure = measure();
    let tab = r#"{"root":{"split":"row","children":[{},{},{},{}]}}"#;
    let text = format!(
        r#"{{"version":1,"windows":[{{"tabs":[{{"root":{{}}}}]}},
            {{"size":{{"columns":30,"rows":10}},"tabs":[{tab}]}}]}}"#
    );
    let layout = layout_of(&text);
    let extents: Vec<Extent> = layout
        .windows
        .iter()
        .map(|window| measure.extent(window, (120, 30), screen((4000, 3000))))
        .collect();
    let mut fake = Fake::default();
    let refused = open_all(&mut fake, &layout, |next, opening| {
        check_room(next, opening, &extents, measure)
    })
    .expect_err("four panes in thirty columns");
    assert_eq!(refused.code, ErrorCode::NoRoom);
    assert_eq!(refused.problems.len(), 1);
    assert_eq!(refused.problems[0].at, "windows[1].tabs[0]");
    assert!(fake.made.is_empty());
    assert!(fake.workspace.windows().is_empty());
}

#[test]
fn a_saved_size_is_one_the_panes_fit_into() {
    let size = |columns, rows| CellSize { columns, rows };
    let fits = |size: CellSize| (size.columns >= 45, size.rows >= 5);
    let all = size(*COLUMNS.end(), *ROWS.end());
    let larger = grown(size(30, 24), all, fits);
    assert!(larger.columns >= 45 && larger.columns < 50, "{larger:?}");
    assert_eq!(larger.rows, 24);
    assert_eq!(grown(size(80, 24), all, fits), size(80, 24));
    // Not past the most.
    let never = grown(size(80, 24), size(100, 30), |_| (false, false));
    assert_eq!(never, size(100, 30));
}

/// A screen with `room`, and the borders a maximized window has off it.
fn screen(room: (u32, u32)) -> Screen {
    Screen {
        room,
        full: (room.0 + 16, room.1 + 16),
    }
}

/// A window of `panes` panes side by side, and what `saved_facts` asks of it.
struct Row {
    workspace: Workspace,
    text: String,
}

impl Row {
    fn new(panes: usize) -> Self {
        let children = vec!["{}"; panes].join(",");
        let text = format!(r#"{{"split":"row","children":[{children}]}}"#);
        let mut workspace = Workspace::default();
        let layout = layout_of(&format!(
            r#"{{"version":1,"windows":[{{"tabs":[{{"root":{text}}}]}}]}}"#
        ));
        workspace.open_layout(&layout).expect("opened");
        Self { workspace, text }
    }

    fn fits(&self, measure: Measure, client: (u32, u32)) -> (bool, bool) {
        let tabs = &self.workspace.windows()[0].tabs;
        let geometry = measure.geometry(client);
        tabs_room(&self.workspace, tabs, &geometry, &mut Solved::default())
    }

    /// What a layout says of the window when it has the client area `client`.
    fn saved(&self, screen: Screen, client: (u32, u32), maximized: bool) -> (WindowFacts, bool) {
        let measure = measure();
        let own = own_size(measure, client, None, 1);
        saved_facts(measure, screen, own, 1, maximized, |client| {
            self.fits(measure, client)
        })
    }

    /// Whether `open` takes the window that is written as `facts` on `screen`.
    fn opens(&self, screen: Screen, facts: WindowFacts) -> bool {
        let size = facts.size.expect("a size");
        let layout = layout_of(&format!(
            r#"{{"version":1,"windows":[{{"size":{{"columns":{},"rows":{}}},"maximized":{},
                "tabs":[{{"root":{}}}]}}]}}"#,
            size.columns, size.rows, facts.maximized, self.text
        ));
        let measure = measure();
        let extents = [measure.extent(&layout.windows[0], (120, 30), screen)];
        let mut fake = Fake::default();
        open_all(&mut fake, &layout, |next, opening| {
            check_room(next, opening, &extents, measure)
        })
        .is_ok()
    }

    /// The narrowest client area of this height that the panes fit into.
    fn narrowest(&self, height: u32) -> u32 {
        (1..100_000)
            .find(|&width| self.fits(measure(), (width, height)) == (true, true))
            .expect("a width")
    }
}

#[test]
fn a_window_too_small_for_its_panes_is_saved_as_one_they_fit_into() {
    let row = Row::new(8);
    let screen = screen((4000, 3000));
    let small = (100, 100);
    assert_ne!(row.fits(measure(), small), (true, true));
    let (facts, opens) = row.saved(screen, small, false);
    assert!(opens && !facts.maximized);
    assert!(facts.size.expect("a size").columns >= 80, "{facts:?}");
    assert!(row.opens(screen, facts), "{facts:?}");
}

#[test]
fn a_window_stretched_past_the_screen_is_saved_as_it_would_open() {
    let measure = measure();
    let row = Row::new(2);
    let screen = screen((1000, 800));
    let (facts, opens) = row.saved(screen, (6000, 2000), false);
    assert!(opens && !facts.maximized);
    assert_eq!(facts.size, Some(measure.cells(screen.room, 1)));
    assert!(row.opens(screen, facts));
}

#[test]
fn panes_that_need_the_borders_of_a_maximized_window_are_not_refused() {
    let row = Row::new(12);
    let height = 800;
    let width = row.narrowest(height);
    // Such a window holds them, one with a frame on the same screen does not.
    let screen = Screen {
        room: (width - 1, height - 16),
        full: (width + 15, height),
    };
    assert_ne!(row.fits(measure(), screen.room), (true, true));
    // As it is, and stretched over two monitors without being maximized.
    for (client, maximized) in [(screen.full, true), ((width * 2, height), false)] {
        let (facts, opens) = row.saved(screen, client, maximized);
        assert!(opens && facts.maximized, "{facts:?}");
        assert!(row.opens(screen, facts), "{facts:?}");
    }
}

#[test]
fn what_is_said_to_open_does_open() {
    let row = Row::new(5);
    let narrowest = row.narrowest(600);
    for room in narrowest - 40..narrowest + 40 {
        let screen = screen((room, 600));
        for (client, maximized) in [
            ((300, 200), false),
            ((5000, 600), false),
            ((700, 400), true),
        ] {
            let (facts, opens) = row.saved(screen, client, maximized);
            assert_eq!(
                opens,
                row.opens(screen, facts),
                "{room} {client:?} {facts:?}"
            );
            assert_eq!(opens, screen.full.0 >= narrowest, "{room} {client:?}");
            // Only a window that needs the whole screen is said to be maximized.
            if opens && !maximized {
                assert_eq!(
                    facts.maximized,
                    screen.room.0 < narrowest,
                    "{room} {client:?} {facts:?}"
                );
            }
        }
    }
}

#[test]
fn the_size_before_a_window_was_maximized_is_counted_in_the_cells_of_then() {
    let normal = measure();
    let cell = CellMetrics::new(units(), em_pixels(11.0, 192), 192);
    let doubled = Measure {
        cell,
        dpi: 192,
        ..normal
    };
    let size = normal.client((100, 30), 1, (4000, 3000));
    let restored = Restored {
        size,
        cell: normal.cell,
        dpi: normal.dpi,
    };
    let cells = own_size(doubled, (3840, 2000), Some(restored), 1);
    assert_eq!((cells.columns, cells.rows), (100, 30));
    // In pixels, at the DPI of now, it would be about half.
    let pixels = own_size(doubled, size, None, 1);
    assert!(pixels.columns < 60 && pixels.rows < 20, "{pixels:?}");
}
