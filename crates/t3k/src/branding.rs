//! Single place for the product name.
//!
//! "Terminal 3000" and `t3k` are working names. Everything that shows or
//! derives a name (window titles, the settings directory, the named pipe,
//! environment variable prefixes) must take it from here, so a rename is a
//! change in this file plus the `[[bin]]` name in `Cargo.toml`.

/// The one literal of the name, for the constants that are built from it.
macro_rules! app_name {
    () => {
        "Terminal 3000"
    };
}

/// Human-readable product name.
pub const APP_NAME: &str = app_name!();

/// The menu item that opens the About window; `&` marks its access key.
pub const ABOUT_LABEL: &str = concat!("&About ", app_name!());

/// The title of the About window.
pub const ABOUT_TITLE: &str = concat!("About ", app_name!());

/// What the product is, in one sentence.
pub const DESCRIPTION: &str =
    "A light, fast terminal for Windows with tabs, splits, layouts and Claude Code alerts.";

/// Where the project lives.
pub const PROJECT_URL: &str = "https://github.com/mstaniszczak/terminal3000";

/// Identifier used for the settings directory (`%APPDATA%\<APP_ID>`) and
/// other machine-facing names.
pub const APP_ID: &str = "terminal3000";

/// Executable name without the extension. Taken from the `[[bin]]` name in
/// `Cargo.toml`, which is its only source.
pub const EXE_NAME: &str = env!("CARGO_BIN_NAME");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_id_is_safe_for_paths_and_pipe_names() {
        assert!(!APP_ID.is_empty());
        assert!(
            APP_ID
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        );
    }
}
