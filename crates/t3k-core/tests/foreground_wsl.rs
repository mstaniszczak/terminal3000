//! The probe of a WSL distribution, as Windows starts it: the script has to
//! arrive whole through `wsl.exe`, name what is in the foreground of the pane's
//! terminal and nothing else. Needs a distribution with `bash`, `script`, `ssh`,
//! `top` and `vmstat`, so it runs only when asked:
//!
//! ```text
//! T3K_TEST_WSL_DISTRO=<name> cargo test -p t3k-core --test foreground_wsl -- --ignored --nocapture
//! ```
//!
//! It also prints how long a probe takes. Nothing is sent over the network:
//! `ssh` only waits for its proxy command. Every program it starts ends by
//! itself.

use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime};

use t3k_core::ShellCommand;
use t3k_core::foreground::{Remote, Remoteness, wsl_probe, wsl_remote};

/// Generous: a distribution that is stopped has to start first.
const LIMIT: Duration = Duration::from_secs(60);

/// A process started here, killed if it still runs when the test lets go of it.
struct Started(Child);

impl Started {
    fn finish(&mut self) -> ExitStatus {
        let started = Instant::now();
        loop {
            if let Some(status) = self.0.try_wait().expect("waiting for wsl.exe") {
                return status;
            }
            assert!(
                started.elapsed() < LIMIT,
                "wsl.exe did not end in {LIMIT:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn input(&mut self) -> &mut ChildStdin {
        self.0.stdin.as_mut().expect("a pipe")
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            // Failing here means that it has just ended.
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

/// The standard output of a command that ends with status 0 in time.
fn output(command: &ShellCommand) -> String {
    let child = Command::new(&command.program)
        .args(&command.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("starting wsl.exe");
    let mut child = Started(child);
    let mut pipe = child.0.stdout.take().expect("a pipe");
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).expect("reading the output");
        bytes
    });
    let status = child.finish();
    let text = String::from_utf8_lossy(&reader.join().expect("the reader")).into_owned();
    assert!(status.success(), "{status}: {text}");
    text
}

/// Runs `line` in a terminal of its own, as pane `pane` of instance `instance`.
fn terminal(distro: &str, pane: &str, instance: &str, line: &str) -> Started {
    let child = Command::new("wsl.exe")
        .args(["-d", distro, "-e", "/usr/bin/env"])
        .arg(format!("T3K_PANE={pane}"))
        .arg(format!("T3K_INSTANCE={instance}"))
        .args(["/usr/bin/script", "-qfec", line, "/dev/null"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("starting the terminal");
    Started(child)
}

/// Asks until a line of the answer is `line`, and returns that answer.
fn until(probe: &ShellCommand, line: &str) -> String {
    let started = Instant::now();
    loop {
        let text = output(probe);
        if text.lines().any(|found| found == line) {
            return text;
        }
        assert!(started.elapsed() < LIMIT, "no {line:?} in {text:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// None of the programs that run elsewhere or in the background.
fn assert_only_the_foreground(text: &str) {
    for other in ["fg vmstat", "fg sleep", "fg top"] {
        assert!(
            !text.lines().any(|line| line == other),
            "{other} in {text:?}"
        );
    }
}

#[test]
#[ignore = "needs a WSL distribution named in T3K_TEST_WSL_DISTRO"]
fn the_probe_names_what_is_in_the_foreground_of_the_pane() {
    let distro = std::env::var("T3K_TEST_WSL_DISTRO").expect("T3K_TEST_WSL_DISTRO");
    // Ids that no pane of a running terminal is likely to have.
    let number = std::process::id().max(1_000_000);
    let pane = format!("p{number}");
    // The pane id is a prefix of it.
    let other_pane = format!("{pane}0");
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("a clock past 1970");
    let instance = format!("{}-{:x}", std::process::id(), time.as_millis());
    let other_instance = format!("{instance}0");
    let probe = |pane: &str, instance: &str| wsl_probe(&distro, pane, instance).expect("a command");
    let ours = probe(&pane, &instance);

    let mut shell = terminal(&distro, &pane, &instance, "exec bash --norc --noprofile -i");
    shell
        .input()
        .write_all(b"vmstat 1 40 >/dev/null &\n")
        .expect("typing");
    let _other_pane = terminal(&distro, &other_pane, &instance, "exec sleep 40");
    let _other_instance = terminal(&distro, &pane, &other_instance, "exec top -b -d 1 -n 40");

    // What must not show does run.
    until(&probe(&other_pane, &instance), "fg sleep");
    until(&probe(&pane, &other_instance), "fg top");
    let all = ShellCommand {
        program: "wsl.exe".into(),
        args: [
            "-d",
            &distro,
            "-e",
            "/bin/sh",
            "-c",
            r#"for e in $(grep -lsz "^T3K_INSTANCE=$1\$" /proc/[0-9]*/environ); do cat "${e%/environ}/comm"; done; exit 0"#,
            "sh",
            &instance,
        ]
        .map(str::to_owned)
        .to_vec(),
    };
    until(&all, "vmstat");

    let at_prompt = until(&ours, "fg bash");
    assert_only_the_foreground(&at_prompt);
    assert_eq!(wsl_remote(&at_prompt), Remoteness::Local, "{at_prompt:?}");

    let mut times: Vec<Duration> = (0..10)
        .map(|_| {
            let started = Instant::now();
            output(&ours);
            started.elapsed()
        })
        .collect();
    times.sort();
    println!(
        "probe: median {:?}, min {:?}, max {:?}",
        (times[4] + times[5]) / 2,
        times[0],
        times[9]
    );

    shell
        .input()
        .write_all(b"ssh -F /dev/null -o ProxyCommand='sleep 8' nohost.invalid\n")
        .expect("typing");
    let in_ssh = until(&ours, "fg ssh");
    assert_only_the_foreground(&in_ssh);
    assert_eq!(
        wsl_remote(&in_ssh),
        Remoteness::Remote(Remote::named("ssh").expect("known")),
        "{in_ssh:?}"
    );

    let nobody = output(&probe("p999999999", &instance));
    assert_eq!(nobody, "");
    assert_eq!(wsl_remote(&nobody), Remoteness::Unknown);

    // Read once `ssh` has given up.
    shell.input().write_all(b"exit\n").expect("typing");
    shell.finish();
}
