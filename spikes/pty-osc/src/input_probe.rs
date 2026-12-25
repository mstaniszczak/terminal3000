//! `pty-osc input-probe`: what gets through the system ConPTY in both
//! directions, and what Claude Code does with it.
//!
//! `input-probe [all|a|b|c-start|c-keys] [windows|wsl|wsl-inner] [KEY=VALUE..]`
//!
//! Part C never sends anything a model would see: only `/help`, the candidate
//! key sequences and `x`, and it types nothing unless the normal prompt shows.

use std::collections::HashMap;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf, Prefix};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use alacritty_terminal::term::Config;

use crate::seqlog;
use crate::session::Session;
use crate::tap::lock;
use crate::win;

pub const WATCHDOG: Duration = Duration::from_secs(600);
const DISTRO: &str = "Ubuntu-22.04";
/// Claude Code is started here; the owner has already trusted this directory.
const PROJECT_DIR: &str = r"D:\terminal3000";
/// Set in the relaunched copy, whose environment is already cleaned.
const CLEAN_MARK: &str = "T3K_PROBE_CLEAN";
const START: Duration = Duration::from_secs(30);
/// Typed after each input case. It needs no modifier key, so it adds no extra
/// records, and no tested sequence contains it.
const MARKER: u8 = b'=';

/// Byte sequences written to the PTY in part A.
const INPUT_CASES: [(&str, &str); 19] = [
    ("CSI 13;2u (kitty Shift+Enter)", "\x1b[13;2u"),
    ("CSI 27;2;13~ (modifyOtherKeys)", "\x1b[27;2;13~"),
    ("ESC CR", "\x1b\r"),
    ("LF", "\n"),
    ("CR", "\r"),
    (
        "win32-input-mode Shift+Enter down+up",
        "\x1b[13;28;13;1;16;1_\x1b[13;28;13;0;16;1_",
    ),
    ("CSI 97;5u (kitty Ctrl+A)", "\x1b[97;5u"),
    ("0x7F", "\x7f"),
    ("0x08", "\x08"),
    ("UTF-8 a-ogonek", "ą"),
    ("UTF-8 L-stroke", "Ł"),
    ("bracketed paste", "\x1b[200~text\x1b[201~"),
    ("focus in CSI I", "\x1b[I"),
    ("SGR mouse press", "\x1b[<0;10;5M"),
    (
        "extra: bracketed paste with CR inside",
        "\x1b[200~a\rb\x1b[201~",
    ),
    ("extra: CSI 27u (kitty Esc)", "\x1b[27u"),
    ("extra: CSI 99;5u (kitty Ctrl+C)", "\x1b[99;5u"),
    ("extra: SGR mouse release", "\x1b[<0;10;5m"),
    ("extra: SGR wheel up", "\x1b[<64;10;5M"),
];

/// Byte sequences the child writes in part B.
const OUTPUT_CASES: [(&str, &str); 22] = [
    ("CSI > 1 u", "\x1b[>1u"),
    ("CSI ? u (after push)", "\x1b[?u"),
    ("CSI = 1;1 u", "\x1b[=1;1u"),
    ("CSI < u", "\x1b[<u"),
    ("CSI ? u (after pop)", "\x1b[?u"),
    ("CSI > 4;2 m", "\x1b[>4;2m"),
    ("extra: CSI ? 4 m", "\x1b[?4m"),
    ("CSI ? 2026 $ p", "\x1b[?2026$p"),
    ("CSI ? 2004 h", "\x1b[?2004h"),
    ("CSI ? 1004 h", "\x1b[?1004h"),
    ("CSI ? 1000 h + 1006 h", "\x1b[?1000h\x1b[?1006h"),
    ("CSI ? 1049 h", "\x1b[?1049h"),
    ("CSI ? 1049 l", "\x1b[?1049l"),
    ("CSI c (DA1)", "\x1b[c"),
    ("CSI 6 n (DSR)", "\x1b[6n"),
    ("extra: CSI > c (DA2)", "\x1b[>c"),
    ("extra: CSI > 0 q (XTVERSION)", "\x1b[>0q"),
    ("extra: OSC 11 ? (background)", "\x1b]11;?\x07"),
    ("extra: CSI ? 1004 $ p", "\x1b[?1004$p"),
    ("extra: CSI > 4;0 m", "\x1b[>4;0m"),
    ("extra: CSI ? u + CSI c in one write", "\x1b[?u\x1b[c"),
    ("extra: CSI ? 2026 h, text, l", "\x1b[?2026hsync\x1b[?2026l"),
];

