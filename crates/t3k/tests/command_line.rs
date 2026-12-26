//! The program as something shells call: what arrives of the arguments, that a
//! process it leaves behind does not hold the caller up, and the manifest that
//! makes it usable from Explorer as well. Each test that starts a process gives
//! it a time limit.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use t3k_core::{quote_argument, quote_program};

const EXE: &str = env!("CARGO_BIN_EXE_t3k");
/// Generous: the first start of a shell on a busy machine takes seconds.
const LIMIT: Duration = Duration::from_secs(60);

/// Runs a command to its end and returns its standard output; kills it and
/// fails after [`LIMIT`].
fn output(command: &mut Command) -> String {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("starting the shell");
    let mut pipe = child.stdout.take().expect("a pipe");
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).expect("reading the output");
        bytes
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("waiting for the shell") {
            break status;
        }
        if started.elapsed() > LIMIT {
            child.kill().expect("killing the shell started here");
            panic!("{command:?} did not end in {LIMIT:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(status.success(), "{command:?}: {status}");
    String::from_utf8(reader.join().expect("the reader")).expect("output in ASCII")
}

/// Windows PowerShell 5.1, or `None` with a message where there is none.
fn powershell() -> Option<PathBuf> {
    let found = std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
        .filter(|path| path.is_file());
    if found.is_none() {
        eprintln!("SKIPPED: powershell.exe is not installed");
    }
    found
}

/// Writes a script into the temporary directory of this build.
fn script(name: &str, text: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, text).expect("writing the script");
    path
}

fn run_script(powershell: PathBuf, name: &str, body: &str) -> String {
    // The byte order mark makes PowerShell 5.1 read the file as UTF-8.
    let exe = EXE.replace('\'', "''");
    let text = format!("\u{feff}$ErrorActionPreference = 'Stop'\r\n$exe = '{exe}'\r\n{body}");
    let path = script(name, &text);
    output(
        Command::new(powershell)
            .args(["-NoProfile", "-NonInteractive"])
            .args(["-ExecutionPolicy", "RemoteSigned", "-File"])
            .arg(path),
    )
}

/// What `dev args` prints for these arguments.
fn json(args: &[&str]) -> String {
    let strings: Vec<String> = args
        .iter()
        .map(|arg| {
            let escaped: String = arg
                .encode_utf16()
                .map(|unit| match u8::try_from(unit) {
                    Ok(byte @ (b'"' | b'\\')) => format!("\\{}", char::from(byte)),
                    Ok(byte @ b' '..=b'~') => char::from(byte).to_string(),
                    _ => format!("\\u{unit:04x}"),
                })
                .collect();
            format!("\"{escaped}\"")
        })
        .collect();
    format!("[{}]", strings.join(","))
}

#[track_caller]
fn assert_arrivals(table: &[(&str, &[&str])], printed: &str) {
    let lines: Vec<&str> = printed.lines().collect();
    assert_eq!(lines.len(), table.len(), "{printed}");
    for ((typed, arrived), line) in table.iter().zip(lines) {
        assert_eq!(line, json(arrived), "typed: {typed}");
    }
}

/// Characters that must reach the program as they are.
const INTACT: &[&str] = &[
    "--",
    ";",
    "|",
    "&",
    "$HOME",
    "#",
    "30%",
    "a b",
    "zażółć",
    "😀",
];

