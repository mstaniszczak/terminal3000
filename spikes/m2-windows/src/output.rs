//! Where result lines go: stdout and, when asked for, a file they are appended
//! to.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

pub struct Output {
    file: Option<File>,
}

impl Output {
    pub fn open(path: Option<&Path>) -> Result<Self, String> {
        let Some(path) = path else {
            return Ok(Self { file: None });
        };
        let failed = |e: std::io::Error| format!("opening {}: {e}", path.display());
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(failed)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(failed)?;
        Ok(Self { file: Some(file) })
    }

    /// `println!` would panic on a closed pipe.
    pub fn line(&mut self, line: &str) -> Result<(), String> {
        writeln!(std::io::stdout(), "{line}")
            .map_err(|e| format!("writing to stdout failed: {e}"))?;
        if let Some(file) = &mut self.file {
            writeln!(file, "{line}").map_err(|e| format!("writing the result file: {e}"))?;
        }
        Ok(())
    }
}