/// Candidates for Shift+Enter in part C; the last one is the control.
const CANDIDATES: [(&str, &str); 6] = [
    ("CSI 13;2u", "\x1b[13;2u"),
    ("CSI 27;2;13~", "\x1b[27;2;13~"),
    ("ESC CR", "\x1b\r"),
    ("LF", "\n"),
    (
        "win32-input-mode Shift+Enter",
        "\x1b[13;28;13;1;16;1_\x1b[13;28;13;0;16;1_",
    ),
    ("CR (control: plain Enter)", "\r"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Platform {
    Windows,
    Wsl,
    /// Claude Code under `script(1)` inside WSL, to see its own writes before
    /// ConPTY handles them.
    WslInner,
}

pub fn run(args: &[String]) -> Result<(), String> {
    if env::var_os(CLEAN_MARK).is_none() {
        return relaunch_clean(args);
    }
    // A `conpty.dll` found on PATH would silently change every result.
    win::restrict_dll_search().map_err(|e| format!("SetDefaultDllDirectories: {e}"))?;
    let part = args.first().map_or("all", String::as_str);
    let rest = args.get(1..).unwrap_or_default();
    let result = match part {
        "a" => part_a(),
        "b" => part_b(),
        "c-start" => part_c_start(rest),
        "c-keys" => part_c_keys(rest),
        "all" => part_a()
            .and_then(|()| part_b())
            .and_then(|()| part_c_start(&[]))
            .and_then(|()| part_c_keys(&[])),
        other => Err(format!(
            "unknown part {other:?}; use all, a, b, c-start or c-keys"
        )),
    };
    println!(
        "\nconpty.dll loaded in this process: {:?}",
        win::loaded_module("conpty.dll")
    );
    result
}

/// Whether a variable must not reach the children. The probe starts Claude
/// Code itself; variables left by another instance of it, or by the terminal
/// the spike is started from, would change what the child does.
fn is_removed_env(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    name.starts_with("CLAUDE")
        || name.starts_with("ANTHROPIC")
        || [
            // Set by a running instance of Claude Code.
            "AI_AGENT",
            "COREPACK_ENABLE_AUTO_PIN",
            "GIT_EDITOR",
            "NODEFAULTCURRENTDIRECTORYINEXEPATH",
            // They describe the outer terminal and shell, not ours.
            "WT_SESSION",
            "WT_PROFILE_ID",
            "TERM",
            "SHELL",
            "MSYSTEM",
        ]
        .contains(&name.as_str())
}

/// Drop the removed variables from a `WSLENV` list.
fn clean_wslenv(value: &str) -> String {
    value
        .split(':')
        .filter(|entry| {
            let name = entry.split('/').next().unwrap_or_default();
            !name.is_empty() && !is_removed_env(name)
        })
        .collect::<Vec<_>>()
        .join(":")
}

/// Run this program again without the inherited variables. `Options::env` of the
/// crate can only add variables, so they have to go from our own environment.
fn relaunch_clean(args: &[String]) -> Result<(), String> {
    let exe = env::current_exe().map_err(|e| format!("own path: {e}"))?;
    let mut command = Command::new(exe);
    command.arg("input-probe").args(args).env(CLEAN_MARK, "1");
    let mut removed: Vec<OsString> = env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| name.to_str().is_some_and(is_removed_env))
        .collect();
    removed.sort();
    for name in &removed {
        command.env_remove(name);
    }
    if let Some(list) = env::var_os("WSLENV") {
        command.env("WSLENV", clean_wslenv(&list.to_string_lossy()));
    }
    println!("removed from the children's environment: {removed:?}");
    let status = command.status().map_err(|e| format!("relaunch: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("the probe failed: {status}"))
    }
}

/// `D:\a\b` as WSL sees it: `/mnt/d/a/b`.
fn wsl_path(path: &Path) -> Result<String, String> {
    let bad = || format!("no WSL form for {path:?}");
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return Err(bad());
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return Err(bad());
    };
    let mut result = format!("/mnt/{}", char::from(letter.to_ascii_lowercase()));
    for part in parts {
        match part {
            Component::RootDir => {}
            Component::Normal(name) => {
                result.push('/');
                result.push_str(name.to_str().ok_or_else(bad)?);
            }
            _ => return Err(bad()),
        }
    }
    Ok(result)
}

/// The directory of this executable, inside `target/`.
fn out_dir() -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|e| format!("own path: {e}"))?;
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "own path has no parent".to_owned())
}

