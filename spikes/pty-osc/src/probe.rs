//! Shows where the crate's `LoadLibraryW("conpty.dll")` picks a DLL from.
//!
//! A harmless system DLL (`version.dll`) is copied under the name `conpty.dll`
//! into a directory inside `target/`, and a child copy of this program starts
//! one PTY with that directory as its current directory or on its `PATH`.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use crate::session::Session;
use crate::win;

pub fn child(mode: Option<&str>) -> Result<(), String> {
    if mode == Some("restricted") {
        win::restrict_dll_search().map_err(|e| format!("SetDefaultDllDirectories: {e}"))?;
    }
    let session = Session::spawn("cmd.exe", &["/d", "/c", "exit"])?;
    println!("conpty.dll loaded: {:?}", win::loaded_module("conpty.dll"));
    session.close();
    Ok(())
}

pub fn parent() -> Result<(), String> {
    let exe = env::current_exe().map_err(|e| format!("own path: {e}"))?;
    let exe_dir = exe.parent().ok_or("own path has no parent")?;
    let plant_dir = exe_dir.join("dll-plant");
    let planted = plant_dir.join("conpty.dll");
    let windows = env::var_os("SystemRoot").ok_or("SystemRoot is not set")?;
    let source = PathBuf::from(windows).join(r"System32\version.dll");
    fs::create_dir_all(&plant_dir).map_err(|e| format!("create {plant_dir:?}: {e}"))?;
    fs::copy(&source, &planted).map_err(|e| format!("copy {source:?}: {e}"))?;

    let result = runs(&exe, exe_dir, &plant_dir);

    fs::remove_file(&planted).map_err(|e| format!("remove {planted:?}: {e}"))?;
    remove_dir_when_released(&plant_dir)?;
    result
}

/// The conhost of the last probe keeps its current directory open for a moment
/// after the probe has exited.
fn remove_dir_when_released(dir: &Path) -> Result<(), String> {
    let start = Instant::now();
    loop {
        match fs::remove_dir(dir) {
            Ok(()) => return Ok(()),
            Err(e) if start.elapsed() >= Duration::from_secs(10) => {
                return Err(format!("remove {dir:?}: {e}"));
            }
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    }
}

fn runs(exe: &Path, exe_dir: &Path, plant_dir: &Path) -> Result<(), String> {
    let mut path = OsString::from(plant_dir);
    path.push(";");
    path.push(env::var_os("PATH").unwrap_or_default());

    for (label, mode, in_cwd) in [
        (
            "planted in current directory, default search",
            "plain",
            true,
        ),
        ("planted on PATH, default search", "plain", false),
        (
            "planted in current directory, restricted search",
            "restricted",
            true,
        ),
        ("planted on PATH, restricted search", "restricted", false),
    ] {
        let mut command = Command::new(exe);
        command.args(["--dll-probe-child", mode]);
        if in_cwd {
            command.current_dir(plant_dir);
        } else {
            command.current_dir(exe_dir).env("PATH", &path);
        }
        let output = command.output().map_err(|e| format!("run probe: {e}"))?;
        println!(
            "  {label}: {}{}",
            String::from_utf8_lossy(&output.stdout).trim(),
            String::from_utf8_lossy(&output.stderr).trim(),
        );
    }
    Ok(())
}
