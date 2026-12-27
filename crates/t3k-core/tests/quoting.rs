//! Pasted paths read back by the shells installed on this machine.

#![forbid(unsafe_code)]

mod common;

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::*;
use t3k_core::directory::Directory;
use t3k_core::quote::{Target, paste_paths};
use t3k_core::{PaneConfig, StartDirectory};

/// File names that a shell could take for something else.
const NAMES: &[&str] = &[
    "plain.txt",
    "with space.txt",
    "zażółć gęślą.txt",
    "emoji 😀.txt",
    "it's.txt",
    "it’s.txt",
    "‘a‚b‛.txt",
    "“a„b”.txt",
    "“$(echo INJECTED)”",
    "’$(echo INJECTED)‘",
    "R&D.txt",
    "-dash.txt",
    "a & b.txt",
    "100%PATH%.txt",
    "50%.txt",
    "%TEMP%",
    "%",
    "%%OS%%",
    "a^b.txt",
    "^%OS^%",
    "bang!PATH!.txt",
    "$HOME",
    "`id`",
    "$(x)",
    "a;b",
    "(1).txt",
    "[a].txt",
    "#x",
    "~x",
    "-x",
    "a,b=c",
    "{x}@+",
    "$(echo INJECTED)",
    "`echo INJECTED`",
    "& echo INJECTED",
    "x & echo INJECTED & y",
    "; echo INJECTED",
    "'; echo INJECTED; '",
    "’; echo INJECTED; ’",
    "%OS% & echo INJECTED",
];

/// Folders, pasted with a separator at the end.
const FOLDERS: &[&str] = &["sub dir", "sub 50%"];

/// Names the file that [`print_arguments`] writes to.
const ARGUMENTS_FILE: &str = "T3K_ARGUMENTS_FILE";

const LIMIT: Duration = Duration::from_secs(60);

fn temporary() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
}

/// A directory with one file per name, removed when dropped.
struct Files {
    root: PathBuf,
    names: Vec<&'static str>,
}

impl Files {
    fn new(shell: &str) -> Self {
        Self::with(shell, NAMES.to_vec())
    }

    fn with(shell: &str, names: Vec<&'static str>) -> Self {
        let files = Self {
            root: temporary().join(format!("quoting-{shell}-{}", std::process::id())),
            names,
        };
        // Left by an earlier run that was stopped.
        let _ = std::fs::remove_dir_all(&files.root);
        std::fs::create_dir_all(&files.root).expect("the directory is made");
        for (number, path) in files.files().iter().enumerate() {
            std::fs::write(path, format!("{}\n", content(number))).expect("the file is written");
        }
        for (number, folder) in files.folders().iter().enumerate() {
            std::fs::create_dir(folder).expect("the folder is made");
            std::fs::write(folder.join(inside(number)), "").expect("the file is written");
        }
        files
    }

    fn files(&self) -> Vec<PathBuf> {
        let names = self.names.iter();
        names.map(|name| self.root.join(name)).collect()
    }