fn utf8(path: &Path) -> Result<&str, String> {
    path.to_str().ok_or_else(|| format!("not UTF-8: {path:?}"))
}

/// A file the child writes to, plus the `.ready` file next to it.
struct ChildLog {
    path: PathBuf,
    ready: PathBuf,
}

impl ChildLog {
    fn new(name: &str) -> Result<Self, String> {
        let path = out_dir()?.join(name);
        let ready = out_dir()?.join(format!("{name}.ready"));
        for old in [&path, &ready] {
            if let Err(err) = fs::remove_file(old)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!("remove {old:?}: {err}"));
            }
        }
        Ok(Self { path, ready })
    }

    /// Empty while the child has not written anything.
    fn read(&self) -> Vec<u8> {
        fs::read(&self.path).unwrap_or_default()
    }

    fn wait_ready(&self, session: &Session) -> Result<(), String> {
        if session.wait(START, |_| self.ready.exists()) {
            Ok(())
        } else {
            let raw = lock(&session.tap).raw.escape_ascii().to_string();
            Err(format!("the child never became ready; it wrote: {raw}"))
        }
    }

    /// Wait at least `least`, then until the file has not grown for 300 ms.
    fn settle(&self, least: Duration) {
        let start = Instant::now();
        let mut len = self.read().len();
        let mut changed = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(50));
            let now = self.read().len();
            if now != len {
                len = now;
                changed = Instant::now();
            }
            if start.elapsed() >= least && changed.elapsed() >= Duration::from_millis(300) {
                return;
            }
        }
    }
}

fn helper() -> Result<String, String> {
    let path = out_dir()?.join("conprobe.exe");
    if !path.is_file() {
        return Err(format!("{path:?} is missing; run `cargo build --release`"));
    }
    // The crate does not quote the program.
    Ok(format!("\"{}\"", utf8(&path)?))
}

/// Write a bash script and return its WSL path.
fn script(name: &str, body: &str) -> Result<String, String> {
    let path = out_dir()?.join(name);
    fs::write(&path, body).map_err(|e| format!("write {path:?}: {e}"))?;
    wsl_path(&path)
}

fn hex(bytes: &[u8]) -> String {
    let parts: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    parts.join(" ")
}

// --- Part A ---------------------------------------------------------------

