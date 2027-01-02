use std::time::Duration;

use alacritty_terminal::vte::ansi::Rgb;
use serde_json::Value;

use super::read::{MAX_SHORTCUTS, migrate};
use super::*;
use crate::json::{MAX_PROBLEMS, disturbs};
use crate::keys::{self, Bindings, Mods};
use crate::model::Tint;
use crate::{COLOR_NAMES, Palette};

/// A file as version 1 wrote it, with every key used. It stays as it is: later
/// versions have to read it through their migrations.
const VERSION_1: &str = r#"{
  "version": 1,
  "shell": { "program": "C:\\Windows\\System32\\cmd.exe", "args": ["/d"] },
  "scrollback": 12000,
  "tab_bar": "auto",
  "pane_header": "never",
  "menu_bar": false,
  "confirm_close": "never",
  "shortcuts": {
    "tab.new": ["Ctrl+Shift+T"],
    "pane.jump:1": ["Alt+1", "Ctrl+Shift+F1"],
    "pane.zoom": [],
    "pane.color:#336699": ["F9"],
    "tab.color:#ABCDEF": ["Ctrl+Shift+F5"],
    "pane.grid:6x5": ["Ctrl+Shift+F6"],
    "pane.grid:2x2": ["Ctrl+Shift+F7"]
  }
}"#;

fn chord(text: &str) -> Chord {
    match Chord::parse(text) {
        Ok(chord) => chord,
        Err(error) => panic!("{text:?}: {error}"),
    }
}

fn chords(settings: &Settings, command: Command) -> Vec<String> {
    Bindings::new(&settings.shortcuts)
        .chords(command)
        .iter()
        .map(ToString::to_string)
        .collect()
}

/// The problems as they would be shown.
fn shown(problems: &[Problem]) -> Vec<String> {
    problems.iter().map(ToString::to_string).collect()
}

fn clean_load(text: &str) -> Settings {
    let (settings, problems) = load(text.as_bytes());
    assert_eq!(shown(&problems), Vec::<String>::new(), "{text}");
    settings
}

/// The file is not taken at all; the one problem is returned.
fn refused(bytes: &[u8]) -> Problem {
    let (settings, mut problems) = load(bytes);
    assert_eq!(settings, Settings::default());
    assert_eq!(problems.len(), 1, "{problems:?}");
    let problem = problems.remove(0);
    assert!(problem.whole_file, "{problem}");
    problem
}

#[test]
fn the_defaults_are_the_documented_ones() {
    let settings = Settings::default();
    assert_eq!(settings.version, VERSION);
    assert_eq!(settings.shell, None);
    assert!(settings.profiles.is_empty());
    assert_eq!(settings.scrollback, 5000);
    assert_eq!(settings.tab_bar, TabBar::Always);
    assert_eq!(settings.pane_header, PaneHeader::Auto);
    assert!(settings.menu_bar);
    assert!(settings.shell_integration);
    assert_eq!(settings.confirm_close, ConfirmClose::Alive);
    assert_eq!(settings.close_on_exit, CloseOnExit::Never);
    assert!(settings.shortcuts.is_empty());
}

#[test]
fn an_empty_object_gives_the_defaults() {
    assert_eq!(clean_load("{}"), Settings::default());
}

#[test]
fn a_file_of_version_1_is_read() {
    let settings = clean_load(VERSION_1);
    assert_eq!(settings.version, VERSION);
    assert_eq!(
        settings.shell,
        Some(ShellRef::Command(ShellCommand::new(
            r"C:\Windows\System32\cmd.exe",
            ["/d"]
        )))
    );
    assert_eq!(settings.scrollback, 12000);
    assert_eq!(settings.tab_bar, TabBar::Auto);
    assert_eq!(settings.pane_header, PaneHeader::Never);
    assert!(!settings.menu_bar);
    assert_eq!(settings.confirm_close, ConfirmClose::Never);
    assert_eq!(chords(&settings, Command::TabNew), ["Ctrl+Shift+T"]);
    assert_eq!(
        chords(&settings, Command::PaneJump(1)),
        ["Alt+1", "Ctrl+Shift+F1"]
    );
    assert_eq!(chords(&settings, Command::PaneZoom), Vec::<String>::new());
    assert_eq!(
        chords(
            &settings,
            Command::PaneColor(Some(Tint::Custom(0x33, 0x66, 0x99)))
        ),
        ["F9"]
    );
    let grid = Command::PaneGrid {
        columns: 6,
        rows: 5,
    };
    assert_eq!(chords(&settings, grid), ["Ctrl+Shift+F6"]);
    // What the file does not name keeps its default.
    assert_eq!(chords(&settings, Command::PaneClose), ["Ctrl+Shift+W"]);
}

#[test]
fn migrating_the_newest_version_changes_nothing() {
    let Ok(Value::Object(mut settings)) = serde_json::from_str(VERSION_1) else {
        panic!("the fixture is an object");
    };
    let before = settings.clone();
    for from in [0, 1, VERSION, u32::MAX] {
        migrate(&mut settings, from);
        assert_eq!(settings, before, "{from}");
    }
}

/// A user who once opened the settings must get the defaults of later
/// versions: the file that is created binds no shortcut.
#[test]
fn the_created_file_holds_the_basic_values_and_no_shortcut() {
    let file = default_file();
    assert_eq!(clean_load(&file), Settings::default());
    let value: Value = serde_json::from_str(&file).expect("JSON");
    let keys: Vec<&str> = value
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    let mut wanted = ["version", "shell", "profiles", "scrollback", "tab_bar"];
    wanted.sort_unstable();
    let mut keys = keys;
    keys.sort_unstable();
    assert_eq!(keys, wanted);
}

/// The end of a program that ran long enough and left nothing waiting.
fn clean(state: &PaneState) -> Ending<'_> {
    Ending {
        state,
        ran_for: Some(Duration::from_secs(60)),
        copying: false,
        asked: false,
    }
}