    fn folders(&self) -> Vec<PathBuf> {
        FOLDERS
            .iter()
            .map(|name| {
                let mut folder = self.root.join(name).into_os_string();
                folder.push("\\");
                PathBuf::from(folder)
            })
            .collect()
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        // A leftover under the target directory does no harm.
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn content(number: usize) -> String {
    format!("content-of-{number}")
}

fn inside(number: usize) -> String {
    format!("inside-{number}")
}

/// What a script prints: every file read on its own, then all of them read
/// from one paste, then the listing of each folder.
fn expected_output(files: &Files) -> Vec<String> {
    let contents = || (0..files.names.len()).map(content);
    contents()
        .chain(contents())
        .chain((0..FOLDERS.len()).map(inside))
        .collect()
}

fn paste(paths: &[PathBuf], target: &Target) -> String {
    paste_paths(paths, target).expect("the paths can be pasted")
}

fn paste_one(path: &Path, target: &Target) -> String {
    paste(&[path.to_owned()], target)
}

fn lines(path: &Path) -> Vec<String> {
    let bytes = std::fs::read(path).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Runs a child to its end, within the time limit, and returns what it printed
/// to its output and to its errors.
fn finish(mut command: Command, files: &Files) -> (Vec<String>, Vec<String>) {
    let output = files.root.join("stdout.log");
    let errors = files.root.join("stderr.log");
    command
        .stdin(Stdio::null())
        .stdout(File::create(&output).expect("the log is made"))
        .stderr(File::create(&errors).expect("the log is made"));
    let mut child = command.spawn().expect("the shell starts");
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < LIMIT => std::thread::sleep(Duration::from_millis(20)),
            other => {
                // Our own child, nothing else.
                let _ = child.kill();
                let _ = child.wait();
                panic!("the shell did not finish: {other:?}, {:?}", lines(&errors));
            }
        }
    };
    assert!(status.success(), "{status}: {:?}", lines(&errors));
    (lines(&output), lines(&errors))
}

/// Runs a script that reads the pasted files.
fn run(command: Command, files: &Files) {
    let (printed, errors) = finish(command, files);
    assert_eq!(printed, expected_output(files), "{errors:?}");
}

/// Not a test of its own: a program that reads its arguments by the C runtime
/// rules, which the `cmd.exe` test starts.
#[test]
fn print_arguments() {
    let Some(file) = std::env::var_os(ARGUMENTS_FILE) else {
        return;
    };
    let arguments: Vec<String> = std::env::args()
        .skip_while(|argument| argument != "--")
        .skip(1)
        .collect();
    std::fs::write(file, arguments.join("\n")).expect("the arguments are written");
}

/// The lines are typed at the prompt, where `%` works unlike in a batch file.
#[test]
fn cmd_reads_pasted_paths() {
    let files = Files::new("cmd");
    let log = files.root.join("typed.log");
    let arguments = files.root.join("arguments.log");
    let mut config = PaneConfig::new(cmd());
    // Not the directory that is removed: a process keeps its own in use.
    config.start_directory = StartDirectory::required(temporary());
    config.env = vec![(
        ARGUMENTS_FILE.to_owned(),
        arguments.to_str().expect("UTF-8").to_owned(),
    )];
    let shell = Shell::start_with(config);
    shell.until_prompt('>');

    let to_log = format!(">>{}", paste_one(&log, &Target::Cmd));
    for path in files.files() {
        shell.line(&format!("type {}{to_log}", paste_one(&path, &Target::Cmd)));
    }
    for folder in files.folders() {
        shell.line(&format!(
            "dir /b {}{to_log}",
            paste_one(&folder, &Target::Cmd)
        ));
    }
    // Why no `%` is left inside quotes.
    shell.line(&format!("echo \"%OS%\"{to_log}"));
    let all: Vec<PathBuf> = files.files().into_iter().chain(files.folders()).collect();
    let program = std::env::current_exe().expect("the test program has a path");
    shell.line(&format!(
        "\"{}\" --exact print_arguments --nocapture -- {}",
        program.display(),
        paste(&all, &Target::Cmd)
    ));
    shell.line("echo t3kmark-done");
    shell.until_row("t3kmark-done");

    let rows = shell.all_rows();
    let mut expected: Vec<String> = (0..NAMES.len()).map(content).collect();
    expected.extend((0..FOLDERS.len()).map(inside));
    expected.push("\"Windows_NT\"".to_owned());
    // `echo` keeps the space that ends the line.
    let typed: Vec<String> = lines(&log)
        .iter()
        .map(|line| line.trim_end().to_owned())
        .collect();
    assert_eq!(typed, expected, "{}", rows.join("\n"));
    let seen: Vec<PathBuf> = lines(&arguments).into_iter().map(PathBuf::from).collect();
    assert_eq!(seen, all, "{}", rows.join("\n"));
    assert!(!rows.iter().any(|row| row == "INJECTED"));
    shell.line("exit");
    shell.finished();
}

#[test]
fn powershell_reads_pasted_paths() {
    reads_pasted_paths(&powershell().program, "powershell");
}

#[test]
fn pwsh_reads_pasted_paths() {
    if let Some(program) = pwsh_program() {
        reads_pasted_paths(&program, "pwsh");
    }
}

fn reads_pasted_paths(program: &Path, name: &str) {
    let files = Files::new(name);
    let target = Target::PowerShell;
    let mut script = String::from(
        "[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false\n\
         function Read-All { foreach ($path in $args) { Get-Content -LiteralPath $path } }\n",
    );
    for path in files.files() {
        script += &format!("Get-Content -LiteralPath {}\n", paste_one(&path, &target));
    }
    script += &format!("Read-All {}\n", paste(&files.files(), &target));
    for folder in files.folders() {
        script += &format!(
            "Get-ChildItem -LiteralPath {}| ForEach-Object Name\n",
            paste_one(&folder, &target)
        );
    }
    run(powershell_script(program, &files, &script), &files);
}

/// What [`Target::PowerShell`] doubles is what ends a single-quoted string.
#[test]
fn powershell_single_quotes() {
    single_quotes(&powershell().program, "powershell-quotes");
}

#[test]
fn pwsh_single_quotes() {
    if let Some(program) = pwsh_program() {
        single_quotes(&program, "pwsh-quotes");
    }
}

fn single_quotes(program: &Path, name: &str) {
    let files = Files::new(name);
    let script = r#"
function Test-Text($text) {
    $problems = $null
    $tokens = [System.Management.Automation.PSParser]::Tokenize("'$text'", [ref]$problems)
    $problems.Count -eq 0 -and $tokens.Count -eq 1
}
$quotes = 0x27, 0x2018, 0x2019, 0x201a, 0x201b
foreach ($quote in $quotes) {
    "{0:x} alone {1}, doubled {2}" -f $quote, (Test-Text "a$([char]$quote)b"), (Test-Text ("a" + [string]([char]$quote) * 2 + "b"))
}
$others = New-Object System.Text.StringBuilder
foreach ($code in 0x20..0xfffd) {
    if (($code -lt 0xd800 -or $code -gt 0xdfff) -and $quotes -notcontains $code) {
        $null = $others.Append([char]$code)
    }
}
"others {0}" -f (Test-Text $others.ToString())
"#;
    let (printed, errors) = finish(powershell_script(program, &files, script), &files);
    let mut expected: Vec<String> = ["27", "2018", "2019", "201a", "201b"]
        .iter()
        .map(|quote| format!("{quote} alone False, doubled True"))
        .collect();
    // No other character of the first plane ends the string.
    expected.push("others True".to_owned());
    assert_eq!(printed, expected, "{errors:?}");
}

/// Writes the script, with the byte order mark without which PowerShell 5.1
/// reads it as ANSI, and returns the command that runs it.
fn powershell_script(program: &Path, files: &Files, script: &str) -> Command {
    let path = files.root.join("script.ps1");
    std::fs::write(&path, format!("\u{feff}{script}")).expect("the script is written");
    let mut command = Command::new(program);
    command
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(&path);
    command
}

fn posix_script(files: &Files, target: &Target) -> PathBuf {
    let mut script = String::from("read_all() { cat -- \"$@\"; }\n");
    for path in files.files() {
        script += &format!("cat -- {}\n", paste_one(&path, target));
    }
    script += &format!("read_all {}\n", paste(&files.files(), target));
    for folder in files.folders() {
        script += &format!("ls -- {}\n", paste_one(&folder, target));
    }
    let path = files.root.join("script.sh");
    std::fs::write(&path, script).expect("the script is written");
    path
}

/// The names that the form for a session elsewhere is written for: the others
/// hold a quote or an operator of `cmd.exe` and are refused.
fn names_for_elsewhere() -> Vec<&'static str> {
    let kept =
        |name: &&str| paste_paths(&[PathBuf::from(format!(r"C:\d\{name}"))], &Target::Remote);
    let names: Vec<_> = NAMES
        .iter()
        .copied()
        .filter(|name| kept(name).is_ok())
        .collect();
    // Those with what a Posix shell would run are among them.
    assert!(names.contains(&"$(echo INJECTED)") && names.contains(&"`echo INJECTED`"));
    names
}