#[derive(Clone, Copy)]
enum InputChild {
    Helper(&'static str),
    WslCat,
}

fn part_a() -> Result<(), String> {
    for (label, child) in [
        (
            "Windows helper, bytes, VT input on",
            InputChild::Helper("bytes"),
        ),
        (
            "Windows helper, INPUT_RECORD, VT input on",
            InputChild::Helper("records-vt"),
        ),
        (
            "Windows helper, INPUT_RECORD, VT input off",
            InputChild::Helper("records"),
        ),
        ("WSL, raw mode, cat", InputChild::WslCat),
    ] {
        println!("\n=== A: {label} ===");
        input_child(child)?;
    }
    Ok(())
}

fn input_child(child: InputChild) -> Result<(), String> {
    let records = matches!(child, InputChild::Helper(mode) if mode != "bytes");
    let (session, log) = match child {
        InputChild::Helper(mode) => {
            let log = ChildLog::new(&format!("input-a-{mode}.log"))?;
            let session = Session::spawn_with(&helper()?, &[mode, utf8(&log.path)?], true)?;
            (session, log)
        }
        InputChild::WslCat => {
            let log = ChildLog::new("input-a-wsl.log")?;
            // `min 0 time 80`: cat sees the end of input after 8 s of silence.
            let body = "#!/bin/bash\n\
                        stty raw -echo min 0 time 80 || exit 1\n\
                        printf '\\033[?2004h\\033[?1004h\\033[?1000h\\033[?1006h'\n\
                        : > \"$1.ready\"\n\
                        exec cat > \"$1\"\n";
            let script = script("input-a.sh", body)?;
            let target = wsl_path(&log.path)?;
            let session = Session::spawn_with(
                "wsl.exe",
                &["-d", DISTRO, "--exec", "bash", &script, &target],
                true,
            )?;
            (session, log)
        }
    };
    log.wait_ready(&session)?;
    thread::sleep(Duration::from_millis(700));
    println!(
        "  ConPTY output before the first case: {}",
        lock(&session.tap).raw.escape_ascii()
    );
    println!("  replies sent by Term so far: {:?}", replies(&session));

    for (label, bytes) in INPUT_CASES {
        let start = log.read().len();
        session.send(bytes);
        log.settle(Duration::from_millis(600));
        let before_marker = log.read().len() - start;
        session.send(char::from(MARKER).encode_utf8(&mut [0; 4]));
        let arrived = session.wait(Duration::from_secs(5), |_| {
            let all = log.read();
            let new = all.get(start..).unwrap_or_default();
            if records {
                contains(new, format!("ch=U+{:04X}", MARKER).as_bytes())
            } else {
                new.contains(&MARKER)
            }
        });
        log.settle(Duration::from_millis(200));
        let all = log.read();
        let new = all.get(start..).unwrap_or_default();
        println!("  [{label}] sent: {}", hex(bytes.as_bytes()));
        if !arrived {
            println!("      ! the marker never arrived");
        }
        if records {
            print_records(new, before_marker);
        } else {
            print_bytes(new, bytes.as_bytes());
        }
    }

    session.send("@@@");
    let ended = session.wait(Duration::from_secs(20), Session::loop_finished);
    println!("  child ended by itself: {ended}");
    session.close();
    Ok(())
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn print_bytes(new: &[u8], sent: &[u8]) {
    let got = new.strip_suffix(&[MARKER]).unwrap_or(new);
    if got.is_empty() {
        println!("      DROPPED: nothing arrived");
    } else if got == sent {
        println!("      unchanged");
    } else {
        println!("      got: {}  \"{}\"", hex(got), got.escape_ascii());
    }
}

fn print_records(new: &[u8], before_marker: usize) {
    let text = String::from_utf8_lossy(new);
    let marker = format!("ch=U+{:04X}", MARKER);
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.contains(&marker) && *l != "SIZE")
        .collect();
    if lines.is_empty() {
        println!("      DROPPED: no record");
    }
    for line in &lines {
        println!("      {line}");
    }
    if before_marker == 0 && !lines.is_empty() {
        println!("      (held back until the marker was typed)");
    }
}

// --- Part B ---------------------------------------------------------------

/// The replies `Term` has sent to the child, in order.
fn replies(session: &Session) -> Vec<String> {
    let log = lock(&session.listener.log);
    log.entries
        .iter()
        .filter_map(|(_, name, count)| {
            let reply = name.strip_prefix("PtyWrite(")?.strip_suffix(')')?;
            Some(std::iter::repeat_n(reply.to_owned(), *count as usize))
        })
        .flatten()
        .collect()
}

fn kitty() -> Config {
    Config {
        kitty_keyboard: true,
        ..Config::default()
    }
}

/// Every byte as a `printf` octal escape, so no quoting can go wrong.
fn printf_escape(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("\\{b:03o}")).collect()
}

fn output_script() -> String {
    let mut body = String::from(
        "#!/bin/bash\n\
         log=\"$1\"\n\
         stty raw -echo || exit 1\n\
         : > \"$log\"\n\
         : > \"$log.ready\"\n",
    );
    for (index, (_, bytes)) in OUTPUT_CASES.iter().enumerate() {
        body.push_str(&format!(
            "IFS= read -r -N 1 -t 30 go || exit 1\n\
             printf '<<B{index:02}>>'; printf '{}'; printf '<<A{index:02}>>'\n\
             stty min 0 time 10\n\
             reply=$(cat | od -An -tx1 -v | tr -d '\\n')\n\
             stty min 1 time 0\n\
             printf '{index:02}%s\\n' \"$reply\" >> \"$log\"\n",
            printf_escape(bytes.as_bytes())
        ));
    }
    body.push_str("stty sane\n");
    body
}

fn part_b() -> Result<(), String> {
    println!("\n=== B: Windows helper (VT output and input on) ===");
    let log = ChildLog::new("input-b-windows.log")?;
    let cases: Vec<String> = OUTPUT_CASES
        .iter()
        .map(|(_, bytes)| bytes.bytes().map(|b| format!("{b:02x}")).collect())
        .collect();
    let mut args = vec!["emit", utf8(&log.path)?];
    args.extend(cases.iter().map(String::as_str));
    let session =
        Session::spawn_configured(&helper()?, &args, None, HashMap::new(), kitty(), true)?;
    output_child(session, &log)?;

    println!("\n=== B: WSL, bash printf ===");
    let log = ChildLog::new("input-b-wsl.log")?;
    let script = script("input-b.sh", &output_script())?;
    let target = wsl_path(&log.path)?;
    let session = Session::spawn_configured(
        "wsl.exe",
        &["-d", DISTRO, "--exec", "bash", &script, &target],
        None,
        HashMap::new(),
        kitty(),
        true,
    )?;
    output_child(session, &log)
}

