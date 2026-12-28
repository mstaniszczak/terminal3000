//! Where the settings file of Claude Code is, and what its backup is called.
//! From values only; nothing here looks at the file system or the environment.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The variable that moves the folder of Claude Code.
pub const CONFIG_DIR_VARIABLE: &str = "CLAUDE_CONFIG_DIR";
/// The folder of Claude Code in a home directory.
const HOME_FOLDER: &str = ".claude";
const FILE_NAME: &str = "settings.json";

/// The user settings file on Windows, from the values of `CLAUDE_CONFIG_DIR`
/// and `USERPROFILE`. An empty value counts as not set.
pub fn windows_file(
    config_dir: Option<&OsStr>,
    profile: Option<&OsStr>,
) -> Result<PathBuf, String> {
    let full = |name: &str, value: &OsStr| {
        let path = Path::new(value);
        if path.is_absolute() {
            Ok(path.to_owned())
        } else {
            Err(format!(
                "{name} is not a full path: '{}'; name the file with --file",
                path.display()
            ))
        }
    };
    let set = |value: Option<&OsStr>| value.is_some_and(|value| !value.is_empty());
    let folder = match (config_dir, profile) {
        (Some(folder), _) if set(config_dir) => full(CONFIG_DIR_VARIABLE, folder)?,
        (_, Some(home)) if set(profile) => full("USERPROFILE", home)?.join(HOME_FOLDER),
        _ => return Err("USERPROFILE is not set; name the file with --file".to_owned()),
    };
    Ok(folder.join(FILE_NAME))
}

/// The user settings file in a Linux system, from the values of
/// `CLAUDE_CONFIG_DIR` and `HOME` there. An empty value counts as not set.
pub fn linux_file(config_dir: &str, home: &str) -> Result<String, String> {
    let (name, folder, below) = if config_dir.is_empty() {
        ("HOME", home, Some(HOME_FOLDER))
    } else {
        (CONFIG_DIR_VARIABLE, config_dir, None)
    };
    if !folder.starts_with('/') || folder.chars().any(char::is_control) {
        return Err(format!(
            "{name} in the distribution is not a full path; name the file with --file"
        ));
    }
    let folder = folder.trim_end_matches('/');
    Ok(match below {
        Some(below) => format!("{folder}/{below}/{FILE_NAME}"),
        None => format!("{folder}/{FILE_NAME}"),
    })
}

/// What is put after the name of a file to name its backup, made at
/// `unix_seconds`: `t3k-20260131T235959Z`. The full name ends in `.bak`, and
/// has a number before that if it is taken.
pub fn backup_suffix(unix_seconds: u64) -> String {
    let (days, seconds) = (unix_seconds / 86_400, unix_seconds % 86_400);
    // The civil date of a day number, by eras of 400 years that begin on
    // 1 March 0000, so that the leap day is the last day of a year.
    let day = days + 719_468;
    let (era, of_era) = (day / 146_097, day % 146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * march_month + 2) / 5 + 1;
    let month = if march_month < 10 {
        march_month + 3
    } else {
        march_month - 9
    };
    let year = era * 400 + year_of_era + u64::from(month <= 2);
    format!(
        "t3k-{year:04}{month:02}{day:02}T{:02}{:02}{:02}Z",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows(config_dir: Option<&str>, profile: Option<&str>) -> Result<PathBuf, String> {
        windows_file(config_dir.map(OsStr::new), profile.map(OsStr::new))
    }

    #[test]
    fn the_windows_file_is_in_the_profile_unless_the_folder_is_moved() {
        let usual = Ok(PathBuf::from(r"C:\Users\me\.claude\settings.json"));
        assert_eq!(windows(None, Some(r"C:\Users\me")), usual);
        assert_eq!(windows(Some(""), Some(r"C:\Users\me")), usual);
        for profile in [Some(r"C:\Users\me"), None] {
            assert_eq!(
                windows(Some(r"D:\conf dir"), profile),
                Ok(PathBuf::from(r"D:\conf dir\settings.json"))
            );
        }
        for (config_dir, profile, word) in [
            (None, None, "USERPROFILE is not set"),
            (None, Some(""), "USERPROFILE is not set"),
            (None, Some("me"), "USERPROFILE is not a full path"),
            (
                Some("conf"),
                Some(r"C:\Users\me"),
                "CLAUDE_CONFIG_DIR is not a full path: 'conf'",
            ),
        ] {
            let why = windows(config_dir, profile).expect_err(word);
            assert!(why.contains(word), "{why}");
            assert!(why.contains("--file"), "{why}");
        }
    }

    #[test]
    fn the_linux_file_is_in_the_home_unless_the_folder_is_moved() {
        for (config_dir, home, file) in [
            ("", "/home/me", "/home/me/.claude/settings.json"),
            ("", "/home/me/", "/home/me/.claude/settings.json"),
            ("", "/", "/.claude/settings.json"),
            ("/srv/a b/ż", "/home/me", "/srv/a b/ż/settings.json"),
            ("/srv/conf/", "", "/srv/conf/settings.json"),
        ] {
            assert_eq!(linux_file(config_dir, home), Ok(file.to_owned()));
        }
        for (config_dir, home, name) in [
            ("", "", "HOME"),
            ("", "home/me", "HOME"),
            ("", "/home/a\nb", "HOME"),
            ("conf", "/home/me", "CLAUDE_CONFIG_DIR"),
            (r"C:\conf", "/home/me", "CLAUDE_CONFIG_DIR"),
        ] {
            let why = linux_file(config_dir, home).expect_err(home);
            assert!(why.starts_with(name), "{why}");
        }
    }

    #[test]
    fn a_backup_is_named_by_the_time_in_utc() {
        for (seconds, name) in [
            (0, "t3k-19700101T000000Z"),
            (951_782_399, "t3k-20000228T235959Z"),
            (951_782_400, "t3k-20000229T000000Z"),
            (1_735_689_599, "t3k-20241231T235959Z"),
            (1_798_452_672, "t3k-20261228T101112Z"),
            (4_107_542_400, "t3k-21000301T000000Z"),
        ] {
            assert_eq!(backup_suffix(seconds), name, "{seconds}");
        }
    }
}