/// The form for a session elsewhere, read by the one Posix shell that knows the
/// paths of this machine.
#[test]
fn git_bash_reads_paths_quoted_for_a_shell_elsewhere() {
    let Some(bash) = std::env::var_os("ProgramFiles")
        .map(|root| PathBuf::from(root).join(r"Git\bin\bash.exe"))
        .filter(|bash| bash.is_file())
    else {
        eprintln!("SKIPPED: Git Bash is not installed");
        return;
    };
    let files = Files::with("git-bash-elsewhere", names_for_elsewhere());
    let script = posix_script(&files, &Target::Remote);
    let mut command = Command::new(bash);
    command.args(["--norc", "--noprofile"]).arg(script);
    run(command, &files);
}

/// The same form where it cannot be told what reads it: PowerShell takes the
/// quotes literally as well. Folders are left out, as their last separator
/// stands outside the quotes.
#[test]
fn powershell_reads_paths_quoted_for_an_unknown_reader() {
    let files = Files::with("powershell-unsure", names_for_elsewhere());
    let target = Target::Unsure;
    let mut script = String::from(
        "[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false\n\
         function Read-All { foreach ($path in $args) { Get-Content -LiteralPath $path } }\n",
    );
    for path in files.files() {
        script += &format!("Get-Content -LiteralPath {}\n", paste_one(&path, &target));
    }
    script += &format!("Read-All {}\n", paste(&files.files(), &target));
    let program = powershell().program;
    let (printed, errors) = finish(powershell_script(&program, &files, &script), &files);
    let contents = || (0..files.names.len()).map(content);
    let expected: Vec<String> = contents().chain(contents()).collect();
    assert_eq!(printed, expected, "{errors:?}");
}