fn output_child(session: Session, log: &ChildLog) -> Result<(), String> {
    log.wait_ready(&session)?;
    thread::sleep(Duration::from_millis(700));
    println!(
        "  ConPTY output before the first case: {}",
        lock(&session.tap).raw.escape_ascii()
    );
    for (index, (label, bytes)) in OUTPUT_CASES.iter().enumerate() {
        let from = session.raw_len();
        let sent_before = replies(&session).len();
        session.send("g");
        let line = format!("{index:02}");
        let logged = session.wait(Duration::from_secs(8), |_| {
            log.read()
                .split(|&b| b == b'\n')
                .any(|l| l.starts_with(line.as_bytes()))
        });
        thread::sleep(Duration::from_millis(200));
        let segment = lock(&session.tap).raw[from..].to_vec();
        let all = String::from_utf8_lossy(&log.read()).into_owned();
        let child_read = all
            .lines()
            .find_map(|l| l.strip_prefix(&line))
            .map_or("?", str::trim);
        println!("  [{label}] wrote: {}", bytes.as_bytes().escape_ascii());
        println!(
            "      identical at tap: {}; tap segment: {}",
            contains(&segment, bytes.as_bytes()),
            segment.escape_ascii()
        );
        println!(
            "      Term replied: {:?}",
            &replies(&session)[sent_before..]
        );
        println!(
            "      child read: {}",
            if !logged {
                "! no log line"
            } else if child_read.is_empty() {
                "nothing"
            } else {
                child_read
            }
        );
        println!("      Term modes: {:?}", session.mode());
    }
    session.wait(Duration::from_secs(10), Session::loop_finished);
    session.close();
    Ok(())
}

// --- Part C ---------------------------------------------------------------

fn platforms(args: &[String]) -> Result<Vec<Platform>, String> {
    let named: Vec<&String> = args.iter().filter(|a| !a.contains('=')).collect();
    named
        .iter()
        .map(|name| match name.as_str() {
            "windows" => Ok(Platform::Windows),
            "wsl" => Ok(Platform::Wsl),
            "wsl-inner" => Ok(Platform::WslInner),
            other => Err(format!("unknown platform {other:?}")),
        })
        .collect()
}

