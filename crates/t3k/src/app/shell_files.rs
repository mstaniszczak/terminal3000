//! The files that a shell has to read for its hook, kept below
//! `%LOCALAPPDATA%\<APP_ID>\shell`: today the start-up file of zsh in WSL.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use t3k_core::integration::{ZSH_STARTUP, ZSH_STARTUP_FILE};

use crate::branding::APP_ID;

/// The folder to name to zsh, below the value of `%LOCALAPPDATA%`, holding its
/// start-up file as this program writes it.
///
/// The file is read and compared each time, and written only if it differs: a
/// folder named to zsh without it would keep zsh from the files of the user.
pub fn zsh_folder(local_app_data: Option<OsString>) -> Result<String, String> {
    let base = local_app_data
        .map(PathBuf::from)
        .filter(|base| base.is_absolute())
        .ok_or_else(|| {
            "zsh is not set up to report its folder: %LOCALAPPDATA% is not set to a full path"
                .to_owned()
        })?;
    let folder = base.join(APP_ID).join("shell").join("zsh");
    let failed = |why: String| {
        format!(
            "zsh is not set up to report its folder: {}: {why}",
            folder.join(ZSH_STARTUP_FILE).display()
        )
    };
    let text = folder
        .to_str()
        .ok_or_else(|| failed("the path is not valid Unicode".to_owned()))?
        .to_owned();
    keep(&folder, ZSH_STARTUP_FILE, ZSH_STARTUP.as_bytes())
        .map_err(|error| failed(error.to_string()))?;
    Ok(text)
}

/// Makes `name` in `folder` hold `content`. A shell that starts meanwhile,
/// of this run or another, reads the file that was there or the whole new one.
fn keep(folder: &Path, name: &str, content: &[u8]) -> io::Result<()> {
    let file = folder.join(name);
    let holds = || fs::read(&file).is_ok_and(|found| found == content);
    if holds() {
        return Ok(());
    }
    fs::create_dir_all(folder)?;
    let new = folder.join(format!("{name}.{}.new", std::process::id()));
    let written = fs::write(&new, content).and_then(|()| fs::rename(&new, &file));
    match written {
        Ok(()) => Ok(()),
        Err(error) => {
            // What is left of the attempt is of no use to anyone.
            let _ = fs::remove_file(&new);
            // Another run may have put the same there just now.
            if holds() { Ok(()) } else { Err(error) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own, removed again.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("t3k-{name}-{}", std::process::id()));
            fs::create_dir_all(&path).expect("made");
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .expect("read")
            .map(|entry| entry.expect("entry").file_name().display().to_string())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_start_up_file_is_written_and_put_right() {
        let base = Scratch::new("shell-files");
        let folder = zsh_folder(Some(base.0.clone().into())).expect("a folder");
        assert_eq!(
            PathBuf::from(&folder),
            base.0.join(APP_ID).join("shell").join("zsh")
        );
        let file = Path::new(&folder).join(".zshenv");
        assert_eq!(fs::read(&file).expect("read"), ZSH_STARTUP.as_bytes());
        // As it is: left alone.
        let before = fs::metadata(&file)
            .and_then(|m| m.modified())
            .expect("time");
        std::thread::sleep(std::time::Duration::from_millis(30));
        zsh_folder(Some(base.0.clone().into())).expect("a folder");
        let after = fs::metadata(&file)
            .and_then(|m| m.modified())
            .expect("time");
        assert_eq!(before, after);
        // Changed, or gone: written again, and nothing else is left.
        fs::write(&file, "changed").expect("written");
        zsh_folder(Some(base.0.clone().into())).expect("a folder");
        assert_eq!(fs::read(&file).expect("read"), ZSH_STARTUP.as_bytes());
        fs::remove_file(&file).expect("removed");
        zsh_folder(Some(base.0.clone().into())).expect("a folder");
        assert_eq!(names(Path::new(&folder)), [".zshenv"]);
    }

    #[test]
    fn a_folder_that_cannot_be_made_is_said() {
        for value in [None, Some(OsString::from("relative"))] {
            let error = zsh_folder(value).expect_err("refused");
            assert!(error.contains("%LOCALAPPDATA%"), "{error}");
        }
        // A file where the folder would go.
        let base = Scratch::new("shell-files-refused");
        fs::write(base.0.join(APP_ID), "").expect("written");
        let error = zsh_folder(Some(base.0.clone().into())).expect_err("refused");
        assert!(error.contains(".zshenv"), "{error}");
    }
}