#[test]
fn git_bash_reads_pasted_paths() {
    let Some(bash) = std::env::var_os("ProgramFiles")
        .map(|root| PathBuf::from(root).join(r"Git\bin\bash.exe"))
        .filter(|bash| bash.is_file())
    else {
        eprintln!("SKIPPED: Git Bash is not installed");
        return;
    };
    let files = Files::new("git-bash");
    let script = posix_script(&files, &Target::Posix);
    let mut command = Command::new(bash);
    command.args(["--norc", "--noprofile"]).arg(script);
    run(command, &files);
}

#[test]
fn wsl_bash_reads_pasted_paths() {
    if !wsl_available() {
        return;
    }
    let files = Files::new("wsl");
    let target = Target::Wsl {
        distro: WSL_DISTRO.to_owned(),
    };
    let script = posix_script(&files, &target);
    let script = Directory::Windows(script)
        .to_linux(WSL_DISTRO)
        .expect("the script is on a drive");
    let mut command = Command::new(wsl().program);
    command
        .args(["-d", WSL_DISTRO, "--exec", "/bin/bash", "--norc"])
        .args(["--noprofile", &script]);
    run(command, &files);
}

/// The same forms in zsh, the other shell that a WSL pane may run.
#[test]
fn wsl_zsh_reads_pasted_paths() {
    if !wsl_available() {
        return;
    }
    let mut probe = Command::new(wsl().program);
    probe.args(["-d", WSL_DISTRO, "--exec", "zsh", "-f", "-c", "exit"]);
    if !run_bounded(&mut probe).is_ok_and(|status| status.success()) {
        eprintln!("SKIPPED: zsh is unavailable in {WSL_DISTRO}");
        return;
    }
    let files = Files::new("wsl-zsh");
    let target = Target::Wsl {
        distro: WSL_DISTRO.to_owned(),
    };
    let script = posix_script(&files, &target);
    let script = Directory::Windows(script)
        .to_linux(WSL_DISTRO)
        .expect("the script is on a drive");
    let mut command = Command::new(wsl().program);
    command.args(["-d", WSL_DISTRO, "--exec", "zsh", "-f", &script]);
    run(command, &files);
}

/// Names that are ordinary in Linux and that Windows cannot hold as they are.
const LINUX_NAMES: &[&str] = &[
    "a\"b",
    "a'b\"c",
    "back\\slash",
    "both\\'kinds",
    "$HOME\"",
    "\"$(echo INJECTED)",
    "\"; echo INJECTED; \"",
    "a*b?",
    "x:y<z>|w",
    "a\\",
];

/// Runs `shell` inside the distribution with `script` on its input, and returns
/// the lines it prints.
fn wsl_reads(shell: &[&str], script: &str) -> Vec<String> {
    let mut child = Command::new(wsl().program)
        .args(["-d", WSL_DISTRO, "--exec"])
        .args(shell)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("wsl.exe starts");
    let mut input = child.stdin.take().expect("piped");
    input.write_all(script.as_bytes()).expect("the shell reads");
    drop(input);
    let output = child.wait_with_output().expect("the shell ends");
    assert!(output.status.success(), "{}", output.status);
    let printed = String::from_utf8_lossy(&output.stdout);
    printed.lines().map(str::to_owned).collect()
}

/// A folder of a test inside the distribution, removed by its exact name.
struct LinuxFolder(String);

impl LinuxFolder {
    fn new() -> Self {
        let template = format!("/tmp/t3k-test-{}-XXXXXX", std::process::id());
        let output = Command::new(wsl().program)
            .args(["-d", WSL_DISTRO, "--exec", "mktemp", "-d", &template])
            .stdin(Stdio::null())
            .output()
            .expect("wsl.exe starts");
        let made = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let prefix = template.trim_end_matches('X');
        assert!(made.starts_with(prefix), "{made:?}");
        Self(made)
    }