#[test]
fn a_pane_closes_by_itself_only_after_a_clean_end_and_when_asked_to() {
    let asked = clean_load(r#"{"close_on_exit": "success"}"#).close_on_exit;
    assert_eq!(asked, CloseOnExit::Success);
    let done = PaneState::Exited(Some(0));
    assert!(asked.closes(&clean(&done)));
    for state in [
        PaneState::Exited(Some(1)),
        PaneState::Exited(Some(3)),
        PaneState::Exited(Some(-1)),
        PaneState::Exited(None),
        PaneState::Dead("cannot start".to_owned()),
        PaneState::Starting,
        PaneState::Running,
    ] {
        assert!(!asked.closes(&clean(&state)), "{state:?}");
    }
    let never = clean_load(r#"{"close_on_exit": "never"}"#).close_on_exit;
    assert!(!never.closes(&clean(&done)));
    let (settings, problems) = load(br#"{"close_on_exit": "always"}"#);
    assert_eq!(settings.close_on_exit, CloseOnExit::Never);
    assert_eq!(
        shown(&problems),
        ["close_on_exit: expected \"never\" or \"success\"; using \"never\""]
    );
}

#[test]
fn a_program_that_ends_at_once_leaves_its_pane() {
    let done = PaneState::Exited(Some(0));
    let ran = |ran_for| Ending {
        ran_for,
        ..clean(&done)
    };
    let closes = |end| CloseOnExit::Success.closes(&end);
    assert!(!closes(ran(None)));
    assert!(!closes(ran(Some(Duration::ZERO))));
    assert!(!closes(ran(Some(
        MIN_RUN_TO_CLOSE - Duration::from_millis(1)
    ))));
    assert!(closes(ran(Some(MIN_RUN_TO_CLOSE))));
}

#[test]
fn a_pane_that_is_still_needed_stays() {
    let done = PaneState::Exited(Some(0));
    for (copying, asked) in [(true, false), (false, true), (true, true)] {
        let end = Ending {
            copying,
            asked,
            ..clean(&done)
        };
        assert!(!CloseOnExit::Success.closes(&end), "{copying} {asked}");
    }
}

#[test]
fn a_byte_order_mark_is_skipped() {
    let mut bytes = b"\xEF\xBB\xBF".to_vec();
    bytes.extend_from_slice(br#"{"menu_bar": false}"#);
    let (settings, problems) = load(&bytes);
    assert_eq!(problems, []);
    assert!(!settings.menu_bar);
}

#[test]
fn utf_16_says_so() {
    let units: Vec<u16> = "{\"menu_bar\": false}".encode_utf16().collect();
    let little: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    let big: Vec<u8> = units.iter().flat_map(|u| u.to_be_bytes()).collect();
    let marked = |mark: [u8; 2], text: &[u8]| [&mark[..], text].concat();
    for bytes in [
        marked([0xFF, 0xFE], &little),
        marked([0xFE, 0xFF], &big),
        little.clone(),
        big.clone(),
    ] {
        let problem = refused(&bytes);
        assert!(problem.text.contains("UTF-16"), "{problem}");
    }
}

#[test]
fn a_syntax_error_has_its_line_and_column() {
    let problem = refused(b"{\n  \"menu_bar\": false,\n  oops\n}");
    assert_eq!(
        problem.to_string(),
        "line 3, column 3: key must be a string"
    );
    let problem = refused(b"");
    assert_eq!(problem.at, "line 1, column 0");
}

#[test]
fn comments_and_trailing_commas_are_taken() {
    let plain = r##"{"version": 1, "menu_bar": false, "scrollback": 500,
        "colors": {"background": "#101010"}, "shortcuts": {"tab.new": ["Ctrl+Shift+N"]}}"##;
    let commented = "\u{feff}// mine\r\n{\r\n  /* the version,\r\n     zażółć */\r\n  \
         \"version\": 1,\r\n  \"menu_bar\": false, // hidden\r\n  \"scrollback\": /* few */ 500,\r\n  \
         \"colors\": {\"background\": \"#101010\", },\r\n  \
         \"shortcuts\": {\"tab.new\": [\"Ctrl+Shift+N\", /* \"Ctrl+T\" */ ],},\r\n}\r\n// end";
    assert_eq!(clean_load(commented), clean_load(plain));
    assert_ne!(clean_load(plain), Settings::default());
}

#[test]
fn a_commented_out_key_is_an_absent_one() {
    let settings = clean_load(
        "{\n  // \"font_size\": 20,\n  /* \"menu_bar\": false,\n  \"nonsense\": 1, */\n  \
         \"scrollback\": 7,\n}",
    );
    let only = Settings {
        scrollback: 7,
        ..Settings::default()
    };
    assert_eq!(settings, only);
}

#[test]
fn what_is_in_a_string_is_not_a_comment() {
    let settings = clean_load(r#"{"alerts": {"wait_marker": "// /* ,}"}}"#);
    assert_eq!(settings.alerts.wait_marker, "// /* ,}");
}

#[test]
fn an_error_in_a_commented_file_has_its_line_and_column() {
    let problem = refused("{\n  /* zażółć\n  */ \"menu_bar\": false,\n  /**/ oops\n}".as_bytes());
    assert_eq!(
        problem.to_string(),
        "line 4, column 8: key must be a string"
    );
    let problem = refused(b"{ // one\n  \"scrollback\": /* two */ }");
    assert_eq!(problem.to_string(), "line 2, column 27: expected value");
    let problem = refused(b"{\n  /* open\n}");
    assert_eq!(
        problem.to_string(),
        "line 2, column 3: a comment opened with /* is not closed"
    );
    assert!(
        refused(b"{\"menu_bar\": true,,}")
            .text
            .contains("key must be")
    );
    // Only a comment: as little an object as nothing at all.
    assert_eq!(refused(b"// hello\n").at, "line 2, column 0");
}

#[test]
fn a_file_of_comments_and_blank_space_says_nothing() {
    let nothing: [&[u8]; 4] = [
        b"",
        b"// later",
        b"  /* all\n of it */\r\n// and this\n",
        b"\xEF\xBB\xBF// marked",
    ];
    for bytes in nothing {
        assert!(says_nothing(bytes), "{bytes:?}");
    }
    let too_large = [b"//".as_slice(), &vec![b' '; MAX_FILE_BYTES]].concat();
    let something: [&[u8]; 6] = [
        b" \n",
        b"{}",
        b"// a\n{}",
        b"/* open",
        b"// \xB9",
        &too_large,
    ];
    for bytes in something {
        assert!(!says_nothing(bytes), "{:?}", bytes.get(..20));
    }
}

#[test]
fn invalid_utf_8_has_its_line_and_column() {
    // A letter of Windows-1250.
    let problem = refused(b"{\n  \"shell\": \"\xB9\"}");
    assert_eq!(problem.at, "line 2, column 13");
    assert!(problem.text.contains("UTF-8"), "{problem}");
}

#[test]
fn the_size_limit_is_1_mib() {
    let mut bytes = b"{}".to_vec();
    bytes.resize(MAX_FILE_BYTES, b' ');
    assert_eq!(load(&bytes), (Settings::default(), Vec::new()));
    bytes.push(b' ');
    assert!(refused(&bytes).text.contains("1 MiB"));
}

#[test]
fn only_an_object_is_a_settings_file() {
    for text in ["[]", "1", "\"x\"", "null", "true"] {
        assert!(refused(text.as_bytes()).text.contains("object"), "{text}");
    }
}

#[test]
fn a_newer_version_is_not_read() {
    for version in ["2", "1.5", "1e30", "18446744073709551615"] {
        let text = format!("{{\"version\": {version}, \"menu_bar\": false}}");
        let problem = refused(text.as_bytes());
        assert_eq!(problem.at, "version", "{version}");
        assert!(problem.text.contains("newer"), "{problem}");
    }
}

#[test]
fn a_version_that_is_none_is_read_as_1() {
    for version in ["0", "-1", "\"1\"", "\"2\"", "null", "0.5", "[1]"] {
        let text = format!("{{\"version\": {version}, \"menu_bar\": false}}");
        let (settings, problems) = load(text.as_bytes());
        assert!(!settings.menu_bar, "{version}");
        assert_eq!(settings.version, VERSION);
        assert_eq!(
            shown(&problems),
            ["version: expected 1; reading the file as 1"],
            "{version}"
        );
        assert!(!problems[0].whole_file);
    }
}

#[test]
fn a_bad_value_costs_only_itself() {
    let cases = [
        ("scrollback", "-1"),
        ("scrollback", "100001"),
        ("scrollback", "1.5"),
        ("scrollback", "1e300"),
        ("scrollback", "\"100\""),
        ("tab_bar", "\"Always\""),
        ("tab_bar", "1"),
        ("pane_header", "\"sometimes\""),
        ("confirm_close", "true"),
        ("close_on_exit", "0"),
        ("menu_bar", "\"false\""),
        ("menu_bar", "null"),
        ("shell_integration", "0"),
        ("shell_integration", "\"true\""),
        ("shell", "\"cmd.exe\""),
        ("shell", "[]"),
        ("shortcuts", "[]"),
        ("shortcuts", "null"),
    ];
    for (key, value) in cases {
        let other = if key == "menu_bar" {
            "\"scrollback\": 7"
        } else {
            "\"menu_bar\": false"
        };
        let text = format!("{{\"{key}\": {value}, {other}}}");
        let (settings, problems) = load(text.as_bytes());
        assert_eq!(problems.len(), 1, "{text}: {problems:?}");
        assert_eq!(problems[0].at, key, "{text}");
        assert!(!problems[0].whole_file);
        let mut expected = Settings::default();
        if key == "menu_bar" {
            expected.scrollback = 7;
        } else {
            expected.menu_bar = false;
        }
        assert_eq!(settings, expected, "{text}");
    }
    let (_, problems) = load(br#"{"pane_header": 1, "scrollback": null}"#);
    assert_eq!(
        shown(&problems),
        [
            "pane_header: expected \"auto\" or \"always\" or \"never\"; using \"auto\"",
            "scrollback: expected a whole number from 0 to 100000; using 5000",
        ]
    );
}

#[test]
fn the_keyboard_protocol_is_off_unless_it_is_asked_for() {
    assert!(!Settings::default().kitty_keyboard);
    assert!(!clean_load("{}").kitty_keyboard);
    assert!(!clean_load(r#"{"kitty_keyboard": false}"#).kitty_keyboard);
    assert!(clean_load(r#"{"kitty_keyboard": true}"#).kitty_keyboard);
    assert!(!default_file().contains("kitty_keyboard"));
    let (settings, problems) = load(br#"{"kitty_keyboard": "yes"}"#);
    assert!(!settings.kitty_keyboard);
    assert_eq!(
        problems.iter().map(ToString::to_string).collect::<Vec<_>>(),
        ["kitty_keyboard: expected true or false; using false"]
    );
}

#[test]
fn the_alerts_blink_and_have_a_wait_marker_unless_said_otherwise() {
    let defaults = Alerts {
        blink: true,
        wait_marker: DEFAULT_WAIT_MARKER.to_owned(),
        flash_taskbar: true,
    };
    assert_eq!(Settings::default().alerts, defaults);
    assert_eq!(clean_load(r#"{"alerts": {}}"#).alerts, defaults);
    assert!(!default_file().contains("alerts"));
    let chosen = clean_load(r#"{"alerts": {"blink": false, "wait_marker": "[WAIT]"}}"#).alerts;
    assert!(!chosen.blink);
    assert_eq!(chosen.wait_marker, "[WAIT]");
    // Empty is a choice: no marker.
    assert_eq!(
        clean_load(r#"{"alerts": {"wait_marker": ""}}"#)
            .alerts
            .wait_marker,
        ""
    );
    assert!(
        !clean_load(r#"{"alerts": {"flash_taskbar": false}}"#)
            .alerts
            .flash_taskbar
    );
    let (settings, problems) = load(br#"{"alerts": {"flash_taskbar": 1}}"#);
    assert!(settings.alerts.flash_taskbar);
    assert_eq!(
        problems.iter().map(ToString::to_string).collect::<Vec<_>>(),
        ["alerts.flash_taskbar: expected true or false; using true"]
    );
    let longest = "x".repeat(MAX_WAIT_MARKER_BYTES);
    let text = format!(r#"{{"alerts": {{"wait_marker": "{longest}"}}}}"#);
    assert_eq!(clean_load(&text).alerts.wait_marker, longest);

    let refused = "alerts.wait_marker: expected one line of at most 128 bytes, empty for none; \
                   using \"[CZEKAM]\"";
    let too_long = format!("\"{longest}x\"");
    for value in [r#""a\nb""#, r#""a\u0000""#, "7", "null", too_long.as_str()] {
        let text = format!(r#"{{"alerts": {{"wait_marker": {value}, "blink": false}}}}"#);
        let (settings, problems) = load(text.as_bytes());
        // The other value of the group is taken all the same.
        assert!(!settings.alerts.blink, "{value}");
        assert_eq!(settings.alerts.wait_marker, DEFAULT_WAIT_MARKER, "{value}");
        assert_eq!(shown(&problems), [refused], "{value}");
    }
    let (settings, problems) = load(br#"{"alerts": {"blink": "no", "colour": 1}}"#);
    assert_eq!(settings.alerts, defaults);
    assert_eq!(
        shown(&problems),
        [
            "alerts.blink: expected true or false; using true",
            "alerts.colour: unknown key, ignored",
        ]
    );
    let (settings, problems) = load(br#"{"alerts": true}"#);
    assert_eq!(settings.alerts, defaults);
    assert_eq!(
        shown(&problems),
        [
            "alerts: expected an object with \"blink\", \"wait_marker\" and \"flash_taskbar\"; \
             using the defaults"
        ]
    );
}

#[test]
fn shell_integration_can_be_turned_off() {
    assert!(!clean_load(r#"{"shell_integration": false}"#).shell_integration);
    assert!(clean_load(r#"{"shell_integration": true}"#).shell_integration);
    let (_, problems) = load(br#"{"shell_integration": null}"#);
    assert_eq!(
        shown(&problems),
        ["shell_integration: expected true or false; using true"]
    );
}

#[test]
fn the_ends_of_the_scrollback_range_are_taken() {
    assert_eq!(clean_load(r#"{"scrollback": 0}"#).scrollback, 0);
    assert_eq!(clean_load(r#"{"scrollback": 100000}"#).scrollback, 100_000);
}

#[test]
fn the_font_size_is_a_whole_number_of_points_within_its_range() {
    assert_eq!(Settings::default().font_size, 11);
    assert_eq!(clean_load("{}").font_size, 11);
    for points in [6, 14, 72] {
        let settings = clean_load(&format!("{{\"font_size\": {points}}}"));
        assert_eq!(settings.font_size, points);
    }
    assert!(!default_file().contains("font_size"));
    // Out of range and of the wrong type.
    for value in [
        "5",
        "73",
        "0",
        "-12",
        "11.5",
        "4294967308",
        "\"12\"",
        "null",
    ] {
        let (settings, problems) = load(format!("{{\"font_size\": {value}}}").as_bytes());
        assert_eq!(settings.font_size, 11, "{value}");
        assert_eq!(
            shown(&problems),
            ["font_size: expected a whole number from 6 to 72; using 11"],
            "{value}"
        );
    }
}

#[test]
fn the_font_family_is_a_name_or_null() {
    assert_eq!(Settings::default().font_family, None);
    assert_eq!(clean_load(r#"{"font_family": null}"#).font_family, None);
    let settings = clean_load(r#"{"font_family": "Courier New"}"#);
    assert_eq!(settings.font_family.as_deref(), Some("Courier New"));
    assert!(!default_file().contains("font_family"));
    let longest = "a".repeat(MAX_FONT_FAMILY_BYTES);
    let settings = clean_load(&format!("{{\"font_family\": \"{longest}\"}}"));
    assert_eq!(settings.font_family, Some(longest.clone()));

    for value in [
        r#""""#.to_owned(),
        format!("\"{longest}a\""),
        r#""a\u0000b""#.to_owned(),
        r#""a\nb""#.to_owned(),
        r#""a\u202eb""#.to_owned(),
        "11".to_owned(),
        "[\"Consolas\"]".to_owned(),
    ] {
        let (settings, problems) = load(format!("{{\"font_family\": {value}}}").as_bytes());
        assert_eq!(settings.font_family, None, "{value}");
        assert_eq!(
            shown(&problems),
            [
                "font_family: expected the name of an installed font, or null; using the default font"
            ],
            "{value}"
        );
    }
}

fn color(text: &str) -> Rgb {
    match text.parse::<Tint>() {
        Ok(Tint::Custom(r, g, b)) => Rgb { r, g, b },
        other => panic!("{text}: {other:?}"),
    }
}

#[test]
fn every_color_can_be_chosen() {
    assert_eq!(Settings::default().colors, Palette::default());
    assert_eq!(clean_load(r#"{"colors": {}}"#).colors, Palette::default());
    assert!(!default_file().contains("colors"));
    let entries: Vec<String> = COLOR_NAMES
        .iter()
        .enumerate()
        .map(|(index, name)| format!("\"{name}\": \"#0000{index:02X}\""))
        .collect();
    let colors = clean_load(&format!("{{\"colors\": {{{}}}}}", entries.join(","))).colors;
    let blue = |b| Rgb { r: 0, g: 0, b };
    assert_eq!(colors.foreground, blue(0));
    assert_eq!(colors.background, blue(1));
    assert_eq!(colors.cursor, Some(blue(2)));
    assert_eq!(colors.selection_foreground, Some(blue(3)));
    assert_eq!(colors.selection_background, Some(blue(4)));
    for (index, &ansi) in colors.ansi.iter().enumerate() {
        assert_eq!(ansi, blue(5 + u8::try_from(index).expect("16")));
    }
}

#[test]
fn a_color_that_is_left_out_keeps_its_default() {
    let colors = clean_load(r##"{"colors": {"background": "#FDF6E3", "red": "#dc322f"}}"##).colors;
    let mut expected = Palette {
        background: color("#fdf6e3"),
        ..Palette::default()
    };
    expected.ansi[1] = color("#dc322f");
    assert_eq!(colors, expected);
}

#[test]
fn a_bad_color_costs_only_itself() {
    for value in [
        r#""red""#,
        r#""000000""#,
        r##""#000""##,
        r##""#0000000""##,
        r##""#00000g""##,
        r##""#+00000""##,
        r##"" #000000""##,
        "0",
        "null",
        r##"["#000000"]"##,
    ] {
        let text =
            format!("{{\"colors\": {{\"background\": {value}, \"foreground\": \"#010203\"}}}}");
        let (settings, problems) = load(text.as_bytes());
        assert_eq!(
            settings.colors.background,
            Palette::default().background,
            "{value}"
        );
        assert_eq!(settings.colors.foreground, color("#010203"), "{value}");
        assert_eq!(
            shown(&problems),
            ["colors.background: expected a color as \"#rrggbb\"; using the default"],
            "{value}"
        );
    }
}

#[test]
fn an_unknown_color_and_colors_that_are_no_object_are_reported() {
    let text = r##"{"colors": {"purple": "#000000", "Red": 1, "red": "#000001"}}"##;
    let (settings, problems) = load(text.as_bytes());
    assert_eq!(settings.colors.ansi[1], color("#000001"));
    assert_eq!(
        shown(&problems),
        [
            "colors.Red: unknown key, ignored",
            "colors.purple: unknown key, ignored",
        ]
    );
    for value in [r##""#000000""##, "null", "[]", "1"] {
        let (settings, problems) = load(format!("{{\"colors\": {value}}}").as_bytes());
        assert_eq!(settings.colors, Palette::default(), "{value}");
        assert_eq!(
            shown(&problems),
            ["colors: expected an object of color names and \"#rrggbb\"; using the defaults"],
            "{value}"
        );
    }
}

#[test]
fn an_unknown_key_is_reported_and_harmless() {
    let (settings, problems) = load(br#"{"menu_bar": false, "colour": 1, "a b": 2}"#);
    assert!(!settings.menu_bar);
    assert_eq!(
        shown(&problems),
        [
            "\"a b\": unknown key, ignored",
            "colour: unknown key, ignored",
        ]
    );
    assert!(problems.iter().all(|p| !p.whole_file && !p.warning));
}

#[test]
fn an_unknown_key_in_the_shell_keeps_the_default_shell() {
    let (settings, problems) =
        load(br#"{"shell": {"program": "C:\\sh.exe", "Args": ["-l"]}, "menu_bar": false}"#);
    assert_eq!(settings.shell, None);
    assert!(!settings.menu_bar);
    assert_eq!(
        shown(&problems),
        ["shell.Args: unknown key; using the default shell"]
    );
    assert!(!problems[0].warning && !problems[0].whole_file);
    // Also beside another mistake, which is told as well.
    let (settings, problems) = load(br#"{"shell": {"program": "sh", "cwd": "x"}}"#);
    assert_eq!(settings.shell, None);
    assert_eq!(problems.len(), 2);
}

#[test]
fn an_entry_that_takes_a_default_wins_over_it() {
    // `tab.new` comes before `pane.zoom` in the table and keeps its own entry.
    let settings = clean_load(r#"{"shortcuts": {"pane.zoom": ["Ctrl+Shift+T"]}}"#);
    assert_eq!(chords(&settings, Command::PaneZoom), ["Ctrl+Shift+T"]);
    assert_eq!(chords(&settings, Command::TabNew), Vec::<String>::new());

    // What loses one of two defaults keeps the other.
    let settings = clean_load(r#"{"shortcuts": {"pane.zoom": ["Ctrl+Insert"]}}"#);
    assert_eq!(chords(&settings, Command::PaneZoom), ["Ctrl+Insert"]);
    assert_eq!(chords(&settings, Command::Copy), ["Ctrl+Shift+C"]);

    let settings = clean_load(r#"{"shortcuts": {"pane.swap:left": ["Alt+Left"]}}"#);
    let left = crate::model::Side::Left;
    assert_eq!(chords(&settings, Command::PaneSwap(left)), ["Alt+Left"]);
    assert_eq!(
        chords(&settings, Command::PaneFocus(left)),
        Vec::<String>::new()
    );
}

#[test]
fn an_entry_that_loses_everything_is_back_on_its_default() {
    let (settings, problems) = load(br#"{"shortcuts": {"tab.new": ["F6"], "pane.zoom": ["F6"]}}"#);
    assert_eq!(
        shown(&problems),
        ["shortcuts.\"pane.zoom\"[0]: 'F6' is already used by 'tab.new'"]
    );
    assert_eq!(chords(&settings, Command::TabNew), ["F6"]);
    assert_eq!(chords(&settings, Command::PaneZoom), ["Ctrl+Shift+X"]);
}

#[test]
fn a_risky_shortcut_is_taken_with_a_warning() {
    let (settings, problems) = load(
        br#"{"shortcuts": {
            "tab.new": ["Ctrl+C", "Left", "Alt+V", "Alt+5", "Ctrl+Alt+Left", "F6"],
            "window.close": ["Ctrl+Alt+Delete"]
        }}"#,
    );
    let taken = ["Ctrl+C", "Left", "Alt+V", "Alt+5", "Ctrl+Alt+Left", "F6"];
    assert_eq!(chords(&settings, Command::TabNew), taken);
    let at = |n| format!("shortcuts.\"tab.new\"[{n}]");
    assert_eq!(
        shown(&problems),
        [
            "shortcuts.\"window.close\"[0]: 'Ctrl+Alt+Delete' is refused: \
             the system uses this shortcut"
                .to_owned(),
            format!(
                "{}: 'Ctrl+C': programs receive Ctrl+letter as a control code",
                at(0)
            ),
            format!(
                "{}: 'Left': programs use this key and will no longer receive it",
                at(1)
            ),
            format!(
                "{}: 'Alt+V': programs receive Alt+letter as ESC and the letter",
                at(2)
            ),
            format!(
                "{}: 'Alt+5': programs receive Alt+digit as ESC and the digit",
                at(3)
            ),
            format!(
                "{}: 'Ctrl+Alt+Left': AltGr plus this key will trigger it too",
                at(4)
            ),
        ]
    );
    // The refusal first, then the advice.
    let warnings: Vec<bool> = problems.iter().map(|p| p.warning).collect();
    assert_eq!(warnings, [false, true, true, true, true, true]);
    assert!(problems.iter().all(|p| !p.whole_file));
}

#[test]
fn a_shortcut_that_was_lost_has_no_warning() {
    let (_, problems) = load(br#"{"shortcuts": {"tab.new": ["Alt+V"], "pane.zoom": ["Alt+V"]}}"#);
    let kinds: Vec<(&str, bool)> = problems
        .iter()
        .map(|p| (p.at.as_str(), p.warning))
        .collect();
    assert_eq!(
        kinds,
        [
            ("shortcuts.\"pane.zoom\"[0]", false),
            ("shortcuts.\"tab.new\"[0]", true),
        ]
    );
}

#[test]
fn warnings_never_push_a_problem_out() {
    // 126 shortcuts that are taken with a warning, each on a command of its
    // own, and a mistake that comes after them in the file.
    let letters = ["Alt+", "Alt+Shift+", "Ctrl+"]
        .into_iter()
        .flat_map(|held| ('A'..='Z').map(move |key| format!("{held}{key}")));
    let functions = ["Ctrl+Alt+F", "Ctrl+Alt+Shift+F"]
        .into_iter()
        .flat_map(|held| (1..=24).map(move |key| format!("{held}{key}")));
    let entries: Vec<String> = letters
        .chain(functions)
        .enumerate()
        .map(|(n, key)| format!("\"pane.color:#0000{n:02x}\": [\"{key}\"]"))
        .collect();
    let text = format!(
        "{{\"shortcuts\": {{{}}}, \"tab_bar\": 1}}",
        entries.join(",")
    );
    let (_, problems) = load(text.as_bytes());
    assert_eq!(problems.len(), MAX_PROBLEMS + 1);
    assert_eq!(problems[0].at, "tab_bar");
    assert!(!problems[0].warning);
    assert!(problems[1..].iter().all(|p| p.warning));
    assert_eq!(
        problems[MAX_PROBLEMS].to_string(),
        "file: 27 more problems not listed"
    );
}

#[test]
fn a_shell_with_a_mistake_is_not_run() {
    for (shell, at) in [
        ("{}", "shell.program"),
        (r#"{"program": ""}"#, "shell.program"),
        (r#"{"program": 1}"#, "shell.program"),
        (r#"{"program": "cmd.exe"}"#, "shell.program"),
        (r#"{"program": "C:\\t\\x.bat"}"#, "shell.program"),
        (r#"{"program": "C:\\a\u0000.exe"}"#, "shell.program"),
        (r#"{"program": "C:\\sh.exe", "args": "-l"}"#, "shell.args"),
        (r#"{"program": "C:\\sh.exe", "args": null}"#, "shell.args"),
        (
            r#"{"program": "C:\\sh.exe", "args": ["-l", 1]}"#,
            "shell.args[1]",
        ),
        (
            r#"{"program": "C:\\sh.exe", "args": ["\u0000"]}"#,
            "shell.args[0]",
        ),
    ] {
        let (settings, problems) = load(format!("{{\"shell\": {shell}}}").as_bytes());
        assert_eq!(settings.shell, None, "{shell}");
        assert_eq!(problems.len(), 1, "{shell}: {problems:?}");
        assert_eq!(problems[0].at, at, "{shell}");
        assert!(problems[0].text.ends_with("using the default shell"));
        assert!(!problems[0].text.contains(char::is_control));
    }
    assert_eq!(clean_load(r#"{"shell": null}"#).shell, None);
}

#[test]
fn shortcuts_are_checked_one_by_one() {
    let (settings, problems) = load(
        br#"{"shortcuts": {
            "tab.new": ["F6", "Ctrl+Alt+T", 3, "Ctrl+Nope", "F7", "F6"],
            "pane.close": ["Ctrl+Alt+W"],
            "pane.zoom": 7,
            "pane.equalize": "F8",
            "pane.split:right": [],
            "pane.split:sideways": ["F9"]
        }}"#,
    );
    assert_eq!(
        shown(&problems),
        [
            "shortcuts.\"pane.close\"[0]: 'Ctrl+Alt+W' is refused: \
             Ctrl+Alt with a printable key is AltGr",
            "shortcuts.\"pane.split:sideways\": invalid argument in command \
             'pane.split:sideways'",
            "shortcuts.\"pane.zoom\": expected a list of shortcuts; keeping the default",
            "shortcuts.\"tab.new\"[1]: 'Ctrl+Alt+T' is refused: \
             Ctrl+Alt with a printable key is AltGr",
            "shortcuts.\"tab.new\"[2]: expected a string such as \"Ctrl+Shift+T\"",
            "shortcuts.\"tab.new\"[3]: unknown key 'Nope'",
        ]
    );
    assert!(problems.iter().all(|p| !p.whole_file));
    assert_eq!(chords(&settings, Command::TabNew), ["F6", "F7"]);
    // Nothing of the list could be taken: the default stays.
    assert_eq!(chords(&settings, Command::PaneClose), ["Ctrl+Shift+W"]);
    assert_eq!(chords(&settings, Command::PaneZoom), ["Ctrl+Shift+X"]);
    assert_eq!(chords(&settings, Command::PaneEqualize), ["F8"]);
    // An empty list unbinds.
    assert_eq!(
        chords(&settings, Command::PaneSplit(crate::model::Side::Right)),
        Vec::<String>::new()
    );
}

#[test]
fn two_entries_with_one_shortcut_are_reported() {
    // `pane.zoom` is before `tab.new` in the file, after it in the table.
    let (settings, problems) =
        load(br#"{"shortcuts": {"pane.zoom": ["F5", "F6"], "tab.new": ["F6"]}}"#);
    assert_eq!(
        shown(&problems),
        ["shortcuts.\"pane.zoom\"[1]: 'F6' is already used by 'tab.new'"]
    );
    assert_eq!(chords(&settings, Command::PaneZoom), ["F5"]);
    assert_eq!(chords(&settings, Command::TabNew), ["F6"]);
}

#[test]
fn taking_a_default_is_not_a_problem() {
    let settings = clean_load(r#"{"shortcuts": {"pane.zoom": ["Ctrl+Shift+T"]}}"#);
    assert_eq!(chords(&settings, Command::PaneZoom), ["Ctrl+Shift+T"]);
    assert_eq!(chords(&settings, Command::TabNew), Vec::<String>::new());
    let bindings = Bindings::new(&settings.shortcuts);
    let held = Mods {
        ctrl: true,
        shift: true,
        ..Mods::default()
    };
    assert_eq!(
        bindings.command(u16::from(b'T'), held),
        Some(Command::PaneZoom)
    );
}

#[test]
fn two_names_of_one_command_are_one_entry() {
    let settings = clean_load(
        r##"{"shortcuts": {"pane.color:#aabbcc": ["F5"], "pane.color:#AABBCC": ["F6", "F5"]}}"##,
    );
    assert_eq!(settings.shortcuts.len(), 1);
    let command = Command::PaneColor(Some(Tint::Custom(0xAA, 0xBB, 0xCC)));
    assert_eq!(chords(&settings, command).len(), 2);
}

#[test]
fn a_command_takes_only_so_many_shortcuts() {
    let list: Vec<String> = (1..=20).map(|n| format!("\"F{n}\"")).collect();
    let text = format!("{{\"shortcuts\": {{\"tab.new\": [{}]}}}}", list.join(","));
    let (settings, problems) = load(text.as_bytes());
    assert_eq!(chords(&settings, Command::TabNew).len(), MAX_SHORTCUTS);
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].at, "shortcuts.\"tab.new\"");
    assert_eq!(settings.shortcuts[0].1[0], chord("F1"));
}

#[test]
fn text_from_the_file_is_shortened_in_messages() {
    let long = "x".repeat(10_000);
    let text = format!(
        "{{\"{long}\": 1, \"shortcuts\": {{\"{long}\": [], \
         \"tab.new\": [\"{long}\", \"a\\u001b[31m\\u009b\"]}}}}"
    );
    let (_, problems) = load(text.as_bytes());
    assert_eq!(problems.len(), 4);
    for problem in problems {
        let line = problem.to_string();
        assert!(line.len() < 300, "{}", line.len());
        assert!(!line.contains(char::is_control), "{line:?}");
    }
}

#[test]
fn text_that_could_reorder_or_break_a_line_is_replaced() {
    let hostile = [
        '\u{61c}', '\u{200e}', '\u{200f}', '\u{2028}', '\u{2029}', '\u{202a}', '\u{202b}',
        '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
        '\u{200b}', '\u{feff}', '\u{ad}', '\u{9b}', '\u{7f}',
    ];
    assert!(hostile.into_iter().all(disturbs));
    assert!(!['a', ' ', 'ą', '€', '😀', '?'].into_iter().any(disturbs));
    let odd: String = hostile.iter().collect();
    let text = serde_json::json!({
        odd.as_str(): 1,
        "shell": { "program": "C:\\sh.exe", odd.as_str(): 1 },
        "shortcuts": {
            odd.as_str(): [],
            "tab.new": ["Ctrl+\u{202e}", "\u{202e}+A"],
        },
    });
    let (_, problems) = load(text.to_string().as_bytes());
    assert_eq!(problems.len(), 5, "{problems:?}");
    for problem in &problems {
        let line = problem.to_string();
        assert!(!line.contains(disturbs), "{line:?}");
    }
    assert!(
        shown(&problems).contains(&"shortcuts.\"tab.new\"[0]: unknown key '?'".to_owned()),
        "{problems:?}"
    );
}

#[test]
fn only_so_many_problems_are_listed() {
    let entries: Vec<String> = (0..5000).map(|n| format!("\"k{n}\": 0")).collect();
    let text = format!("{{{}}}", entries.join(","));
    let (_, problems) = load(text.as_bytes());
    assert_eq!(problems.len(), MAX_PROBLEMS + 1);
    assert_eq!(
        problems[MAX_PROBLEMS].to_string(),
        "file: 4900 more problems not listed"
    );
}

#[test]
fn of_a_key_written_twice_the_last_counts() {
    let settings = clean_load(r#"{"scrollback": 1, "scrollback": 2}"#);
    assert_eq!(settings.scrollback, 2);
}

#[test]
fn hostile_nesting_and_numbers_are_errors_not_panics() {
    for open in ["[", "{\"a\":"] {
        let deep = open.repeat(100_000);
        assert!(
            refused(deep.as_bytes()).text.contains("recursion"),
            "{open}"
        );
        let inside = format!("{{\"shell\": {deep}");
        assert!(refused(inside.as_bytes()).text.contains("recursion"));
    }
    let huge = "9".repeat(10_000);
    for text in [
        format!("{{\"scrollback\": {huge}}}"),
        format!("{{\"version\": {huge}}}"),
        "{\"scrollback\": 1e99999}".to_owned(),
    ] {
        let (settings, problems) = load(text.as_bytes());
        assert_eq!(settings, Settings::default());
        assert_eq!(problems.len(), 1);
    }
}

#[test]
fn odd_values_everywhere_are_not_panics() {
    let odd = [
        "null",
        "true",
        "0",
        "-9223372036854775808",
        "18446744073709551615",
        "1e308",
        "\"\"",
        "\"\\u0000\"",
        "[]",
        "{}",
        "[null]",
        "[[[]]]",
        "{\"program\": null}",
        "{\"\": []}",
        "{\"tab.new\": [{}]}",
    ];
    for key in [
        "version",
        "shell",
        "scrollback",
        "font_size",
        "font_family",
        "colors",
        "tab_bar",
        "pane_header",
        "menu_bar",
        "shell_integration",
        "kitty_keyboard",
        "confirm_close",
        "close_on_exit",
        "restore_session",
        "shortcuts",
        "",
    ] {
        for value in odd {
            let (settings, _) = load(format!("{{\"{key}\": {value}}}").as_bytes());
            assert!(settings.scrollback <= crate::MAX_SCROLLBACK);
        }
    }
}

/// A small generator, so that the runs repeat.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % limit as u64).expect("below a usize")
    }

    fn byte(&mut self) -> u8 {
        self.0.to_le_bytes()[self.below(8)]
    }
}

/// What holds for every file, whatever is in it.
fn holds(bytes: &[u8]) {
    let (settings, problems) = load(bytes);
    let text = || String::from_utf8_lossy(bytes);
    assert!(problems.len() <= MAX_PROBLEMS + 1, "{}", text());
    for problem in &problems {
        assert!(!problem.at.contains(disturbs), "{problem:?}");
        assert!(!problem.text.contains(disturbs), "{problem:?}");
        assert!(!(problem.warning && problem.whole_file), "{problem:?}");
    }
    for (_, chords) in &settings.shortcuts {
        for &chord in chords {
            assert!(keys::check(chord).is_ok(), "{chord} of {}", text());
        }
    }
}

#[test]
fn truncated_damaged_and_random_files_are_not_panics() {
    let generated = default_file();
    for length in 0..generated.len() - 2 {
        refused(&generated.as_bytes()[..length]);
    }
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let pieces: &[&str] = &[
        "{", "}", "[", "]", "\"", ",", ":", "\\", "+", "1", "e", "-", "\0", "null", "\u{202e}",
        "\u{2028}", "\\u202e", "\\u001b", "Ctrl+", "Alt+", "Shift+", "Delete", "#", "x",
    ];
    for file in [generated.as_str(), VERSION_1] {
        holds(file.as_bytes());
        for _ in 0..3000 {
            let mut damaged = file.as_bytes().to_vec();
            for _ in 0..=random.below(4) {
                let at = random.below(damaged.len());
                match random.below(4) {
                    0 => {
                        damaged.remove(at);
                    }
                    1 => damaged[at] = random.byte(),
                    _ => {
                        let piece = pieces[random.below(pieces.len())];
                        damaged.splice(at..at, piece.bytes());
                    }
                }
            }
            holds(&damaged);
        }
    }
    for _ in 0..3000 {
        let length = random.below(64);
        let bytes: Vec<u8> = (0..length).map(|_| random.byte()).collect();
        holds(&bytes);
    }
}

/// A full path of this machine's kind for a profile.
const TOOL: &str = r#"{"program": "C:\\tools\\sh.exe", "args": ["-l"]}"#;

fn tool() -> ShellCommand {
    ShellCommand::new(r"C:\tools\sh.exe", ["-l"])
}

/// Stands for the programs of a machine: all but `pwsh.exe`.
fn find(program: &str) -> Option<std::path::PathBuf> {
    (program != "pwsh.exe").then(|| std::path::Path::new(r"C:\bin").join(program))
}

fn named(name: &str) -> ShellRef {
    ShellRef::Profile(name.to_owned())
}

#[test]
fn profiles_are_read_and_the_shell_may_name_one() {
    let settings = clean_load(&format!(
        r#"{{"shell": "My shell_2.0-ż", "profiles": {{"My shell_2.0-ż": {TOOL}}}}}"#
    ));
    assert_eq!(settings.shell, Some(named("My shell_2.0-ż")));
    assert_eq!(settings.profiles.get("My shell_2.0-ż"), Some(&tool()));
    for name in ["powershell", "pwsh", "cmd", "wsl", "wsl:Ubuntu-22.04"] {
        let settings = clean_load(&format!(r#"{{"shell": "{name}"}}"#));
        assert_eq!(settings.shell, Some(named(name)));
    }
    assert_eq!(clean_load(r#"{"profiles": {}}"#), Settings::default());
}

#[test]
fn a_shell_name_that_no_profile_has_is_reported() {
    let (settings, problems) = load(
        format!(r#"{{"shell": "Cmd", "profiles": {{"mine": {TOOL}}}, "menu_bar": false}}"#)
            .as_bytes(),
    );
    assert_eq!(settings.shell, None);
    assert!(!settings.menu_bar);
    assert_eq!(
        shown(&problems),
        [
            "shell: unknown shell profile \"Cmd\"; known: powershell, pwsh, cmd, wsl, mine, \
          wsl:<distribution>; using the default shell"
        ]
    );
    for bad in [
        "",
        "cmd.exe",
        "wsl:",
        "wsl:a b",
        "wsl:a/b",
        "wsl:ż",
        "wsl:--shutdown",
        "wsl:-u",
        "wsl:.",
        "wsl:..",
        "wsl:_a",
    ] {
        let (settings, problems) = load(format!(r#"{{"shell": "{bad}"}}"#).as_bytes());
        assert_eq!(settings.shell, None, "{bad}");
        assert_eq!(problems.len(), 1, "{bad}: {problems:?}");
        assert_eq!(problems[0].at, "shell");
        assert!(problems[0].text.ends_with("using the default shell"));
    }
}

#[test]
fn a_bad_profile_is_left_out() {
    let long = "a".repeat(MAX_PROFILE_NAME + 1);
    for (name, value, at) in [
        ("", TOOL, "profiles.\"\""),
        (long.as_str(), TOOL, ""),
        ("a/b", TOOL, "profiles.\"a/b\""),
        ("a:b", TOOL, "profiles.\"a:b\""),
        ("wsl:mine", TOOL, "profiles.\"wsl:mine\""),
        ("x", "1", "profiles.\"x\""),
        ("x", "{}", "profiles.\"x\".program"),
        ("x", r#"{"program": "sh.exe"}"#, "profiles.\"x\".program"),
        ("x", r#"{"program": "C:\\a.bat"}"#, "profiles.\"x\".program"),
        (
            "x",
            r#"{"program": "C:\\a.exe", "args": 1}"#,
            "profiles.\"x\".args",
        ),
        (
            "x",
            r#"{"program": "C:\\a.exe", "args": ["a", 2]}"#,
            "profiles.\"x\".args[1]",
        ),
        (
            "x",
            r#"{"program": "C:\\a.exe", "Args": []}"#,
            "profiles.\"x\".Args",
        ),
    ] {
        let text = format!(r#"{{"profiles": {{"{name}": {value}, "good": {TOOL}}}}}"#);
        let (settings, problems) = load(text.as_bytes());
        assert_eq!(problems.len(), 1, "{text}: {problems:?}");
        if !at.is_empty() {
            assert_eq!(problems[0].at, at, "{text}");
        }
        assert!(problems[0].text.ends_with("ignored"), "{}", problems[0]);
        assert!(!problems[0].whole_file && !problems[0].warning);
        assert_eq!(settings.profiles.keys().collect::<Vec<_>>(), ["good"]);
    }
    let longest = "a".repeat(MAX_PROFILE_NAME);
    let settings = clean_load(&format!(r#"{{"profiles": {{"{longest}": {TOOL}}}}}"#));
    assert_eq!(settings.profiles.len(), 1);
    let (settings, problems) = load(br#"{"profiles": []}"#);
    assert!(settings.profiles.is_empty());
    assert_eq!(problems[0].at, "profiles");
}

#[test]
fn built_in_profiles_resolve_to_what_the_machine_has() {
    let settings = Settings::default();
    let cases: [(&str, &str, &[&str]); 5] = [
        ("powershell", r"C:\bin\powershell.exe", &["-NoLogo"]),
        ("cmd", r"C:\bin\cmd.exe", &[]),
        ("wsl", r"C:\bin\wsl.exe", &[]),
        (
            "wsl:Ubuntu-22.04",
            r"C:\bin\wsl.exe",
            &["-d", "Ubuntu-22.04"],
        ),
        ("wsl:a_b.c", r"C:\bin\wsl.exe", &["-d", "a_b.c"]),
    ];
    for (name, program, args) in cases {
        let command = ShellCommand::new(program, args.iter().copied());
        assert_eq!(settings.resolve(&named(name), find), Ok(command), "{name}");
    }
    assert_eq!(
        settings.resolve(&named("pwsh"), find),
        Err(ResolveError::NotFound {
            name: "pwsh".to_owned(),
            program: "pwsh.exe"
        })
    );
    let longest = format!("wsl:{}", "d".repeat(MAX_PROFILE_NAME));
    assert!(settings.resolve(&named(&longest), find).is_ok());
    for bad in [
        format!("{longest}d"),
        "wsl:".into(),
        "wsl:a;b".into(),
        "wsl:--shutdown".into(),
        "wsl:-u".into(),
        "wsl:.".into(),
        "wsl:..".into(),
        "wsl:_a".into(),
    ] {
        assert_eq!(
            settings.resolve(&named(&bad), find),
            Err(ResolveError::Distribution { name: bad.clone() }),
        );
    }
}

#[test]
fn a_profile_of_the_settings_resolves_and_replaces_a_built_in_one() {
    let settings = clean_load(&format!(
        r#"{{"profiles": {{"mine": {TOOL}, "cmd": {TOOL}}}}}"#
    ));
    for name in ["mine", "cmd"] {
        // The machine is not asked.
        assert_eq!(settings.resolve(&named(name), |_| None), Ok(tool()));
    }
    let command = ShellRef::Command(tool());
    assert_eq!(settings.resolve(&command, |_| None), Ok(tool()));
    let error = settings.resolve(&named("nope"), find);
    let known = ["powershell", "pwsh", "cmd", "wsl", "mine"].map(str::to_owned);
    assert_eq!(
        error,
        Err(ResolveError::Unknown {
            name: "nope".to_owned(),
            known: known.to_vec()
        })
    );
}

#[test]
fn a_distribution_name_starts_with_a_letter_or_a_digit() {
    for name in ["wsl:U", "wsl:2", "wsl:a-", "wsl:a.."] {
        assert_eq!(Settings::default().check_profile(name), Ok(()), "{name}");
    }
}

#[test]
fn the_command_prompt_is_told_by_the_program() {
    for (program, cmd) in [
        (r"C:\Windows\System32\cmd.exe", true),
        (r"C:\a\CMD.EXE", true),
        (r"C:\a\cmder.exe", false),
        (r"C:\cmd\sh.exe", false),
    ] {
        let command = ShellCommand::new(program, Vec::<String>::new());
        assert_eq!(is_cmd(&command), cmd, "{program}");
    }
    let settings = clean_load(
        r#"{"profiles": {
            "prompt": {"program": "C:\\Windows\\System32\\cmd.exe"},
            "cmd": {"program": "C:\\sh.exe"}
        }, "shell": "prompt"}"#,
    );
    assert!(settings.runs_cmd(None));
    assert!(settings.runs_cmd(Some(&named("prompt"))));
    assert!(!settings.runs_cmd(Some(&named("cmd"))));
    assert!(!settings.runs_cmd(Some(&named("powershell"))));
    assert!(Settings::default().runs_cmd(Some(&named("cmd"))));
    assert!(!Settings::default().runs_cmd(None));
}

#[test]
fn wsl_is_told_by_the_program() {
    for (program, wsl) in [
        (r"C:\Windows\System32\wsl.exe", true),
        (r"C:\a\WSL.EXE", true),
        (r"C:\a\wsl", true),
        (r"C:\a\wslg.exe", false),
        (r"C:\wsl\cmd.exe", false),
    ] {
        let command = ShellCommand::new(program, Vec::<String>::new());
        assert_eq!(is_wsl(&command), wsl, "{program}");
    }
    let settings = clean_load(
        r#"{"profiles": {
            "linux": {"program": "C:\\Windows\\System32\\wsl.exe", "args": ["-d", "x"]},
            "wsl": {"program": "C:\\sh.exe"}
        }, "shell": "linux"}"#,
    );
    assert!(settings.runs_wsl(None));
    assert!(settings.runs_wsl(Some(&named("linux"))));
    assert!(settings.runs_wsl(Some(&named("wsl:Debian"))));
    assert!(!settings.runs_wsl(Some(&named("wsl"))));
    assert!(!settings.runs_wsl(Some(&named("cmd"))));
    assert!(!settings.runs_wsl(Some(&named("nope"))));
    assert!(!settings.runs_wsl(Some(&ShellRef::Command(tool()))));
    assert!(!Settings::default().runs_wsl(None));
    assert!(Settings::default().runs_wsl(Some(&named("wsl"))));
}

#[test]
fn the_session_is_restored_only_when_asked_for() {
    assert!(!Settings::default().restore_session);
    assert!(clean_load(r#"{"restore_session": true}"#).restore_session);
    assert!(!clean_load(r#"{"restore_session": false}"#).restore_session);
    let (settings, problems) = load(br#"{"restore_session": "yes"}"#);
    assert!(!settings.restore_session);
    assert_eq!(
        shown(&problems),
        ["restore_session: expected true or false; using false"]
    );
}
