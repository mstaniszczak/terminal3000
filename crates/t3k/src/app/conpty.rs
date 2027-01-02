//! The two files that replace the console host of Windows when both lie beside
//! the program: `conpty.dll`, which each new pane loads, and `OpenConsole.exe`,
//! which that library starts. With one of them alone the panes silently get the
//! host of Windows, so the user is told.

use std::path::Path;

use crate::branding::EXE_NAME;

pub const LIBRARY: &str = "conpty.dll";
pub const HOST: &str = "OpenConsole.exe";

/// What to tell the user if only one of the two files is in `directory`.
pub fn half_a_pair(directory: &Path) -> Option<String> {
    let (present, missing) = match (
        directory.join(LIBRARY).is_file(),
        directory.join(HOST).is_file(),
    ) {
        (true, false) => (LIBRARY, HOST),
        (false, true) => (HOST, LIBRARY),
        _ => return None,
    };
    Some(format!(
        "{present} is beside {EXE_NAME}.exe but {missing} is not, so panes use the console host \
         of Windows; put both files there or remove {present}"
    ))
}

#[cfg(test)]
mod tests {
    use t3k_core::ShellCommand;

    use super::super::preferences::{Editor, Preferences};
    use super::super::{ClipboardChoice, Serve, Settings, start_tabs};
    use super::*;
    use crate::frame::recovery::DeviceKind;

    /// The warning used to replace what else the start had to say.
    #[test]
    fn the_warning_replaces_no_other_message() {
        let directory =
            std::env::temp_dir().join(format!("t3k-conpty-shown-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("a scratch folder");
        let file = directory.join("settings.json");
        std::fs::write(&file, "{}").expect("the settings file");
        let system = crate::platform::system_directory().expect("the system");
        let shell = ShellCommand::new(system.join("cmd.exe"), ["/d", "/k"]);
        let settings = Settings {
            shells: vec![shell.clone()],
            cells: (80, 24),
            device: DeviceKind::Warp,
            activate: false,
            clipboard: ClipboardChoice::Private(None),
            trace_input: false,
            preferences: Preferences::load(
                Some(file),
                Editor::Recorded(Vec::new()),
                Path::new(&system),
            ),
            serve: Serve::Nobody,
        };
        let app = start_tabs(settings, 1, 1, (1, 1), shell).expect("the application");
        {
            let mut app = app.borrow_mut();
            let pane = app.win.focus;
            let shown = |app: &super::super::App| {
                let slot = app.win.panes.get(pane).expect("the pane");
                slot.error.clone()
            };
            app.show_if_quiet(pane, "half a pair".to_owned());
            assert_eq!(shown(&app).as_deref(), Some("half a pair"));
            app.show_error(pane, "settings.json: 1 problem".to_owned());
            app.show_if_quiet(pane, "half a pair".to_owned());
            assert_eq!(shown(&app).as_deref(), Some("settings.json: 1 problem"));
            app.close();
        }
        std::fs::remove_dir_all(&directory).expect("cleared away");
    }

    #[test]
    fn only_one_file_of_the_two_is_told_of() {
        let directory =
            std::env::temp_dir().join(format!("t3k-conpty-pair-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("a scratch folder");
        assert_eq!(half_a_pair(&directory), None);

        std::fs::write(directory.join(LIBRARY), []).expect("the library");
        let told = half_a_pair(&directory).expect("a warning");
        assert!(told.starts_with("conpty.dll is beside "), "{told}");
        assert!(told.contains("but OpenConsole.exe is not"), "{told}");

        std::fs::write(directory.join(HOST), []).expect("the host");
        assert_eq!(half_a_pair(&directory), None);

        std::fs::remove_file(directory.join(LIBRARY)).expect("the library goes");
        let told = half_a_pair(&directory).expect("a warning");
        assert!(told.starts_with("OpenConsole.exe is beside "), "{told}");
        assert!(told.ends_with("remove OpenConsole.exe"), "{told}");

        std::fs::remove_dir_all(&directory).expect("cleared away");
    }
}
