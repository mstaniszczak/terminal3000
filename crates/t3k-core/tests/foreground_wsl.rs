//! The probe of a WSL distribution, as Windows starts it: the script has to
//! arrive whole through `wsl.exe`, name what is in the foreground of the pane's
//! terminal and nothing else. Needs a distribution with `bash`, `script`, `ssh`,
//! `top` and `vmstat`, so it runs only when asked:
//!
//! ```text
//! T3K_TEST_WSL_DISTRO=<name> cargo test -p t3k-core --test foreground_wsl -- --ignored --nocapture
//! ```
//!
//! The probe for a program that leads to another shell runs in a real pane, as
//! only there is the terminal one that WSL made for it. It needs `ssh` too and,
//! for the Windows one started from inside, that of Windows. It writes stand-ins
//! for `su`, `docker` and `gcloud` to a new directory below `/tmp` and removes
//! it.
//!
//! It also prints how long a probe takes. Nothing is sent over the network:
//! `ssh` only waits for its proxy command. Every program it starts ends by
//! itself.

mod common;

use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime};

use t3k_core::ShellCommand;
use t3k_core::foreground::command::suggest;
use t3k_core::foreground::{
    Remote, Remoteness, WslFarRun, wsl_far_probe, wsl_far_run, wsl_probe, wsl_remote,
};
use t3k_core::quote::Target;

use common::{Shell, system32};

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

    let mut shell = terminal(
        &distro,
        &pane,
        &instance,
        "exec env HISTFILE=/dev/null bash --norc --noprofile -i",
    );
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

/// A directory inside the distribution with stand-ins for programs, removed when
/// the test lets go of it.
struct StandIns {
    distro: String,
    directory: String,
}

/// What `script` prints when `/bin/sh` of the distribution runs it.
fn inside(distro: &str, script: &str) -> String {
    let args = ["-d", distro, "-e", "/bin/sh", "-c", script];
    output(&ShellCommand {
        program: "wsl.exe".into(),
        args: args.map(str::to_owned).to_vec(),
    })
}

impl StandIns {
    fn new(distro: &str) -> Self {
        // `su` is a shell by another name, and `doas` is `script`, which makes
        // a terminal of its own as `sudo` may; `deep` starts itself as many
        // times as it is told; `docker` waits; `gcloud` waits for an `ssh` that
        // waits for its proxy command.
        let directory = inside(
            distro,
            r#"d=$(mktemp -d) && cp /bin/dash "$d/su" && cp /usr/bin/script "$d/doas" &&
               printf '[ "$1" -gt 0 ] && sh "$0" $(($1 - 1)) || sleep 8\n:\n' >"$d/deep" &&
               printf '#!/bin/sh\nsleep 8\n:\n' >"$d/docker" &&
               printf '#!/bin/sh\nssh -F /dev/null -o ProxyCommand="sleep 8" nohost.invalid\n:\n' >"$d/gcloud" &&
               chmod 755 "$d/docker" "$d/gcloud" && printf %s "$d""#,
        );
        assert!(directory.starts_with("/tmp/"), "{directory:?}");
        Self {
            distro: distro.to_owned(),
            directory,
        }
    }
}

impl Drop for StandIns {
    fn drop(&mut self) {
        // A test that failed may leave a stand-in waiting. Only what was started
        // from this directory is ended; the `^` keeps this shell out of it.
        let script = format!("pkill -f -- '^{0}/'; rm -rf -- '{0}'", self.directory);
        // A failure leaves a small directory below `/tmp`.
        let _ = Command::new("wsl.exe")
            .args(["-d", &self.distro, "-e", "/bin/sh", "-c", &script])
            .status();
    }
}