/// What Windows PowerShell 5.1 makes of what is typed. The grammar of the user
/// commands rests on these rows.
#[test]
fn windows_powershell_hands_arguments_over() {
    let Some(powershell) = powershell() else {
        return;
    };
    let table: &[(&str, &[&str])] = &[
        // The backslash escapes the closing quote: `--cwd` refuses a quote and
        // says to leave out the trailing backslash.
        (
            r"--cwd 'D:\my project\' --name x",
            &["--cwd", r#"D:\my project" --name x"#],
        ),
        // Quotes are not escaped, so the line breaks apart: `--run -` is the
        // way for such a line.
        (r#"--run 'echo "a b"'"#, &["--run", "echo a", "b"]),
        // An empty argument is dropped, and the next option would be the name:
        // no value may start with `--`.
        ("--name '' --jump 2", &["--name", "--jump", "2"]),
        // Split in two: there are no single-dash options with values.
        ("-x.y", &["-x", ".y"]),
        // `#` starts a comment: a colour `#rrggbb` must be quoted.
        ("--color #ff0000", &["--color"]),
        // The separator before a program arrives, quoted or not, and `30%` too.
        (
            "split -- git --size 30%",
            &["split", "--", "git", "--size", "30%"],
        ),
        // In single quotes these arrive as they are.
        (
            "'--' ';' '|' '&' '$HOME' '#' '30%' 'a b' 'zażółć' '😀'",
            INTACT,
        ),
    ];
    let body: String = table
        .iter()
        .map(|(typed, _)| {
            format!("$line = & $exe dev args {typed}\r\n[Console]::Out.WriteLine($line)\r\n")
        })
        .collect();
    let printed = run_script(powershell, "arguments.ps1", &body);
    assert_arrivals(table, &printed);
}

/// The same for `cmd.exe`, with its double quotes.
#[test]
fn cmd_hands_arguments_over() {
    let table: &[(&str, &[&str])] = &[
        // As in PowerShell: the trailing backslash takes the quote with it.
        (
            r#"--cwd "D:\my project\" --name x"#,
            &["--cwd", r#"D:\my project" --name x"#],
        ),
        // A doubled quote is a quote.
        (r#"--run "echo ""a b""""#, &["--run", r#"echo "a b""#]),
        // An empty argument is kept: an empty name is refused as such.
        (r#"--name "" --jump 2"#, &["--name", "", "--jump", "2"]),
        ("-x.y", &["-x.y"]),
        (
            r##""--" ";" "|" "&" "$HOME" "#" "30%" "a b" "zażółć" "😀""##,
            INTACT,
        ),
    ];
    let printed: String = table
        .iter()
        .map(|(typed, _)| {
            output(
                Command::new("cmd.exe")
                    .args(["/d", "/s", "/c"])
                    .raw_arg(format!("\"\"{EXE}\" dev args {typed}\"")),
            )
        })
        .collect();
    assert_arrivals(table, &printed);

    // In a batch file a lone `%` disappears, so `--size` takes a plain number.
    let batch = script("percent.cmd", "@\"%~1\" dev args --size 30% --name x\r\n");
    let printed = output(
        Command::new("cmd.exe")
            .args(["/d", "/s", "/c"])
            .raw_arg(format!("\"\"{}\" \"{EXE}\"\"", batch.display())),
    );
    assert_arrivals(
        &[(
            "--size 30% in a batch file",
            &["--size", "30", "--name", "x"],
        )],
        &printed,
    );
}

/// How Windows splits a command line.
fn split(line: &str) -> Vec<String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::UI::Shell::CommandLineToArgvW;
    use windows::core::{PCWSTR, PWSTR};

    /// The block that holds the parts, freed on drop.
    struct Parts(*mut PWSTR);
    impl Drop for Parts {
        fn drop(&mut self) {
            // SAFETY: the block came from `CommandLineToArgvW` and is freed
            // once.
            unsafe { LocalFree(Some(HLOCAL(self.0.cast()))) };
        }
    }

    let wide: Vec<u16> = line.encode_utf16().chain(Some(0)).collect();
    let mut count = 0;
    // SAFETY: the line is NUL-terminated and `count` is a live local.
    let parts = Parts(unsafe { CommandLineToArgvW(PCWSTR(wide.as_ptr()), &mut count) });
    assert!(!parts.0.is_null(), "splitting failed: {line}");
    // SAFETY: the call returned that many pointers in this block.
    let found = unsafe { std::slice::from_raw_parts(parts.0, count as usize) };
    found
        .iter()
        // SAFETY: each points to a NUL-terminated string in the block.
        .map(|part| unsafe { part.to_string() }.expect("valid UTF-16"))
        .collect()
}

/// PowerShell 7 builds the usual command line of C programs, which is what
/// `quote_argument` writes; so does the program when it starts another one.
#[test]
fn a_standard_command_line_arrives_as_it_was_meant() {
    let mut args = vec![
        "--cwd",
        r"D:\my project\",
        "--name",
        "",
        "--run",
        r#"echo "a b""#,
        "-x.y",
        r#"q\"q"#,
        r"trailing\\",
    ];
    args.extend_from_slice(INTACT);
    let mut line = quote_program(std::path::Path::new(EXE)).expect("a program path");
    for arg in &args {
        line.push(' ');
        line.push_str(&quote_argument(arg));
    }
    assert_eq!(split(&line)[1..], args);
}

/// A shell that captures the output must get it when the program ends, not
/// when the process the program left behind ends.
#[test]
fn a_detached_child_does_not_hold_up_the_caller() {
    let Some(powershell) = powershell() else {
        return;
    };
    let body = [
        "$watch = [System.Diagnostics.Stopwatch]::StartNew()",
        "$id = & $exe dev detach-test",
        "$elapsed = $watch.ElapsedMilliseconds",
        "$child = Get-Process -Id ([int]$id)",
        "[Console]::Out.WriteLine($elapsed)",
        "[Console]::Out.WriteLine(-not $child.HasExited)",
        "[Console]::Out.WriteLine($child.WaitForExit(30000))",
    ]
    .join("\r\n");
    let printed = run_script(powershell, "detach.ps1", &body);
    let lines: Vec<&str> = printed.lines().collect();
    let [elapsed, running, ended] = lines[..] else {
        panic!("unexpected output: {printed}");
    };
    // The child stays for five seconds.
    let elapsed: u64 = elapsed.parse().expect("milliseconds");
    assert!(elapsed < 3500, "the capture took {elapsed} ms");
    assert_eq!(running, "True", "the child ended with its parent");
    assert_eq!(ended, "True", "the child did not end");
}

#[test]
fn the_executable_has_exactly_the_one_manifest() {
    let bytes = std::fs::read(EXE).expect("reading the program");
    let count = |needle: &str| {
        bytes
            .windows(needle.len())
            .filter(|window| *window == needle.as_bytes())
            .count()
    };
    assert_eq!(count("<assembly "), 1);
    for needle in [
        "<consoleAllocationPolicy ",
        ">detached<",
        "asInvoker",
        "{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}",
    ] {
        assert_eq!(count(needle), 1, "{needle}");
    }
}