    /// Runs a bash script, given on the input, and returns the lines it prints.
    fn run(&self, script: &str) -> Vec<String> {
        wsl_reads(&["/bin/bash", "--norc", "--noprofile", "-s"], script)
    }
}

impl Drop for LinuxFolder {
    fn drop(&mut self) {
        let _ = Command::new(wsl().program)
            .args(["-d", WSL_DISTRO, "--exec", "rm", "-rf", "--", &self.0])
            .stdin(Stdio::null())
            .status();
    }
}

/// The names are read from the folder as Windows shows it, which is what a drag
/// from there gives.
#[test]
fn wsl_bash_reads_names_that_windows_shows_otherwise() {
    if !wsl_available() {
        return;
    }
    let folder = LinuxFolder::new();
    let mut script = format!("cd -- {} || exit 1\n", folder.0);
    for (number, name) in LINUX_NAMES.iter().enumerate() {
        let name = name.replace('\'', r"'\''");
        script += &format!("printf '%s\\n' {} > './{name}'\n", content(number));
    }
    script += "printf x > $'./line\\nend'\n";
    folder.run(&script);

    let name = folder.0.trim_start_matches("/tmp/");
    let windows = PathBuf::from(format!(r"\\wsl.localhost\{WSL_DISTRO}\tmp\{name}"));
    let mut found = vec![None; LINUX_NAMES.len()];
    let mut with_line_end = None;
    for entry in std::fs::read_dir(&windows).expect("Windows lists the folder") {
        let path = entry.expect("an entry").path();
        let held = std::fs::read_to_string(&path).expect("Windows reads the file");
        match (0..LINUX_NAMES.len()).find(|&n| held.trim_end() == content(n)) {
            Some(number) => found[number] = Some(path),
            None => with_line_end = Some(path),
        }
    }
    let paths: Vec<PathBuf> = found
        .into_iter()
        .map(|path| path.expect("listed"))
        .collect();

    let target = Target::Wsl {
        distro: WSL_DISTRO.to_owned(),
    };
    let mut script = String::new();
    for path in &paths {
        script += &format!("cat -- {}\n", paste_one(path, &target));
    }
    script += &format!("cat -- {}\n", paste(&paths, &target));
    let contents = || (0..LINUX_NAMES.len()).map(content);
    let expected: Vec<String> = contents().chain(contents()).collect();
    assert_eq!(folder.run(&script), expected, "{script}");

    // A line end in a name is refused, and no other shell is given a stand-in.
    let line_end = with_line_end.expect("listed");
    assert!(paste_paths(&[line_end], &target).is_err());
    assert!(paste_paths(&paths[..1], &Target::PowerShell).is_err());
}

/// The form for a Linux shell that the user named at the far end, which reads
/// paths of this machine as words. The names would print a word if the quoting
/// let them run.
#[test]
fn wsl_bash_and_zsh_read_paths_for_a_far_linux_shell() {
    if !wsl_available() {
        return;
    }
    let paths = [
        r"C:\dl\';echo INJECTED;#",
        r"C:\",
        r"C:\dl\",
        r"\\server\share\x y",
        r"C:\dl\it's.txt",
        r"C:\dl\'start",
        r"C:\dl\end'",
        r"C:\dl\$(echo INJECTED)",
        r"C:\dl\`echo INJECTED`",
        r"C:\dl\a & echo INJECTED",
        r"C:\a\\b\\'c",
        r"C:\dl\x\\'; echo INJECTED; '",
        r"C:\dl\zażółć 100%.txt",
        r"C:\dl\bang!.txt",
    ];
    let list: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
    let script = format!("printf '%s\\n' {}\n", paste(&list, &Target::FarPosix));
    for shell in [
        &["/bin/bash", "--norc", "--noprofile", "-s"][..],
        &["zsh", "-f", "-s"][..],
    ] {
        if !has_in_wsl(shell[0]) {
            eprintln!("SKIPPED: {} is not installed in {WSL_DISTRO}", shell[0]);
            continue;
        }
        assert_eq!(wsl_reads(shell, &script), paths, "{shell:?}: {script}");
    }
}

fn has_in_wsl(program: &str) -> bool {
    Command::new(wsl().program)
        .args(["-d", WSL_DISTRO, "--exec", "/bin/sh", "-c"])
        .args(["command -v -- \"$1\"", "sh", program])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}