/// Asks until the program that leads on is `program`, and returns what was found.
fn until_far(probe: &ShellCommand, program: &str) -> WslFarRun {
    let started = Instant::now();
    loop {
        let text = output(probe);
        if let Some(found) = wsl_far_run(&text)
            && found.far.program.to_string() == program
        {
            return found;
        }
        assert!(started.elapsed() < LIMIT, "no {program:?} in {text:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Asks until nothing leads on.
fn until_near(probe: &ShellCommand) {
    let started = Instant::now();
    loop {
        let text = output(probe);
        assert!(text.ends_with("ok\0"), "{text:?}");
        if wsl_far_run(&text).is_none() {
            return;
        }
        assert!(started.elapsed() < LIMIT, "still far: {text:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// A pane whose program is a `bash` of the distribution, as pane `pane` of
/// instance `instance`.
fn real_pane(distro: &str, pane: &str, instance: &str) -> Shell {
    let pane = format!("T3K_PANE={pane}");
    let instance = format!("T3K_INSTANCE={instance}");
    Shell::start(ShellCommand::new(
        system32("wsl.exe"),
        [
            "-d",
            distro,
            "--exec",
            "/usr/bin/env",
            &pane,
            &instance,
            // Keeps what is typed here out of the history of the user.
            "HISTFILE=/dev/null",
            "/bin/bash",
            "--norc",
            "--noprofile",
            "-i",
        ],
    ))
}

/// Asks until the output of the probe satisfies `done`, and returns it.
fn until_probe(probe: &ShellCommand, what: &str, done: impl Fn(&str) -> bool) -> String {
    let started = Instant::now();
    loop {
        let text = output(probe);
        if done(&text) {
            return text;
        }
        assert!(started.elapsed() < LIMIT, "no {what} in {text:?}");
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
#[ignore = "needs a WSL distribution named in T3K_TEST_WSL_DISTRO"]
fn the_far_probe_finds_what_leads_to_another_shell() {
    let distro = std::env::var("T3K_TEST_WSL_DISTRO").expect("T3K_TEST_WSL_DISTRO");
    let pane = format!("p{}", std::process::id().max(1_000_000) + 1);
    let time = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("a clock past 1970");
    let instance = format!("{}-{:x}", std::process::id(), time.as_millis());
    let probe = wsl_far_probe(&distro, &pane, &instance).expect("a command");
    let stand_ins = StandIns::new(&distro);
    let directory = &stand_ins.directory;

    let shell = real_pane(&distro, &pane, &instance);
    let in_front = |name: &str| {
        // The name of a leader is the field before its count of arguments.
        let field = format!("\0{name}\0");
        until_probe(&probe, name, |text| text.contains(&field))
    };
    let at_prompt = in_front("bash");
    assert_eq!(wsl_far_run(&at_prompt), None, "{at_prompt:?}");
    println!("at the prompt: {at_prompt:?}");

    let mut times: Vec<Duration> = (0..10)
        .map(|_| {
            let started = Instant::now();
            output(&probe);
            started.elapsed()
        })
        .collect();
    times.sort();
    println!(
        "far probe: median {:?}, min {:?}, max {:?}",
        (times[4] + times[5]) / 2,
        times[0],
        times[9]
    );

    let ssh = "ssh -F /dev/null -o ProxyCommand='sleep 6' nohost.invalid";
    shell.line(ssh);
    let first = until_far(&probe, "ssh");
    assert_eq!(
        first.argv,
        [
            "ssh",
            "-F",
            "/dev/null",
            "-o",
            "ProxyCommand=sleep 6",
            "nohost.invalid"
        ]
    );
    // The id and the time of start are those of the distribution.
    let stat = inside(&distro, &format!("cat /proc/{}/stat", first.far.run.id));
    let start = stat
        .rsplit_once(") ")
        .and_then(|(_, rest)| rest.split(' ').nth(19));
    assert_eq!(
        start,
        Some(first.far.run.created.to_string().as_str()),
        "{stat}"
    );
    assert_eq!(until_far(&probe, "ssh"), first);
    let linux = Target::Wsl {
        distro: distro.clone(),
    };
    let files = [r"C:\work\notes.txt".into()];
    let command = suggest(&first.argv, &files, "/srv", &linux);
    assert_eq!(
        command.as_deref(),
        Some(
            "scp -F /dev/null -o 'ProxyCommand=sleep 6' /mnt/c/work/notes.txt nohost.invalid:/srv/"
        )
    );
    until_near(&probe);
    // Another run of the same program is another session.
    shell.line(ssh);
    assert_ne!(until_far(&probe, "ssh").far.run, first.far.run);
    until_near(&probe);

    // No shell is at the far end of these.
    for line in [
        "ssh -F /dev/null -N -o ProxyCommand='sleep 5' nohost.invalid",
        "ssh -F /dev/null -o ProxyCommand='sleep 5' nohost.invalid top",
    ] {
        shell.line(line);
        let text = in_front("ssh");
        assert_eq!(wsl_far_run(&text), None, "{text:?}");
        until_probe(&probe, "bash", |text| !text.contains("\0ssh\0"));
    }

    // In a terminal that a program inside the pane opened.
    shell.line(&format!("script -qfec \"{ssh}\" /dev/null"));
    let text = in_front("ssh");
    assert_eq!(wsl_far_run(&text), None, "{text:?}");
    until_probe(&probe, "bash", |text| !text.contains("\0ssh\0"));

    shell.line(&format!("{directory}/docker exec -it web sh"));
    let docker = until_far(&probe, "docker");
    assert_eq!(docker.argv.first().map(String::as_str), Some("/bin/sh"));
    let command = suggest(&docker.argv, &files, "/srv", &linux);
    assert_eq!(
        command.as_deref(),
        Some("docker cp /mnt/c/work/notes.txt web:/srv/")
    );
    until_near(&probe);

    shell.line(&format!("{directory}/gcloud compute ssh vm"));
    until_far(&probe, "gcloud");
    until_near(&probe);

    // The stand-in for `su` counts only with a shell below it.
    shell.line(&format!("{directory}/su"));
    let text = in_front("su");
    assert_eq!(wsl_far_run(&text), None, "{text:?}");
    shell.line("sleep 5");
    let text = in_front("sleep");
    assert_eq!(wsl_far_run(&text), None, "{text:?}");
    until_probe(&probe, "su", |text| !text.contains("\0sleep\0"));
    shell.line("/bin/sh");
    let su = until_far(&probe, "su");
    assert!(su.argv[0].ends_with("/su"), "{su:?}");
    shell.line("exit");
    shell.line("exit");
    until_near(&probe);

    // A shell in a terminal that `su` had made for it, as `sudo` does.
    shell.line(&format!(
        "{directory}/su -c '{directory}/doas -qfec \"exec bash --norc -i\" /dev/null; :'"
    ));
    until_far(&probe, "su");
    // The first command of the pipeline, which leads its group, ends at once.
    shell.line("true | sleep 6");
    let text = in_front("sleep");
    assert_eq!(wsl_far_run(&text), None, "{text:?}");
    until_far(&probe, "su");
    shell.line("exit");
    until_near(&probe);

    // More below than is printed.
    shell.line(&format!(
        "{directory}/su -c '/bin/sh {directory}/deep 6; :'"
    ));
    let text = until_probe(&probe, "a cut list", |text| text.contains("\0x\0"));
    assert_eq!(wsl_far_run(&text), None, "{text:?}");
    until_probe(&probe, "bash", |text| !text.contains("\0su\0"));

    // A program of Windows, started from inside.
    shell.line(
        "/mnt/c/Windows/System32/OpenSSH/ssh.exe -F none \
         -o 'ProxyCommand=ping -n 6 127.0.0.1' nohost.invalid",
    );
    let windows = until_far(&probe, "ssh");
    assert_eq!(
        windows.argv.first().map(String::as_str),
        Some("/init"),
        "{windows:?}"
    );
    // The `scp` of Linux would read other settings than this `ssh` does.
    assert_eq!(suggest(&windows.argv, &files, "/srv", &linux), None);
    until_near(&probe);

    let nobody = output(&wsl_far_probe(&distro, "p999999999", &instance).expect("a command"));
    assert_eq!(nobody, "ok\0");
    assert_eq!(wsl_far_run(&nobody), None);

    shell.line("exit");
    shell.finished();
}