/// `KEY=VALUE` arguments, added to the environment of the child (`wsl.exe` for
/// the WSL platforms, so add `WSLENV=KEY` to pass one on).
fn extra_env(args: &[String]) -> HashMap<String, String> {
    args.iter()
        .filter_map(|a| a.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

fn first_line(command: &mut Command) -> Option<String> {
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(str::to_owned)
}

/// The path of Claude Code on this platform, `None` if it is not installed.
fn find_claude(platform: Platform) -> Option<String> {
    match platform {
        Platform::Windows => first_line(Command::new("where").arg("claude")),
        Platform::Wsl | Platform::WslInner => first_line(Command::new("wsl.exe").args([
            "-d",
            DISTRO,
            "--",
            "bash",
            "-lic",
            "command -v claude",
        ])),
    }
}

struct Claude {
    session: Session,
    platform: Platform,
    /// The Linux process id and, for `WslInner`, the capture of its writes.
    pid_file: Option<PathBuf>,
    capture: Option<PathBuf>,
}

fn start_claude(
    platform: Platform,
    program: &str,
    env: HashMap<String, String>,
) -> Result<Claude, String> {
    if platform == Platform::Windows {
        let session = Session::spawn_configured(
            &format!("\"{program}\""),
            &[],
            Some(PathBuf::from(PROJECT_DIR)),
            env,
            kitty(),
            true,
        )?;
        return Ok(Claude {
            session,
            platform,
            pid_file: None,
            capture: None,
        });
    }
    let pid_file = ChildLog::new("input-c.pid")?.path;
    let capture = (platform == Platform::WslInner)
        .then(|| ChildLog::new("input-c-inner.log"))
        .transpose()?
        .map(|log| log.path);
    let body = "#!/bin/bash\n\
                unset HISTFILE\n\
                echo $$ > \"$1\"\n\
                if [ -n \"$2\" ]; then exec script -q -f -c claude \"$2\"; fi\n\
                exec claude\n";
    let script = script("input-c.sh", body)?;
    let directory = wsl_path(Path::new(PROJECT_DIR))?;
    let pid_target = wsl_path(&pid_file)?;
    let capture_target = capture.as_deref().map(wsl_path).transpose()?;
    let mut args = vec![
        "-d",
        DISTRO,
        "--cd",
        &directory,
        "--exec",
        "bash",
        "-li",
        &script,
        &pid_target,
    ];
    args.extend(capture_target.as_deref());
    // Variables in `env` reach Linux only if `WSLENV` in it lists them too.
    let session = Session::spawn_configured("wsl.exe", &args, None, env, kitty(), true)?;
    Ok(Claude {
        session,
        platform,
        pid_file: Some(pid_file),
        capture,
    })
}

/// The text after the prompt character on the input line, and that line's index.
/// The input box is a `❯` line (`>` where Claude Code does not assume a Unicode
/// terminal) directly below a horizontal rule.
fn prompt_line(lines: &[String]) -> Option<(usize, &str)> {
    lines.iter().enumerate().rev().find_map(|(index, line)| {
        let above = lines.get(index.checked_sub(1)?)?;
        let text = line.strip_prefix(['❯', '>'])?;
        above.starts_with("───").then(|| (index, text.trim()))
    })
}

/// Only then may anything be typed: no trust, permission, login or update
/// question, and the input box is there.
fn is_normal_prompt(lines: &[String]) -> bool {
    let screen = lines.join("\n").to_lowercase();
    let asks = [
        "do you trust",
        "trust this folder",
        "trust the files",
        "do you want",
        "enter to confirm",
        "enter to continue",
        "select login",
        "log in to",
        "please run /login",
        "update now",
    ];
    !asks.iter().any(|a| screen.contains(a)) && prompt_line(lines).is_some()
}

/// The first command in the suggestion list, which may carry a selection mark.
fn first_suggestion(lines: &[String]) -> Option<&str> {
    lines.iter().find_map(|line| {
        let word = line
            .trim_start()
            .trim_start_matches(['❯', '>'])
            .split_whitespace()
            .next()?;
        word.starts_with('/').then_some(word)
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    NewlineInserted,
    Submitted,
    NoNewline,
    Other,
}

/// What the screen shows after `/help`, the candidate and `x`.
fn classify(lines: &[String]) -> Outcome {
    match prompt_line(lines) {
        Some((index, "/help")) if lines.get(index + 1).is_some_and(|l| l.trim() == "x") => {
            Outcome::NewlineInserted
        }
        Some((_, text)) if text.starts_with("/help") && text.ends_with('x') => Outcome::NoNewline,
        // The footer of the local help screen.
        _ if lines.iter().any(|l| l.contains("esc to close")) => Outcome::Submitted,
        _ => Outcome::Other,
    }
}

fn screen(session: &Session) -> Vec<String> {
    let lines = session.grid_lines();
    let end = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(0, |i| i + 1);
    lines[..end].to_vec()
}

fn print_screen(lines: &[String], last: usize) {
    for line in &lines[lines.len().saturating_sub(last)..] {
        println!("      | {line}");
    }
}

/// Leave with Ctrl+C when the screen allows it, else by closing the PTY, which
/// ends only the processes attached to it. Then confirm they are gone.
fn end_claude(claude: Claude, may_type: bool) {
    let Claude {
        session,
        platform,
        pid_file,
        ..
    } = claude;
    let mut handles = Vec::new();
    if let Some(pid) = session.child_pid {
        match win::descendants(pid) {
            Ok(found) => {
                for (id, name) in std::iter::once((pid, "child".to_owned())).chain(found) {
                    if let Some(handle) = win::open_process(id) {
                        handles.push((id, name, handle));
                    }
                }
            }
            Err(err) => println!("  ! process snapshot: {err}"),
        }
    }
    let mut presses = 0;
    while may_type && presses < 4 && !session.loop_finished() {
        session.send("\x03");
        presses += 1;
        // Claude Code only counts a second press that follows quickly.
        session.wait(Duration::from_millis(300), Session::loop_finished);
    }
    session.wait(Duration::from_secs(5), Session::loop_finished);
    let clean = session.loop_finished();
    println!("  exit: by itself after {presses} Ctrl+C: {clean}");
    session.close();
    let left: Vec<String> = handles
        .iter()
        .filter(|(_, _, handle)| !win::exits_within(handle, 8000))
        .map(|(id, name, _)| format!("{name} ({id})"))
        .collect();
    println!(
        "  Windows processes of this PTY: {}, still running: {left:?}",
        handles.len()
    );
    if platform == Platform::Windows {
        return;
    }
    let pid = pid_file
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| text.trim().parse::<u32>().ok());
    let Some(pid) = pid else {
        println!("  ! no Linux process id recorded");
        return;
    };
    thread::sleep(Duration::from_secs(2));
    if !linux_alive(pid) {
        println!("  Linux process {pid} gone: true");
        return;
    }
    // Closing the PTY did not end it. It is ours (our script recorded the id),
    // so stop it and its direct children.
    println!("  ! Linux process {pid} survived closing the PTY; stopping it");
    let kill = "kill $(cat /proc/$0/task/$0/children) $0";
    if let Err(err) = Command::new("wsl.exe")
        .args(["-d", DISTRO, "--exec", "bash", "-c", kill, &pid.to_string()])
        .status()
    {
        println!("  ! cannot run kill: {err}");
    }
    thread::sleep(Duration::from_secs(2));
    println!("  Linux process {pid} gone: {}", !linux_alive(pid));
}

/// Also true when it cannot be checked, so that a leftover is not overlooked.
fn linux_alive(pid: u32) -> bool {
    match Command::new("wsl.exe")
        .args([
            "-d",
            DISTRO,
            "--exec",
            "test",
            "-d",
            &format!("/proc/{pid}"),
        ])
        .status()
    {
        Ok(status) => status.success(),
        Err(err) => {
            println!("  ! cannot check the Linux process: {err}");
            true
        }
    }
}

fn part_c_start(args: &[String]) -> Result<(), String> {
    let mut chosen = platforms(args)?;
    if chosen.is_empty() {
        chosen = vec![Platform::Windows, Platform::Wsl, Platform::WslInner];
    }
    for platform in chosen {
        println!("\n=== C: startup, {platform:?} ===");
        let Some(program) = find_claude(platform) else {
            println!("  Claude Code is not installed here; skipped");
            continue;
        };
        println!("  claude: {program}");
        println!("  extra environment: {:?}", extra_env(args));
        let claude = start_claude(platform, &program, extra_env(args))?;
        thread::sleep(Duration::from_secs(6));
        let raw = lock(&claude.session.tap).raw.clone();
        claude.session.dump_raw(&format!("c-start-{platform:?}"));
        println!("  {} bytes reached the tap in 6 s; distinct:", raw.len());
        for (name, count) in seqlog::summarize(&raw) {
            println!("      {name} x{count}");
        }
        if let Some(path) = &claude.capture {
            let written = fs::read(path).unwrap_or_default();
            println!("  {} bytes written by Claude Code itself:", written.len());
            for (name, count) in seqlog::summarize(&written) {
                println!("      {name} x{count}");
            }
        }
        println!("  replies sent by Term: {:?}", replies(&claude.session));
        let mut events: Vec<String> = lock(&claude.session.listener.log)
            .entries
            .iter()
            .map(|e| e.1.clone())
            .filter(|n| !n.starts_with("PtyWrite") && n != "Wakeup")
            .collect();
        events.sort();
        events.dedup();
        println!("  other events: {events:?}");
        println!("  Term modes: {:?}", claude.session.mode());
        let lines = screen(&claude.session);
        let normal = is_normal_prompt(&lines);
        println!("  normal prompt: {normal}; screen:");
        print_screen(&lines, 40);
        end_claude(claude, normal);
    }
    Ok(())
}

fn part_c_keys(args: &[String]) -> Result<(), String> {
    let mut chosen = platforms(args)?;
    if chosen.is_empty() {
        chosen = vec![Platform::Windows, Platform::Wsl];
    }
    for platform in chosen {
        let Some(program) = find_claude(platform) else {
            println!("\n=== C: keys, {platform:?}: not installed; skipped ===");
            continue;
        };
        for (label, candidate) in CANDIDATES {
            println!("\n=== C: keys, {platform:?}, {label} ===");
            if !try_candidate(platform, &program, extra_env(args), candidate)? {
                println!("  stopping this platform: the screen is not what was expected");
                break;
            }
        }
    }
    Ok(())
}

/// Returns false when the screen was unexpected and nothing more may be typed.
fn try_candidate(
    platform: Platform,
    program: &str,
    env: HashMap<String, String>,
    candidate: &str,
) -> Result<bool, String> {
    let claude = start_claude(platform, program, env)?;
    let session = &claude.session;
    session.wait(START, |s| is_normal_prompt(&screen(s)));
    session.wait_quiet(Duration::from_millis(1500), Duration::from_secs(10));
    let lines = screen(session);
    if !is_normal_prompt(&lines) {
        println!("  no normal prompt:");
        print_screen(&lines, 40);
        end_claude(claude, false);
        return Ok(false);
    }
    // One key at a time, so it is not taken for a paste.
    for key in "/help".chars() {
        session.send(key.encode_utf8(&mut [0; 4]));
        thread::sleep(Duration::from_millis(80));
    }
    thread::sleep(Duration::from_millis(1200));
    let lines = screen(session);
    // The first suggestion is the one Enter would run; it must be `/help`.
    let safe = prompt_line(&lines).is_some_and(|(index, text)| {
        text == "/help" && first_suggestion(&lines[index + 1..]).is_none_or(|c| c == "/help")
    });
    println!("  before the candidate:");
    print_screen(&lines, 10);
    if !safe {
        end_claude(claude, false);
        return Ok(false);
    }
    session.send(candidate);
    thread::sleep(Duration::from_millis(900));
    session.send("x");
    thread::sleep(Duration::from_millis(2500));
    let lines = screen(session);
    let outcome = classify(&lines);
    println!("  sent {} then `x`: {outcome:?}", hex(candidate.as_bytes()));
    print_screen(&lines, 16);
    // Leave a help screen or a menu before Ctrl+C.
    session.send("\x1b");
    thread::sleep(Duration::from_millis(800));
    end_claude(claude, true);
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &[&str]) -> Vec<String> {
        text.iter().map(|l| (*l).to_owned()).collect()
    }

    #[test]
    fn converts_drive_paths_for_wsl() {
        assert_eq!(wsl_path(Path::new(r"D:\a b\c")), Ok("/mnt/d/a b/c".into()));
        assert!(wsl_path(Path::new(r"\\server\share\a")).is_err());
        assert!(wsl_path(Path::new(r"relative\a")).is_err());
    }

    #[test]
    fn removes_what_another_instance_set_from_the_environment() {
        assert!(is_removed_env("CLAUDECODE"));
        assert!(is_removed_env("anthropic_api_key"));
        assert!(is_removed_env("WT_SESSION"));
        assert!(!is_removed_env("PATH"));
        assert_eq!(
            clean_wslenv("WT_SESSION:FOO/p:CLAUDE_X/u:WT_PROFILE_ID:"),
            "FOO/p"
        );
    }

    #[test]
    fn escapes_every_byte_for_printf() {
        assert_eq!(printf_escape(b"\x1b[%'"), "\\033\\133\\045\\047");
    }

    #[test]
    fn tells_a_newline_from_a_submission() {
        let rule = "──────";
        assert_eq!(
            classify(&lines(&[rule, "❯\u{a0}/help", "  x", rule])),
            Outcome::NewlineInserted
        );
        assert_eq!(
            classify(&lines(&[rule, "> /helpx", rule])),
            Outcome::NoNewline
        );
        assert_eq!(
            classify(&lines(&["  Shortcuts", "  ←/→ to switch · esc to close"])),
            Outcome::Submitted
        );
        assert_eq!(classify(&lines(&["nothing"])), Outcome::Other);
    }

    #[test]
    fn finds_the_selected_suggestion() {
        let list = lines(&["───", "  > /help   Show help", "    /debug   Turn on"]);
        assert_eq!(first_suggestion(&list), Some("/help"));
        assert_eq!(
            first_suggestion(&lines(&["───", "  ❯ /debug"])),
            Some("/debug")
        );
        assert_eq!(first_suggestion(&lines(&["───"])), None);
    }

    #[test]
    fn types_only_at_the_input_box() {
        let rule = "──────";
        assert!(is_normal_prompt(&lines(&[rule, "❯ ", rule])));
        // What it looks like when no Unicode terminal is recognised.
        assert!(is_normal_prompt(&lines(&[rule, "> Try something", rule])));
        assert!(!is_normal_prompt(&lines(&["❯ 1. Yes, I trust"])));
        assert!(!is_normal_prompt(&lines(&[
            "Do you trust the files in this folder?",
            rule,
            "❯ 1. Yes",
        ])));
    }
}
